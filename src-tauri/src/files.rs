use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use flate2::read::{GzDecoder, MultiGzDecoder};
use serde_json::{json, Value};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::{entry_name, rel_path, HIDDEN_FILES};
use crate::util::{
    atomic_write_bytes, is_real_file, is_symlink, truncate_chars, zip_entry_parts, ANSI_RE,
    MAX_EDIT_BYTES, MAX_UPLOAD_BYTES,
};

const MAX_EXTRACT_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_EXTRACT_ENTRIES: usize = 100_000;

const TEXT_EXT: [&str; 15] = [
    ".txt",
    ".yml",
    ".yaml",
    ".json",
    ".properties",
    ".toml",
    ".cfg",
    ".conf",
    ".ini",
    ".log",
    ".md",
    ".xml",
    ".csv",
    ".mcmeta",
    ".lang",
];
// ".sk" and ".secret" are also considered text
const TEXT_EXT_EXTRA: [&str; 2] = [".sk", ".secret"];

fn is_text_ext(ext: &str) -> bool {
    TEXT_EXT.contains(&ext) || TEXT_EXT_EXTRA.contains(&ext)
}

fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

fn mtime_secs(md: &fs::Metadata) -> f64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn files_list(sd: &Path, rel: &str) -> ApiResult<Value> {
    let p = rel_path(sd, rel)?;
    if !p.is_dir() {
        return Err(ApiError::not_found("Folder not found."));
    }
    let base = fs::canonicalize(sd)?;
    let mut out: Vec<Value> = Vec::new();
    let rd = match fs::read_dir(&p) {
        Ok(r) => r,
        Err(_) => return Err(ApiError::not_found("Folder not found.")),
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let low = name.to_lowercase();
        if (p == base && HIDDEN_FILES.contains(&low.as_str())) || name.ends_with(".part") {
            continue;
        }
        let md = match fs::symlink_metadata(e.path()) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_dir = md.is_dir();
        let items: Option<usize> = if is_dir {
            Some(fs::read_dir(e.path()).map(|r| r.count()).unwrap_or(0))
        } else {
            None
        };
        let ext = ext_of(&name);
        out.push(json!({
            "name": name,
            "dir": is_dir,
            "size": if is_dir { 0 } else { md.len() },
            "items": items,
            "modified": mtime_secs(&md),
            "text": !is_dir && is_text_ext(&ext),
        }));
    }
    out.sort_by(|a, b| {
        let ad = a.get("dir").and_then(|v| v.as_bool()).unwrap_or(false);
        let bd = b.get("dir").and_then(|v| v.as_bool()).unwrap_or(false);
        let an = a
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        let bn = b
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        (!ad, an).cmp(&(!bd, bn))
    });
    let rel_out = if p == base {
        String::new()
    } else {
        p.strip_prefix(&base)
            .map(|r| {
                r.components()
                    .filter_map(|c| match c {
                        std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default()
    };
    Ok(json!({ "path": rel_out, "entries": out }))
}

pub fn file_read(sd: &Path, rel: &str) -> ApiResult<Value> {
    let p = rel_path(sd, rel)?;
    if !is_real_file(&p) {
        return Err(ApiError::not_found("File not found."));
    }
    let md = fs::metadata(&p)?;
    if md.len() > MAX_EDIT_BYTES {
        return Err(ApiError::new("File too large to edit here (1 MB max)."));
    }
    let data = fs::read(&p)?;
    if data.contains(&0) {
        return Err(ApiError::new(
            "This file is not UTF-8 text and cannot be edited here.",
        ));
    }
    let has_bak = p
        .file_name()
        .map(|n| {
            let bak = p.with_file_name(format!("{}.bak", n.to_string_lossy()));
            is_real_file(&bak)
        })
        .unwrap_or(false);
    match String::from_utf8(data) {
        Ok(text) => Ok(json!({ "text": text, "has_bak": has_bak })),
        Err(_) => Err(ApiError::new(
            "This file is not UTF-8 text and cannot be edited here.",
        )),
    }
}

fn bak_path(p: &Path) -> PathBuf {
    match p.file_name() {
        Some(n) => p.with_file_name(format!("{}.bak", n.to_string_lossy())),
        None => p.with_extension("bak"),
    }
}

pub fn file_write(sd: &Path, rel: &str, text_value: Option<&Value>) -> ApiResult<()> {
    let p = rel_path(sd, rel)?;
    if !is_real_file(&p) {
        return Err(ApiError::not_found("File not found."));
    }
    let text = match text_value {
        Some(Value::String(s)) => s,
        _ => return Err(ApiError::new("Invalid file content.")),
    };
    let data = text.as_bytes();
    if data.len() as u64 > MAX_EDIT_BYTES * 2 {
        return Err(ApiError::new("File content too large."));
    }
    // Keep the previous contents as <file>.bak so the last edit can be reverted.
    let old = fs::read(&p).map_err(|_| ApiError::not_found("File not found."))?;
    if old == data {
        return Ok(());
    }
    if old.len() as u64 <= MAX_EDIT_BYTES * 2 {
        atomic_write_bytes(&bak_path(&p), &old)?;
    }
    atomic_write_bytes(&p, data)
}

/// Restores `<file>.bak` over `<file>` and returns the restored text.
pub fn file_revert(sd: &Path, rel: &str) -> ApiResult<Value> {
    let p = rel_path(sd, rel)?;
    if !is_real_file(&p) {
        return Err(ApiError::not_found("File not found."));
    }
    let bak = bak_path(&p);
    if !is_real_file(&bak) {
        return Err(ApiError::not_found(
            "There is no previous version of this file.",
        ));
    }
    let md = fs::metadata(&bak)?;
    if md.len() > MAX_EDIT_BYTES * 2 {
        return Err(ApiError::new("The previous version is too large."));
    }
    let data = fs::read(&bak)?;
    let text = String::from_utf8(data.clone())
        .map_err(|_| ApiError::new("The previous version is not valid UTF-8 text."))?;
    atomic_write_bytes(&p, &data)?;
    Ok(json!({ "text": text, "has_bak": true }))
}

fn rel_of(sd: &Path, p: &Path) -> String {
    let base = fs::canonicalize(sd).unwrap_or_else(|_| sd.to_path_buf());
    let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon
        .strip_prefix(&base)
        .map(|r| {
            r.components()
                .filter_map(|c| match c {
                    std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default()
}

pub fn file_rename(
    core: &Core,
    name: &str,
    sd: &Path,
    rel: &str,
    new_name_value: Option<&Value>,
) -> ApiResult<Value> {
    let p = rel_path(sd, rel)?;
    let base = fs::canonicalize(sd)?;
    if p == base {
        return Err(ApiError::new("The root folder cannot be renamed."));
    }
    if is_symlink(&p) {
        return Err(ApiError::new("Symbolic links are not accessible."));
    }
    if !p.exists() {
        return Err(ApiError::not_found("Not found."));
    }
    let new_name = match new_name_value {
        Some(Value::String(s)) => entry_name(s)?,
        _ => return Err(ApiError::new("Invalid name.")),
    };
    let parent = p
        .parent()
        .map(|x| x.to_path_buf())
        .unwrap_or_else(|| base.clone());
    if parent == base && HIDDEN_FILES.contains(&new_name.to_lowercase().as_str()) {
        return Err(ApiError::new("This name is internal to CraftDock."));
    }
    if p.is_dir() && core.status_of(name) != "stopped" {
        return Err(ApiError::new("Stop the server before renaming folders."));
    }
    let target = parent.join(&new_name);
    if target.exists() {
        return Err(ApiError::new(
            "A file or folder with this name already exists.",
        ));
    }
    fs::rename(&p, &target)?;
    Ok(json!({ "ok": true, "path": rel_of(sd, &target) }))
}

pub fn file_move(
    core: &Core,
    name: &str,
    sd: &Path,
    rel: &str,
    dest_value: Option<&Value>,
) -> ApiResult<Value> {
    let p = rel_path(sd, rel)?;
    let base = fs::canonicalize(sd)?;
    if p == base || rel.trim_matches('/').is_empty() {
        return Err(ApiError::new("The root folder cannot be moved."));
    }
    if is_symlink(&p) || !p.exists() {
        return Err(ApiError::not_found("Not found."));
    }
    let dest_rel = match dest_value {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    let dest_dir = rel_path(sd, &dest_rel)?;
    if !dest_dir.is_dir() || is_symlink(&dest_dir) {
        return Err(ApiError::not_found("Destination folder not found."));
    }
    let fname = p
        .file_name()
        .ok_or_else(|| ApiError::new("Invalid path."))?
        .to_os_string();
    let target = dest_dir.join(&fname);
    let same_parent = p.parent().map(|x| x == dest_dir).unwrap_or(false);
    if same_parent {
        return Err(ApiError::new("The item is already in this folder."));
    }
    if p.is_dir() {
        if core.status_of(name) != "stopped" {
            return Err(ApiError::new("Stop the server before moving folders."));
        }
        let p_c = fs::canonicalize(&p)?;
        let d_c = fs::canonicalize(&dest_dir)?;
        if d_c.starts_with(&p_c) {
            return Err(ApiError::new("A folder cannot be moved into itself."));
        }
    }
    if target.exists() {
        return Err(ApiError::new(
            "The destination already has a file or folder with this name.",
        ));
    }
    fs::rename(&p, &target)?;
    Ok(json!({ "ok": true, "path": rel_of(sd, &target) }))
}

fn unique_dest(dir: &Path, name: &str) -> PathBuf {
    let dest = dir.join(name);
    if !dest.exists() {
        return dest;
    }
    let p = Path::new(name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string());
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut n = 2;
    loop {
        let cand = dir.join(format!("{stem} ({n}){ext}"));
        if !cand.exists() {
            return cand;
        }
        n += 1;
    }
}

pub fn downloads_dir() -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let d = PathBuf::from(&profile).join("Downloads");
        if d.is_dir() {
            return d;
        }
        return PathBuf::from(profile);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home);
    }
    std::env::temp_dir()
}

fn add_dir_to_zip(
    zf: &mut ZipWriter<File>,
    root: &Path,
    dir: &Path,
    total: &mut u64,
) -> ApiResult<()> {
    for entry in fs::read_dir(dir)?.flatten() {
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".part") {
            continue;
        }
        if ft.is_dir() {
            add_dir_to_zip(zf, root, &p, total)?;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let rel = p
            .strip_prefix(root)
            .map(|r| {
                r.components()
                    .filter_map(|c| match c {
                        std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_else(|_| name.clone());
        let md = fs::metadata(&p)?;
        *total = total.saturating_add(md.len());
        if *total > MAX_EXTRACT_BYTES {
            return Err(ApiError::new(
                "Folder is too large to download as a ZIP (8 GB max).",
            ));
        }
        let mut src = File::open(&p)?;
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zf.start_file(rel, opts)
            .map_err(|e| ApiError::internal(format!("Could not create ZIP: {e}")))?;
        io::copy(&mut src, zf)?;
    }
    Ok(())
}

/// Copies a file, or zips a folder, into the user's Downloads folder.
pub fn file_export(core: &Core, name: &str, sd: &Path, rel: &str) -> ApiResult<Value> {
    let _ = core;
    let p = rel_path(sd, rel)?;
    let base = fs::canonicalize(sd)?;
    if p == base || is_symlink(&p) || !p.exists() {
        return Err(ApiError::not_found("Not found."));
    }
    let fname = p
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .ok_or_else(|| ApiError::new("Invalid path."))?;
    let out_dir = downloads_dir().join("CraftDock Exports").join(name);
    fs::create_dir_all(&out_dir)?;
    if p.is_dir() {
        let dest = unique_dest(&out_dir, &format!("{fname}.zip"));
        let tmp = out_dir.join(format!(".export-{}.part", Uuid::new_v4().simple()));
        let res = (|| -> ApiResult<()> {
            let file = File::create(&tmp)?;
            let mut zf = ZipWriter::new(file);
            let mut total: u64 = 0;
            add_dir_to_zip(&mut zf, &p, &p, &mut total)?;
            let f = zf
                .finish()
                .map_err(|e| ApiError::internal(format!("Could not create ZIP: {e}")))?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &dest)?;
            Ok(())
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        res?;
        return Ok(
            json!({ "ok": true, "path": dest.to_string_lossy(), "dir": out_dir.to_string_lossy() }),
        );
    }
    let md = fs::metadata(&p)?;
    if md.len() > 4 * 1024 * 1024 * 1024 {
        return Err(ApiError::new("File is too large to download (4 GB max)."));
    }
    let dest = unique_dest(&out_dir, &fname);
    let tmp = out_dir.join(format!(".export-{}.part", Uuid::new_v4().simple()));
    let res = (|| -> ApiResult<()> {
        let mut src = File::open(&p)?;
        let mut out = File::create(&tmp)?;
        io::copy(&mut src, &mut out)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&tmp, &dest)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res?;
    let _ = (fname, base);
    Ok(json!({ "ok": true, "path": dest.to_string_lossy(), "dir": out_dir.to_string_lossy() }))
}

/// Recursively searches file and folder names inside the server folder.
pub fn files_search(sd: &Path, query: &str) -> ApiResult<Value> {
    let q = truncate_chars(query.trim(), 100).to_lowercase();
    if q.is_empty() {
        return Ok(json!({ "results": [], "truncated": false }));
    }
    let base = fs::canonicalize(sd)?;
    let mut out: Vec<Value> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(base.clone(), 0)];
    let mut visited = 0usize;
    let mut truncated = false;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if visited >= 30000 || out.len() >= 200 {
                truncated = true;
                break;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.ends_with(".part") {
                continue;
            }
            if dir == base && HIDDEN_FILES.contains(&name.to_lowercase().as_str()) {
                continue;
            }
            visited += 1;
            let is_dir = ft.is_dir();
            if name.to_lowercase().contains(&q) {
                let md = fs::symlink_metadata(&path).ok();
                out.push(json!({
                    "name": name,
                    "path": rel_of(&base, &path),
                    "dir": is_dir,
                    "size": md.as_ref().map(|m| if is_dir { 0 } else { m.len() }).unwrap_or(0),
                    "modified": md.as_ref().map(mtime_secs).unwrap_or(0.0),
                }));
            }
            if is_dir && depth < 12 {
                stack.push((path, depth + 1));
            }
        }
        if visited >= 30000 || out.len() >= 200 {
            truncated = true;
            break;
        }
    }
    out.sort_by(|a, b| {
        let ap = a["path"].as_str().unwrap_or("").to_lowercase();
        let bp = b["path"].as_str().unwrap_or("").to_lowercase();
        ap.cmp(&bp)
    });
    Ok(json!({ "results": out, "truncated": truncated }))
}

pub(crate) fn extract_zip_to(zip_path: &Path, stage: &Path) -> ApiResult<usize> {
    let file = File::open(zip_path)?;
    let mut archive =
        ZipArchive::new(file).map_err(|e| ApiError::new(format!("Invalid ZIP file: {e}")))?;
    if archive.len() > MAX_EXTRACT_ENTRIES {
        return Err(ApiError::new("Archive has too many files."));
    }
    let base = fs::canonicalize(stage)?;
    let mut total: u64 = 0;
    let mut count = 0usize;
    for i in 0..archive.len() {
        let mut m = archive
            .by_index(i)
            .map_err(|e| ApiError::new(format!("Invalid ZIP file: {e}")))?;
        let name = m
            .name()
            .map_err(|e| ApiError::new(format!("Invalid ZIP file: {e}")))?;
        let parts = zip_entry_parts(&name, m.unix_mode())?;
        if parts.is_empty() {
            continue;
        }
        let mut target = base.clone();
        for part in &parts {
            target.push(part);
        }
        if m.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        total = total
            .checked_add(m.size())
            .ok_or_else(|| ApiError::new("Archive is too large to extract."))?;
        if total > MAX_EXTRACT_BYTES {
            return Err(ApiError::new("Archive is too large to extract (8 GB max)."));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&target)?;
        let copied = io::copy(&mut m, &mut out)?;
        if copied != m.size() {
            return Err(ApiError::new("Archive is corrupted."));
        }
        count += 1;
    }
    Ok(count)
}

fn extract_tar_to<R: Read>(reader: R, stage: &Path) -> ApiResult<usize> {
    let mut archive = tar::Archive::new(reader);
    let entries = archive
        .entries()
        .map_err(|e| ApiError::new(format!("Invalid TAR file: {e}")))?;
    let base = fs::canonicalize(stage)?;
    let mut total: u64 = 0;
    let mut count = 0usize;
    let mut seen = 0usize;
    for entry in entries {
        let mut entry = entry.map_err(|e| ApiError::new(format!("Invalid TAR file: {e}")))?;
        seen += 1;
        if seen > MAX_EXTRACT_ENTRIES {
            return Err(ApiError::new("Archive has too many files."));
        }
        let etype = entry.header().entry_type();
        let is_dir = etype.is_dir();
        let is_file = etype.is_file() || etype == tar::EntryType::Continuous;
        if !is_dir && !is_file {
            return Err(ApiError::new(
                "Archive contains links or special files, which are not allowed.",
            ));
        }
        let path = entry
            .path()
            .map_err(|_| ApiError::new("Archive contains invalid paths."))?
            .to_string_lossy()
            .to_string();
        let parts = zip_entry_parts(&path, None)?;
        if parts.is_empty() {
            continue;
        }
        let mut target = base.clone();
        for part in &parts {
            target.push(part);
        }
        if is_dir {
            fs::create_dir_all(&target)?;
            continue;
        }
        let size = entry.header().size().unwrap_or(0);
        total = total
            .checked_add(size)
            .ok_or_else(|| ApiError::new("Archive is too large to extract."))?;
        if total > MAX_EXTRACT_BYTES {
            return Err(ApiError::new("Archive is too large to extract (8 GB max)."));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&target)?;
        let copied = io::copy(&mut entry, &mut out)?;
        if copied != size {
            return Err(ApiError::new("Archive is corrupted or truncated."));
        }
        count += 1;
    }
    Ok(count)
}

/// Extracts a .zip, .tar, .tar.gz or .tgz archive into a sibling folder.
pub fn file_extract(core: &Core, name: &str, sd: &Path, rel: &str) -> ApiResult<Value> {
    if core.status_of(name) != "stopped" {
        return Err(ApiError::new("Stop the server before extracting archives."));
    }
    let p = rel_path(sd, rel)?;
    let base = fs::canonicalize(sd)?;
    if p == base || is_symlink(&p) || !is_real_file(&p) {
        return Err(ApiError::not_found("File not found."));
    }
    let fname = p
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let low = fname.to_lowercase();
    enum Kind {
        Zip,
        Tar,
        TarGz,
    }
    let (kind, stem) = if low.ends_with(".zip") {
        (Kind::Zip, fname[..fname.len() - 4].to_string())
    } else if low.ends_with(".tar.gz") {
        (Kind::TarGz, fname[..fname.len() - 7].to_string())
    } else if low.ends_with(".tgz") {
        (Kind::TarGz, fname[..fname.len() - 4].to_string())
    } else if low.ends_with(".tar") {
        (Kind::Tar, fname[..fname.len() - 4].to_string())
    } else {
        return Err(ApiError::new(
            "Only .zip, .tar, .tar.gz and .tgz archives can be extracted.",
        ));
    };
    let folder = match entry_name(&stem) {
        Ok(f) => f,
        Err(_) => "extracted".to_string(),
    };
    let parent = p
        .parent()
        .map(|x| x.to_path_buf())
        .unwrap_or_else(|| base.clone());
    if parent == base && HIDDEN_FILES.contains(&folder.to_lowercase().as_str()) {
        return Err(ApiError::new("This name is internal to CraftDock."));
    }
    let mut target = parent.join(&folder);
    if target.exists() {
        let mut n = 2;
        loop {
            let cand = parent.join(format!("{folder} ({n})"));
            if !cand.exists() {
                target = cand;
                break;
            }
            n += 1;
        }
    }
    let stage = parent.join(format!(".extract-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&stage)?;
    let res = (|| -> ApiResult<usize> {
        match kind {
            Kind::Zip => extract_zip_to(&p, &stage),
            Kind::Tar => {
                let f = File::open(&p)?;
                extract_tar_to(BufReader::new(f), &stage)
            }
            Kind::TarGz => {
                let f = File::open(&p)?;
                extract_tar_to(GzDecoder::new(BufReader::new(f)), &stage)
            }
        }
    })();
    match res {
        Ok(count) => {
            if let Err(e) = fs::rename(&stage, &target) {
                let _ = fs::remove_dir_all(&stage);
                return Err(e.into());
            }
            Ok(json!({ "ok": true, "folder": rel_of(sd, &target), "files": count }))
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            Err(e)
        }
    }
}

pub fn file_delete(core: &Core, name: &str, sd: &Path, rel: &str) -> ApiResult<()> {
    let lock = core.server_lock(name);
    let _g = lock.lock();
    if core.status_of(name) != "stopped" {
        return Err(ApiError::new("Stop the server before deleting files."));
    }
    let p = rel_path(sd, rel)?;
    let base = fs::canonicalize(sd)?;
    if p == base {
        return Err(ApiError::new("The root folder cannot be deleted."));
    }
    if is_symlink(&p) {
        fs::remove_file(&p)?;
    } else if p.is_dir() {
        fs::remove_dir_all(&p)?;
    } else if p.exists() {
        fs::remove_file(&p)?;
    } else {
        return Err(ApiError::not_found("Not found."));
    }
    Ok(())
}

pub fn file_mkdir(sd: &Path, path: &str, name_value: Option<&Value>) -> ApiResult<()> {
    let parent = rel_path(sd, path)?;
    if !parent.is_dir() {
        return Err(ApiError::not_found("Folder not found."));
    }
    let name = match name_value {
        Some(Value::String(s)) => entry_name(s)?,
        _ => return Err(ApiError::new("Invalid name.")),
    };
    let base = fs::canonicalize(sd)?;
    let child = parent.join(&name);
    if parent == base && HIDDEN_FILES.contains(&name.to_lowercase().as_str()) {
        return Err(ApiError::new("This name is internal to CraftDock."));
    }
    if child.exists() {
        if child.is_dir() {
            return Ok(());
        }
        return Err(ApiError::new("A file with this name already exists."));
    }
    fs::create_dir(&child)?;
    Ok(())
}

pub fn file_upload(sd: &Path, parent_rel: &str, filename: &str, data: &[u8]) -> ApiResult<Value> {
    if data.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(ApiError::with_code("Request body too large.", 413));
    }
    let parent = rel_path(sd, parent_rel)?;
    if !parent.is_dir() {
        return Err(ApiError::not_found("Folder not found."));
    }
    let fname = entry_name(filename)?;
    let base = fs::canonicalize(sd)?;
    if parent == base && HIDDEN_FILES.contains(&fname.to_lowercase().as_str()) {
        return Err(ApiError::new("This file is internal to CraftDock."));
    }
    let dest = parent.join(&fname);
    if dest.is_dir() {
        return Err(ApiError::new("A folder with this name already exists."));
    }
    atomic_write_bytes(&dest, data)?;
    Ok(json!({ "ok": true }))
}

pub(crate) fn dir_size(path: &Path) -> u64 {
    let mut total: u64 = 0;
    let mut stack: Vec<PathBuf> = vec![path.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else { continue };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let Ok(md) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if md.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(md.len());
            }
        }
    }
    total
}

pub fn worlds_list(sd: &Path) -> ApiResult<Value> {
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    let rd = fs::read_dir(sd)?;
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            dirs.push((e.file_name().to_string_lossy().to_string(), e.path()));
        }
    }
    dirs.sort_by_key(|x| x.0.to_lowercase());
    let mut out = Vec::new();
    for (name, p) in dirs {
        let lvl = p.join("level.dat");
        if lvl.is_file() && !is_symlink(&lvl) {
            let modified = fs::metadata(&lvl).map(|m| mtime_secs(&m)).unwrap_or(0.0);
            out.push(json!({
                "name": name,
                "size": dir_size(&p),
                "modified": modified,
            }));
        }
    }
    Ok(json!({ "worlds": out }))
}

pub fn world_delete(
    core: &Core,
    name: &str,
    sd: &Path,
    world_value: Option<&Value>,
) -> ApiResult<()> {
    let lock = core.server_lock(name);
    let _g = lock.lock();
    if core.status_of(name) != "stopped" {
        return Err(ApiError::new("Stop the server before deleting a world."));
    }
    let world = match world_value {
        Some(Value::String(s)) => entry_name(s)?,
        _ => return Err(ApiError::new("Invalid name.")),
    };
    let d = rel_path(sd, &world)?;
    if is_symlink(&d) || !(d.is_dir() && d.join("level.dat").is_file()) {
        return Err(ApiError::not_found("World not found."));
    }
    // Move the world to the trash so it can be restored by mistake.
    core.trash_add("world", name, &world, &d)?;
    Ok(())
}

pub fn logs_files(sd: &Path) -> Vec<String> {
    let d = sd.join("logs");
    if !d.is_dir() || is_symlink(&d) {
        return Vec::new();
    }
    let mut items: Vec<(bool, f64, String)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&d) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !(name.ends_with(".log") || name.ends_with(".log.gz")) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_file() {
                continue;
            }
            let mtime = e.metadata().map(|m| mtime_secs(&m)).unwrap_or(0.0);
            items.push((name != "latest.log", -mtime, name));
        }
    }
    items.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.2.cmp(&b.2))
    });
    items.into_iter().map(|x| x.2).collect()
}

fn read_log_lines<R: Read>(reader: R, tail: usize) -> ApiResult<Vec<String>> {
    let mut br = BufReader::new(reader);
    let mut buf: Vec<u8> = Vec::new();
    let mut recent: VecDeque<String> = VecDeque::new();
    loop {
        buf.clear();
        let n = br.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let raw = String::from_utf8_lossy(&buf);
        let raw = raw.trim_end_matches(['\r', '\n']);
        let clean = ANSI_RE.replace_all(raw, "");
        recent.push_back(truncate_chars(&clean, 8192));
        if recent.len() > tail {
            recent.pop_front();
        }
    }
    Ok(recent.into_iter().collect())
}

pub fn logs_read(sd: &Path, file: &str, tail: usize) -> ApiResult<Value> {
    let fname = entry_name(file)?;
    if !(fname.ends_with(".log") || fname.ends_with(".log.gz")) {
        return Err(ApiError::not_found("Log not found."));
    }
    let path = sd.join("logs").join(&fname);
    if is_symlink(&path) || !path.is_file() {
        return Err(ApiError::not_found("Log not found."));
    }
    let f = File::open(&path)?;
    let lines = if fname.ends_with(".gz") {
        read_log_lines(MultiGzDecoder::new(f), tail)?
    } else {
        read_log_lines(f, tail)?
    };
    Ok(json!({ "lines": lines }))
}

/// Saves the console text shown in the UI as `logs/console-<timestamp>.log`.
pub fn logs_save(sd: &Path, text_value: Option<&Value>) -> ApiResult<Value> {
    let text = match text_value {
        Some(Value::String(s)) => s.as_str(),
        _ => return Err(ApiError::new("Invalid log content.")),
    };
    if text.len() > 4 * 1024 * 1024 {
        return Err(ApiError::new(
            "The console is too large to save (4 MB max).",
        ));
    }
    let dir = sd.join("logs");
    if is_symlink(&dir) {
        return Err(ApiError::new("Refusing to operate on a symbolic link."));
    }
    fs::create_dir_all(&dir)?;
    let stamp = crate::util::local_strftime(crate::util::now_unix(), "%Y%m%d-%H%M%S");
    let mut name = format!("console-{stamp}.log");
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("console-{stamp}-{n}.log");
        n += 1;
    }
    let body = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = if body.ends_with('\n') {
        body
    } else {
        format!("{body}\n")
    };
    atomic_write_bytes(&dir.join(&name), body.as_bytes())?;
    Ok(json!({ "file": name }))
}

pub fn open_folder(path: &Path) -> ApiResult<()> {
    open::that_detached(path).map_err(|_| ApiError::internal("Could not open the folder."))?;
    Ok(())
}

impl Core {
    pub fn open_server_folder(&self, name: &str, which: &str, rel: &str) -> ApiResult<()> {
        let sd = self.sdir_of(name)?;
        let target: PathBuf = match which {
            "path" => {
                let t = rel_path(&sd, rel)?;
                if !t.exists() {
                    return Err(ApiError::not_found("Folder not found."));
                }
                if t.is_dir() {
                    t
                } else {
                    t.parent().map(|p| p.to_path_buf()).unwrap_or(t)
                }
            }
            "backups" => {
                let t = self.paths.backups.join(name);
                fs::create_dir_all(&t)?;
                t
            }
            _ => sd,
        };
        // Only folders inside the CraftDock data folder can be opened from the app.
        let home = fs::canonicalize(&self.paths.home).unwrap_or_else(|_| self.paths.home.clone());
        let resolved = fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
        if resolved != home && !resolved.starts_with(&home) {
            return Err(ApiError::new("Invalid folder path."));
        }
        open_folder(&resolved)
    }
}
