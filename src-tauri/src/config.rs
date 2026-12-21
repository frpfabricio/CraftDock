use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{ApiError, ApiResult};
use crate::paths::Paths;
use crate::util::atomic_write_text;

/// Default RAM (MB) for new servers and servers that reset to the app defaults.
pub const DEFAULT_RAM_MB: i64 = 4096;

fn default_ram() -> i64 {
    DEFAULT_RAM_MB
}

fn default_true() -> bool {
    true
}

/// Global settings shared by every server (stored in `<home>/config.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Custom Java executable (empty = auto-detect).
    #[serde(default)]
    pub java_path: String,
    /// Extra JVM arguments, split on whitespace (quotes supported).
    #[serde(default)]
    pub jvm_flags: String,
    /// Default memory allocation in MB for servers without their own value.
    #[serde(default = "default_ram")]
    pub default_ram: i64,
    /// UI language ("en" or "pt-BR").
    #[serde(default)]
    pub language: String,
    /// Show Windows notifications (server ready, crash, scheduled actions).
    #[serde(default = "default_true")]
    pub notifications: bool,
    /// Closing the window hides CraftDock to the system tray instead of quitting.
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    /// Show a generic "N servers running" status on Discord (needs the Discord app running).
    /// Off by default; see `presence.rs`.
    #[serde(default)]
    pub discord_presence: bool,
    /// Interface theme: "system", "light" or "dark".
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Interface size in percent (80 to 140).
    #[serde(default = "default_ui_scale")]
    pub ui_scale: i64,
    #[serde(flatten, default)]
    pub extra: Map<String, Value>,
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_ui_scale() -> i64 {
    100
}

impl Default for Config {
    fn default() -> Self {
        Self {
            java_path: String::new(),
            jvm_flags: String::new(),
            default_ram: default_ram(),
            language: String::new(),
            notifications: true,
            close_to_tray: true,
            discord_presence: false,
            theme: default_theme(),
            ui_scale: default_ui_scale(),
            extra: Map::new(),
        }
    }
}

pub fn config_path(paths: &Paths) -> PathBuf {
    paths.home.join("config.json")
}

pub fn read_config(paths: &Paths) -> Config {
    let mut cfg = fs::read_to_string(config_path(paths))
        .ok()
        .and_then(|t| serde_json::from_str::<Config>(&t).ok())
        .unwrap_or_default();
    if !(512..=65536).contains(&cfg.default_ram) {
        cfg.default_ram = DEFAULT_RAM_MB;
    }
    // Memory is always a multiple of 512 MB (same step as the UI slider).
    cfg.default_ram = ((cfg.default_ram + 256) / 512 * 512).clamp(512, 65536);
    cfg.theme = match cfg.theme.trim().to_ascii_lowercase().as_str() {
        "light" => "light".to_string(),
        "dark" => "dark".to_string(),
        _ => "system".to_string(),
    };
    cfg.ui_scale = cfg.ui_scale.clamp(80, 140);
    cfg
}

pub fn write_config(paths: &Paths, cfg: &Config) -> ApiResult<()> {
    fs::create_dir_all(&paths.home)?;
    let txt = serde_json::to_string_pretty(cfg).map_err(|e| ApiError::internal(e.to_string()))?;
    atomic_write_text(&config_path(paths), &txt)
}
