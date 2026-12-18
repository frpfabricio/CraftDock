use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use regex::Regex;
use uuid::Uuid;

/// Characters left unencoded by `quote(s, safe="")` in Python (RFC 3986 unreserved).
const URI_COMPONENT: AsciiSet = NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Percent-encodes a single URI path/query component, matching Python's `urllib.parse.quote(s, safe="")`.
pub fn quote_uri(s: &str) -> String {
    utf8_percent_encode(s, &URI_COMPONENT).to_string()
}

use crate::error::{ApiError, ApiResult};

pub const UA: &str = concat!(
    "CraftDock/",
    env!("CARGO_PKG_VERSION"),
    " (local Minecraft server manager; https://github.com/frpfabricio/CraftDock)"
);

pub const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_UPLOAD_BYTES: u64 = 256 * 1024 * 1024;
// Paper/plugins are far smaller; the extra room is for the portable JDK (~190 MB).
pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_HTTP_JSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_EDIT_BYTES: u64 = 1_000_000;
pub const MAX_RESTORE_BYTES: u64 = 20 * 1024 * 1024 * 1024;
/// Maximum size of an uploaded server ZIP.
pub const MAX_IMPORT_BYTES: u64 = 512 * 1024 * 1024;
pub const AUTO_KEEP: usize = 3;
pub const VERSIONS_CACHE_TTL_SECS: u64 = 900;
pub const LOADERS: [&str; 5] = ["paper", "spigot", "bukkit", "purpur", "folia"];
pub const SORTS: [&str; 5] = ["relevance", "downloads", "follows", "newest", "updated"];

pub static PROPS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([^#=]+)=(.*)$").unwrap());

pub const NO_COMPRESS_EXT: &[&str] = &[
    ".jar", ".zip", ".gz", ".xz", ".bz2", ".zst", ".mca", ".mcc", ".png", ".jpg", ".jpeg", ".webp",
    ".ogg", ".mp3",
];

pub static WIN_RESERVED_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)").unwrap());
pub static SAFE_ID_CHARS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]{1,64}$").unwrap());
pub static PLAYER_CHARS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.]{1,16}$").unwrap());
pub static ANSI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap());
pub static JOIN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[[^\]]+(?:\]\s*\[[^\]]+)?\]:\s*([A-Za-z0-9_.]{1,16}) joined the game\s*$")
        .unwrap()
});
pub static LEFT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[[^\]]+(?:\]\s*\[[^\]]+)?\]:\s*([A-Za-z0-9_.]{1,16}) left the game\s*$").unwrap()
});
pub static READY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[[^\]]+(?:\]\s*\[[^\]]+)?\]:\s*Done \(.*For help").unwrap());
pub static LIST_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\[[^\]]+(?:\]\s*\[[^\]]+)?\]:\s*There are (\d+) of a max of (\d+) players online:(.*)$",
    )
    .unwrap()
});
pub static URL_MODRINTH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://modrinth\.com/project/([A-Za-z0-9_.-]{1,64})$").unwrap()
});
pub static URL_HANGAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://hangar\.papermc\.io/([A-Za-z0-9_.-]{1,64})/([A-Za-z0-9_.-]{1,64})$")
        .unwrap()
});
/// Project pages on GitHub (README, license, privacy, releases, issues, security).
pub static URL_PROJECT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/frpfabricio/CraftDock(?:/(?:[A-Za-z0-9_.-]{1,64}))*$")
        .unwrap()
});
pub static NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9 _.-]{0,39}$").unwrap());
pub static VER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9][0-9A-Za-z._-]{0,20}$").unwrap());
pub static ENTRY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^[^\x00-\x1f<>:"/\\|?*]{1,180}$"#).unwrap());
pub static IP_TEXT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-fA-F:.]{3,45}$").unwrap());
pub static TIME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([01][0-9]|2[0-3]):[0-5][0-9]$").unwrap());
pub static TPS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"TPS from last 1m, 5m, 15m:\s*(?:Â§.)?\*?([0-9]+(?:\.[0-9]+)?),\s*(?:Â§.)?\*?([0-9]+(?:\.[0-9]+)?),\s*(?:Â§.)?\*?([0-9]+(?:\.[0-9]+)?)",
    )
    .unwrap()
});
pub static MSPT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Server tick times \(avg/min/max\):\s*(?:Â§.)?\*?([0-9]+(?:\.[0-9]+)?)").unwrap()
});

/// Shortens a string to at most `n` Unicode scalar values.
pub fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Replaces control characters (0x00-0x1f) with spaces, trims and truncates.
pub fn clean_text(v: &str, n: usize) -> String {
    let replaced: String = v
        .chars()
        .map(|c| if (c as u32) <= 0x1f { ' ' } else { c })
        .collect();
    truncate_chars(replaced.trim(), n)
}

/// Removes newlines / control characters from a kick/ban reason.
pub fn clean_reason(r: &str) -> String {
    let replaced: String = r
        .chars()
        .map(|c| {
            if c == '\r' || c == '\n' || (c as u32) <= 0x1f {
                ' '
            } else {
                c
            }
        })
        .collect();
    truncate_chars(replaced.trim(), 100)
}

pub fn clean_icon(v: &str) -> String {
    if v.starts_with("https://") && v.len() <= 300 {
        v.to_string()
    } else {
        String::new()
    }
}

/// Cleans a multi-line text (changelogs), keeping line breaks and tabs.
pub fn clean_multiline(v: &str, n: usize) -> String {
    let normalized = v.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned: String = normalized
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || (*c as u32) >= 0x20)
        .collect();
    truncate_chars(cleaned.trim(), n)
}

/// Validates one zip entry name and returns its safe path components.
/// Rejects absolute paths, `..`, drive letters, reserved Windows names and symlinks.
pub fn zip_entry_parts(name: &str, unix_mode: Option<u32>) -> ApiResult<Vec<String>> {
    if let Some(mode) = unix_mode {
        if (mode & 0o170000) == 0o120000 {
            return Err(ApiError::new("Archive contains symbolic links."));
        }
    }
    let raw = name.replace('\\', "/");
    let bytes = raw.as_bytes();
    if raw.contains('\0') || raw.starts_with('/') || (bytes.len() >= 2 && bytes[1] == b':') {
        return Err(ApiError::new("Archive contains invalid paths."));
    }
    let mut parts: Vec<String> = Vec::new();
    for part in raw.split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "."
            || part == ".."
            || part.ends_with('.')
            || part.contains(':')
            || WIN_RESERVED_RE.is_match(part)
        {
            return Err(ApiError::new("Archive contains invalid paths."));
        }
        parts.push(part.to_string());
    }
    Ok(parts)
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn now_unix_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Formats a unix timestamp (seconds) in local time using a chrono format string.
pub fn local_strftime(unix_secs: i64, fmt: &str) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(unix_secs, 0).single() {
        Some(dt) => dt.format(fmt).to_string(),
        None => String::new(),
    }
}

pub fn is_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// Returns `<parent>/.<name>.<random>.part`, used for atomic writes.
pub fn temp_sibling(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    dest.with_file_name(format!(".{}.{}.part", name, Uuid::new_v4().simple()))
}

/// Writes `data` to a temporary sibling file and renames it over `dest`.
pub fn atomic_write_bytes(dest: &Path, data: &[u8]) -> ApiResult<()> {
    if is_symlink(dest) {
        return Err(ApiError::new("Refusing to write through a symbolic link."));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(dest);
    let res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        // Flush to disk before the atomic rename so a power loss cannot leave a half-written file.
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, dest)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

pub fn atomic_write_text(dest: &Path, text: &str) -> ApiResult<()> {
    atomic_write_bytes(dest, text.as_bytes())
}

pub fn is_real_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

/// Validates a CraftDock plugin id (Modrinth project id / Hangar slug).
pub fn is_safe_id(s: &str) -> bool {
    s != "." && s != ".." && SAFE_ID_CHARS_RE.is_match(s)
}

pub fn is_valid_player(p: &str) -> bool {
    PLAYER_CHARS_RE.is_match(p) && !p.chars().all(|c| c == '.')
}
