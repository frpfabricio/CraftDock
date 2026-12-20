//! Usage history (CPU, RAM and players over the last week) and RAM alert state helpers.
//!
//! Samples are recorded by the background monitor every 30 seconds while a server is running
//! and stored per server in `<home>/history/<server>.json`.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::util::{atomic_write_text, now_unix};

const SAMPLE_INTERVAL_SECS: f64 = 30.0;
const WEEK_SECS: i64 = 7 * 86400;
const MAX_SAMPLES: usize = 20160; // 7 days at 30 s

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistorySample {
    /// Unix timestamp in seconds.
    pub t: i64,
    /// CPU usage of the server process (% of the whole machine).
    pub cpu: f64,
    /// Resident memory in MB.
    pub mem_mb: f64,
    pub players: u32,
}

fn history_dir(core: &Core) -> PathBuf {
    core.paths.home.join("history")
}

fn history_file(core: &Core, name: &str) -> PathBuf {
    history_dir(core).join(format!("{name}.json"))
}

pub fn sample_interval() -> f64 {
    SAMPLE_INTERVAL_SECS
}

pub fn record_sample(core: &Core, name: &str, cpu: f64, mem_mb: f64, players: u32) {
    let path = history_file(core, name);
    let now = now_unix();
    let mut samples: Vec<HistorySample> = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<HistorySample>>(&t).ok())
        .unwrap_or_default();
    samples.push(HistorySample {
        t: now,
        cpu: ((cpu.clamp(0.0, 100.0)) * 10.0).round() / 10.0,
        mem_mb: ((mem_mb.max(0.0)) * 10.0).round() / 10.0,
        players,
    });
    samples.retain(|s| now - s.t <= WEEK_SECS);
    if samples.len() > MAX_SAMPLES {
        let drop_n = samples.len() - MAX_SAMPLES;
        samples.drain(0..drop_n);
    }
    if let Ok(txt) = serde_json::to_string(&samples) {
        let _ = atomic_write_text(&path, &txt);
    }
}

pub fn remove_history(core: &Core, name: &str) {
    let _ = fs::remove_file(history_file(core, name));
}

/// Returns `true` only when a server crosses its RAM limit (`limit_mb > 0`), then keeps returning
/// `false` until usage drops below 90% of the limit (so a single spike fires one alert).
pub fn ram_alert_crosses(
    alerted: &mut HashSet<String>,
    name: &str,
    mem_mb: f64,
    limit_mb: i64,
) -> bool {
    if limit_mb <= 0 {
        alerted.remove(name);
        return false;
    }
    let limit = limit_mb as f64;
    if mem_mb >= limit {
        alerted.insert(name.to_string())
    } else {
        if mem_mb < limit * 0.9 {
            alerted.remove(name);
        }
        false
    }
}

pub fn server_history(core: &Core, name: &str, range: &str) -> ApiResult<Value> {
    let _ = core.sdir_of(name)?;
    let window = match range {
        "day" | "" => 86400,
        "week" => WEEK_SECS,
        _ => return Err(ApiError::new("Invalid range (use day or week).")),
    };
    let now = now_unix();
    let samples: Vec<HistorySample> = fs::read_to_string(history_file(core, name))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<HistorySample>>(&t).ok())
        .unwrap_or_default();
    let samples: Vec<HistorySample> = samples
        .into_iter()
        .filter(|s| s.t >= now - window && s.t <= now + 60)
        .collect();
    Ok(json!({
        "range": if window == 86400 { "day" } else { "week" },
        "now": now,
        "samples": samples,
    }))
}
