//! Datapacks and resource packs manager.
//!
//! Datapacks are stored in `<world>/datapacks/` (the folder Minecraft reads) for the active world
//! (`level-name` in `server.properties`). Resource packs are kept in `<server>/resourcepacks/`;
//! Minecraft servers send resource packs to players through a URL configured in
//! `server.properties`, so the manager also edits `resource-pack`, `resource-pack-sha1`,
//! `resource-pack-prompt` and `require-resource-pack`.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use sha1::Sha1;

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::util::{
    atomic_write_bytes, is_symlink, truncate_chars, ENTRY_RE, MAX_UPLOAD_BYTES, PROPS_RE,
    WIN_RESERVED_RE,
};

fn read_prop(sd: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(sd.join("server.properties")).ok()?;
    let mut found = None;
    for ln in text.lines() {
        if let Some(cap) = PROPS_RE.captures(ln) {
            if let (Some(k), Some(v)) = (cap.get(1), cap.get(2)) {
                if k.as_str().trim() == key {
                    found = Some(v.as_str().to_string());
                }
            }
        }
    }
    found
}

fn active_world(sd: &Path) -> String {
    let raw = read_prop(sd, "level-name").unwrap_or_default();
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && ENTRY_RE.is_match(trimmed)
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.ends_with('.')
        && !WIN_RESERVED_RE.is_match(trimmed)
    {
        trimmed.to_string()
    } else {
        "world".to_string()
    }
}

fn kind_dir(sd: &Path, kind: &str) -> ApiResult<PathBuf> {
    match kind {
        "datapack" => Ok(sd.join(active_world(sd)).join("datapacks")),
        "resourcepack" => Ok(sd.join("resourcepacks")),
        _ => Err(ApiError::new("Unknown pack type.")),
    }
}

fn require_stopped(core: &Core, name: &str, what: &str) -> ApiResult<()> {
    if core.status_of(name) != "stopped" {
        return Err(ApiError::new(format!(
            "Stop the server before changing {what}."
        )));
    }
    Ok(())
}

fn pack_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.contains('/')
        || name.contains('\\')
        || name.starts_with('.')
        || name.ends_with('.')
        || !ENTRY_RE.is_match(name)
        || WIN_RESERVED_RE.is_match(name)
        || !name.to_lowercase().ends_with(".zip")
    {
        return Err(ApiError::new("Invalid file name (use a .zip file)."));
    }
    Ok(name.to_string())
}

fn pack_name_input(v: Option<&Value>) -> ApiResult<String> {
    match v {
        Some(Value::String(s)) => {
            let base = s.strip_suffix(".disabled").unwrap_or(s).to_string();
            pack_name(&base)
        }
        _ => Err(ApiError::new("Invalid file name (use a .zip file).")),
    }
}

fn sha1_file(path: &Path) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        use sha1::Digest;
        hasher.update(&buf[..n]);
    }
    use sha1::Digest;
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect(),
    )
}

fn list_dir(dir: &Path, with_sha1: bool) -> Vec<Value> {
    let mut items: Vec<(String, bool, u64, f64, Option<String>)> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let (base, enabled) = if let Some(b) = name.strip_suffix(".disabled") {
                (b.to_string(), false)
            } else if name.to_lowercase().ends_with(".zip") {
                (name.clone(), true)
            } else {
                continue;
            };
            let Ok(md) = e.metadata() else { continue };
            let modified = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            let sha1 = if with_sha1 {
                sha1_file(&e.path())
            } else {
                None
            };
            items.push((base, enabled, md.len(), modified, sha1));
        }
    }
    items.sort_by_key(|x| x.0.to_lowercase());
    items
        .into_iter()
        .map(|(name, enabled, size, modified, sha1)| {
            let mut v = json!({
                "name": name,
                "enabled": enabled,
                "size": size,
                "modified": modified,
            });
            if let Some(h) = sha1 {
                v["sha1"] = json!(h);
            }
            v
        })
        .collect()
}

fn resourcepack_config(sd: &Path) -> Value {
    let url = read_prop(sd, "resource-pack").unwrap_or_default();
    let sha1 = read_prop(sd, "resource-pack-sha1")
        .unwrap_or_default()
        .to_lowercase();
    let prompt = crate::server::get_props(sd)
        .get("resource-pack-prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let require = read_prop(sd, "require-resource-pack")
        .map(|v| v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    json!({
        "url": url,
        "sha1": sha1,
        "prompt": prompt,
        "require": require,
    })
}

pub fn packs_list(core: &Core, sd: &Path) -> ApiResult<Value> {
    let sname = sd
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let _ = core;
    let world = active_world(sd);
    let dp_dir = kind_dir(sd, "datapack")?;
    let rp_dir = kind_dir(sd, "resourcepack")?;
    let _ = &sname;
    Ok(json!({
        "world": world,
        "datapacks": list_dir(&dp_dir, false),
        "resourcepacks": list_dir(&rp_dir, true),
        "datapacks_folder": dp_dir.to_string_lossy(),
        "resourcepacks_folder": rp_dir.to_string_lossy(),
        "resourcepack_config": resourcepack_config(sd),
    }))
}

pub fn toggle_pack(
    core: &Core,
    name: &str,
    sd: &Path,
    body: &Map<String, Value>,
) -> ApiResult<Value> {
    let kind = match body.get("kind") {
        Some(Value::String(s)) => s.as_str(),
        _ => return Err(ApiError::new("Unknown pack type.")),
    };
    let pack = pack_name_input(body.get("name"))?;
    if kind == "datapack" {
        require_stopped(core, name, "datapacks")?;
    }
    let dir = kind_dir(sd, kind)?;
    fs::create_dir_all(&dir)?;
    let on = dir.join(&pack);
    let off = dir.join(format!("{pack}.disabled"));
    if is_symlink(&on) || is_symlink(&off) {
        return Err(ApiError::new("Refusing to operate on a symbolic link."));
    }
    if on.is_file() {
        fs::rename(&on, &off)?;
        return Ok(json!({ "enabled": false }));
    }
    if off.is_file() {
        fs::rename(&off, &on)?;
        return Ok(json!({ "enabled": true }));
    }
    Err(ApiError::not_found("Pack not found."))
}

pub fn delete_pack(
    core: &Core,
    name: &str,
    sd: &Path,
    body: &Map<String, Value>,
) -> ApiResult<Value> {
    let kind = match body.get("kind") {
        Some(Value::String(s)) => s.as_str(),
        _ => return Err(ApiError::new("Unknown pack type.")),
    };
    let pack = pack_name_input(body.get("name"))?;
    if kind == "datapack" {
        require_stopped(core, name, "datapacks")?;
    }
    let dir = kind_dir(sd, kind)?;
    let existing: Vec<PathBuf> = [dir.join(&pack), dir.join(format!("{pack}.disabled"))]
        .into_iter()
        .filter(|p| p.is_file() && !is_symlink(p))
        .collect();
    if existing.is_empty() {
        return Err(ApiError::not_found("Pack not found."));
    }
    core.safety_backup(name, sd, "before-pack-change")?;
    for p in existing {
        fs::remove_file(&p)?;
    }
    Ok(json!({ "ok": true }))
}

/// Saves the resource pack settings in `server.properties`.
pub fn set_resourcepack_config(
    core: &Core,
    name: &str,
    sd: &Path,
    body: &Map<String, Value>,
) -> ApiResult<Value> {
    require_stopped(core, name, "the resource pack settings")?;
    let url = match body.get("url") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => return Err(ApiError::new("Invalid resource pack link.")),
    };
    let sha1 = match body.get("sha1") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_lowercase(),
        Some(_) => return Err(ApiError::new("Invalid resource pack SHA-1.")),
    };
    let prompt = match body.get("prompt") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => truncate_chars(&s.trim().replace(['\r', '\n'], " "), 256),
        Some(_) => return Err(ApiError::new("Invalid resource pack message.")),
    };
    let require = match body.get("require") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        Some(_) => return Err(ApiError::new("Invalid value for require-resource-pack.")),
    };
    let mut values = Map::new();
    values.insert("resource-pack".to_string(), json!(url));
    values.insert("resource-pack-sha1".to_string(), json!(sha1));
    values.insert("resource-pack-prompt".to_string(), json!(prompt));
    values.insert("require-resource-pack".to_string(), json!(require));
    core.safety_backup(name, sd, "before-pack-change")?;
    core.save_props_for_server(name, sd, &values)?;
    Ok(json!({ "ok": true, "config": resourcepack_config(sd) }))
}

pub fn upload_pack(
    core: &Core,
    sd: &Path,
    kind: &str,
    filename: &str,
    data: &[u8],
) -> ApiResult<Value> {
    if data.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(ApiError::with_code("Request body too large.", 413));
    }
    let sname = sd
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let fname = pack_name(filename)?;
    if kind == "datapack" {
        require_stopped(core, &sname, "datapacks")?;
    } else if kind != "resourcepack" {
        return Err(ApiError::new("Unknown pack type."));
    }
    let dir = kind_dir(sd, kind)?;
    if is_symlink(&dir) {
        return Err(ApiError::new("Refusing to operate on a symbolic link."));
    }
    fs::create_dir_all(&dir)?;
    let dest = dir.join(&fname);
    let off = dir.join(format!("{fname}.disabled"));
    if is_symlink(&dest) || is_symlink(&off) {
        return Err(ApiError::new("Refusing to operate on a symbolic link."));
    }
    core.safety_backup(&sname, sd, "before-pack-change")?;
    atomic_write_bytes(&dest, data)?;
    if off.is_file() {
        let _ = fs::remove_file(&off);
    }
    Ok(json!({ "ok": true, "name": fname }))
}
