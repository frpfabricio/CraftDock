use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;

use parking_lot::ReentrantMutex;
use serde_json::{json, Value};

use crate::error::{ApiError, ApiResult};
use crate::net::Transport;
use crate::paths::{self, Paths};
use crate::proc::Proc;

pub struct LockTable {
    map: Mutex<HashMap<String, Arc<ReentrantMutex<()>>>>,
}

impl LockTable {
    pub fn new() -> Self {
        LockTable {
            map: Mutex::new(HashMap::new()),
        }
    }
    pub fn get(&self, name: &str) -> Arc<ReentrantMutex<()>> {
        let mut map = self.map.lock().unwrap();
        map.entry(name.to_string())
            .or_insert_with(|| Arc::new(ReentrantMutex::new(())))
            .clone()
    }
}

impl Default for LockTable {
    fn default() -> Self {
        Self::new()
    }
}

pub struct VersionCache {
    pub fetched_at: Option<Instant>,
    pub data: Option<Vec<String>>,
}

pub struct Core {
    pub paths: Paths,
    pub transport: Arc<dyn Transport>,
    pub running: Mutex<HashMap<String, Arc<Proc>>>,
    pub server_locks: LockTable,
    pub backup_locks: LockTable,
    pub auto_locks: LockTable,
    /// Version lists cached per server type.
    pub versions: Mutex<HashMap<String, VersionCache>>,
    /// Messages for the UI (orphan servers, crashes, low disk space, scheduled actions).
    pub notices: Mutex<Vec<String>>,
    /// Simple activity timeline shown in the notifications/activity center (newest last).
    pub activity: Mutex<Vec<Value>>,
    /// Monitoring/scheduler state (CPU samples, schedules, crash history).
    pub mon: Mutex<crate::monitor::MonState>,
    /// Last crash diagnosis per server (see `crash.rs`).
    pub diagnoses: Mutex<HashMap<String, Value>>,
    /// Tauri handle used for system tray / Windows notifications (None in tests).
    pub app_handle: Mutex<Option<tauri::AppHandle>>,
    /// Optional Discord Rich Presence worker (see `presence.rs`).
    pub presence: Mutex<crate::presence::PresenceManager>,
    pub shutting_down: std::sync::atomic::AtomicBool,
    /// Serializes writes to the application diagnostic log.
    diag_lock: Mutex<()>,
    self_ref: OnceLock<Weak<Core>>,
}

impl Core {
    pub fn new(base: PathBuf, transport: Arc<dyn Transport>) -> Arc<Self> {
        let paths = Paths::from_env(base);
        Self::from_paths(paths, transport)
    }

    #[cfg(test)]
    pub fn with_home(base: PathBuf, home: PathBuf, transport: Arc<dyn Transport>) -> Arc<Self> {
        let paths = Paths::with_home(base, home);
        Self::from_paths(paths, transport)
    }

    fn from_paths(paths: Paths, transport: Arc<dyn Transport>) -> Arc<Self> {
        let activity = fs::read_to_string(paths.home.join("activity.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
            .unwrap_or_default();
        let core = Arc::new(Core {
            paths,
            transport,
            running: Mutex::new(HashMap::new()),
            server_locks: LockTable::new(),
            backup_locks: LockTable::new(),
            auto_locks: LockTable::new(),
            versions: Mutex::new(HashMap::new()),
            notices: Mutex::new(Vec::new()),
            activity: Mutex::new(activity),
            mon: Mutex::new(crate::monitor::MonState::default()),
            diagnoses: Mutex::new(HashMap::new()),
            app_handle: Mutex::new(None),
            presence: Mutex::new(crate::presence::PresenceManager::new()),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
            diag_lock: Mutex::new(()),
            self_ref: OnceLock::new(),
        });
        let _ = core.self_ref.set(Arc::downgrade(&core));
        core
    }

    pub fn self_weak(&self) -> Weak<Core> {
        self.self_ref.get().cloned().unwrap_or_else(Weak::new)
    }

    /// Creates the data folders and moves data from old locations (next to the old program).
    pub fn init(&self) -> ApiResult<()> {
        self.paths.migrate_old_folders();
        fs::create_dir_all(&self.paths.data)?;
        fs::create_dir_all(&self.paths.backups)?;
        fs::create_dir_all(&self.paths.auto_backups)?;
        fs::create_dir_all(&self.paths.logs)?;
        fs::create_dir_all(&self.paths.trash)?;
        crate::win::init_job();
        self.recover_interrupted_restore();
        self.recover_safe_mode();
        self.trash_purge_expired();
        crate::java::scan_orphans(self);
        self.diag(&format!(
            "CraftDock started. Data folder: {}",
            self.paths.home.display()
        ));
        // Orphans only exist when the debug/old binary left processes behind. A single-instance
        // check happens in `run()` before this.
        Ok(())
    }

    pub fn diag_path(&self) -> PathBuf {
        self.paths.logs.join("craftdock.log")
    }

    /// Appends a line to `<home>/logs/craftdock.log`, rotating to `craftdock.old.log` past 2 MB.
    pub fn diag(&self, msg: &str) {
        let _g = self.diag_lock.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.diag_path();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(md) = fs::metadata(&path) {
            if md.len() > 2 * 1024 * 1024 {
                let old = self.paths.logs.join("craftdock.old.log");
                let _ = fs::remove_file(&old);
                let _ = fs::rename(&path, &old);
            }
        }
        let clean: String = msg
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect();
        let line = format!(
            "[{}] {}\n",
            crate::util::local_strftime(crate::util::now_unix(), "%Y-%m-%d %H:%M:%S"),
            crate::util::truncate_chars(&clean, 2000)
        );
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
            use std::io::Write;
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// Last `max_lines` lines of the diagnostic log.
    pub fn diag_tail(&self, max_lines: usize) -> Vec<String> {
        let Ok(txt) = fs::read_to_string(self.diag_path()) else {
            return Vec::new();
        };
        let mut lines: Vec<String> = txt.lines().map(|l| l.to_string()).collect();
        if lines.len() > max_lines {
            lines = lines.split_off(lines.len() - max_lines);
        }
        lines
    }

    pub fn push_notice(&self, msg: String) {
        self.diag(&format!("NOTICE: {msg}"));
        self.log_activity("notice", None, &msg);
        let mut n = self.notices.lock().unwrap();
        if n.len() >= 50 {
            n.remove(0);
        }
        n.push(msg);
    }

    /// Returns and clears pending notices for the UI.
    pub fn take_notices(&self) -> Vec<String> {
        let mut n = self.notices.lock().unwrap();
        std::mem::take(&mut *n)
    }

    /// Appends a timestamped entry to the activity timeline (capped and stored in
    /// `<home>/activity.json` so the history survives app restarts).
    pub fn log_activity(&self, kind: &str, server: Option<&str>, detail: &str) {
        let ts = crate::util::now_unix_f64();
        let mut items = self.activity.lock().unwrap_or_else(|e| e.into_inner());
        let id = format!("{:.3}-{}", ts, items.len());
        items.push(json!({
            "id": id,
            "ts": ts,
            "kind": kind,
            "server": server.unwrap_or(""),
            "detail": crate::util::truncate_chars(detail.trim(), 500),
        }));
        let overflow = items.len().saturating_sub(200);
        if overflow > 0 {
            items.drain(0..overflow);
        }
        let _ = fs::create_dir_all(&self.paths.home);
        let text = serde_json::to_string_pretty(&*items).unwrap_or_else(|_| "[]".to_string());
        let _ = crate::util::atomic_write_text(&self.paths.home.join("activity.json"), &text);
    }

    /// Activity entries, newest first.
    pub fn activity_list(&self) -> Vec<Value> {
        let items = self.activity.lock().unwrap_or_else(|e| e.into_inner());
        items.iter().rev().cloned().collect()
    }

    /// Removes the whole activity history.
    pub fn activity_clear(&self) {
        let mut items = self.activity.lock().unwrap_or_else(|e| e.into_inner());
        items.clear();
        let _ = fs::create_dir_all(&self.paths.home);
        let _ = crate::util::atomic_write_text(&self.paths.home.join("activity.json"), "[]");
    }

    /// Rolls back a backup restore that was interrupted between the two folder renames.
    /// The swap moves `Servers/<name>` to `Servers/.old-<name>-<uuid>` and then the extracted
    /// folder to `Servers/<name>`. If the app dies in between, the original folder is put back;
    /// if the swap already finished, the leftover `.old-` folder is cleaned up.
    pub fn recover_interrupted_restore(&self) {
        let data = &self.paths.data;
        let Ok(rd) = fs::read_dir(data) else {
            return;
        };
        for entry in rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if fname.starts_with(".restore-") || fname.starts_with(".import-") {
                let _ = fs::remove_dir_all(entry.path());
                continue;
            }
            let Some(rest) = fname.strip_prefix(".old-") else {
                continue;
            };
            if rest.len() <= 33 {
                continue;
            }
            let (name, tail) = rest.split_at(rest.len() - 33);
            let uuid_like =
                tail.starts_with('-') && tail[1..].bytes().all(|b| b.is_ascii_hexdigit());
            if !uuid_like || name.is_empty() {
                continue;
            }
            let target = data.join(name);
            if target.exists() {
                let _ = fs::remove_dir_all(entry.path());
            } else {
                let _ = fs::rename(entry.path(), &target);
            }
        }
    }

    pub fn server_lock(&self, name: &str) -> Arc<ReentrantMutex<()>> {
        self.server_locks.get(name)
    }
    pub fn backup_lock(&self, name: &str) -> Arc<ReentrantMutex<()>> {
        self.backup_locks.get(name)
    }
    pub fn auto_lock(&self, name: &str) -> Arc<ReentrantMutex<()>> {
        self.auto_locks.get(name)
    }

    pub fn sdir_of(&self, name: &str) -> ApiResult<PathBuf> {
        paths::find_server_dir(&self.paths.data, name)
    }

    pub fn running_proc(&self, name: &str) -> Option<Arc<Proc>> {
        self.running.lock().unwrap().get(name).cloned()
    }

    pub fn running_proc_by_dir(&self, sd: &Path) -> Option<Arc<Proc>> {
        let map = self.running.lock().unwrap();
        map.values()
            .find(|p| p.sdir.as_deref() == Some(sd))
            .cloned()
    }

    pub fn status_of(&self, name: &str) -> &'static str {
        match self.running_proc(name) {
            Some(pr) if pr.running() => {
                if pr.ready.load(std::sync::atomic::Ordering::SeqCst) {
                    "ready"
                } else {
                    "starting"
                }
            }
            _ => "stopped",
        }
    }

    pub fn has_running_servers(&self) -> bool {
        let procs: Vec<Arc<Proc>> = self.running.lock().unwrap().values().cloned().collect();
        procs.iter().any(|p| p.running())
    }

    pub fn http_get_json(&self, url: &str, timeout_secs: u64) -> ApiResult<Value> {
        self.transport.get_json(url, timeout_secs)
    }

    pub fn http_get_text(&self, url: &str, timeout_secs: u64) -> ApiResult<String> {
        self.transport.get_text(url, timeout_secs)
    }

    pub fn http_post_json(&self, url: &str, body: &Value, timeout_secs: u64) -> ApiResult<Value> {
        self.transport.post_json(url, body, timeout_secs)
    }

    pub fn set_app_handle(&self, handle: tauri::AppHandle) {
        *self.app_handle.lock().unwrap() = Some(handle);
    }

    /// Sends a Windows notification when notifications are enabled and the app is running.
    pub fn os_notify(&self, title: &str, body: &str) {
        if !crate::config::read_config(&self.paths).notifications {
            return;
        }
        let guard = self.app_handle.lock().unwrap();
        if let Some(app) = guard.as_ref() {
            use tauri_plugin_notification::NotificationExt;
            let _ = app.notification().builder().title(title).body(body).show();
        }
    }

    pub fn set_diagnosis(&self, name: &str, value: Value) {
        self.diagnoses
            .lock()
            .unwrap()
            .insert(name.to_string(), value);
    }

    pub fn get_diagnosis(&self, name: &str) -> Option<Value> {
        self.diagnoses.lock().unwrap().get(name).cloned()
    }

    pub fn clear_diagnosis(&self, name: &str) {
        self.diagnoses.lock().unwrap().remove(name);
    }

    pub fn download(
        &self,
        url: &str,
        dest: &Path,
        algo: Option<&str>,
        expected: Option<&str>,
    ) -> ApiResult<()> {
        self.transport.download(url, dest, algo, expected)
    }
}

/// Python-style integer coercion with clamping; rejects booleans, null and non-numeric text.
pub fn parse_int_value(v: &Value, label: &str, lo: i64, hi: i64) -> ApiResult<i64> {
    let n: i64 = match v {
        Value::Bool(_) | Value::Null => {
            return Err(ApiError::new(format!("Invalid value for {label}.")));
        }
        Value::Number(num) => {
            if let Some(i) = num.as_i64() {
                i
            } else if let Some(f) = num.as_f64() {
                if !f.is_finite() {
                    return Err(ApiError::new(format!("Invalid value for {label}.")));
                }
                // Python int() truncates toward zero; clamp to i64 range before casting.
                if f >= i64::MAX as f64 {
                    i64::MAX
                } else if f <= i64::MIN as f64 {
                    i64::MIN
                } else {
                    f.trunc() as i64
                }
            } else {
                return Err(ApiError::new(format!("Invalid value for {label}.")));
            }
        }
        Value::String(s) => {
            let t = s.trim();
            let invalid = || ApiError::new(format!("Invalid value for {label}."));
            if t.is_empty() {
                return Err(invalid());
            }
            let (neg, digits) = match t.as_bytes()[0] {
                b'-' => (true, &t[1..]),
                b'+' => (false, &t[1..]),
                _ => (false, t),
            };
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
            // Python ints are arbitrary precision: clamp huge values to the i64 range
            // instead of failing to parse them.
            match digits.parse::<i128>() {
                Ok(mag) => {
                    let signed = if neg { -mag } else { mag };
                    signed.clamp(i64::MIN as i128, i64::MAX as i128) as i64
                }
                Err(_) => {
                    if neg {
                        i64::MIN
                    } else {
                        i64::MAX
                    }
                }
            }
        }
        _ => return Err(ApiError::new(format!("Invalid value for {label}."))),
    };
    Ok(n.clamp(lo, hi))
}

/// Python truthiness for JSON values.
pub fn value_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
