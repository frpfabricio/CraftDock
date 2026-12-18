//! Import existing servers (from a folder or a ZIP) and export a server as a ZIP.

use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use uuid::Uuid;
use zip::ZipArchive;

use crate::backup::{validate_zip_member, zip_server};
use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::{read_meta, safe_name, write_meta, Meta};
use crate::servertypes::{content_folder, neoforge_mc_from_version, normalize_type, type_label};
use crate::util::{MAX_IMPORT_BYTES, MAX_RESTORE_BYTES, VER_RE};

static MC_LOG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Starting minecraft server version ([0-9][0-9A-Za-z._-]{0,20})").unwrap()
});
static JAR_PAPER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:paper|purpur)-([0-9][0-9.]*)-[0-9]+\.jar$").unwrap());
static JAR_FORGE_MC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^forge-([0-9][0-9.]*)-.*\.jar$").unwrap());
static FORGE_DIR_MC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9][0-9.]*)-").unwrap());
static BAD_NAME_CHARS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^A-Za-z0-9 _.-]+").unwrap());

/// Turns a folder name into a valid CraftDock server name.
fn safe_suggested_name(raw: &str) -> String {
    let cleaned = BAD_NAME_CHARS_RE.replace_all(raw, " ");
    let cleaned: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut s: String = cleaned
        .trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .chars()
        .take(40)
        .collect();
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    if s.is_empty() || safe_name(&s).is_err() {
        "Imported".to_string()
    } else {
        s
    }
}

fn eula_accepted(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim();
        l.starts_with("eula=") && l[5..].trim().eq_ignore_ascii_case("true")
    })
}

fn count_tree(root: &Path) -> (u64, u64) {
    fn rec(dir: &Path, files: &mut u64, bytes: &mut u64) {
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                rec(&e.path(), files, bytes);
            } else if ft.is_file() {
                *files += 1;
                if let Ok(md) = e.metadata() {
                    *bytes = bytes.saturating_add(md.len());
                }
            }
        }
    }
    let mut files = 0;
    let mut bytes = 0;
    rec(root, &mut files, &mut bytes);
    (files, bytes)
}

/// Guesses which server software the folder contains from its files.
pub fn detect_type(src: &Path) -> String {
    if src.join("fabric-server-launch.jar").is_file() {
        return "fabric".to_string();
    }
    if src.join("libraries/net/neoforged/neoforge").is_dir()
        || src.join("libraries/net/neoforged/forge").is_dir()
    {
        return "neoforge".to_string();
    }
    if src.join("libraries/net/minecraftforge/forge").is_dir() {
        return "forge".to_string();
    }
    if let Ok(rd) = fs::read_dir(src) {
        for e in rd.flatten() {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.starts_with("neoforge-") && n.ends_with(".jar") {
                return "neoforge".to_string();
            }
        }
    }
    if let Ok(rd) = fs::read_dir(src) {
        for e in rd.flatten() {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.starts_with("forge-")
                && n.ends_with(".jar")
                && !n.contains("installer")
                && !n.contains("shim")
                && !n.contains("universal")
            {
                return "forge".to_string();
            }
            if n.starts_with("purpur-") && n.ends_with(".jar") {
                return "purpur".to_string();
            }
        }
    }
    if let Ok(mt) = read_meta(src) {
        if let Ok(t) = normalize_type(&mt.server_type) {
            return t;
        }
    }
    "paper".to_string()
}

fn read_log_head(path: &Path) -> Option<String> {
    let f = File::open(path).ok()?;
    let mut buf = Vec::new();
    f.take(2 * 1024 * 1024).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).to_string())
}

fn version_from_log_text(text: &str) -> Option<String> {
    let cap = MC_LOG_RE.captures(text)?;
    let v = cap[1].to_string();
    if VER_RE.is_match(&v) {
        Some(v)
    } else {
        None
    }
}

fn version_from_files(src: &Path, stype: &str) -> Option<String> {
    // Forge / NeoForge libraries
    if stype == "forge" || stype == "neoforge" {
        let roots: &[&str] = if stype == "forge" {
            &["libraries/net/minecraftforge/forge"]
        } else {
            &[
                "libraries/net/neoforged/neoforge",
                "libraries/net/neoforged/forge",
            ]
        };
        for root in roots {
            let dir = src.join(root);
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            let mut names: Vec<String> = rd
                .flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            for n in names {
                if root.ends_with("/neoforge") {
                    if let Some(mc) = neoforge_mc_from_version(&n) {
                        return Some(mc);
                    }
                } else if let Some(cap) = FORGE_DIR_MC_RE.captures(&n) {
                    let mc = cap[1].to_string();
                    if VER_RE.is_match(&mc) {
                        return Some(mc);
                    }
                }
            }
        }
    }
    // Root jars: paper-<mc>-<build>.jar, purpur-<mc>-<build>.jar, forge-<mc>-<forge>.jar
    let Ok(rd) = fs::read_dir(src) else {
        return None;
    };
    let mut jars: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    jars.sort();
    for jar in jars {
        let low = jar.to_lowercase();
        if (low.starts_with("forge-") || low.starts_with("neoforge-"))
            && (low.contains("installer") || low.contains("shim") || low.contains("universal"))
        {
            continue;
        }
        for re in [&*JAR_PAPER_RE, &*JAR_FORGE_MC_RE] {
            if let Some(cap) = re.captures(&jar) {
                let mc = cap[1].to_string();
                if VER_RE.is_match(&mc) {
                    return Some(mc);
                }
            }
        }
    }
    None
}

/// Guesses the Minecraft/game version from metadata, logs or file names.
pub fn detect_version(src: &Path, stype: &str) -> String {
    if let Ok(mt) = read_meta(src) {
        if !mt.mc_version.is_empty() && VER_RE.is_match(&mt.mc_version) {
            return mt.mc_version;
        }
    }
    if let Ok(txt) = fs::read_to_string(src.join("version_history.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
            if let Some(cur) = v.get("currentVersion").and_then(|x| x.as_str()) {
                if let Some(mc) = cur
                    .split("MC: ")
                    .nth(1)
                    .and_then(|r| r.split(|c: char| c == ')' || c.is_whitespace()).next())
                {
                    if VER_RE.is_match(mc) {
                        return mc.to_string();
                    }
                }
            }
        }
    }
    let logs = src.join("logs");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if logs.join("latest.log").is_file() {
        candidates.push(logs.join("latest.log"));
    }
    if let Ok(rd) = fs::read_dir(&logs) {
        let mut others: Vec<(std::time::SystemTime, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let is_log = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| x.eq_ignore_ascii_case("log"))
                    .unwrap_or(false);
                if is_log && e.file_name().to_string_lossy() != "latest.log" {
                    let t = e
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    Some((t, p))
                } else {
                    None
                }
            })
            .collect();
        others.sort_by_key(|x| std::cmp::Reverse(x.0));
        candidates.extend(others.into_iter().map(|(_, p)| p));
    }
    for lf in candidates {
        if let Some(text) = read_log_head(&lf) {
            if let Some(v) = version_from_log_text(&text) {
                return v;
            }
        }
    }
    version_from_files(src, stype).unwrap_or_default()
}

fn reject_inside_home(core: &Core, canon: &Path) -> ApiResult<()> {
    let home = fs::canonicalize(&core.paths.home).unwrap_or_else(|_| core.paths.home.clone());
    if canon == home || canon.starts_with(&home) {
        return Err(ApiError::new(
            "Choose a folder outside CraftDock's data folder.",
        ));
    }
    Ok(())
}

fn inspect_canon(canon: &Path) -> Value {
    let server_type = detect_type(canon);
    let mc_version = detect_version(canon, &server_type);
    let (files, size) = count_tree(canon);
    let has_meta = canon.join("meta.json").is_file();
    let folder_name = canon
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let name = safe_suggested_name(&folder_name);
    json!({
        "ok": true,
        "path": canon.to_string_lossy(),
        "folder": canon.to_string_lossy(),
        "name": name,
        "server_type": server_type,
        "type_label": type_label(&server_type),
        "mc_version": mc_version,
        "has_meta": has_meta,
        "files": files,
        "size": size,
    })
}

fn parse_source_path(core: &Core, path_val: Option<&Value>) -> ApiResult<PathBuf> {
    let raw = match path_val {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => return Err(ApiError::new("Choose the server folder.")),
    };
    if raw.is_empty() {
        return Err(ApiError::new("Choose the server folder."));
    }
    if raw.contains('\0') {
        return Err(ApiError::new("Invalid folder path."));
    }
    let src = PathBuf::from(&raw);
    if !src.is_dir() {
        return Err(ApiError::new("Folder not found."));
    }
    let canon = fs::canonicalize(&src)?;
    reject_inside_home(core, &canon)?;
    Ok(canon)
}

/// Inspects a folder to suggest name, type and version before importing it.
pub fn inspect(core: &Core, path_val: Option<&Value>) -> ApiResult<Value> {
    let canon = parse_source_path(core, path_val)?;
    Ok(inspect_canon(&canon))
}

fn copy_tree_filtered(src: &Path, dst: &Path, total: &mut u64) -> ApiResult<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)?.flatten() {
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "session.lock" || name.ends_with(".part") {
            continue;
        }
        if name == "meta.json" && entry.path().parent() == Some(src) {
            continue;
        }
        if name.starts_with(".import-")
            || name.starts_with(".restore-")
            || name.starts_with(".old-")
        {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if ft.is_dir() {
            copy_tree_filtered(&from, &to, total)?;
        } else if ft.is_file() {
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            *total = total.saturating_add(len);
            if *total > MAX_RESTORE_BYTES {
                return Err(ApiError::new(
                    "Folder exceeds the maximum allowed size for import.",
                ));
            }
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn unique_zip_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(format!("{name}.zip"));
    if !first.exists() {
        return first;
    }
    let mut n = 2;
    loop {
        let cand = dir.join(format!("{name} ({n}).zip"));
        if !cand.exists() {
            return cand;
        }
        n += 1;
    }
}

fn finalize_import(stage: &Path, target: &Path) -> ApiResult<()> {
    fs::rename(stage, target)?;
    Ok(())
}

fn build_import_meta(
    src_meta: Option<Meta>,
    name: &str,
    stype: &str,
    mc: &str,
    stage: &Path,
    default_ram: i64,
) -> Meta {
    let mut meta = src_meta.unwrap_or_else(|| {
        let mut m = Meta::new_typed(name, mc, stype);
        m.ram = default_ram.clamp(512, 65536);
        m
    });
    meta.name = name.to_string();
    meta.mc_version = mc.to_string();
    meta.server_type = stype.to_string();
    if meta.ram < 512 {
        meta.ram = default_ram.clamp(512, 65536);
    }
    if meta.port < 1024 || meta.port > 65535 {
        meta.port = 25565;
    }
    if let Ok(text) = fs::read_to_string(stage.join("eula.txt")) {
        if eula_accepted(&text) {
            meta.eula = true;
        }
    }
    let _ = fs::create_dir_all(stage.join(content_folder(stype)));
    meta
}

fn pick_meta_str<'a>(body: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    body.and_then(|b| b.get(key))
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
}

/// Imports an existing server folder into `Servers/<name>`.
pub fn import_folder(core: &Core, body: &Map<String, Value>) -> ApiResult<Value> {
    let canon = parse_source_path(core, body.get("path"))?;
    let insp = inspect_canon(&canon);
    let name_raw = pick_meta_str(Some(body), "name")
        .map(|s| s.to_string())
        .unwrap_or_else(|| insp["name"].as_str().unwrap_or("Imported").to_string());
    let name = safe_name(&name_raw)?;
    let stype = match pick_meta_str(Some(body), "server_type") {
        Some(s) => normalize_type(s)?,
        None => insp["server_type"].as_str().unwrap_or("paper").to_string(),
    };
    let mc = match pick_meta_str(Some(body), "mc_version") {
        Some(s) => s.to_string(),
        None => insp["mc_version"].as_str().unwrap_or("").to_string(),
    };
    if mc.is_empty() {
        return Err(ApiError::new("Minecraft version is required."));
    }
    if !VER_RE.is_match(&mc) {
        return Err(ApiError::new("Invalid Minecraft version."));
    }
    fs::create_dir_all(&core.paths.data)?;
    let target = core.paths.data.join(&name);
    if target.exists() {
        return Err(ApiError::new("A server with this name already exists."));
    }
    let stage = core
        .paths
        .data
        .join(format!(".import-{}", Uuid::new_v4().simple()));
    let res = (|| -> ApiResult<()> {
        let mut total = 0u64;
        copy_tree_filtered(&canon, &stage, &mut total)?;
        let src_meta = read_meta(&canon).ok();
        let default_ram = crate::config::read_config(&core.paths).default_ram;
        let meta = build_import_meta(src_meta, &name, &stype, &mc, &stage, default_ram);
        write_meta(&stage, &meta)?;
        finalize_import(&stage, &target)
    })();
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    res?;
    core.diag(&format!(
        "Imported server \"{name}\" ({stype} {mc}) from folder {}",
        canon.display()
    ));
    Ok(json!({
        "ok": true,
        "name": name,
        "server_type": stype,
        "mc_version": mc,
    }))
}

fn resolve_path(p: &Path) -> PathBuf {
    if let Ok(c) = fs::canonicalize(p) {
        return c;
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    while let Some(name) = cur.file_name().map(|n| n.to_os_string()) {
        tail.push(name);
        let Some(parent) = cur.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() {
            break;
        }
        cur = parent.to_path_buf();
        if let Ok(c) = fs::canonicalize(&cur) {
            let mut out = c;
            for t in tail.iter().rev() {
                out.push(t);
            }
            return out;
        }
    }
    p.to_path_buf()
}

/// Exports the whole server folder as a ZIP into `dest` (default: Downloads).
pub fn export(core: &Core, name: &str, dest: Option<&Value>) -> ApiResult<Value> {
    let sd = core.sdir_of(name)?;
    let dest_dir: PathBuf = match dest {
        Some(Value::String(s)) if !s.trim().is_empty() => {
            let raw = s.trim();
            if raw.contains('\0') {
                return Err(ApiError::new("Invalid destination folder."));
            }
            let p = PathBuf::from(raw);
            let cs = fs::canonicalize(&sd).unwrap_or_else(|_| sd.clone());
            let cd = resolve_path(&p);
            if cd == cs || cd.starts_with(&cs) {
                return Err(ApiError::new(
                    "Choose a destination outside the server folder.",
                ));
            }
            p
        }
        Some(Value::String(_)) | Some(Value::Null) | None => crate::files::downloads_dir(),
        Some(_) => return Err(ApiError::new("Invalid destination folder.")),
    };
    if dest_dir.exists() && !dest_dir.is_dir() {
        return Err(ApiError::new("Destination must be a folder."));
    }
    fs::create_dir_all(&dest_dir)?;
    let dest_path = unique_zip_path(&dest_dir, name);
    let lock = core.backup_lock(name);
    let _g = lock.lock();
    let skipped = zip_server(&sd, &dest_path)?;
    let size = fs::metadata(&dest_path).map(|m| m.len()).unwrap_or(0);
    core.diag(&format!(
        "Exported server \"{name}\" to {}",
        dest_path.display()
    ));
    Ok(json!({
        "ok": true,
        "path": dest_path.to_string_lossy(),
        "dir": dest_dir.to_string_lossy(),
        "size": size,
        "skipped": skipped,
    }))
}

/// Imports a server from uploaded ZIP bytes. Accepts either the contents at the archive root
/// or a single top-level folder.
pub fn import_zip(
    core: &Core,
    name_hdr: &str,
    type_hdr: &str,
    version_hdr: &str,
    filename: &str,
    data: &[u8],
) -> ApiResult<Value> {
    if data.is_empty() {
        return Err(ApiError::new("Choose a .zip file."));
    }
    if data.len() as u64 > MAX_IMPORT_BYTES {
        return Err(ApiError::new("File is too large to import (512 MB max)."));
    }
    let display_name = if filename.trim().is_empty() {
        "server.zip".to_string()
    } else {
        filename.trim().to_string()
    };
    let fallback_name = Path::new(&display_name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let desired = if name_hdr.trim().is_empty() {
        safe_suggested_name(&fallback_name)
    } else {
        name_hdr.trim().to_string()
    };
    let name = safe_name(&desired)?;
    fs::create_dir_all(&core.paths.data)?;
    let target = core.paths.data.join(&name);
    if target.exists() {
        return Err(ApiError::new("A server with this name already exists."));
    }
    let stage = core
        .paths
        .data
        .join(format!(".import-{}", Uuid::new_v4().simple()));
    let res = (|| -> ApiResult<(String, String)> {
        let mut archive = ZipArchive::new(Cursor::new(data))
            .map_err(|e| ApiError::new(format!("Invalid or corrupted ZIP file: {e}")))?;
        let mut entries: Vec<(Vec<String>, bool)> = Vec::with_capacity(archive.len());
        let mut total: u64 = 0;
        for i in 0..archive.len() {
            let m = archive
                .by_index(i)
                .map_err(|e| ApiError::new(format!("Invalid or corrupted ZIP file: {e}")))?;
            let name = m
                .name()
                .map_err(|e| ApiError::new(format!("Invalid or corrupted ZIP file: {e}")))?
                .into_owned();
            validate_zip_member(name.as_ref(), m.unix_mode(), Path::new(""))?;
            let raw = name.replace('\\', "/");
            let parts: Vec<String> = raw
                .split('/')
                .filter(|p| !p.is_empty())
                .map(|p| p.to_string())
                .collect();
            let is_dir = m.is_dir() || raw.ends_with('/');
            total = total
                .checked_add(m.size())
                .ok_or_else(|| ApiError::new("Archive is too large to import."))?;
            if total > MAX_RESTORE_BYTES {
                return Err(ApiError::new("Archive is too large to import."));
            }
            entries.push((parts, is_dir));
        }
        // Detect a single top-level folder wrapping every file.
        let mut top: Option<String> = None;
        let mut common = true;
        for (parts, is_dir) in &entries {
            if parts.is_empty() {
                continue;
            }
            if parts.len() == 1 {
                if *is_dir {
                    continue;
                }
                common = false;
                break;
            }
            match &top {
                None => top = Some(parts[0].clone()),
                Some(t) if *t != parts[0] => {
                    common = false;
                    break;
                }
                _ => {}
            }
        }
        let strip: Option<String> = if common { top } else { None };
        fs::create_dir_all(&stage)?;
        let stage_base = fs::canonicalize(&stage)?;
        let mut source_meta_txt: Option<String> = None;
        let mut written: u64 = 0;
        for i in 0..archive.len() {
            let mut m = archive
                .by_index(i)
                .map_err(|e| ApiError::new(format!("Invalid or corrupted ZIP file: {e}")))?;
            let name = m
                .name()
                .map_err(|e| ApiError::new(format!("Invalid or corrupted ZIP file: {e}")))?
                .into_owned();
            let raw = name.replace('\\', "/");
            let parts_all: Vec<&str> = raw.split('/').filter(|p| !p.is_empty()).collect();
            let parts: Vec<&str> = match &strip {
                Some(t) if !parts_all.is_empty() && parts_all[0] == t.as_str() => {
                    parts_all[1..].to_vec()
                }
                _ => parts_all.clone(),
            };
            if parts.is_empty() {
                continue;
            }
            let rel = parts.join("/");
            validate_zip_member(&rel, m.unix_mode(), &stage_base)?;
            if rel == "meta.json" {
                let mut s = String::new();
                let _ = (&mut m).take(64 * 1024).read_to_string(&mut s);
                source_meta_txt = Some(s);
                continue;
            }
            if rel == "session.lock" || rel.ends_with(".part") {
                continue;
            }
            let mut target_path = stage_base.clone();
            for p in &parts {
                target_path.push(p);
            }
            if m.is_dir() || raw.ends_with('/') {
                fs::create_dir_all(&target_path)?;
                continue;
            }
            if let Some(parent) = target_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target_path)?;
            let copied = io::copy(&mut m, &mut out)?;
            written = written.saturating_add(copied);
            if written > MAX_RESTORE_BYTES {
                return Err(ApiError::new("Archive is too large to import."));
            }
        }
        let src_meta: Option<Meta> = source_meta_txt
            .as_deref()
            .and_then(|t| serde_json::from_str::<Meta>(t).ok());
        let stype = if !type_hdr.trim().is_empty() {
            normalize_type(type_hdr)?
        } else if let Some(mt) = &src_meta {
            normalize_type(&mt.server_type).unwrap_or_else(|_| detect_type(&stage))
        } else {
            detect_type(&stage)
        };
        let mc = if !version_hdr.trim().is_empty() {
            version_hdr.trim().to_string()
        } else if let Some(mt) = &src_meta {
            if !mt.mc_version.is_empty() {
                mt.mc_version.clone()
            } else {
                detect_version(&stage, &stype)
            }
        } else {
            detect_version(&stage, &stype)
        };
        if mc.is_empty() {
            return Err(ApiError::new("Minecraft version is required."));
        }
        if !VER_RE.is_match(&mc) {
            return Err(ApiError::new("Invalid Minecraft version."));
        }
        let default_ram = crate::config::read_config(&core.paths).default_ram;
        let meta = build_import_meta(src_meta, &name, &stype, &mc, &stage, default_ram);
        write_meta(&stage, &meta)?;
        finalize_import(&stage, &target)?;
        Ok((stype, mc))
    })();
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    let (stype, mc) = res?;
    core.diag(&format!(
        "Imported server \"{name}\" ({stype} {mc}) from ZIP {display_name}"
    ));
    Ok(json!({
        "ok": true,
        "name": name,
        "server_type": stype,
        "mc_version": mc,
    }))
}
