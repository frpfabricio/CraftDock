//! Crash diagnosis: when a server stops unexpectedly (or on demand), reads the end of
//! `logs/latest.log` and the newest crash report and explains the most likely cause in
//! plain language, with a suggestion of what to do.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;
use std::time::SystemTime;

use regex::Regex;
use serde_json::{json, Value};

use crate::core::Core;
use crate::error::ApiResult;
use crate::paths::read_meta;
use crate::servertypes::normalize_type;
use crate::util::{now_unix_f64, truncate_chars};

const LOG_TAIL_BYTES: u64 = 256 * 1024;
const REPORT_TAIL_BYTES: u64 = 192 * 1024;
const MAX_DETAILS: usize = 6;

static SUSPECT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:suspected mods?|suspect(?:ed)? mod|mod file|modid|mod id|mod name)\s*[:=]\s*([^\r\n]{1,100})")
        .unwrap()
});

fn read_tail(path: &Path, max_bytes: u64) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len > max_bytes {
        f.seek(SeekFrom::Start(len - max_bytes)).ok()?;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).to_string())
}

fn newest_crash_report(sd: &Path) -> Option<(String, String)> {
    let dir = sd.join("crash-reports");
    let rd = fs::read_dir(&dir).ok()?;
    let mut best: Option<(SystemTime, String, std::path::PathBuf)> = None;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let low = name.to_lowercase();
        if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        if !low.ends_with(".txt") {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        let Ok(mod_time) = md.modified() else {
            continue;
        };
        if best.as_ref().map(|(t, _, _)| mod_time > *t).unwrap_or(true) {
            best = Some((mod_time, name, e.path()));
        }
    }
    best.and_then(|(_, name, path)| read_tail(&path, REPORT_TAIL_BYTES).map(|t| (name, t)))
}

fn matching_lines(text: &str, needles: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.len() < 6 {
            continue;
        }
        let low = line.to_lowercase();
        if needles.iter().any(|n| low.contains(n)) {
            let cleaned = truncate_chars(line, 260);
            if !out.contains(&cleaned) {
                out.push(cleaned);
            }
            if out.len() >= MAX_DETAILS {
                break;
            }
        }
    }
    out
}

struct Finding {
    kind: &'static str,
    title: String,
    summary: String,
    advice: String,
}

fn classify(lower: &str, mc_version: &str, required_java: u32, port: i64, ready: bool) -> Finding {
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));

    if has(&[
        "java.lang.outofmemoryerror",
        "outofmemoryerror",
        "java heap space",
        "gc overhead limit exceeded",
        "insufficient memory",
    ]) {
        return Finding {
            kind: "out_of_memory",
            title: "Not enough memory".to_string(),
            summary: "The server ran out of memory while running.".to_string(),
            advice: "Increase the memory in Settings > Memory (or lower view-distance and remove heavy mods/plugins), then start the server again.".to_string(),
        };
    }
    if has(&[
        "unsupportedclassversionerror",
        "unsupported major.minor version",
        "unsupported class file major version",
        "compiled by a more recent version of the java runtime",
        "has been compiled by a more recent version",
        "class file version",
        "requires java",
        "requires jdk",
    ]) {
        return Finding {
            kind: "java_version",
            title: "Wrong Java version".to_string(),
            summary: format!(
                "This server is for Minecraft {mc_version}, which needs Java {required_java}, but it was started with a different (usually older) Java version."
            ),
            advice: format!(
                "Go to Settings > Java and click \"Download Java {required_java}\", then start the server again. If you chose a custom Java path, clear it so CraftDock picks the right version automatically."
            ),
        };
    }
    if has(&[
        "failed to bind to port",
        "address already in use",
        "perhaps a server is already running on that port",
        "bind exception",
    ]) {
        return Finding {
            kind: "port_in_use",
            title: "Port already in use".to_string(),
            summary: format!(
                "The server could not use port {port} because another program (or another server) is already using it."
            ),
            advice: "Stop the other program/server using this port, or change the port in Settings > Network (CraftDock suggests a free port there).".to_string(),
        };
    }
    if has(&[
        "you need to agree to the eula",
        "eula=false",
        "agree to the eula",
    ]) {
        return Finding {
            kind: "eula",
            title: "Minecraft EULA not accepted".to_string(),
            summary: "The server refused to start because the Minecraft EULA was not accepted.".to_string(),
            advice: "Accept the Minecraft EULA when CraftDock asks (or enable it in Settings > General) and start the server again.".to_string(),
        };
    }
    if has(&[
        "missing or unsupported mandatory dependencies",
        "modresolutionexception",
        "requires mod",
        "requires fabric api",
        "requires fabricapi",
        "requires fabric-api",
        "missing dependency",
        "incompatible mod set",
        "mod '",
        "which is missing",
        "dependency resolution",
    ]) {
        return Finding {
            kind: "missing_dependency",
            title: "Missing or incompatible mod".to_string(),
            summary: "A mod needs another mod (for example Fabric API) that is missing, disabled or for another Minecraft version.".to_string(),
            advice: "Open the Content tab and click \"Check mods/plugins\" to see which dependency is missing, install it, and make sure every mod matches this Minecraft version.".to_string(),
        };
    }
    if has(&[
        "invalid or corrupt jarfile",
        "incompatible mod set",
        "modloadingexception",
        "failed to load mods",
        "error loading mods",
        "mod file is not",
        "not a valid mod",
        "zip file closed",
        "modloadingcrash",
    ]) {
        return Finding {
            kind: "mod_problem",
            title: "Problem with a mod or plugin".to_string(),
            summary: "The server found a corrupted or incompatible mod/plugin file while starting.".to_string(),
            advice: "Open the Content tab and run \"Check mods/plugins\"; remove or disable the file named below (or in the logs) and try again.".to_string(),
        };
    }
    if has(&[
        "watchdog",
        "server thread dump",
        "a single server tick took",
        "can't keep up",
        "server is overloaded",
    ]) {
        return Finding {
            kind: "watchdog",
            title: "Server overloaded (watchdog)".to_string(),
            summary: "The server took too long to respond and was stopped by the watchdog.".to_string(),
            advice: "Give the server more memory in Settings > Memory, reduce view-distance, and remove heavy mods/plugins or datapacks.".to_string(),
        };
    }
    if has(&[
        "encountered an unexpected exception",
        "exception in server tick loop",
        "this crash report has been saved",
        "fatal error",
        "a fatal error has been detected",
        "java.lang.exception",
        "java.lang.error",
        "crash report",
    ]) {
        return Finding {
            kind: "crash",
            title: "The server crashed".to_string(),
            summary: "The server stopped because of an unexpected error.".to_string(),
            advice: "Open the Logs tab and look for the first line with ERROR or \"Caused by\" (shown below when found). If the error mentions a mod or plugin, remove or update it first.".to_string(),
        };
    }
    if !ready {
        return Finding {
            kind: "startup_failed",
            title: "The server stopped before finishing startup".to_string(),
            summary: "The server closed before it was ready to accept players.".to_string(),
            advice: "Open the Logs tab and look for the first ERROR line. Common causes are a wrong Java version, a mod for another Minecraft version, or a port already in use.".to_string(),
        };
    }
    Finding {
        kind: "unknown",
        title: "The server stopped unexpectedly".to_string(),
        summary: "No common cause was found in the logs.".to_string(),
        advice: "Open the Logs tab to see the last lines before the server stopped, and check the crash-reports folder if it exists.".to_string(),
    }
}

/// Analyzes the logs of the server folder and returns a diagnosis object (not stored).
pub fn analyze(
    sd: &Path,
    mc_version: &str,
    stype: &str,
    port: i64,
    ready: bool,
    code: i32,
) -> Value {
    let log_path = sd.join("logs").join("latest.log");
    let log_text = read_tail(&log_path, LOG_TAIL_BYTES).unwrap_or_default();
    let report = newest_crash_report(sd);
    let report_text = report.as_ref().map(|(_, t)| t.as_str()).unwrap_or("");
    let combined = format!("{report_text}\n{log_text}");
    let lower = combined.to_lowercase();
    let required_java = crate::java::required_java_major(mc_version);
    let finding = classify(&lower, mc_version, required_java, port, ready);

    let needles = match finding.kind {
        "out_of_memory" => vec!["outofmemoryerror", "java heap space", "gc overhead"],
        "java_version" => vec![
            "unsupportedclassversionerror",
            "unsupported major.minor",
            "class file version",
            "compiled by a more recent",
            "requires java",
            "requires jdk",
            "java version",
        ],
        "port_in_use" => vec!["bind", "address already in use", "port"],
        "eula" => vec!["eula"],
        "missing_dependency" => vec![
            "requires",
            "missing",
            "dependency",
            "dependencies",
            "modresolution",
            "fabric",
        ],
        "mod_problem" => vec![
            "modloading",
            "mod file",
            "incompatible",
            "corrupt",
            "invalid",
            "failed to load",
            "not a valid mod",
        ],
        "watchdog" => vec!["watchdog", "tick took", "keep up", "thread dump"],
        "startup_failed" | "crash" | "unknown" => vec![
            "error",
            "exception",
            "caused by",
            "fatal",
            "failed",
            "crash",
            "requires",
        ],
        _ => vec!["error", "exception", "caused by", "failed", "crash"],
    };
    let mut details = matching_lines(&combined, &needles);
    if details.is_empty() && !log_text.is_empty() {
        let lines: Vec<&str> = log_text.lines().filter(|l| !l.trim().is_empty()).collect();
        let start = lines.len().saturating_sub(4);
        details = lines[start..]
            .iter()
            .map(|l| truncate_chars(l.trim(), 260))
            .collect();
    }
    let culprit = SUSPECT_RE
        .captures(&combined)
        .map(|c| c[1].trim().trim_end_matches([';', '.']).to_string())
        .filter(|s| !s.is_empty());

    let mut out = json!({
        "available": true,
        "kind": finding.kind,
        "severity": "error",
        "title": finding.title,
        "summary": finding.summary,
        "advice": finding.advice,
        "details": details,
        "exit_code": code,
        "ready": ready,
        "mc_version": mc_version,
        "server_type": stype,
        "required_java": required_java,
        "log_found": !log_text.is_empty(),
        "report_file": report.as_ref().map(|(n, _)| n.clone()),
        "has_report": report.is_some(),
        "diagnosed_at": now_unix_f64() as i64,
    });
    if let Some(c) = culprit {
        out["culprit"] = json!(c);
    }
    out
}

/// Called by the monitor when a process exits without being asked to stop. Stores the
/// diagnosis for the UI and returns it.
pub fn diagnose_crash(core: &Core, name: &str, sd: &Path, ready: bool, code: i32) -> Value {
    let meta = read_meta(sd).ok();
    let mc = meta
        .as_ref()
        .map(|m| m.mc_version.clone())
        .unwrap_or_default();
    let stype = meta
        .as_ref()
        .and_then(|m| normalize_type(&m.server_type).ok())
        .unwrap_or_else(|| "paper".to_string());
    let port = meta.as_ref().map(|m| m.port).unwrap_or(25565);
    let diag = analyze(sd, &mc, &stype, port, ready, code);
    core.set_diagnosis(name, diag.clone());
    core.diag(&format!(
        "Crash diagnosis of \"{name}\": {} ({})",
        diag["title"].as_str().unwrap_or("?"),
        diag["kind"].as_str().unwrap_or("?")
    ));
    diag
}

/// On-demand diagnosis (`POST /servers/{name}/diagnose`).
pub fn diagnose_now(core: &Core, name: &str, sd: &Path) -> ApiResult<Value> {
    let meta = read_meta(sd)?;
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    let prev = core.get_diagnosis(name);
    let ready = prev
        .as_ref()
        .and_then(|v| v.get("ready"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let code = prev
        .as_ref()
        .and_then(|v| v.get("exit_code"))
        .and_then(|v| v.as_i64())
        .unwrap_or(-1) as i32;
    let diag = analyze(sd, &meta.mc_version, &stype, meta.port, ready, code);
    core.set_diagnosis(name, diag.clone());
    Ok(diag)
}

/// `GET /servers/{name}/diagnosis`
pub fn get_diagnosis(core: &Core, name: &str) -> Value {
    match core.get_diagnosis(name) {
        Some(v) => v,
        None => json!({ "available": false }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_for(text: &str, ready: bool) -> String {
        let lower = text.to_lowercase();
        classify(&lower, "1.20.1", 17, 25565, ready)
            .kind
            .to_string()
    }

    #[test]
    fn recognizes_common_crashes() {
        assert_eq!(
            kind_for("java.lang.OutOfMemoryError: Java heap space\n", true),
            "out_of_memory"
        );
        assert_eq!(
            kind_for(
                "java.lang.UnsupportedClassVersionError: class file version 65.0",
                false
            ),
            "java_version"
        );
        assert_eq!(
            kind_for("**** FAILED TO BIND TO PORT!\nThe exception was: java.net.BindException: Address already in use", false),
            "port_in_use"
        );
        assert_eq!(
            kind_for(
                "You need to agree to the EULA in order to run the server.",
                false
            ),
            "eula"
        );
        assert_eq!(
            kind_for(
                "ModResolutionException: Mod 'pfm' requires mod 'fabric-api' which is missing",
                true
            ),
            "missing_dependency"
        );
        assert_eq!(
            kind_for("Watchdog: A single server tick took 60.00 seconds", true),
            "watchdog"
        );
        assert_eq!(kind_for("Some random line\n", false), "startup_failed");
        assert_eq!(kind_for("Some random line\n", true), "unknown");
        assert_eq!(
            kind_for(
                "Encountered an unexpected exception\njava.lang.NullPointerException",
                true
            ),
            "crash"
        );
    }

    #[test]
    fn extracts_details_and_culprit() {
        let dir = std::env::temp_dir().join(format!("craftdock_crash_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("logs")).unwrap();
        fs::create_dir_all(dir.join("crash-reports")).unwrap();
        fs::write(
            dir.join("logs/latest.log"),
            "[12:00:00] [Server thread/ERROR]: Encountered an unexpected exception\nCaused by: java.lang.OutOfMemoryError: Java heap space\n",
        )
        .unwrap();
        fs::write(
            dir.join("crash-reports/crash-2026-01-01_12.00.00-server.txt"),
            "Suspected Mods: examplemod (Example Mod)\njava.lang.OutOfMemoryError: Java heap space\n",
        )
        .unwrap();
        let d = analyze(&dir, "1.20.1", "forge", 25565, true, 1);
        assert_eq!(d["kind"], json!("out_of_memory"));
        assert_eq!(d["has_report"], json!(true));
        assert_eq!(d["culprit"], json!("examplemod (Example Mod)"));
        assert!(!d["details"].as_array().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
