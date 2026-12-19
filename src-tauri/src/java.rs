use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};
use zip::ZipArchive;

use crate::config::{read_config, write_config};
use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::Paths;
use crate::util::{atomic_write_text, clean_text, is_symlink, zip_entry_parts};

const MAX_JAVA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Java major versions CraftDock can download and manage, one folder per major version.
pub const JAVA_MAJORS: [u32; 3] = [8, 17, 21];

fn adoptium_assets_url(major: u32) -> String {
    format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture=x64&image_type=jdk&os=windows&vendor=eclipse"
    )
}

pub fn managed_root(paths: &Paths) -> PathBuf {
    paths.home.join("java")
}

fn java_exe_in_dir(dir: &Path) -> Option<PathBuf> {
    let exe = dir.join("bin").join(java_exe_name());
    if exe.is_file() && !is_symlink(&exe) {
        Some(exe)
    } else {
        None
    }
}

/// Managed JDK for a specific Java major version (`<home>/java/<major>/...`).
pub fn find_managed_java_major(paths: &Paths, major: u32) -> Option<PathBuf> {
    let root = managed_root(paths).join(major.to_string());
    if let Some(exe) = java_exe_in_dir(&root) {
        return Some(exe);
    }
    let rd = fs::read_dir(&root).ok()?;
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    dirs.sort();
    dirs.into_iter()
        .filter(|p| p.is_dir())
        .find_map(|d| java_exe_in_dir(&d))
}

/// Any managed Java install (prefers the newest major version, also understands the old
/// layout where the JDK was extracted directly inside `<home>/java`).
pub fn find_managed_java(paths: &Paths) -> Option<PathBuf> {
    let root = managed_root(paths);
    if let Some(exe) = java_exe_in_dir(&root) {
        return Some(exe);
    }
    let mut majors: Vec<u32> = Vec::new();
    if let Ok(rd) = fs::read_dir(&root) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Ok(m) = name.parse::<u32>() {
                if entry.path().is_dir() {
                    majors.push(m);
                }
            }
        }
    }
    majors.sort_unstable();
    majors.reverse();
    for m in &majors {
        if let Some(exe) = find_managed_java_major(paths, *m) {
            return Some(exe);
        }
    }
    // Legacy layout: old versions extracted `jdk-21.../bin/java.exe` straight into `<home>/java`.
    let rd = fs::read_dir(&root).ok()?;
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.parse::<u32>().is_err())
                    .unwrap_or(false)
        })
        .collect();
    dirs.sort();
    dirs.reverse();
    dirs.into_iter().find_map(|d| java_exe_in_dir(&d))
}

/// Minecraft's Java requirement: below 1.17 needs Java 8, 1.17 to 1.20.4 needs Java 17,
/// 1.20.5 and newer need Java 21.
pub fn required_java_major(mc_version: &str) -> u32 {
    let v = mc_version.trim();
    let mut parts = v.split(['.', '-', '_']);
    let first = parts.next().unwrap_or("");
    let second = parts.next().unwrap_or("");
    let third = parts.next().unwrap_or("0");
    let minor: u32 = match second.parse() {
        Ok(n) => n,
        Err(_) => return 21,
    };
    if first != "1" {
        return 21;
    }
    let patch: u32 = third.parse().unwrap_or(0);
    if minor < 17 {
        8
    } else if minor == 17 || minor == 18 || minor == 19 || (minor == 20 && patch <= 4) {
        17
    } else {
        21
    }
}

fn java_exe_name() -> &'static str {
    if cfg!(windows) {
        "java.exe"
    } else {
        "java"
    }
}

pub fn valid_custom_java(path: &str) -> ApiResult<Option<PathBuf>> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > 500 || trimmed.chars().any(|c| (c as u32) < 0x20) {
        return Err(ApiError::new("Invalid Java path."));
    }
    let p = PathBuf::from(trimmed);
    if !p.is_file() || is_symlink(&p) {
        return Err(ApiError::new(format!(
            "Java not found at this path: {trimmed}"
        )));
    }
    Ok(Some(p))
}

/// Java used by a server of Minecraft version `mc_version`: per-server override, global
/// override, the managed JDK for the required Java version (8, 17 or 21), any managed JDK,
/// then the Java found in PATH.
pub fn resolve_java_for(core: &Core, meta_java: &str, mc_version: &str) -> ApiResult<PathBuf> {
    if let Some(p) = valid_custom_java(meta_java)? {
        return Ok(p);
    }
    let cfg = read_config(&core.paths);
    if let Some(p) = valid_custom_java(&cfg.java_path)? {
        return Ok(p);
    }
    let major = required_java_major(mc_version);
    if let Some(p) = find_managed_java_major(&core.paths, major) {
        return Ok(p);
    }
    if let Some(p) = find_managed_java(&core.paths) {
        return Ok(p);
    }
    which::which("java").map_err(|_| {
        ApiError::new(format!(
            "Java {major} not found. Download Java {major} in Settings > Java (or install Temurin {major})."
        ))
    })
}

/// Kept for the test-suite (no Minecraft version known -> defaults to Java 21).
#[cfg(test)]
pub fn resolve_java(core: &Core, meta_java: &str) -> ApiResult<PathBuf> {
    resolve_java_for(core, meta_java, "")
}

fn effective_java(core: &Core) -> Option<PathBuf> {
    let cfg = read_config(&core.paths);
    valid_custom_java(&cfg.java_path)
        .ok()
        .flatten()
        .or_else(|| find_managed_java(&core.paths).or_else(|| which::which("java").ok()))
}

pub fn java_version(exe: &Path) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    for line in text.lines() {
        let line = line.trim();
        if let Some(pos) = line.find("version \"") {
            let rest = &line[pos + 9..];
            if let Some(end) = rest.find('"') {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn path_text(p: &Option<PathBuf>) -> String {
    p.as_ref()
        .map(|x| x.to_string_lossy().to_string())
        .unwrap_or_default()
}

pub fn java_info(core: &Core) -> Value {
    let cfg = read_config(&core.paths);
    let system = which::which("java").ok();
    let managed = find_managed_java(&core.paths);
    let effective = effective_java(core);
    let (free, total) = crate::win::free_space(&core.paths.home).unwrap_or((0, 0));
    let system_version = system.as_deref().and_then(java_version);
    let managed_version = managed.as_deref().and_then(java_version);
    let effective_version = effective.as_deref().and_then(java_version);
    let mut managed_majors = serde_json::Map::new();
    for major in JAVA_MAJORS {
        let p = find_managed_java_major(&core.paths, major);
        managed_majors.insert(
            major.to_string(),
            json!({
                "path": path_text(&p),
                "installed": p.is_some(),
                "version": p.as_deref().and_then(java_version),
            }),
        );
    }
    json!({
        "system_path": path_text(&system),
        "system_version": system_version,
        "managed_path": path_text(&managed),
        "managed_version": managed_version,
        "managed_installed": managed.is_some(),
        "managed_majors": managed_majors,
        "effective_path": path_text(&effective),
        "effective_version": effective_version,
        "custom": cfg.java_path,
        "jvm_flags": cfg.jvm_flags,
        "default_ram": cfg.default_ram,
        "system_ram_mb": crate::win::total_memory_mb(),
        "aikar_flags": AIKAR_FLAGS,
        "free": free,
        "total": total,
    })
}

/// Checks whether a Java executable (or the effective app Java when `path` is empty) works.
pub fn validate_java(core: &Core, path: &str) -> Value {
    let trimmed = path.trim();
    let candidate = if trimmed.is_empty() {
        effective_java(core)
    } else {
        match valid_custom_java(trimmed) {
            Ok(Some(p)) => Some(p),
            Ok(None) => effective_java(core),
            Err(e) => {
                return json!({
                    "valid": false,
                    "path": trimmed,
                    "version": Value::Null,
                    "error": e.message,
                })
            }
        }
    };
    let Some(exe) = candidate else {
        return json!({
            "valid": false,
            "path": "",
            "version": Value::Null,
            "error": "Java not found.",
        });
    };
    let version = java_version(&exe);
    json!({
        "valid": true,
        "path": exe.to_string_lossy(),
        "version": version,
        "error": Value::Null,
    })
}

fn java_executable_in_dir(dir: &Path) -> Option<PathBuf> {
    let exe = dir.join("bin").join(java_exe_name());
    if exe.is_file() && !is_symlink(&exe) {
        Some(exe)
    } else {
        let direct = dir.join(java_exe_name());
        if direct.is_file() && !is_symlink(&direct) {
            Some(direct)
        } else {
            None
        }
    }
}

/// Looks for a working Java installation (JAVA_HOME, PATH, managed Java, common install folders).
pub fn detect_java(core: &Core) -> Value {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(jh) = std::env::var_os("JAVA_HOME") {
        if let Some(p) = java_executable_in_dir(Path::new(&jh)) {
            candidates.push(p);
        }
    }
    if let Ok(p) = which::which("java") {
        candidates.push(p);
    }
    if let Some(p) = find_managed_java(&core.paths) {
        candidates.push(p);
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for base in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(pf) = std::env::var_os(base) {
                let pf = PathBuf::from(pf);
                for vendor in [
                    "Java",
                    "Eclipse Adoptium",
                    "Microsoft",
                    "Zulu",
                    "Amazon Corretto",
                ] {
                    roots.push(pf.join(vendor));
                }
            }
        }
    }
    for root in roots {
        let Ok(rd) = fs::read_dir(&root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        dirs.reverse();
        for d in dirs {
            if let Some(p) = java_executable_in_dir(&d) {
                candidates.push(p);
            }
        }
    }
    for exe in candidates {
        if exe.is_file() {
            let version = java_version(&exe);
            return json!({
                "found": true,
                "path": exe.to_string_lossy(),
                "version": version,
            });
        }
    }
    json!({ "found": false, "path": "", "version": Value::Null })
}

pub fn save_config(core: &Core, body: &serde_json::Map<String, Value>) -> ApiResult<Value> {
    let mut cfg = read_config(&core.paths);
    if let Some(v) = body.get("java_path") {
        let s = match v {
            Value::String(s) => s.trim().to_string(),
            Value::Null => String::new(),
            _ => return Err(ApiError::new("Invalid Java path.")),
        };
        if let Some(p) = valid_custom_java(&s)? {
            cfg.java_path = p.to_string_lossy().to_string();
        } else {
            cfg.java_path = String::new();
        }
    }
    if let Some(v) = body.get("jvm_flags") {
        let s = match v {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            _ => return Err(ApiError::new("Invalid JVM flags.")),
        };
        cfg.jvm_flags = clean_text(&s, 2000);
    }
    if let Some(v) = body.get("default_ram") {
        let n = crate::core::parse_int_value(v, "default_ram", 512, 65536)?;
        cfg.default_ram = ((n + 256) / 512 * 512).clamp(512, 65536);
    }
    write_config(&core.paths, &cfg)?;
    Ok(json!({ "ok": true, "default_ram": cfg.default_ram }))
}

fn safe_zip_extract(zip_path: &Path, dest: &Path) -> ApiResult<()> {
    let file = File::open(zip_path)?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| ApiError::new(format!("Invalid Java archive: {e}")))?;
    fs::create_dir_all(dest)?;
    let base = fs::canonicalize(dest)?;
    let mut written: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| ApiError::new(format!("Invalid Java archive: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| ApiError::new(format!("Invalid Java archive: {e}")))?;
        let parts = zip_entry_parts(&name, entry.unix_mode())?;
        if parts.is_empty() {
            continue;
        }
        let mut target = base.clone();
        for part in &parts {
            target.push(part);
        }
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&target)?;
        let copied = io::copy(&mut entry, &mut out)?;
        written = written.saturating_add(copied);
        if written > MAX_JAVA_BYTES {
            return Err(ApiError::new("Java archive is too large."));
        }
    }
    Ok(())
}

/// Downloads a portable Temurin JDK for `major` (8, 17 or 21) into `<home>/java/<major>`.
pub fn install_java_major(core: &Core, major: u32) -> ApiResult<Value> {
    if !JAVA_MAJORS.contains(&major) {
        return Err(ApiError::new("Unsupported Java version (use 8, 17 or 21)."));
    }
    if let Some(existing) = find_managed_java_major(&core.paths, major) {
        let version = java_version(&existing).unwrap_or_default();
        return Ok(json!({
            "ok": true,
            "msg": format!("Java {major} is already installed."),
            "path": existing.to_string_lossy(),
            "version": version,
            "major": major,
        }));
    }
    let assets = core.http_get_json(&adoptium_assets_url(major), 60)?;
    let first = assets
        .as_array()
        .and_then(|a| a.first())
        .ok_or_else(|| ApiError::internal("Unexpected response from Adoptium."))?;
    let link = first
        .get("binary")
        .and_then(|b| b.get("package"))
        .and_then(|p| p.get("link"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::internal("Unexpected response from Adoptium."))?;
    let checksum = first
        .get("binary")
        .and_then(|b| b.get("package"))
        .and_then(|p| p.get("checksum"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::internal("Unexpected response from Adoptium."))?;
    if checksum.len() != 64 || !checksum.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::internal("Unexpected checksum from Adoptium."));
    }
    let version = first
        .get("version")
        .and_then(|v| v.get("semver"))
        .and_then(|v| v.as_str())
        .unwrap_or("21")
        .to_string();
    let root = managed_root(&core.paths).join(major.to_string());
    fs::create_dir_all(&root)?;
    let zip_path = root.join(format!("jdk{major}.zip"));
    let result = (|| -> ApiResult<()> {
        core.download(link, &zip_path, Some("sha256"), Some(checksum))?;
        safe_zip_extract(&zip_path, &root)?;
        Ok(())
    })();
    let _ = fs::remove_file(&zip_path);
    result?;
    let exe = find_managed_java_major(&core.paths, major)
        .ok_or_else(|| ApiError::internal("Java was downloaded but could not be found."))?;
    let detected = java_version(&exe).unwrap_or(version);
    // Clear any custom global path so the freshly installed JDK is used automatically.
    let mut cfg = read_config(&core.paths);
    cfg.java_path = String::new();
    write_config(&core.paths, &cfg)?;
    Ok(json!({
        "ok": true,
        "msg": format!("Java {detected} installed."),
        "path": exe.to_string_lossy(),
        "version": detected,
        "major": major,
    }))
}

/// Splits a JVM flag string into arguments, honouring single and double quotes.
pub fn split_flags(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in s.chars() {
        if c == '\0' || c == '\r' || c == '\n' {
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Aikar's flags, widely used for Paper servers.
pub const AIKAR_FLAGS: &str = "-XX:+UseG1GC -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=200 \
-XX:+UnlockExperimentalVMOptions -XX:+DisableExplicitGC -XX:+AlwaysPreTouch -XX:G1NewSizePercent=30 \
-XX:G1MaxNewSizePercent=40 -XX:G1HeapRegionSize=8M -XX:G1ReservePercent=20 -XX:G1HeapWastePercent=5 \
-XX:G1MixedGCCountTarget=4 -XX:InitiatingHeapOccupancyPercent=15 -XX:G1MixedGCLiveThresholdPercent=90 \
-XX:G1RSetUpdatingPauseTimePercent=5 -XX:SurvivorRatio=32 -XX:+PerfDisableSharedMem \
-XX:MaxTenuringThreshold=1 -Dusing.aikars.flags=https://mcflags.emc.gs -Daikars.new.flags=true";

pub fn write_pid(core: &Core, name: &str, pid: u32) {
    let dir = core.paths.home.join("pids");
    let _ = fs::create_dir_all(&dir);
    let _ = atomic_write_text(&dir.join(format!("{name}.pid")), &pid.to_string());
}

pub fn clear_pid(core: &Core, name: &str, pid: u32) {
    let path = core.paths.home.join("pids").join(format!("{name}.pid"));
    let current = fs::read_to_string(&path).unwrap_or_default();
    if current.trim() == pid.to_string() {
        let _ = fs::remove_file(path);
    }
}

pub fn orphan_pid(core: &Core, name: &str) -> Option<u32> {
    let path = core.paths.home.join("pids").join(format!("{name}.pid"));
    let txt = fs::read_to_string(&path).ok()?;
    let pid = txt.trim().parse::<u32>().ok()?;
    // The PID file of a server running in this session belongs to the tracked process,
    // not to an orphan from a previous session.
    let tracked = {
        let procs: Vec<std::sync::Arc<crate::proc::Proc>> =
            core.running.lock().unwrap().values().cloned().collect();
        procs.iter().any(|p| p.pid == pid && p.running())
    };
    if tracked {
        return None;
    }
    if crate::win::process_alive(pid) && crate::win::process_is_java(pid) {
        Some(pid)
    } else {
        let _ = fs::remove_file(path);
        None
    }
}

/// Records notices for servers that survived a previous CraftDock session (crash/power loss).
pub fn scan_orphans(core: &Core) {
    let dir = core.paths.home.join("pids");
    let Ok(rd) = fs::read_dir(&dir) else {
        return;
    };
    for entry in rd.flatten() {
        let fname = entry.file_name().to_string_lossy().to_string();
        let Some(name) = fname.strip_suffix(".pid") else {
            continue;
        };
        let txt = fs::read_to_string(entry.path()).unwrap_or_default();
        let Ok(pid) = txt.trim().parse::<u32>() else {
            let _ = fs::remove_file(entry.path());
            continue;
        };
        if crate::win::process_alive(pid) && crate::win::process_is_java(pid) {
            core.push_notice(format!(
                "Server \"{name}\" is still running from a previous session (PID {pid}). Use \"Force stop\" in the server header if it blocks the port."
            ));
        } else {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub fn kill_orphan(core: &Core, name: &str) -> ApiResult<Value> {
    let pid = orphan_pid(core, name)
        .ok_or_else(|| ApiError::new("No orphan Java process was found for this server."))?;
    if !crate::win::kill_process(pid) {
        return Err(ApiError::new(
            "Could not stop the orphan process. Close it from Task Manager.",
        ));
    }
    let _ = fs::remove_file(core.paths.home.join("pids").join(format!("{name}.pid")));
    core.push_notice(format!("Stopped the orphan server \"{name}\" (PID {pid})."));
    Ok(json!({ "ok": true }))
}
