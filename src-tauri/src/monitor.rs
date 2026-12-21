//! Background monitoring and automation: CPU/memory stats, crash detection with optional
//! auto-restart, scheduled backups (with retention) and scheduled restart/stop with chat warnings.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::core::Core;
use crate::error::ApiResult;
use crate::paths::{read_meta, Meta};
use crate::util::{now_unix, now_unix_f64};

#[derive(Default)]
pub struct MonState {
    /// Last CPU sample per server: (process CPU time in 100 ns ticks, wall clock instant).
    pub samples: HashMap<String, (u64, Instant)>,
    pub last_backup: HashMap<String, f64>,
    pub restart_anchor: HashMap<String, f64>,
    pub fired: HashSet<String>,
    pub crash_times: HashMap<String, Vec<f64>>,
    pub auto_restart_pending: HashSet<String>,
    /// Last time a history sample was written per server (unix seconds).
    pub last_history: HashMap<String, f64>,
    /// Servers currently above their configured RAM alert limit (re-arms after dropping below 90%).
    pub ram_alerted: HashSet<String>,
    /// Servers that already received a low disk space notice (re-arms after free space grows).
    pub low_disk: HashSet<String>,
}

/// Low disk space threshold: 1 GB free. Re-arms only after 1.5 GB free (avoids repeated notices).
pub const LOW_DISK_BYTES: u64 = 1024 * 1024 * 1024;
pub const LOW_DISK_REARM_BYTES: u64 = 1536 * 1024 * 1024;

/// Returns Some(true) when a notice should be shown, Some(false) to clear the alert state,
/// and None when nothing changes.
pub fn low_disk_transition(free: u64, alerted: bool) -> Option<bool> {
    if alerted {
        if free >= LOW_DISK_REARM_BYTES {
            Some(false)
        } else {
            None
        }
    } else if free < LOW_DISK_BYTES {
        Some(true)
    } else {
        None
    }
}

fn hhmm_to_secs(s: &str) -> Option<i64> {
    let (h, m) = s.split_once(':')?;
    let h: i64 = h.parse().ok()?;
    let m: i64 = m.parse().ok()?;
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return None;
    }
    Some(h * 3600 + m * 60)
}

fn secs_since_midnight() -> i64 {
    use chrono::Timelike;
    let n = chrono::Local::now();
    n.hour() as i64 * 3600 + n.minute() as i64 * 60 + n.second() as i64
}

fn today() -> String {
    crate::util::local_strftime(now_unix(), "%Y-%m-%d")
}

/// Chat warning thresholds in ascending order (10 s, 1 min, configured minutes).
fn warn_thresholds(warn_mins: i64) -> Vec<i64> {
    let mut v: Vec<i64> = vec![10, 60];
    if warn_mins > 0 {
        v.push(warn_mins * 60);
    }
    v.sort_unstable();
    v.dedup();
    v
}

fn warn_label(threshold_secs: i64) -> String {
    if threshold_secs >= 60 {
        let m = threshold_secs / 60;
        format!("{m} minute{}", if m == 1 { "" } else { "s" })
    } else {
        format!("{threshold_secs} seconds")
    }
}

impl Core {
    /// Starts the background thread that runs the scheduler/monitor every 5 seconds.
    pub fn start_background(self: &Arc<Self>) {
        let weak = self.self_weak();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_secs(5));
            let Some(core) = weak.upgrade() else {
                break;
            };
            core.monitor_tick();
        });
    }

    /// Live stats for the server header (CPU % of the whole machine, memory, players).
    pub fn server_stats(&self, name: &str) -> ApiResult<Value> {
        let sd = self.sdir_of(name)?;
        let Some(pr) = self.running_proc(name) else {
            return Ok(json!({ "running": false }));
        };
        if !pr.running() {
            return Ok(json!({ "running": false }));
        }
        let meta = read_meta(&sd).unwrap_or_else(|_| Meta::new(name, ""));
        let ram_bytes = (meta.ram.max(512) as u64) * 1024 * 1024;
        let uptime = (now_unix_f64() - pr.started).max(0.0) as i64;
        let players = pr.online_players().len();
        let mut cpu: Option<f64> = None;
        let mut mem: u64 = 0;
        if let Some((ticks, working_set)) = crate::win::cpu_ticks_and_mem(pr.pid) {
            mem = working_set;
            let now = Instant::now();
            let cores = thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1) as f64;
            let mut mon = self.mon.lock().unwrap();
            if let Some((prev_ticks, prev_at)) = mon.samples.get(name).copied() {
                let wall = now.saturating_duration_since(prev_at).as_secs_f64();
                if wall > 0.05 {
                    let dticks = ticks.saturating_sub(prev_ticks) as f64;
                    let pct = (dticks / 1e7) / wall * 100.0 / cores;
                    cpu = Some(((pct.clamp(0.0, 100.0)) * 10.0).round() / 10.0);
                }
            }
            mon.samples.insert(name.to_string(), (ticks, now));
        }
        Ok(json!({
            "running": true,
            "pid": pr.pid,
            "cpu": cpu,
            "mem": mem,
            "mem_max": ram_bytes,
            "uptime": uptime,
            "players": players,
        }))
    }

    /// Called by `Proc::finish` when a server process exits without being asked to stop.
    pub fn on_unexpected_exit(&self, name: &str, ready: bool, code: i32, safe_mode: bool) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let sd = match self.sdir_of(name) {
            Ok(sd) => sd,
            Err(_) => return,
        };
        let meta = match read_meta(&sd) {
            Ok(m) => m,
            Err(_) => return,
        };
        let code_txt = if code >= 0 {
            format!("exit code {code}")
        } else {
            "no exit code".to_string()
        };
        let diag = crate::crash::diagnose_crash(self, name, &sd, ready, code);
        let diag_title = diag["title"]
            .as_str()
            .unwrap_or("The server stopped unexpectedly")
            .to_string();
        self.os_notify(
            &format!("CraftDock — {name}"),
            &format!("{diag_title}. Open CraftDock to see the details."),
        );
        if safe_mode {
            self.push_notice(format!(
                "Server \"{name}\" stopped unexpectedly in safe mode ({code_txt}). Plugins/mods were restored; automatic crash restart was skipped."
            ));
            return;
        }
        if !ready {
            self.push_notice(format!(
                "Server \"{name}\" exited before it finished starting ({code_txt}). Check the console."
            ));
            return;
        }
        if !meta.auto_restart_crash {
            self.push_notice(format!(
                "Server \"{name}\" crashed ({code_txt}). Auto-restart after a crash is off, so it was not started again."
            ));
            return;
        }
        let now = now_unix_f64();
        let mut allow = false;
        {
            let mut mon = self.mon.lock().unwrap();
            let times = mon.crash_times.entry(name.to_string()).or_default();
            times.retain(|t| now - *t <= 600.0);
            times.push(now);
            let count = times.len();
            if count <= 3 && !mon.auto_restart_pending.contains(name) {
                mon.auto_restart_pending.insert(name.to_string());
                allow = true;
            }
            if count > 3 {
                self.push_notice(format!(
                    "Server \"{name}\" crashed more than 3 times in 10 minutes. Automatic restart was paused to avoid a loop."
                ));
            }
        }
        if !allow {
            return;
        }
        self.push_notice(format!(
            "Server \"{name}\" crashed ({code_txt}). Restarting automatically in 5 seconds..."
        ));
        let weak = self.self_weak();
        let sname = name.to_string();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(5));
            let Some(core) = weak.upgrade() else {
                return;
            };
            let pending = core.mon.lock().unwrap().auto_restart_pending.remove(&sname);
            if !pending || core.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            if core.status_of(&sname) != "stopped" {
                return; // someone started it manually meanwhile
            }
            match core.start_server(&sname) {
                Ok(()) => core.push_notice(format!(
                    "Server \"{sname}\" was restarted automatically after the crash."
                )),
                Err(e) => core.push_notice(format!(
                    "Could not restart server \"{sname}\" after the crash: {e}"
                )),
            }
        });
    }

    pub fn monitor_tick(&self) {
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        self.presence_tick();
        let Ok(rd) = fs::read_dir(&self.paths.data) else {
            return;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let sd = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() || !sd.join("meta.json").is_file() {
                continue;
            }
            let Ok(meta) = read_meta(&sd) else { continue };
            let status = self.status_of(&name);
            self.disk_tick(&name, &sd);
            self.history_tick(&name, &meta, status);
            self.tick_server(&name, &sd, &meta, status);
        }
        let mut mon = self.mon.lock().unwrap();
        if mon.fired.len() > 2000 {
            mon.fired.clear();
        }
        let now = now_unix_f64();
        for v in mon.crash_times.values_mut() {
            v.retain(|t| now - *t <= 600.0);
        }
    }

    /// Warns once when the drive holding a server gets below 1 GB free.
    fn disk_tick(&self, name: &str, sd: &std::path::Path) {
        let Some((free, _)) = crate::win::free_space(sd) else {
            return;
        };
        let alerted = self.mon.lock().unwrap().low_disk.contains(name);
        match low_disk_transition(free, alerted) {
            Some(true) => {
                self.mon.lock().unwrap().low_disk.insert(name.to_string());
                let mb = free / 1024 / 1024;
                let msg = format!(
                    "Low disk space for server \"{name}\": only {mb} MB free. Backups and changes may fail. Free some space on this drive."
                );
                self.os_notify("CraftDock", &msg);
                self.push_notice(msg);
            }
            Some(false) => {
                self.mon.lock().unwrap().low_disk.remove(name);
            }
            None => {}
        }
    }

    /// Records CPU/RAM/players history every 30 seconds and fires the RAM usage alert.
    fn history_tick(&self, name: &str, meta: &Meta, status: &'static str) {
        if status == "stopped" {
            self.mon.lock().unwrap().ram_alerted.remove(name);
            return;
        }
        let Some(pr) = self.running_proc(name) else {
            return;
        };
        if !pr.running() {
            return;
        }
        let Some((ticks, working_set)) = crate::win::cpu_ticks_and_mem(pr.pid) else {
            return;
        };
        let mem_mb = working_set as f64 / 1_048_576.0;
        let now = now_unix_f64();
        if meta.ram_alert_mb > 0 {
            let crossing = {
                let mut mon = self.mon.lock().unwrap();
                crate::history::ram_alert_crosses(
                    &mut mon.ram_alerted,
                    name,
                    mem_mb,
                    meta.ram_alert_mb,
                )
            };
            if crossing {
                let msg = format!(
                    "Server \"{name}\" is using {:.0} MB of RAM, above the alert limit of {} MB.",
                    mem_mb, meta.ram_alert_mb
                );
                self.os_notify("CraftDock", &msg);
                self.push_notice(msg);
            }
        }
        let due = {
            let mut mon = self.mon.lock().unwrap();
            let due = !matches!(
                mon.last_history.get(name),
                Some(t) if now - *t < crate::history::sample_interval()
            );
            if due {
                mon.last_history.insert(name.to_string(), now);
            }
            due
        };
        if !due {
            return;
        }
        let now_i = Instant::now();
        let mut cpu = 0.0f64;
        {
            let cores = thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1) as f64;
            let mut mon = self.mon.lock().unwrap();
            if let Some((prev_ticks, prev_at)) = mon.samples.get(name).copied() {
                let wall = now_i.saturating_duration_since(prev_at).as_secs_f64();
                if wall > 0.05 {
                    let dticks = ticks.saturating_sub(prev_ticks) as f64;
                    let pct = (dticks / 1e7) / wall * 100.0 / cores;
                    cpu = ((pct.clamp(0.0, 100.0)) * 10.0).round() / 10.0;
                }
            }
            mon.samples.insert(name.to_string(), (ticks, now_i));
        }
        let players = pr.online_players().len() as u32;
        crate::history::record_sample(self, name, cpu, mem_mb, players);
    }

    fn tick_server(&self, name: &str, sd: &std::path::Path, meta: &Meta, status: &'static str) {
        let now = now_unix_f64();
        let ready = status == "ready";

        // ---- automatic backups ----
        if meta.auto_backup_mins > 0 {
            let due = {
                let mut mon = self.mon.lock().unwrap();
                if !ready {
                    mon.last_backup.insert(name.to_string(), now);
                    false
                } else {
                    let last = *mon.last_backup.entry(name.to_string()).or_insert(now);
                    if now - last >= (meta.auto_backup_mins as f64) * 60.0 {
                        mon.last_backup.insert(name.to_string(), now);
                        true
                    } else {
                        false
                    }
                }
            };
            if due {
                let weak = self.self_weak();
                let sname = name.to_string();
                let sdir = sd.to_path_buf();
                thread::spawn(move || {
                    if let Some(core) = weak.upgrade() {
                        match core.scheduled_backup(&sname, &sdir) {
                            Ok(r) => {
                                let file = r
                                    .get("file")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("backup")
                                    .to_string();
                                core.push_notice(format!(
                                    "Automatic backup of \"{sname}\" created: {file}"
                                ));
                            }
                            Err(e) => core.push_notice(format!(
                                "Automatic backup of \"{sname}\" failed: {e}"
                            )),
                        }
                    }
                });
            }
        }

        // ---- daily restart / stop times ----
        if ready {
            let now_secs = secs_since_midnight();
            let date = today();
            for (kind, time_str) in [
                ("restart", meta.auto_restart_time.as_str()),
                ("stop", meta.auto_stop_time.as_str()),
            ] {
                let Some(target) = hhmm_to_secs(time_str.trim()) else {
                    continue;
                };
                let mut diff = target - now_secs;
                if diff < -43200 {
                    diff += 86400;
                } else if diff > 43200 {
                    diff -= 86400;
                }
                let verb = if kind == "restart" { "restart" } else { "stop" };
                // chat warning: fire the closest threshold that has not been announced yet
                let mut warning: Option<i64> = None;
                if diff > 0 {
                    let thresholds = warn_thresholds(meta.warn_mins);
                    let mut mon = self.mon.lock().unwrap();
                    if let Some(&t) = thresholds.iter().find(|&&t| diff <= t) {
                        let key = format!("{name}:d:{date}:{kind}:w{t}");
                        if !mon.fired.contains(&key) {
                            for tt in thresholds.iter().filter(|&&tt| tt >= t) {
                                mon.fired.insert(format!("{name}:d:{date}:{kind}:w{tt}"));
                            }
                            warning = Some(t);
                        }
                    }
                }
                if let Some(t) = warning {
                    let _ = self.send_cmd(
                        name,
                        &format!("say [CraftDock] Server will {verb} in {}.", warn_label(t)),
                    );
                }
                if diff <= 0 && diff > -90 {
                    let key = format!("{name}:d:{date}:{kind}:run");
                    let fire = {
                        let mut mon = self.mon.lock().unwrap();
                        mon.fired.insert(key)
                    };
                    if fire {
                        let _ = self
                            .send_cmd(name, &format!("say [CraftDock] Server is {verb}ing now."));
                        self.fire_action(name, kind);
                    }
                }
            }
        }

        // ---- restart every N minutes ----
        if meta.auto_restart_mins > 0 {
            let mut warning: Option<i64> = None;
            let mut fire = false;
            {
                let mut mon = self.mon.lock().unwrap();
                let anchor = *mon.restart_anchor.entry(name.to_string()).or_insert(now);
                if !ready {
                    mon.restart_anchor.insert(name.to_string(), now);
                } else {
                    let next = anchor + (meta.auto_restart_mins as f64) * 60.0;
                    let diff = next - now;
                    if diff > 0.0 {
                        let thresholds = warn_thresholds(meta.warn_mins);
                        if let Some(&t) = thresholds.iter().find(|&&t| diff <= t as f64) {
                            let key = format!("{name}:i:{}:w{t}", next as i64);
                            if !mon.fired.contains(&key) {
                                for tt in thresholds.iter().filter(|&&tt| tt >= t) {
                                    mon.fired.insert(format!("{name}:i:{}:w{tt}", next as i64));
                                }
                                warning = Some(t);
                            }
                        }
                    } else if now - next < 90.0 {
                        let key = format!("{name}:i:{}:run", next as i64);
                        if mon.fired.insert(key) {
                            fire = true;
                            mon.restart_anchor.insert(name.to_string(), now);
                        }
                    } else {
                        mon.restart_anchor.insert(name.to_string(), now);
                    }
                }
            }
            if let Some(t) = warning {
                let _ = self.send_cmd(
                    name,
                    &format!("say [CraftDock] Server will restart in {}.", warn_label(t)),
                );
            }
            if fire {
                let _ = self.send_cmd(name, "say [CraftDock] Server is restarting now.");
                self.fire_action(name, "restart");
            }
        }
    }

    fn fire_action(&self, name: &str, kind: &str) {
        if kind == "restart" {
            match self.restart_server(name) {
                Ok(()) => {
                    let msg = format!("Scheduled restart: server \"{name}\" is restarting.");
                    self.os_notify("CraftDock", &msg);
                    self.push_notice(msg)
                }
                Err(e) => self.push_notice(format!("Scheduled restart of \"{name}\" failed: {e}")),
            }
        } else {
            match self.stop_server(name) {
                Ok(()) => {
                    let msg = format!("Scheduled stop: server \"{name}\" is stopping.");
                    self.os_notify("CraftDock", &msg);
                    self.push_notice(msg)
                }
                Err(e) => self.push_notice(format!("Scheduled stop of \"{name}\" failed: {e}")),
            }
        }
    }
}
