use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::{read_meta, safe_zip};
use crate::util::{
    is_symlink, local_strftime, now_unix, temp_sibling, AUTO_KEEP, MAX_RESTORE_BYTES,
    NO_COMPRESS_EXT, WIN_RESERVED_RE,
};

/// Scheduled (and stop-time) backups carry the word "auto" in the file name.
pub fn is_auto_backup(fname: &str) -> bool {
    let low = fname.to_lowercase();
    low.ends_with(" auto.zip") || low.contains(" auto (")
}

fn unique_zip_dest(bdir: &Path, stem: &str) -> PathBuf {
    let dest = bdir.join(format!("{stem}.zip"));
    if !dest.exists() {
        return dest;
    }
    let mut n = 2;
    loop {
        let cand = bdir.join(format!("{stem} ({n}).zip"));
        if !cand.exists() {
            return cand;
        }
        n += 1;
    }
}

fn mtime_secs(md: &fs::Metadata) -> f64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn zip_entry_name(sd: &Path, p: &Path) -> Option<String> {
    let rel = p.strip_prefix(sd).ok()?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn add_zip_dir(
    zf: &mut ZipWriter<File>,
    sd: &Path,
    dir: &Path,
    skipped: &mut usize,
) -> ApiResult<()> {
    let rd = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => {
            *skipped += 1;
            return Ok(());
        }
    };
    for entry in rd.flatten() {
        let ft = match entry.file_type() {
            Ok(t) => t,
            Err(_) => {
                *skipped += 1;
                continue;
            }
        };
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ft.is_dir() {
            add_zip_dir(zf, sd, &p, skipped)?;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().to_string();
        if fname == "session.lock" || fname.ends_with(".part") {
            continue;
        }
        let ext = p
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        let no_compress = NO_COMPRESS_EXT.contains(&ext.as_str());
        let name = match zip_entry_name(sd, &p) {
            Some(n) => n,
            None => continue,
        };
        let mut src = match File::open(&p) {
            Ok(f) => f,
            Err(_) => {
                *skipped += 1;
                continue;
            }
        };
        let res: zip::result::ZipResult<()> = (|| {
            let opts = if no_compress {
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
            } else {
                SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .compression_level(Some(3))
            };
            zf.start_file(name, opts)?;
            io::copy(&mut src, zf)?;
            Ok(())
        })();
        if res.is_err() {
            // A file that cannot be read (for example locked by another program) is skipped,
            // but an error while writing the archive itself must abort the backup.
            // zip::result::ZipError::Io covers both; distinguish by trying to read the source again.
            let mut probe = [0u8; 1];
            if src.read(&mut probe).is_err() {
                *skipped += 1;
                continue;
            }
            return Err(ApiError::internal("Could not write backup archive."));
        }
    }
    Ok(())
}

/// Zips the whole server folder into `dest` (written as .part first).
/// Returns how many files were skipped.
pub fn zip_server(sd: &Path, dest: &Path) -> ApiResult<usize> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(dest);
    let mut skipped = 0usize;
    let res = (|| -> ApiResult<()> {
        let file = File::create(&tmp)?;
        let mut zf = ZipWriter::new(file);
        add_zip_dir(&mut zf, sd, sd, &mut skipped)?;
        let file = zf
            .finish()
            .map_err(|_| ApiError::internal("Could not write backup archive."))?;
        // Make sure the whole archive is on disk before publishing it under its final name.
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, dest)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.map(|_| skipped)
}

impl Core {
    /// Temporary backup made when a server stops. Kept in AutoBackups/<name>, only the last AUTO_KEEP.
    pub fn auto_backup(&self, name: &str, sd: &Path) -> ApiResult<()> {
        let lock = self.auto_lock(name);
        let _g = lock.lock();
        if !sd.is_dir() {
            return Ok(());
        }
        let bdir = self.paths.auto_backups.join(name);
        fs::create_dir_all(&bdir)?;
        let stem = format!(
            "{name} {} auto",
            local_strftime(now_unix(), "%Y-%m-%d_%H-%M-%S")
        );
        let dest = unique_zip_dest(&bdir, &stem);
        zip_server(sd, &dest)?;
        let mut zips: Vec<(f64, PathBuf)> = Vec::new();
        if let Ok(rd) = fs::read_dir(&bdir) {
            for e in rd.flatten() {
                let fname = e.file_name().to_string_lossy().to_lowercase();
                if !fname.ends_with(".zip") {
                    continue;
                }
                let Ok(ft) = e.file_type() else { continue };
                if !ft.is_file() {
                    continue;
                }
                if let Ok(md) = e.metadata() {
                    zips.push((mtime_secs(&md), e.path()));
                }
            }
        }
        zips.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        for (_, p) in zips.into_iter().skip(AUTO_KEEP) {
            let _ = fs::remove_file(p);
        }
        Ok(())
    }

    pub fn backup_create(&self, name: &str, sd: &Path, tag: &str) -> ApiResult<Value> {
        let lock = self.backup_lock(name);
        let _g = lock.lock();
        if let Some((free, _)) = crate::win::free_space(sd) {
            if free < 200 * 1024 * 1024 {
                return Err(ApiError::new(format!(
                    "Not enough disk space to create a backup ({} MB free on this drive).",
                    free / 1024 / 1024
                )));
            }
        }
        let pr = self.running_proc(name);
        let live = pr.as_ref().map(|p| p.running()).unwrap_or(false);
        if live {
            // server is running: pause saving before copying the world files
            self.send_cmd(name, "save-off")?;
        }
        let result = (|| -> ApiResult<Value> {
            if live {
                if let Some(pr) = &pr {
                    // force the world to disk and give it a moment to finish writing
                    let (_, start) = pr.since(0);
                    self.send_cmd(name, "save-all flush")?;
                    self.wait_log(pr, "Saved the game", start, 20);
                }
            }
            let bdir = self.paths.backups.join(name);
            fs::create_dir_all(&bdir)?;
            let stamp = local_strftime(now_unix(), "%Y-%m-%d_%H-%M-%S");
            let stem = if tag.is_empty() {
                format!("{name} {stamp}")
            } else {
                format!("{name} {stamp} {tag}")
            };
            let dest = unique_zip_dest(&bdir, &stem);
            let skipped = zip_server(sd, &dest)?;
            let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
            Ok(json!({
                "file": dest.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                "size": size,
                "skipped": skipped,
            }))
        })();
        if live {
            if let Some(pr) = &pr {
                if pr.running() {
                    let _ = self.send_cmd(name, "save-on");
                }
            }
        }
        if let Ok(ref v) = result {
            if !tag.starts_with("before-") {
                let file = v["file"].as_str().unwrap_or("").to_string();
                let kind = if tag == "auto" {
                    "backup_auto"
                } else {
                    "backup_created"
                };
                self.log_activity(kind, Some(name), &file);
            }
        }
        result
    }

    pub fn backup_list(&self, name: &str) -> Vec<Value> {
        let bdir = self.paths.backups.join(name);
        if !bdir.is_dir() {
            return Vec::new();
        }
        let mut entries: Vec<(f64, u64, String)> = Vec::new();
        if let Ok(rd) = fs::read_dir(&bdir) {
            for e in rd.flatten() {
                let fname = e.file_name().to_string_lossy().to_string();
                if !fname.to_lowercase().ends_with(".zip") {
                    continue;
                }
                let Ok(ft) = e.file_type() else { continue };
                if !ft.is_file() {
                    continue;
                }
                if let Ok(md) = e.metadata() {
                    entries.push((mtime_secs(&md), md.len(), fname));
                }
            }
        }
        entries.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        entries
            .into_iter()
            .map(|(mtime, size, fname)| {
                json!({
                    "auto": is_auto_backup(&fname),
                    "file": fname,
                    "size": size,
                    "date": local_strftime(mtime as i64, "%d/%m/%Y %H:%M"),
                })
            })
            .collect()
    }

    /// Checks a backup archive: opens every entry and reads it to the end so the ZIP CRC is
    /// verified, and confirms it looks like a CraftDock server backup. Nothing is modified.
    pub fn backup_verify(&self, name: &str, fname: &str) -> ApiResult<Value> {
        let file = safe_zip(fname)?;
        let z = self.paths.backups.join(name).join(&file);
        if is_symlink(&z) || !z.is_file() {
            return Err(ApiError::not_found("Backup not found."));
        }
        let zsize = fs::metadata(&z).map(|m| m.len()).unwrap_or(0);
        let reset = || {
            let f = File::open(&z).map_err(|_| ApiError::not_found("Backup not found."))?;
            ZipArchive::new(f).map_err(|e| ApiError::new(format!("This backup is corrupted: {e}")))
        };
        let mut archive = reset()?;
        let mut entries = 0usize;
        let mut total: u64 = 0;
        let mut has_meta = false;
        let mut buf = vec![0u8; 64 * 1024];
        for i in 0..archive.len() {
            let mut m = archive
                .by_index(i)
                .map_err(|e| ApiError::new(format!("This backup is corrupted: {e}")))?;
            let name = m
                .name()
                .map_err(|e| ApiError::new(format!("This backup is corrupted: {e}")))?
                .to_string();
            if name == "meta.json" {
                has_meta = true;
            }
            let expected = m.size();
            let mut read_total: u64 = 0;
            loop {
                let n = m
                    .read(&mut buf)
                    .map_err(|e| ApiError::new(format!("This backup is corrupted: {e}")))?;
                if n == 0 {
                    break;
                }
                read_total += n as u64;
                total = total.saturating_add(n as u64);
                if total > MAX_RESTORE_BYTES.saturating_mul(2) {
                    return Err(ApiError::new(
                        "Backup exceeds the maximum allowed size and cannot be verified.",
                    ));
                }
            }
            if read_total != expected {
                return Err(ApiError::new(format!(
                    "This backup is corrupted (entry \"{}\" is incomplete).",
                    name
                )));
            }
            entries += 1;
        }
        if !has_meta {
            return Err(ApiError::new(
                "This file is not a CraftDock server backup (meta.json is missing).",
            ));
        }
        let mut meta_ok = false;
        {
            let mut archive2 = reset()?;
            let mut m = archive2
                .by_name("meta.json")
                .map_err(|_| ApiError::new("This backup is corrupted (meta.json is missing)."))?;
            let mut txt = String::new();
            let _ = m.read_to_string(&mut txt);
            if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&txt) {
                meta_ok = obj.contains_key("mc_version");
            }
        }
        if !meta_ok {
            return Err(ApiError::new("This backup has a corrupted meta.json."));
        }
        Ok(json!({
            "ok": true,
            "entries": entries,
            "size": zsize,
            "extracted_size": total,
            "msg": format!("Backup is intact ({entries} files, {} MB).", (total / (1024 * 1024)).max(1)),
        }))
    }

    /// Automatic backup created by the scheduler: stored in Backups/<name> with the "auto" tag
    /// and pruned to the server's `auto_backup_keep` setting.
    pub fn scheduled_backup(&self, name: &str, sd: &Path) -> ApiResult<Value> {
        if let Some((free, _)) = crate::win::free_space(sd) {
            if free < 200 * 1024 * 1024 {
                return Err(ApiError::new(format!(
                    "Automatic backup skipped: low disk space ({} MB free).",
                    free / 1024 / 1024
                )));
            }
        }
        let r = self.backup_create(name, sd, "auto")?;
        let keep = read_meta(sd)
            .map(|m| m.auto_backup_keep.clamp(1, 50) as usize)
            .unwrap_or(5);
        self.prune_auto_backups(name, keep);
        Ok(r)
    }

    pub fn prune_auto_backups(&self, name: &str, keep: usize) {
        let bdir = self.paths.backups.join(name);
        let mut zips: Vec<(f64, PathBuf)> = Vec::new();
        let Ok(rd) = fs::read_dir(&bdir) else {
            return;
        };
        for e in rd.flatten() {
            let fname = e.file_name().to_string_lossy().to_string();
            if !is_auto_backup(&fname) {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_file() {
                continue;
            }
            if let Ok(md) = e.metadata() {
                zips.push((mtime_secs(&md), e.path()));
            }
        }
        zips.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        for (_, p) in zips.into_iter().skip(keep) {
            let _ = fs::remove_file(p);
        }
    }

    /// Moves a deleted backup to the trash so it can be restored by mistake.
    pub fn backup_delete(&self, name: &str, fname: &str) -> ApiResult<()> {
        let file = safe_zip(fname)?;
        let z = self.paths.backups.join(name).join(&file);
        self.trash_add("backup", name, &file, &z)?;
        Ok(())
    }

    /// Creates a safety backup before a risky change. If it fails the change must not run.
    /// Old safety backups (`before-*`) are pruned to the last 5.
    pub fn safety_backup(&self, name: &str, sd: &Path, tag: &str) -> ApiResult<Value> {
        if !sd.is_dir() {
            return Ok(Value::Null);
        }
        let r = self.backup_create(name, sd, tag).map_err(|e| {
            ApiError::new(format!(
                "Could not create a safety backup before changing this server, so nothing was changed: {e}"
            ))
        })?;
        self.prune_safety_backups(name, 5);
        Ok(r)
    }

    /// Keeps only the newest `keep` safety backups (file names tagged `before-...`).
    pub fn prune_safety_backups(&self, name: &str, keep: usize) {
        let bdir = self.paths.backups.join(name);
        let mut zips: Vec<(f64, PathBuf)> = Vec::new();
        let Ok(rd) = fs::read_dir(&bdir) else {
            return;
        };
        for e in rd.flatten() {
            let fname = e.file_name().to_string_lossy().to_string();
            if !fname.to_lowercase().contains(" before-") {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_file() {
                continue;
            }
            if let Ok(md) = e.metadata() {
                zips.push((mtime_secs(&md), e.path()));
            }
        }
        zips.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        for (_, p) in zips.into_iter().rev().skip(keep) {
            let _ = fs::remove_file(p);
        }
    }

    /// Tests a backup by extracting it into a temporary folder and checking its contents
    /// (metadata, ZIP integrity and world `level.dat` files). Nothing is restored or changed.
    pub fn backup_test_restore(&self, name: &str, fname: &str) -> ApiResult<Value> {
        let file = safe_zip(fname)?;
        let z = self.paths.backups.join(name).join(&file);
        if is_symlink(&z) || !z.is_file() {
            return Err(ApiError::not_found("Backup not found."));
        }
        let stage = self
            .paths
            .data
            .join(format!(".test-restore-{}", Uuid::new_v4().simple()));
        let res = (|| -> ApiResult<Value> {
            fs::create_dir_all(&stage)?;
            let base = fs::canonicalize(&stage)?;
            extract_backup(&z, &stage, &base)?;
            let txt = fs::read_to_string(base.join("meta.json"))
                .map_err(|_| ApiError::new("This backup has a corrupted meta.json."))?;
            let mt = serde_json::from_str::<crate::paths::Meta>(&txt)
                .map_err(|_| ApiError::new("This backup has a corrupted meta.json."))?;
            if mt.mc_version.trim().is_empty() || mt.name.trim().is_empty() {
                return Err(ApiError::new(
                    "This backup has incomplete server information (meta.json).",
                ));
            }
            let mut worlds = 0usize;
            let mut world_list: Vec<String> = Vec::new();
            if let Ok(rd) = fs::read_dir(&base) {
                for e in rd.flatten() {
                    let Ok(ft) = e.file_type() else { continue };
                    if !ft.is_dir() || ft.is_symlink() {
                        continue;
                    }
                    let lvl = e.path().join("level.dat");
                    if lvl.is_file() && !is_symlink(&lvl) {
                        crate::worldtools::validate_level_dat(&lvl)?;
                        worlds += 1;
                        world_list.push(e.file_name().to_string_lossy().to_string());
                    }
                }
            }
            Ok(json!({
                "ok": true,
                "worlds": worlds,
                "world_names": world_list,
                "msg": format!(
                    "Restore test passed: backup is valid and {} world(s) could be read.",
                    worlds
                ),
            }))
        })();
        if stage.exists() {
            let _ = fs::remove_dir_all(&stage);
        }
        res
    }

    pub fn backup_restore(&self, name: &str, sd: &Path, fname: &str) -> ApiResult<()> {
        let srv = self.server_lock(name);
        let _sg = srv.lock();
        let bk = self.backup_lock(name);
        let _bg = bk.lock();
        let auto = self.auto_lock(name);
        let _ag = auto.lock();
        if self.status_of(name) != "stopped" {
            return Err(ApiError::new("Stop the server before restoring a backup."));
        }
        let z = self.paths.backups.join(name).join(safe_zip(fname)?);
        if is_symlink(&z) || !z.is_file() {
            return Err(ApiError::not_found("Backup not found."));
        }
        let base = fs::canonicalize(sd)?;
        let stage = self
            .paths
            .data
            .join(format!(".restore-{}", Uuid::new_v4().simple()));
        // The old folder name carries the server name so a crash in the swap window can be
        // rolled back on the next start (see Core::recover_interrupted_restore).
        let old_sd = self
            .paths
            .data
            .join(format!(".old-{}-{}", name, Uuid::new_v4().simple()));
        let res = (|| -> ApiResult<()> {
            extract_backup(&z, &stage, &base)?;
            self.backup_create(name, sd, "before-restore")?; // safety: keep the current state
            self.prune_safety_backups(name, 5);
            fs::rename(sd, &old_sd)?;
            if let Err(e) = fs::rename(&stage, sd) {
                if !sd.exists() && old_sd.exists() {
                    let _ = fs::rename(&old_sd, sd);
                }
                return Err(e.into());
            }
            Ok(())
        })();
        if stage.exists() {
            let _ = fs::remove_dir_all(&stage);
        }
        if old_sd.exists() {
            let _ = fs::remove_dir_all(&old_sd);
        }
        if res.is_ok() {
            self.log_activity("backup_restored", Some(name), fname);
        }
        res
    }
}

pub(crate) fn validate_zip_member(
    name: &str,
    unix_mode: Option<u32>,
    base: &Path,
) -> ApiResult<()> {
    if let Some(mode) = unix_mode {
        if (mode & 0o170000) == 0o120000 {
            return Err(ApiError::new("Backup contains symbolic links."));
        }
    }
    let raw = name.replace('\\', "/");
    let bytes = raw.as_bytes();
    if raw.contains('\0') || raw.starts_with('/') || (bytes.len() >= 2 && bytes[1] == b':') {
        return Err(ApiError::new("Backup contains invalid paths."));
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
            return Err(ApiError::new("Backup contains invalid paths."));
        }
        parts.push(part.to_string());
    }
    // Even though every component is validated, make sure the joined target stays inside `base`.
    let mut target = base.to_path_buf();
    for p in &parts {
        target.push(p);
    }
    if target != base && !target.starts_with(base) {
        return Err(ApiError::new("Backup contains invalid paths."));
    }
    Ok(())
}

fn zip_error(e: zip::result::ZipError) -> ApiError {
    ApiError::new(format!("Invalid or corrupted backup file: {e}"))
}

fn extract_backup(z: &Path, stage: &Path, base: &Path) -> ApiResult<()> {
    let file = File::open(z).map_err(|_| ApiError::not_found("Backup not found."))?;
    let mut archive = ZipArchive::new(file).map_err(zip_error)?;
    let mut has_meta = false;
    let mut total_size: u64 = 0;
    let mut names: HashSet<String> = HashSet::new();
    for i in 0..archive.len() {
        let m = archive.by_index(i).map_err(zip_error)?;
        let name = m.name().map_err(zip_error)?;
        validate_zip_member(&name, m.unix_mode(), base)?;
        names.insert(name.to_string());
        if name == "meta.json" {
            has_meta = true;
        }
        total_size = total_size
            .checked_add(m.size())
            .ok_or_else(|| ApiError::new("Backup exceeds maximum allowed extracted size."))?;
        if total_size > MAX_RESTORE_BYTES {
            return Err(ApiError::new(
                "Backup exceeds maximum allowed extracted size.",
            ));
        }
    }
    if !has_meta {
        return Err(ApiError::new(
            "This backup does not look like a CraftDock server backup.",
        ));
    }
    fs::create_dir_all(stage)?;
    let stage_base = fs::canonicalize(stage)?;
    let mut written: u64 = 0;
    for i in 0..archive.len() {
        let mut m = archive.by_index(i).map_err(zip_error)?;
        let name = m.name().map_err(zip_error)?;
        validate_zip_member(&name, m.unix_mode(), &stage_base)?;
        let raw = name.replace('\\', "/");
        let parts: Vec<&str> = raw.split('/').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let mut target = stage_base.clone();
        for p in &parts {
            target.push(p);
        }
        if m.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&target)?;
        let copied = io::copy(&mut m, &mut out)?;
        written = written.saturating_add(copied);
        if written > MAX_RESTORE_BYTES {
            return Err(ApiError::new(
                "Backup exceeds maximum allowed extracted size.",
            ));
        }
    }
    // Check that the restored metadata is valid JSON with a Minecraft version.
    match fs::read_to_string(stage_base.join("meta.json")) {
        Ok(txt) => match serde_json::from_str::<Value>(&txt) {
            Ok(Value::Object(obj)) if obj.contains_key("mc_version") => {}
            _ => return Err(ApiError::new("This backup has a corrupted meta.json.")),
        },
        Err(_) => return Err(ApiError::new("This backup has a corrupted meta.json.")),
    }
    Ok(())
}
