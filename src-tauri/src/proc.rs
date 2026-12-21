use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::core::Core;
use crate::util::{
    is_valid_player, now_unix_f64, truncate_chars, JOIN_RE, LEFT_RE, LIST_RE, READY_RE,
};

const RING_SIZE: usize = 3000;
const MAX_LINE_CHARS: usize = 8192;

struct LinesState {
    lines: VecDeque<String>,
    total: u64,
}

pub struct Proc {
    pub name: String,
    pub sdir: Option<PathBuf>,
    pub pid: u32,
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    lines: Mutex<LinesState>,
    pub ready: AtomicBool,
    /// Set when the user (or the scheduler) asked the server to stop; a process exit without
    /// this flag is treated as a crash.
    pub stop_requested: AtomicBool,
    players: Mutex<HashSet<String>>,
    pub started: f64,
    /// True when the server was started in safe mode (without plugins/mods).
    pub safe_mode: bool,
    finished: Mutex<bool>,
    finished_cv: Condvar,
    core: Weak<Core>,
}

impl Proc {
    pub fn new(
        core: Weak<Core>,
        name: &str,
        sdir: Option<PathBuf>,
        mut child: Child,
        safe_mode: bool,
    ) -> Arc<Self> {
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdin = child.stdin.take();
        let pid = child.id();
        let proc = Arc::new(Proc {
            name: name.to_string(),
            sdir,
            pid,
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            lines: Mutex::new(LinesState {
                lines: VecDeque::with_capacity(256),
                total: 0,
            }),
            ready: AtomicBool::new(false),
            stop_requested: AtomicBool::new(false),
            players: Mutex::new(HashSet::new()),
            started: now_unix_f64(),
            safe_mode,
            finished: Mutex::new(false),
            finished_cv: Condvar::new(),
            core,
        });
        if let Some(stderr) = stderr {
            let p2 = proc.clone();
            thread::spawn(move || {
                p2.read_stderr(stderr);
            });
        }
        let p1 = proc.clone();
        thread::spawn(move || {
            if let Some(out) = stdout {
                p1.read_stdout(out);
            }
            p1.finish();
        });
        proc
    }

    fn read_stdout(&self, out: ChildStdout) {
        let mut reader = BufReader::new(out);
        let mut buf: Vec<u8> = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    let raw = String::from_utf8_lossy(&buf).to_string();
                    self.handle_line(&raw);
                }
                Err(_) => break,
            }
        }
    }

    fn read_stderr(&self, err: ChildStderr) {
        let mut reader = BufReader::new(err);
        let mut buf: Vec<u8> = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    // Lines written to stderr are merged into the console, like the old backend.
                    let raw = String::from_utf8_lossy(&buf).to_string();
                    self.handle_line(&raw);
                }
                Err(_) => break,
            }
        }
    }

    fn handle_line(&self, raw: &str) {
        let cleaned = crate::util::ANSI_RE.replace_all(raw, "");
        let cleaned = cleaned.trim_end_matches(['\r', '\n']);
        let ln = truncate_chars(cleaned, MAX_LINE_CHARS);
        self.add(&ln);
        if let Some(c) = LIST_RE.captures(&ln) {
            let mut players = self.players.lock().unwrap();
            players.clear();
            if let Some(list) = c.get(3) {
                for part in list.as_str().split(',') {
                    let name = part.trim();
                    if is_valid_player(name) {
                        players.insert(name.to_string());
                    }
                }
            }
        } else if let Some(c) = JOIN_RE.captures(&ln) {
            if let Some(m) = c.get(1) {
                self.players.lock().unwrap().insert(m.as_str().to_string());
            }
        } else if let Some(c) = LEFT_RE.captures(&ln) {
            if let Some(m) = c.get(1) {
                self.players.lock().unwrap().remove(m.as_str());
            }
        }
        if READY_RE.is_match(&ln) && !self.ready.swap(true, Ordering::SeqCst) {
            if let Some(core) = self.core.upgrade() {
                core.os_notify(
                    "CraftDock",
                    &format!("Server \"{}\" is online and ready to join.", self.name),
                );
            }
        }
    }

    /// Appends a raw line without parsing it as a game event.
    pub fn add(&self, ln: &str) {
        let mut st = self.lines.lock().unwrap();
        if st.lines.len() >= RING_SIZE {
            st.lines.pop_front();
        }
        st.lines.push_back(ln.to_string());
        st.total += 1;
    }

    /// Returns the lines after position `n` and the new total.
    pub fn since(&self, n: u64) -> (Vec<String>, u64) {
        let st = self.lines.lock().unwrap();
        let total = st.total;
        let len = st.lines.len() as u64;
        let first = total.saturating_sub(len);
        let start = n.max(first);
        let skip = (start - first) as usize;
        let out: Vec<String> = st.lines.iter().skip(skip).cloned().collect();
        (out, total)
    }

    pub fn online_players(&self) -> Vec<String> {
        let mut v: Vec<String> = self.players.lock().unwrap().iter().cloned().collect();
        v.sort_by_key(|s| s.to_lowercase());
        v
    }

    pub fn running(&self) -> bool {
        let mut child = self.child.lock().unwrap();
        matches!(child.try_wait(), Ok(None))
    }

    pub fn write_line(&self, line: &str) -> std::io::Result<()> {
        let mut guard = self.stdin.lock().unwrap();
        match guard.as_mut() {
            Some(stdin) => {
                stdin.write_all(line.as_bytes())?;
                stdin.write_all(b"\n")?;
                stdin.flush()
            }
            None => Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "stdin closed",
            )),
        }
    }

    /// Immediately kills the process (used when stdin is already closed).
    pub fn terminate(&self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
    }

    /// Waits up to `timeout` for the process to exit; kills it when the time runs out.
    pub fn wait_or_kill(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let mut child = self.child.lock().unwrap();
                match child.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) => {}
                    Err(_) => return,
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }

    fn finish(self: &Arc<Self>) {
        self.players.lock().unwrap().clear();
        self.add("[server stopped]");
        let ready = self.ready.load(Ordering::SeqCst);
        // Wait up to 30s for the process to exit (it may still be flushing after stdout closed).
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut exited = false;
        let mut exit_code: i32 = -1;
        loop {
            {
                let mut child = self.child.lock().unwrap();
                match child.try_wait() {
                    Ok(Some(st)) => {
                        exited = true;
                        exit_code = st.code().unwrap_or(-1);
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        exited = true;
                        break;
                    }
                }
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if let Some(core) = self.core.upgrade() {
            crate::java::clear_pid(&core, &self.name, self.pid);
            if self.safe_mode {
                if let Some(sd) = &self.sdir {
                    if let Err(e) = core.restore_after_safe_mode(&self.name, sd) {
                        core.push_notice(format!(
                            "Could not restore plugins/mods after safe mode on \"{}\": {e}",
                            self.name
                        ));
                    }
                }
            }
            if exited && ready {
                if let Some(sd) = &self.sdir {
                    let _ = core.auto_backup(&self.name, sd);
                }
            }
            let intentional = self.stop_requested.load(Ordering::SeqCst);
            let is_current = core
                .running_proc(&self.name)
                .map(|p| Arc::ptr_eq(&p, self))
                .unwrap_or(false);
            if exited && !intentional && is_current {
                core.on_unexpected_exit(&self.name, ready, exit_code, self.safe_mode);
            }
        }
        // Close stdin so the child side sees EOF.
        self.stdin.lock().unwrap().take();
        let mut fin = self.finished.lock().unwrap();
        *fin = true;
        self.finished_cv.notify_all();
    }

    #[cfg(test)]
    pub fn is_finished(&self) -> bool {
        *self.finished.lock().unwrap()
    }

    pub fn wait_finished(&self, timeout: Duration) -> bool {
        let mut fin = self.finished.lock().unwrap();
        if *fin {
            return true;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return *fin;
            }
            let (guard, res) = self
                .finished_cv
                .wait_timeout(fin, deadline.saturating_duration_since(now))
                .unwrap();
            fin = guard;
            if *fin || res.timed_out() {
                return *fin;
            }
        }
    }
}
