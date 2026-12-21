use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::core::{parse_int_value, value_truthy, Core};
use crate::error::{ApiError, ApiResult};
use crate::paths::{read_meta, safe_name, write_meta, Meta};
use crate::proc::Proc;
use crate::servertypes::{
    content_folder, install, launch_args, launch_ready, missing_message, normalize_type,
    type_label, versions as type_versions,
};
use crate::util::{
    atomic_write_text, clean_text, is_symlink, now_unix_f64, truncate_chars, VER_RE,
};

fn prop_escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        if c == '\\' {
            out.push_str("\\\\");
        } else if (c as u32) < 128 {
            out.push(c);
        } else {
            out.push_str(&format!("\\u{:04x}", c as u32));
        }
    }
    out
}

fn prop_unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let chars: Vec<char> = v.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if next == '\\' {
                out.push('\\');
                i += 2;
                continue;
            }
            if next == 'u' && i + 6 <= chars.len() {
                let hex: String = chars[i + 2..i + 6].iter().collect();
                if hex.chars().all(|c| c.is_ascii_hexdigit()) {
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        // Combine UTF-16 surrogate pairs.
                        if (0xD800..=0xDBFF).contains(&code)
                            && i + 12 <= chars.len()
                            && chars[i + 6] == '\\'
                            && chars[i + 7] == 'u'
                        {
                            let low_hex: String = chars[i + 8..i + 12].iter().collect();
                            if let Ok(low) = u32::from_str_radix(&low_hex, 16) {
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let combined =
                                        0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                    if let Some(ch) = char::from_u32(combined) {
                                        out.push(ch);
                                        i += 12;
                                        continue;
                                    }
                                }
                            }
                        }
                        out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                        i += 6;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn lines_of(text: &str) -> Vec<&str> {
    text.lines().collect()
}

pub fn set_props(sd: &Path, values: &[(String, String)]) -> ApiResult<()> {
    let path = sd.join("server.properties");
    if is_symlink(&path) {
        return Err(ApiError::new("Refusing to write through a symbolic link."));
    }
    let existing = if path.exists() {
        fs::read_to_string(&path).unwrap_or_default()
    } else {
        String::new()
    };
    let mut lines: Vec<String> = lines_of(&existing)
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    let mut pending: Vec<(String, String)> = values.to_vec();
    for ln in lines.iter_mut() {
        if let Some(cap) = crate::util::PROPS_RE.captures(ln) {
            let key = cap.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            if let Some(pos) = pending.iter().position(|(k, _)| k == key) {
                let (k, v) = pending.remove(pos);
                *ln = format!("{k}={v}");
            }
        }
    }
    for (k, v) in pending {
        lines.push(format!("{k}={v}"));
    }
    let mut txt = lines.join("\n");
    txt.push('\n');
    atomic_write_text(&path, &txt)
}

/// Reads raw key/value pairs from server.properties.
fn read_raw_props(sd: &Path) -> HashMap<String, String> {
    let mut raw = HashMap::new();
    let path = sd.join("server.properties");
    if let Ok(text) = fs::read_to_string(&path) {
        for ln in text.lines() {
            if let Some(cap) = crate::util::PROPS_RE.captures(ln) {
                if let (Some(k), Some(v)) = (cap.get(1), cap.get(2)) {
                    raw.insert(k.as_str().trim().to_string(), v.as_str().to_string());
                }
            }
        }
    }
    raw
}

/// Editable server.properties options: key -> type, default and rule.
enum PropRule {
    Str,
    Url,
    Sha1,
    Seed,
    Int(i64, i64),
    Enum(&'static [&'static str]),
    Bool,
}

fn prop_spec(key: &str) -> Option<(&'static str, PropRule)> {
    match key {
        "motd" => Some(("A Minecraft Server", PropRule::Str)),
        "max-players" => Some(("20", PropRule::Int(1, 1000))),
        "gamemode" => Some((
            "survival",
            PropRule::Enum(&["survival", "creative", "adventure", "spectator"]),
        )),
        "difficulty" => Some((
            "easy",
            PropRule::Enum(&["peaceful", "easy", "normal", "hard"]),
        )),
        "hardcore" => Some(("false", PropRule::Bool)),
        "pvp" => Some(("true", PropRule::Bool)),
        "generate-structures" => Some(("true", PropRule::Bool)),
        "level-type" => Some((
            "minecraft:normal",
            PropRule::Enum(&[
                "normal",
                "flat",
                "large_biomes",
                "amplified",
                "single_biome_surface",
                "minecraft:normal",
                "minecraft:flat",
                "minecraft:large_biomes",
                "minecraft:amplified",
                "minecraft:single_biome_surface",
            ]),
        )),
        "view-distance" => Some(("10", PropRule::Int(2, 32))),
        "white-list" => Some(("false", PropRule::Bool)),
        "allow-flight" => Some(("false", PropRule::Bool)),
        "level-seed" => Some(("", PropRule::Seed)),
        "resource-pack" => Some(("", PropRule::Url)),
        "resource-pack-sha1" => Some(("", PropRule::Sha1)),
        "resource-pack-prompt" => Some(("", PropRule::Str)),
        "require-resource-pack" => Some(("false", PropRule::Bool)),
        _ => None,
    }
}

const PROP_KEYS: [&str; 16] = [
    "motd",
    "max-players",
    "gamemode",
    "difficulty",
    "hardcore",
    "pvp",
    "generate-structures",
    "level-type",
    "view-distance",
    "white-list",
    "allow-flight",
    "level-seed",
    "resource-pack",
    "resource-pack-sha1",
    "resource-pack-prompt",
    "require-resource-pack",
];

pub fn get_props(sd: &Path) -> Map<String, Value> {
    let raw = read_raw_props(sd);
    let mut out = Map::new();
    for key in PROP_KEYS {
        let (default, rule) = prop_spec(key).unwrap();
        let value = raw.get(key).cloned().unwrap_or_else(|| default.to_string());
        let value = match rule {
            PropRule::Str => prop_unescape(&value),
            _ => value,
        };
        out.insert(key.to_string(), Value::String(value));
    }
    out
}

#[derive(Serialize)]
struct ServerListEntry {
    name: String,
    mc_version: String,
    server_type: String,
    status: &'static str,
}

/// True when something is already listening (or occupying) the TCP port.
pub fn port_in_use(port: u16) -> bool {
    std::net::TcpListener::bind(("0.0.0.0", port)).is_err()
}

/// Finds the next free TCP port at or after `start` (wraps around the valid range).
pub fn suggest_free_port(start: u16) -> u16 {
    let start = start.clamp(1024, 65535);
    for p in start..=65535u16 {
        if !port_in_use(p) {
            return p;
        }
    }
    for p in 1024..start {
        if !port_in_use(p) {
            return p;
        }
    }
    start
}

fn mt_port(sd: &Path) -> u16 {
    read_meta(sd)
        .map(|m| m.port.clamp(1024, 65535) as u16)
        .unwrap_or(25565)
}

impl Core {
    pub fn list_servers(&self) -> ApiResult<Value> {
        fs::create_dir_all(&self.paths.data)?;
        let mut dirs: Vec<(String, std::path::PathBuf)> = Vec::new();
        if let Ok(rd) = fs::read_dir(&self.paths.data) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') {
                    continue;
                }
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() && entry.path().join("meta.json").is_file() {
                        dirs.push((name, entry.path()));
                    }
                }
            }
        }
        dirs.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = Vec::new();
        for (name, d) in dirs {
            let mt = read_meta(&d)?;
            let stype = normalize_type(&mt.server_type).unwrap_or_else(|_| "paper".to_string());
            out.push(ServerListEntry {
                status: self.status_of(&name),
                name,
                mc_version: mt.mc_version,
                server_type: stype,
            });
        }
        Ok(json!({ "servers": out }))
    }

    pub fn create_server(
        &self,
        name: &str,
        mc_version: &str,
        server_type: &str,
    ) -> ApiResult<Value> {
        let name = safe_name(name)?;
        let stype = normalize_type(server_type)?;
        if !VER_RE.is_match(mc_version) {
            return Err(ApiError::new("Invalid Minecraft version."));
        }
        fs::create_dir_all(&self.paths.data)?;
        let sd = self.paths.data.join(&name);
        if sd.exists() {
            return Err(ApiError::new("A server with this name already exists."));
        }
        fs::create_dir_all(sd.join(content_folder(&stype)))?;
        let cfg = crate::config::read_config(&self.paths);
        let mut meta = Meta::new_typed(&name, mc_version, &stype);
        meta.ram = cfg.default_ram.clamp(512, 65536);
        write_meta(&sd, &meta)?;
        self.diag(&format!(
            "Created server \"{name}\" ({} {mc_version})",
            type_label(&stype)
        ));
        Ok(json!({ "ok": true }))
    }

    pub fn server_info(&self, name: &str) -> ApiResult<Value> {
        let sd = self.sdir_of(name)?;
        let mt = {
            let lock = self.server_lock(name);
            let _g = lock.lock();
            read_meta(&sd)?
        };
        let stype = normalize_type(&mt.server_type).unwrap_or_else(|_| "paper".to_string());
        let mut val = serde_json::to_value(&mt).map_err(|e| ApiError::internal(e.to_string()))?;
        val["server_type"] = json!(stype);
        let obj = val
            .as_object_mut()
            .ok_or_else(|| ApiError::internal("metadata"))?;
        let status = self.status_of(name);
        obj.insert("status".into(), json!(status));
        obj.insert("jvm_flags".into(), json!(mt.jvm_flags));
        obj.insert(
            "has_jar".into(),
            json!(launch_ready(&sd, &stype, &mt.mc_version)),
        );
        obj.insert("folder".into(), json!(sd.to_string_lossy()));
        obj.insert(
            "backups_folder".into(),
            json!(self.paths.backups.join(name).to_string_lossy()),
        );
        let uptime = match self.running_proc(name) {
            Some(pr) if pr.running() => (now_unix_f64() - pr.started) as i64,
            _ => 0,
        };
        obj.insert("uptime".into(), json!(uptime));
        // A live server tracked by this session is never an orphan (its PID is its own).
        let orphan = if status == "stopped" {
            crate::java::orphan_pid(self, name)
        } else {
            None
        };
        obj.insert("orphan_pid".into(), json!(orphan));
        let port = mt_port(&sd);
        let busy = self.status_of(name) == "stopped" && orphan.is_none() && port_in_use(port);
        obj.insert("port_in_use".into(), json!(busy));
        Ok(val)
    }

    pub fn update_server(&self, name: &str, body: &Map<String, Value>) -> ApiResult<Value> {
        let sd = self.sdir_of(name)?;
        let lock = self.server_lock(name);
        let _g = lock.lock();
        let mut mt = read_meta(&sd)?;
        if let Some(v) = body.get("server_type") {
            let cur = normalize_type(&mt.server_type).unwrap_or_else(|_| "paper".to_string());
            let requested = match v {
                Value::String(s) => normalize_type(s)?,
                _ => return Err(ApiError::new("Invalid server type.")),
            };
            if requested != cur {
                return Err(ApiError::new(
                    "The server type cannot be changed after creation.",
                ));
            }
        }
        if let Some(v) = body.get("ram") {
            mt.ram = parse_int_value(v, "ram", 512, 65536)?;
        }
        if let Some(v) = body.get("java_path") {
            let s = match v {
                Value::String(s) => s.trim().to_string(),
                Value::Null => String::new(),
                _ => return Err(ApiError::new("Invalid Java path.")),
            };
            if s.is_empty() {
                mt.java_path = String::new();
            } else if let Some(p) = crate::java::valid_custom_java(&s)? {
                mt.java_path = p.to_string_lossy().to_string();
            } else {
                mt.java_path = String::new();
            }
        }
        if let Some(v) = body.get("jvm_flags") {
            mt.jvm_flags = match v {
                Value::Null => None,
                Value::String(s) => Some(clean_text(s, 2000)),
                _ => return Err(ApiError::new("Invalid JVM flags.")),
            };
        }
        if let Some(v) = body.get("port") {
            mt.port = parse_int_value(v, "port", 1024, 65535)?;
        }
        if let Some(v) = body.get("online_mode") {
            mt.online_mode = value_truthy(v);
        }
        if let Some(v) = body.get("eula") {
            mt.eula = value_truthy(v);
        }
        if let Some(v) = body.get("auto_backup_mins") {
            mt.auto_backup_mins = parse_int_value(v, "auto_backup_mins", 0, 10080)?;
        }
        if let Some(v) = body.get("auto_backup_keep") {
            mt.auto_backup_keep = parse_int_value(v, "auto_backup_keep", 1, 50)?;
        }
        if let Some(v) = body.get("auto_restart_mins") {
            mt.auto_restart_mins = parse_int_value(v, "auto_restart_mins", 0, 10080)?;
        }
        if let Some(v) = body.get("warn_mins") {
            mt.warn_mins = parse_int_value(v, "warn_mins", 0, 60)?;
        }
        if let Some(v) = body.get("auto_restart_crash") {
            mt.auto_restart_crash = value_truthy(v);
        }
        if let Some(v) = body.get("ram_alert_mb") {
            let n = parse_int_value(v, "ram_alert_mb", 0, 65536)?;
            if n > 0 && n < 128 {
                return Err(ApiError::new(
                    "The RAM alert limit must be 0 (off) or at least 128 MB.",
                ));
            }
            mt.ram_alert_mb = n;
        }
        for key in ["auto_restart_time", "auto_stop_time"] {
            if let Some(v) = body.get(key) {
                let s = match v {
                    Value::String(s) => s.trim().to_string(),
                    Value::Null => String::new(),
                    _ => return Err(ApiError::new(format!("Invalid value for {key}."))),
                };
                if !s.is_empty() && !crate::util::TIME_RE.is_match(&s) {
                    return Err(ApiError::new(
                        "Use the 24-hour format HH:MM (for example 04:00) or leave it empty.",
                    ));
                }
                if key == "auto_restart_time" {
                    mt.auto_restart_time = s;
                } else {
                    mt.auto_stop_time = s;
                }
            }
        }
        write_meta(&sd, &mt)?;
        Ok(json!({ "ok": true }))
    }

    pub fn delete_server(&self, name: &str) -> ApiResult<Value> {
        let sd = self.sdir_of(name)?;
        let srv = self.server_lock(name);
        let _sg = srv.lock();
        let bk = self.backup_lock(name);
        let _bg = bk.lock();
        let auto = self.auto_lock(name);
        let _ag = auto.lock();
        if self.status_of(name) != "stopped" {
            return Err(ApiError::new("Stop the server before deleting."));
        }
        // Deleting a server moves it to the trash so it can be restored by mistake.
        self.trash_add("server", name, name, &sd)?;
        let _ = fs::remove_dir_all(self.paths.auto_backups.join(name));
        self.running.lock().unwrap().remove(name);
        self.clear_diagnosis(name);
        crate::history::remove_history(self, name);
        self.diag(&format!("Deleted server \"{name}\""));
        Ok(json!({ "ok": true }))
    }

    /// Clones a stopped server (settings, optional content and worlds) into a new server with a
    /// fresh port. Useful to test a new Minecraft/mod version without risking the original.
    pub fn duplicate_server(&self, name: &str, body: &Map<String, Value>) -> ApiResult<Value> {
        let sd = self.sdir_of(name)?;
        let new_name = match body.get("name") {
            Some(Value::String(s)) => safe_name(s)?,
            _ => {
                return Err(ApiError::new(
                    "Invalid name (use letters, numbers, spaces, - _ .).",
                ))
            }
        };
        let include_content = body
            .get("include_content")
            .map(value_truthy)
            .unwrap_or(true);
        let include_worlds = body.get("include_worlds").map(value_truthy).unwrap_or(true);
        let srv = self.server_lock(name);
        let _sg = srv.lock();
        if self.status_of(name) != "stopped" {
            return Err(ApiError::new("Stop the server before duplicating."));
        }
        fs::create_dir_all(&self.paths.data)?;
        let new_sd = self.paths.data.join(&new_name);
        if new_sd.exists() {
            return Err(ApiError::new("A server with this name already exists."));
        }
        let mut mt = read_meta(&sd)?;
        let stype = normalize_type(&mt.server_type).unwrap_or_else(|_| "paper".to_string());
        let content_dir = content_folder(&stype).to_string();
        let port = (mt.port.clamp(1024, 65535) as u16).saturating_add(1);
        let free_port = suggest_free_port(port.max(1024)) as i64;
        fn copy_tree(
            src: &Path,
            dst: &Path,
            skip_top: &[&str],
            content_dir: &str,
            include_content: bool,
            include_worlds: bool,
        ) -> ApiResult<()> {
            fs::create_dir_all(dst)?;
            for entry in fs::read_dir(src)?.flatten() {
                let p = entry.path();
                if is_symlink(&p) {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy().to_string();
                let low = fname.to_lowercase();
                if skip_top.contains(&low.as_str()) || low.starts_with(".safe-mode-") {
                    continue;
                }
                let ft = entry.file_type()?;
                let target = dst.join(&fname);
                if ft.is_dir() {
                    if !include_content && fname.eq_ignore_ascii_case(content_dir) {
                        continue;
                    }
                    if !include_worlds {
                        let is_world = p.join("level.dat").is_file()
                            || low.ends_with("_nether")
                            || low.ends_with("_the_end");
                        if is_world {
                            continue;
                        }
                    }
                    copy_tree(
                        &p,
                        &target,
                        &[],
                        content_dir,
                        include_content,
                        include_worlds,
                    )?;
                } else if ft.is_file() {
                    fs::copy(&p, &target)?;
                }
            }
            Ok(())
        }
        let skip = [
            "meta.json",
            "logs",
            "crash-reports",
            "cache",
            "tmp",
            "backups",
            "debug",
        ];
        let copied = (|| -> ApiResult<()> {
            copy_tree(
                &sd,
                &new_sd,
                &skip,
                &content_dir,
                include_content,
                include_worlds,
            )?;
            mt.name = new_name.clone();
            mt.port = free_port;
            write_meta(&new_sd, &mt)?;
            set_props(
                &new_sd,
                &[("server-port".to_string(), free_port.to_string())],
            )?;
            Ok(())
        })();
        if let Err(e) = copied {
            let _ = fs::remove_dir_all(&new_sd);
            return Err(e);
        }
        self.diag(&format!(
            "Duplicated server \"{name}\" as \"{new_name}\" (port {free_port})"
        ));
        Ok(json!({ "ok": true, "name": new_name, "port": free_port }))
    }

    pub fn save_props_for_server(
        &self,
        name: &str,
        sd: &Path,
        values: &Map<String, Value>,
    ) -> ApiResult<()> {
        // validate first, then write holding the server lock (same as the old backend)
        let mut clean: Vec<(String, String)> = Vec::new();
        for (k, v) in values {
            let (_, rule) =
                prop_spec(k).ok_or_else(|| ApiError::new(format!("Unknown option: {k}")))?;
            let out = match rule {
                PropRule::Str => {
                    let raw = match v {
                        Value::String(s) => s.clone(),
                        Value::Null => "None".to_string(),
                        other => other.to_string(),
                    };
                    let replaced: String = raw
                        .chars()
                        .map(|c| if (c as u32) <= 0x1f { ' ' } else { c })
                        .collect();
                    let cleaned = truncate_chars(replaced.trim(), 120);
                    prop_escape(&cleaned)
                }
                PropRule::Url => {
                    let raw = match v {
                        Value::String(s) => s.trim().to_string(),
                        Value::Null => String::new(),
                        _ => return Err(ApiError::new(format!("Invalid value for {k}."))),
                    };
                    if raw.is_empty() {
                        String::new()
                    } else if raw.len() > 2048
                        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
                        || !(raw.starts_with("https://") || raw.starts_with("http://"))
                        || url::Url::parse(&raw).is_err()
                    {
                        return Err(ApiError::new(
                            "Use a full http:// or https:// link for the resource pack.",
                        ));
                    } else {
                        raw
                    }
                }
                PropRule::Sha1 => {
                    let raw = match v {
                        Value::String(s) => s.trim().to_lowercase(),
                        Value::Null => String::new(),
                        _ => return Err(ApiError::new(format!("Invalid value for {k}."))),
                    };
                    if !raw.is_empty()
                        && (raw.len() != 40 || !raw.chars().all(|c| c.is_ascii_hexdigit()))
                    {
                        return Err(ApiError::new(
                            "The resource pack SHA-1 must have 40 hexadecimal characters (or be empty).",
                        ));
                    }
                    raw
                }
                PropRule::Seed => {
                    let raw = match v {
                        Value::String(s) => s.trim().to_string(),
                        Value::Null => String::new(),
                        _ => return Err(ApiError::new("Invalid value for level-seed.")),
                    };
                    if raw.len() > 64
                        || !raw
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    {
                        return Err(ApiError::new(
                            "Invalid seed (use letters, numbers, - or _, up to 64 characters).",
                        ));
                    }
                    raw
                }
                PropRule::Int(lo, hi) => parse_int_value(v, k, lo, hi)?.to_string(),
                PropRule::Enum(allowed) => match v {
                    Value::String(s) if allowed.contains(&s.as_str()) => s.clone(),
                    _ => return Err(ApiError::new(format!("Invalid value for {k}."))),
                },
                PropRule::Bool => {
                    let truthy = matches!(v, Value::Bool(true))
                        || matches!(v, Value::String(s) if s == "true" || s == "True")
                        || matches!(v, Value::Number(n) if n.as_f64() == Some(1.0));
                    if truthy {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    }
                }
            };
            clean.push((k.clone(), out));
        }
        let lock = self.server_lock(name);
        let _g = lock.lock();
        set_props(sd, &clean)
    }

    pub fn start_server(&self, name: &str) -> ApiResult<()> {
        self.start_server_with_mode(name, false)
    }

    /// Moves `plugins/` or `mods/` to a hidden backup folder before safe mode starts.
    fn enable_safe_mode_folder(&self, sd: &Path, stype: &str) -> ApiResult<bool> {
        let folder = content_folder(stype);
        let cdir = sd.join(folder);
        let sdir = sd.join(format!(".safe-mode-{folder}"));
        if is_symlink(&cdir) || is_symlink(&sdir) {
            return Err(ApiError::new(
                "Refusing to use safe mode on a symbolic link.",
            ));
        }
        if cdir.is_dir() {
            if sdir.exists() {
                return Err(ApiError::new(
                    "A previous safe mode folder still exists. Restart CraftDock to recover it.",
                ));
            }
            fs::rename(&cdir, &sdir)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn restore_safe_mode_folder(&self, sd: &Path, stype: &str) -> ApiResult<()> {
        let folder = content_folder(stype);
        let cdir = sd.join(folder);
        let sdir = sd.join(format!(".safe-mode-{folder}"));
        if is_symlink(&cdir) || is_symlink(&sdir) {
            return Err(ApiError::new(
                "Refusing to restore safe mode folders through a symbolic link.",
            ));
        }
        if !sdir.is_dir() {
            return Ok(());
        }
        if !cdir.exists() {
            fs::rename(&sdir, &cdir)?;
            return Ok(());
        }
        // Both exist: merge the saved content back without overwriting newer files.
        if cdir.is_dir() {
            if let Ok(rd) = fs::read_dir(&sdir) {
                for e in rd.flatten() {
                    let target = cdir.join(e.file_name());
                    if !target.exists() {
                        let _ = fs::rename(e.path(), target);
                    }
                }
            }
            let _ = fs::remove_dir(&sdir);
        }
        Ok(())
    }

    /// Puts the plugins/mods folder back after a safe mode run and clears the flag.
    pub fn restore_after_safe_mode(&self, name: &str, sd: &Path) -> ApiResult<()> {
        let meta = read_meta(sd)?;
        let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
        self.restore_safe_mode_folder(sd, &stype)?;
        let mut meta = read_meta(sd)?;
        if meta.safe_mode_active {
            meta.safe_mode_active = false;
            write_meta(sd, &meta)?;
        }
        self.diag(&format!(
            "Safe mode ended on server \"{name}\"; plugins/mods restored"
        ));
        Ok(())
    }

    /// Repairs leftover safe mode folders if CraftDock closed while a server was in safe mode.
    pub fn recover_safe_mode(&self) {
        let Ok(rd) = fs::read_dir(&self.paths.data) else {
            return;
        };
        for entry in rd.flatten() {
            let sd = entry.path();
            if !sd.is_dir() || is_symlink(&sd) || !sd.join("meta.json").is_file() {
                continue;
            }
            let Ok(meta) = read_meta(&sd) else { continue };
            let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
            let folder = content_folder(&stype);
            let sdir = sd.join(format!(".safe-mode-{folder}"));
            if !sdir.is_dir() || is_symlink(&sdir) {
                continue;
            }
            if let Err(e) = self.restore_safe_mode_folder(&sd, &stype) {
                self.diag(&format!(
                    "Could not recover safe mode folder in {}: {e}",
                    sd.display()
                ));
                continue;
            }
            if let Ok(mut meta) = read_meta(&sd) {
                if meta.safe_mode_active {
                    meta.safe_mode_active = false;
                    let _ = write_meta(&sd, &meta);
                }
            }
            self.diag(&format!(
                "Recovered plugins/mods folder left by safe mode in {}",
                sd.display()
            ));
        }
    }

    /// Starts a server. With `safe_mode = true` the plugins/mods folder is moved aside so the
    /// server starts without content; it is restored when the server stops.
    pub fn start_server_with_mode(&self, name: &str, safe_mode: bool) -> ApiResult<()> {
        let sd = self.sdir_of(name)?;
        let srv = self.server_lock(name);
        let _sg = srv.lock();
        // Holding auto_lock serializes starts with a still-running temporary backup of the
        // previous instance (which takes auto_lock when it finishes).
        let auto = self.auto_lock(name);
        let _ag = auto.lock();
        if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ApiError::new("CraftDock is closing."));
        }
        if let Some(pr) = self.running_proc(name) {
            if pr.running() {
                return Err(ApiError::new("The server is already running."));
            }
        }
        if let Some(pid) = crate::java::orphan_pid(self, name) {
            return Err(ApiError::new(format!(
                "An old instance of this server is still running (PID {pid}). Use the \"Force stop\" option in the server menu before starting it."
            )));
        }
        let meta = read_meta(&sd)?;
        let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
        let launch = launch_args(&sd, &stype, &meta.mc_version)
            .map_err(|_| ApiError::new(missing_message(&stype)))?;
        if !meta.eula {
            return Err(ApiError::new("Accept the Mojang EULA before starting."));
        }
        let java = crate::java::resolve_java_for(self, &meta.java_path, &meta.mc_version)?;
        let port = parse_int_value(&json!(meta.port), "port", 1024, 65535)?;
        let ram = parse_int_value(&json!(meta.ram), "ram", 512, 65536)?;
        if port_in_use(port as u16) {
            let free = suggest_free_port(port as u16 + 1);
            return Err(ApiError::new(format!(
                "Port {port} is already in use by another program. Change the port in Settings > Network (a free port is {free})."
            )));
        }
        atomic_write_text(&sd.join("eula.txt"), "eula=true\n")?;
        set_props(
            &sd,
            &[
                ("server-port".to_string(), port.to_string()),
                ("online-mode".to_string(), meta.online_mode.to_string()),
            ],
        )?;
        let cfg = crate::config::read_config(&self.paths);
        let mut cmd = Command::new(&java);
        cmd.arg(format!("-Xmx{ram}M"))
            .arg(format!("-Xms{}M", ram.min(1024)));
        let flags = meta.jvm_flags.as_deref().unwrap_or(&cfg.jvm_flags);
        for flag in crate::java::split_flags(flags) {
            cmd.arg(flag);
        }
        for arg in launch {
            cmd.arg(arg);
        }
        cmd.current_dir(&sd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        // Safe mode: move plugins/mods away. A normal start restores any leftover folder first.
        let folder = content_folder(&stype);
        let safe_dir = sd.join(format!(".safe-mode-{folder}"));
        let content_dir = sd.join(folder);
        let safe_moved = if safe_mode {
            self.enable_safe_mode_folder(&sd, &stype)?
        } else {
            self.restore_safe_mode_folder(&sd, &stype)?;
            false
        };
        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                if safe_moved && safe_dir.is_dir() && !content_dir.exists() {
                    let _ = fs::rename(&safe_dir, &content_dir);
                }
                return Err(ApiError::with_code(
                    format!("Could not start Java: {e}"),
                    500,
                ));
            }
        };
        // Tie the Java child to CraftDock: Windows kills it if CraftDock exits or crashes.
        crate::win::assign_child(&child);
        crate::java::write_pid(self, name, child.id());
        self.mon.lock().unwrap().auto_restart_pending.remove(name);
        self.clear_diagnosis(name);
        if let Ok(mut mt) = read_meta(&sd) {
            if mt.safe_mode_active != safe_mode {
                mt.safe_mode_active = safe_mode;
                let _ = write_meta(&sd, &mt);
            }
        }
        let proc_ = Proc::new(self.self_weak(), name, Some(sd), child, safe_mode);
        self.running.lock().unwrap().insert(name.to_string(), proc_);
        self.diag(&format!(
            "Started server \"{name}\" ({}{})",
            type_label(&stype),
            if safe_mode { ", safe mode" } else { "" }
        ));
        Ok(())
    }

    pub fn send_cmd(&self, name: &str, cmd: &str) -> ApiResult<()> {
        if cmd.contains('\r') || cmd.contains('\n') || cmd.contains('\0') {
            return Err(ApiError::new("Invalid command."));
        }
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return Err(ApiError::new("Command cannot be empty."));
        }
        let pr = match self.running_proc(name) {
            Some(p) if p.running() => p,
            _ => return Err(ApiError::new("The server is not running.")),
        };
        pr.write_line(cmd)
            .map_err(|_| ApiError::new("Could not send command to the server."))
    }

    pub fn stop_server(&self, name: &str) -> ApiResult<()> {
        self.mon.lock().unwrap().auto_restart_pending.remove(name);
        let pr = match self.running_proc(name) {
            Some(p) if p.running() => p,
            _ => return Ok(()),
        };
        pr.stop_requested
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let res = pr.write_line("stop");
        if res.is_err() {
            pr.terminate();
        }
        thread::spawn(move || {
            pr.wait_or_kill(Duration::from_secs(45));
        });
        Ok(())
    }

    /// Stops the server and starts it again once the old process has exited.
    pub fn restart_server(&self, name: &str) -> ApiResult<()> {
        let pr = match self.running_proc(name) {
            Some(p) if p.running() => p,
            _ => return Err(ApiError::new("The server is not running.")),
        };
        pr.stop_requested
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let res = pr.write_line("stop");
        if res.is_err() {
            pr.terminate();
        }
        let weak = self.self_weak();
        let sname = name.to_string();
        thread::spawn(move || {
            let name = sname;
            // Give the server time to save and exit; kill it if it hangs past the deadline.
            let deadline = Instant::now() + Duration::from_secs(50);
            let mut finished = false;
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                if pr.wait_finished(Duration::from_millis(250).min(deadline - now)) {
                    finished = true;
                    break;
                }
            }
            if !finished {
                pr.terminate();
                finished = pr.wait_finished(Duration::from_secs(10));
            }
            if let Some(core) = weak.upgrade() {
                if finished
                    && !core.shutting_down.load(std::sync::atomic::Ordering::SeqCst)
                    && core.status_of(&name) == "stopped"
                {
                    if let Err(e) = core.start_server(&name) {
                        core.push_notice(format!("Could not restart the server \"{name}\": {e}"));
                    }
                }
            }
        });
        Ok(())
    }

    pub fn log_since(&self, name: &str, since: u64) -> Value {
        match self.running_proc(name) {
            None => json!({ "lines": [], "next": 0, "status": "stopped" }),
            Some(pr) => {
                let (lines, nxt) = pr.since(since);
                json!({ "lines": lines, "next": nxt, "status": self.status_of(name) })
            }
        }
    }

    pub fn wait_log(&self, pr: &Arc<Proc>, text: &str, start: u64, timeout_secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(timeout_secs);
        while Instant::now() < end && pr.running() {
            let (lines, _) = pr.since(start);
            if lines.iter().any(|l| l.contains(text)) {
                return true;
            }
            thread::sleep(Duration::from_millis(300));
        }
        false
    }

    pub fn paper_download(&self, name: &str) -> ApiResult<Value> {
        let sd = self.sdir_of(name)?;
        let (mc_ver, stype) = {
            let lock = self.server_lock(name);
            let _g = lock.lock();
            let meta = read_meta(&sd)?;
            let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
            if self.status_of(name) != "stopped" {
                return Err(ApiError::new(format!(
                    "Stop the server before updating {}.",
                    type_label(&stype)
                )));
            }
            (meta.mc_version, stype)
        };
        let label = install(self, &sd, &stype, &mc_ver)?;
        self.diag(&format!("Downloaded {label} for \"{name}\""));
        Ok(json!({ "ok": true, "msg": format!("Downloaded: {label}") }))
    }

    pub fn change_version(&self, name: &str, new: &str) -> ApiResult<Value> {
        if !VER_RE.is_match(new) {
            return Err(ApiError::new("Invalid version."));
        }
        let sd = self.sdir_of(name)?;
        let stype;
        {
            let lock = self.server_lock(name);
            let _g = lock.lock();
            if self.status_of(name) != "stopped" {
                return Err(ApiError::new(
                    "Stop the server before changing the version.",
                ));
            }
            let meta = read_meta(&sd)?;
            if new == meta.mc_version {
                return Err(ApiError::new("The server is already on this version."));
            }
            stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
        }
        let versions = type_versions(self, &stype, false)?;
        if !versions.iter().any(|v| v == new) {
            return Err(ApiError::new(format!(
                "{} has no version {new}.",
                type_label(&stype)
            )));
        }
        let srv = self.server_lock(name);
        let _sg = srv.lock();
        let bk = self.backup_lock(name);
        let _bg = bk.lock();
        if self.status_of(name) != "stopped" {
            return Err(ApiError::new(
                "Stop the server before changing the version.",
            ));
        }
        let backup = self.backup_create(name, &sd, "before-version-change")?;
        self.prune_safety_backups(name, 5);
        let label = install(self, &sd, &stype, new)?;
        let mut meta = read_meta(&sd)?;
        meta.mc_version = new.to_string();
        write_meta(&sd, &meta)?;
        let backup_file = backup
            .get("file")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        self.diag(&format!("Changed version of \"{name}\" to {new} ({label})"));
        Ok(json!({
            "ok": true,
            "msg": format!("Now on {label}"),
            "backup": backup_file
        }))
    }

    pub fn shutdown_all(&self) {
        self.shutting_down
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let (names, procs): (Vec<String>, Vec<Arc<Proc>>) = {
            let map = self.running.lock().unwrap();
            (
                map.keys().cloned().collect(),
                map.values().cloned().collect(),
            )
        };
        for n in &names {
            let _ = self.stop_server(n);
        }
        let deadline = Instant::now() + Duration::from_secs(45);
        while Instant::now() < deadline && procs.iter().any(|p| p.running()) {
            thread::sleep(Duration::from_millis(500));
        }
        let wait_until = Instant::now() + Duration::from_secs(90);
        for p in procs {
            let now = Instant::now();
            if now >= wait_until {
                break;
            }
            p.wait_finished(wait_until.saturating_duration_since(now));
        }
    }
}
