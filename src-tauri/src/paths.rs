use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{ApiError, ApiResult};
use crate::util::{
    atomic_write_text, is_safe_id, is_symlink, is_valid_player, ENTRY_RE, NAME_RE, WIN_RESERVED_RE,
};

pub const HIDDEN_FILES: [&str; 1] = ["meta.json"];

#[derive(Debug, Clone)]
pub struct Paths {
    pub base: PathBuf,
    pub home: PathBuf,
    pub data: PathBuf,
    pub backups: PathBuf,
    pub auto_backups: PathBuf,
    pub logs: PathBuf,
    pub trash: PathBuf,
}

impl Paths {
    pub fn from_env(base: PathBuf) -> Self {
        let home = if let Some(h) = std::env::var_os("CRAFTDOCK_HOME") {
            PathBuf::from(h)
        } else if cfg!(windows) {
            match std::env::var_os("APPDATA") {
                Some(a) => PathBuf::from(a).join(".craftdock"),
                None => fallback_home().join(".craftdock"),
            }
        } else {
            fallback_home().join(".craftdock")
        };
        Self::with_home(base, home)
    }

    pub fn with_home(base: PathBuf, home: PathBuf) -> Self {
        let logs = home.join("logs");
        Paths {
            data: home.join("Servers"),
            backups: home.join("Backups"),
            auto_backups: home.join("AutoBackups"),
            logs,
            trash: home.join("Trash"),
            home,
            base,
        }
    }

    /// Older versions kept data next to the program; move it to `%APPDATA%\.craftdock`.
    pub fn migrate_old_folders(&self) {
        let _ = fs::create_dir_all(&self.home);
        let legacy = [
            (self.base.join("dados").join("servidores"), &self.data),
            (self.base.join("Data").join("Servers"), &self.data),
            (self.base.join("Data").join("Backups"), &self.backups),
        ];
        for (old, new) in legacy {
            if old.is_dir() && !new.exists() {
                let same = match (fs::canonicalize(&old), fs::canonicalize(new)) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                };
                if !same {
                    // Rename works on the same drive; if it fails the app keeps working with the new empty folder.
                    let _ = fs::rename(&old, new);
                }
            }
        }
        let _ = fs::remove_dir(self.base.join("dados"));
        let _ = fs::remove_dir(self.base.join("Data"));
    }
}

fn fallback_home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn safe_name(name: &str) -> ApiResult<String> {
    if name != name.trim()
        || !NAME_RE.is_match(name)
        || name.ends_with('.')
        || WIN_RESERVED_RE.is_match(name)
    {
        return Err(ApiError::new(
            "Invalid name (use letters, numbers, spaces, - _ .).",
        ));
    }
    Ok(name.to_string())
}

pub fn safe_id(pid: &str) -> ApiResult<String> {
    if !is_safe_id(pid) {
        return Err(ApiError::new("Invalid plugin ID."));
    }
    Ok(pid.to_string())
}

pub fn check_player(p: &str) -> ApiResult<String> {
    if !is_valid_player(p) {
        return Err(ApiError::new("Invalid player name."));
    }
    Ok(p.to_string())
}

pub fn entry_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if !ENTRY_RE.is_match(name)
        || name == "."
        || name == ".."
        || name.ends_with('.')
        || WIN_RESERVED_RE.is_match(name)
    {
        return Err(ApiError::new("Invalid name."));
    }
    Ok(name.to_string())
}

pub fn safe_jar(name: &str) -> ApiResult<String> {
    if name.contains('/') || name.contains('\\') {
        return Err(ApiError::new("Invalid file name."));
    }
    let name = name.trim();
    if !ENTRY_RE.is_match(name)
        || name.starts_with('.')
        || name.ends_with('.')
        || WIN_RESERVED_RE.is_match(name)
        || !name.to_lowercase().ends_with(".jar")
    {
        return Err(ApiError::new("Invalid file name."));
    }
    Ok(name.to_string())
}

pub fn safe_zip(name: &str) -> ApiResult<String> {
    if name.contains('/') || name.contains('\\') {
        return Err(ApiError::new("Invalid backup name."));
    }
    let name = name.trim();
    if !ENTRY_RE.is_match(name)
        || name.starts_with('.')
        || name.ends_with('.')
        || WIN_RESERVED_RE.is_match(name)
        || !name.to_lowercase().ends_with(".zip")
    {
        return Err(ApiError::new("Invalid backup name."));
    }
    Ok(name.to_string())
}

/// Resolves a path relative to the server folder, blocking `..`, drive letters, reserved names
/// and symbolic links pointing anywhere.
pub fn rel_path(sd: &Path, rel: &str) -> ApiResult<PathBuf> {
    if rel.contains('\0') || rel.contains(':') {
        return Err(ApiError::new("Invalid path."));
    }
    let base = fs::canonicalize(sd)?;
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_matches('/').to_string();
    let mut cur = base.clone();
    if !rel.is_empty() {
        let parts: Vec<&str> = rel.split('/').collect();
        for part in &parts {
            if part.is_empty()
                || *part != part.trim()
                || *part == "."
                || *part == ".."
                || part.ends_with('.')
                || WIN_RESERVED_RE.is_match(part)
            {
                return Err(ApiError::new("Invalid path."));
            }
            cur = cur.join(part);
            if is_symlink(&cur) {
                return Err(ApiError::new("Symbolic links are not accessible."));
            }
        }
        if HIDDEN_FILES.contains(&parts[0].to_lowercase().as_str()) {
            return Err(ApiError::new("This file is internal to CraftDock."));
        }
    }
    if cur.parent() == Some(base.as_path()) {
        if let Some(name) = cur.file_name() {
            if HIDDEN_FILES.contains(&name.to_string_lossy().to_lowercase().as_str()) {
                return Err(ApiError::new("This file is internal to CraftDock."));
            }
        }
    }
    Ok(cur)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginMeta {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub version_id: String,
    /// Pinned content is skipped by "Update all" so a working setup is not changed by accident.
    #[serde(default)]
    pub pinned: bool,
    #[serde(flatten, default)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub name: String,
    #[serde(default)]
    pub mc_version: String,
    /// Server software: paper, purpur, fabric, forge or neoforge.
    #[serde(default = "default_server_type")]
    pub server_type: String,
    #[serde(default = "default_ram")]
    pub ram: i64,
    #[serde(default = "default_port")]
    pub port: i64,
    #[serde(default = "default_true")]
    pub online_mode: bool,
    #[serde(default)]
    pub eula: bool,
    #[serde(default)]
    pub plugins: BTreeMap<String, PluginMeta>,
    /// Scheduled backup interval in minutes (0 = off).
    #[serde(default)]
    pub auto_backup_mins: i64,
    /// How many scheduled ("auto") backups to keep in the Backups folder.
    #[serde(default = "default_backup_keep")]
    pub auto_backup_keep: i64,
    /// Restart interval in minutes (0 = off).
    #[serde(default)]
    pub auto_restart_mins: i64,
    /// Daily restart time "HH:MM" (empty = off).
    #[serde(default)]
    pub auto_restart_time: String,
    /// Daily stop time "HH:MM" (empty = off).
    #[serde(default)]
    pub auto_stop_time: String,
    /// Minutes before a scheduled restart/stop to warn players in chat.
    #[serde(default = "default_warn_mins")]
    pub warn_mins: i64,
    /// Per-server Java arguments override (None = use the app default; Some("") = no extra flags).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jvm_flags: Option<String>,
    /// Per-server Java executable override (empty = use the app default).
    #[serde(default)]
    pub java_path: String,
    /// Start the server again automatically after a crash.
    #[serde(default)]
    pub auto_restart_crash: bool,
    /// RAM usage alert limit in MB (0 = off).
    #[serde(default)]
    pub ram_alert_mb: i64,
    /// True while the running server was started without plugins/mods (safe mode).
    #[serde(default)]
    pub safe_mode_active: bool,
    #[serde(flatten, default)]
    pub extra: Map<String, Value>,
}

fn default_server_type() -> String {
    "paper".to_string()
}
fn default_ram() -> i64 {
    4096
}
fn default_port() -> i64 {
    25565
}
fn default_true() -> bool {
    true
}
fn default_backup_keep() -> i64 {
    5
}
fn default_warn_mins() -> i64 {
    5
}

impl Meta {
    pub fn new(name: &str, mc_version: &str) -> Self {
        Self::new_typed(name, mc_version, "paper")
    }

    pub fn new_typed(name: &str, mc_version: &str, server_type: &str) -> Self {
        Meta {
            name: name.to_string(),
            mc_version: mc_version.to_string(),
            server_type: server_type.to_string(),
            ram: 4096,
            port: 25565,
            online_mode: true,
            eula: false,
            plugins: BTreeMap::new(),
            auto_backup_mins: 0,
            auto_backup_keep: default_backup_keep(),
            auto_restart_mins: 0,
            auto_restart_time: String::new(),
            auto_stop_time: String::new(),
            warn_mins: default_warn_mins(),
            jvm_flags: None,
            java_path: String::new(),
            auto_restart_crash: false,
            ram_alert_mb: 0,
            safe_mode_active: false,
            extra: Map::new(),
        }
    }
}

pub fn read_meta(sdir: &Path) -> ApiResult<Meta> {
    let txt = fs::read_to_string(sdir.join("meta.json"))?;
    serde_json::from_str::<Meta>(&txt)
        .map_err(|e| ApiError::internal(format!("Could not read server metadata: {e}")))
}

pub fn write_meta(sdir: &Path, meta: &Meta) -> ApiResult<()> {
    let txt = serde_json::to_string_pretty(meta).map_err(|e| ApiError::internal(e.to_string()))?;
    atomic_write_text(&sdir.join("meta.json"), &txt)
}

/// Finds a server folder by exact (case-sensitive) name.
pub fn find_server_dir(data: &Path, name: &str) -> ApiResult<PathBuf> {
    let name = safe_name(name)?;
    if let Ok(rd) = fs::read_dir(data) {
        for entry in rd.flatten() {
            if entry.file_name().to_string_lossy() == name {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        return Ok(entry.path());
                    }
                }
            }
        }
    }
    Err(ApiError::not_found("Server not found."))
}
