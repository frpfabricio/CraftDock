//! Small Windows-only helpers: a job object that kills child servers when CraftDock exits,
//! process inspection (for orphan detection and live stats) and free disk space.

#[cfg(windows)]
mod imp {
    use std::path::Path;
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    static JOB: OnceLock<usize> = OnceLock::new();

    /// Creates the process-wide job object. Every Java child is assigned to it, so Windows
    /// terminates them even if CraftDock crashes (the handle closes with the process).
    pub fn init_job() -> bool {
        if JOB.get().is_some() {
            return true;
        }
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return false;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                let _ = CloseHandle(job);
                return false;
            }
            let _ = JOB.set(job as usize);
            true
        }
    }

    pub fn assign_child(child: &std::process::Child) {
        let Some(&job) = JOB.get() else {
            return;
        };
        use std::os::windows::io::AsRawHandle;
        let handle = child.as_raw_handle() as HANDLE;
        unsafe {
            let _ = AssignProcessToJobObject(job as HANDLE, handle);
        }
    }

    fn open(pid: u32, access: u32) -> HANDLE {
        unsafe { OpenProcess(access, 0, pid) }
    }

    pub fn process_alive(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION);
        if h.is_null() {
            return false;
        }
        unsafe {
            let _ = CloseHandle(h);
        }
        true
    }

    /// True when the process executable looks like a Java launcher.
    pub fn process_is_java(pid: u32) -> bool {
        let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION);
        if h.is_null() {
            return false;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) };
        unsafe {
            let _ = CloseHandle(h);
        }
        if ok == 0 {
            return false;
        }
        let exe = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
        exe.ends_with("java.exe") || exe.ends_with("javaw.exe")
    }

    pub fn kill_process(pid: u32) -> bool {
        let h = open(pid, PROCESS_TERMINATE);
        if h.is_null() {
            return false;
        }
        let ok = unsafe { TerminateProcess(h, 1) };
        unsafe {
            let _ = CloseHandle(h);
        }
        ok != 0
    }

    fn filetime_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
    }

    /// Returns (CPU time in 100 ns units, working set in bytes) for a process.
    pub fn cpu_ticks_and_mem(pid: u32) -> Option<(u64, u64)> {
        let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION);
        if h.is_null() {
            return None;
        }
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mem_ok = unsafe { K32GetProcessMemoryInfo(h, &mut counters, counters.cb) };
        let mut creation: FILETIME = unsafe { std::mem::zeroed() };
        let mut exit: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
        let mut user: FILETIME = unsafe { std::mem::zeroed() };
        let times_ok =
            unsafe { GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user) };
        unsafe {
            let _ = CloseHandle(h);
        }
        if times_ok == 0 {
            return None;
        }
        let ticks = filetime_to_u64(kernel).saturating_add(filetime_to_u64(user));
        let mem = if mem_ok != 0 {
            counters.WorkingSetSize as u64
        } else {
            0
        };
        Some((ticks, mem))
    }

    /// Creates a named mutex. Returns false when another CraftDock instance already holds it.
    pub fn acquire_single_instance() -> bool {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        static MUTEX: OnceLock<isize> = OnceLock::new();
        let name: Vec<u16> = "Local\\CraftDock_SingleInstance"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if h.is_null() {
                return true; // cannot create the mutex: do not block the app
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return false;
            }
            let _ = MUTEX.set(h as isize);
            true
        }
    }

    /// Brings the window with the given title to the foreground (used on a second launch).
    pub fn focus_window(title: &str) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
        };
        let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let hwnd = FindWindowW(std::ptr::null(), wide.as_ptr());
            if !hwnd.is_null() {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                } else {
                    ShowWindow(hwnd, SW_SHOW);
                }
                SetForegroundWindow(hwnd);
            }
        }
    }

    /// Total physical RAM in MB (0 when it cannot be determined).
    pub fn total_memory_mb() -> u64 {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
            status.ullTotalPhys / (1024 * 1024)
        } else {
            0
        }
    }

    /// Returns (free bytes, total bytes) for the volume that contains `path`.
    pub fn free_space(path: &Path) -> Option<(u64, u64)> {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free: u64 = 0;
        let mut total: u64 = 0;
        let mut total_free: u64 = 0;
        let ok =
            unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut total_free) };
        if ok == 0 {
            None
        } else {
            Some((free, total))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    pub fn init_job() -> bool {
        false
    }
    pub fn assign_child(_child: &std::process::Child) {}
    pub fn process_alive(_pid: u32) -> bool {
        false
    }
    pub fn process_is_java(_pid: u32) -> bool {
        false
    }
    pub fn kill_process(_pid: u32) -> bool {
        false
    }
    pub fn cpu_ticks_and_mem(_pid: u32) -> Option<(u64, u64)> {
        None
    }
    pub fn acquire_single_instance() -> bool {
        true
    }
    pub fn focus_window(_title: &str) {}
    pub fn total_memory_mb() -> u64 {
        0
    }
    pub fn free_space(_path: &Path) -> Option<(u64, u64)> {
        None
    }
}

pub use imp::*;
