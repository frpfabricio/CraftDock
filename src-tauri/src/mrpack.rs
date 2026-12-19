//! ".mrpack" friends package: exports the mods of a Fabric/Forge/NeoForge server as a
//! Modrinth modpack file that a friend can import in the Modrinth App (or Prism Launcher)
//! to get the same mods with one click.

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::Path;

use serde_json::{json, Value};
use sha1::Sha1;
#[cfg(test)]
use sha2::Sha256;
use sha2::{Digest, Sha512};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::read_meta;
use crate::servertypes::{content_folder, is_modded, normalize_type, type_label};
use crate::util::{is_symlink, temp_sibling};

const LOOKUP_BATCH: usize = 50;

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn sha1_hex(data: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(data);
    hex(&h.finalize())
}

fn sha512_hex(data: &[u8]) -> String {
    let mut h = Sha512::new();
    h.update(data);
    hex(&h.finalize())
}

/// Changes a server name into a safe file name (without extension).
pub fn safe_file_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').to_string();
    if cleaned.is_empty() {
        "server".to_string()
    } else {
        cleaned
    }
}

fn subdirs(dir: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    out.sort();
    out
}

/// Finds the loader version installed in the server folder.
/// Returns e.g. `("fabric-loader", "0.16.10")`, `("forge", "54.0.0")`,
/// `("neoforge", "21.4.123")`.
pub fn detect_loader(sd: &Path, stype: &str, mc: &str) -> Option<(&'static str, String)> {
    match stype {
        "fabric" => {
            let mut vers = subdirs(&sd.join("libraries/net/fabricmc/fabric-loader"));
            if let Some(v) = vers.pop() {
                return Some(("fabric-loader", v));
            }
            None
        }
        "forge" => {
            let mut vers: Vec<String> = subdirs(&sd.join("libraries/net/minecraftforge/forge"))
                .into_iter()
                .filter_map(|n| {
                    n.strip_prefix(&format!("{mc}-"))
                        .filter(|r| !r.is_empty())
                        .map(|r| r.to_string())
                        .or(if mc.is_empty() { Some(n) } else { None })
                })
                .collect();
            if let Some(v) = vers.pop() {
                return Some(("forge", v));
            }
            let rd = fs::read_dir(sd).ok()?;
            let mut jars: Vec<String> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| {
                    let low = n.to_lowercase();
                    low.starts_with(&format!("forge-{}-", mc.to_lowercase()))
                        && low.ends_with(".jar")
                        && !low.contains("installer")
                        && !low.contains("universal")
                })
                .collect();
            jars.sort();
            let jar = jars.pop()?;
            let rest = jar.strip_prefix(&format!("forge-{mc}-"))?.to_string();
            let ver = rest.trim_end_matches(".jar").to_string();
            if ver.is_empty() {
                None
            } else {
                Some(("forge", ver))
            }
        }
        "neoforge" => {
            let mut modern: Vec<String> = subdirs(&sd.join("libraries/net/neoforged/neoforge"))
                .into_iter()
                .filter(|n| {
                    mc.is_empty()
                        || crate::servertypes::neoforge_mc_from_version(n).as_deref() == Some(mc)
                })
                .collect();
            if let Some(v) = modern.pop() {
                return Some(("neoforge", v));
            }
            let mut legacy: Vec<String> = subdirs(&sd.join("libraries/net/neoforged/forge"))
                .into_iter()
                .filter_map(|n| {
                    n.strip_prefix(&format!("{mc}-"))
                        .filter(|r| !r.is_empty())
                        .map(|r| r.to_string())
                        .or(if mc.is_empty() { Some(n) } else { None })
                })
                .collect();
            if let Some(v) = legacy.pop() {
                return Some(("neoforge", v));
            }
            None
        }
        _ => None,
    }
}

/// Looks up jars on Modrinth by their SHA-512 hash. Network failures are reported as a
/// warning string instead of aborting the export (all jars then go to `overrides/`).
fn modrinth_lookup(core: &Core, hashes: &[String]) -> (HashMap<String, Value>, Option<String>) {
    let mut found = HashMap::new();
    let mut warning: Option<String> = None;
    for chunk in hashes.chunks(LOOKUP_BATCH) {
        let body = json!({ "hashes": chunk, "algorithm": "sha512" });
        match core.http_post_json("https://api.modrinth.com/v2/version_files", &body, 30) {
            Ok(Value::Object(map)) => {
                for (k, v) in map {
                    found.insert(k.to_lowercase(), v);
                }
            }
            Ok(_) => {
                warning = Some(
                    "Modrinth returned an unexpected answer; files were added as overrides."
                        .to_string(),
                );
            }
            Err(e) => {
                warning = Some(format!(
                    "Could not reach Modrinth ({}), so all files were added as overrides.",
                    e.message
                ));
            }
        }
    }
    (found, warning)
}

fn unique_mrpack_path(dir: &Path, stem: &str) -> std::path::PathBuf {
    let first = dir.join(format!("{stem}.mrpack"));
    if !first.exists() {
        return first;
    }
    for i in 2..1000 {
        let p = dir.join(format!("{stem}-{i}.mrpack"));
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{stem}-{}.mrpack", crate::util::now_unix()))
}

/// Builds a `.mrpack` file of the server mods in the Downloads folder.
pub fn export_mrpack(core: &Core, name: &str, sd: &Path) -> ApiResult<Value> {
    let meta = read_meta(sd)?;
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    if !is_modded(&stype) {
        return Err(ApiError::new(
            "The .mrpack package only works for Fabric, Forge and NeoForge servers.",
        ));
    }
    let folder_name = content_folder(&stype);
    let folder = sd.join(folder_name);
    let mut jars: Vec<(String, std::path::PathBuf, Vec<u8>, String, String)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&folder) {
        for e in rd.flatten() {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let path = e.path();
            if is_symlink(&path) {
                continue;
            }
            let fname = e.file_name().to_string_lossy().to_string();
            if !fname.to_lowercase().ends_with(".jar") {
                continue;
            }
            let Ok(data) = fs::read(&path) else {
                continue;
            };
            let s1 = sha1_hex(&data);
            let s512 = sha512_hex(&data);
            jars.push((fname, path, data, s1, s512));
        }
    }
    jars.sort_by_key(|j| j.0.to_lowercase());

    let hashes: Vec<String> = jars.iter().map(|j| j.4.clone()).collect();
    let (lookup, warning) = if hashes.is_empty() {
        (HashMap::new(), None)
    } else {
        modrinth_lookup(core, &hashes)
    };

    let mut index_files: Vec<Value> = Vec::new();
    let mut overrides: Vec<(String, Vec<u8>)> = Vec::new();
    for (fname, _path, data, s1, s512) in jars.into_iter() {
        let modrinth_file = lookup.get(&s512.to_lowercase()).and_then(|v| {
            let files = v.get("files")?.as_array()?;
            let chosen = files
                .iter()
                .find(|f| {
                    f.get("hashes")
                        .and_then(|h| h.get("sha512"))
                        .and_then(|x| x.as_str())
                        .map(|h| h.eq_ignore_ascii_case(&s512))
                        .unwrap_or(false)
                })
                .or_else(|| {
                    files
                        .iter()
                        .find(|f| f.get("primary").and_then(|p| p.as_bool()) == Some(true))
                })
                .or_else(|| files.first())?;
            let url = chosen.get("url")?.as_str()?;
            if !url.starts_with("https://") {
                return None;
            }
            let remote_name = chosen
                .get("filename")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
                .unwrap_or(&fname);
            Some((url.to_string(), remote_name.to_string()))
        });
        match modrinth_file {
            Some((url, remote_name)) => {
                index_files.push(json!({
                    "path": format!("{folder_name}/{remote_name}"),
                    "hashes": { "sha1": s1, "sha512": s512 },
                    "env": { "client": "required", "server": "required" },
                    "downloads": [url],
                    "fileSize": data.len(),
                }));
            }
            None => {
                overrides.push((format!("overrides/{folder_name}/{fname}"), data));
            }
        }
    }

    let mut dependencies = serde_json::Map::new();
    dependencies.insert("minecraft".to_string(), json!(meta.mc_version));
    let mut loader_missing = false;
    if let Some((key, ver)) = detect_loader(sd, &stype, &meta.mc_version) {
        dependencies.insert(key.to_string(), json!(ver));
    } else {
        loader_missing = true;
    }

    let index = json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": "1.0.0",
        "name": format!("{name} (CraftDock)"),
        "summary": format!("Mods from the {} server \"{name}\" exported by CraftDock.", type_label(&stype)),
        "files": index_files,
        "dependencies": Value::Object(dependencies),
    });

    let downloads = crate::files::downloads_dir();
    fs::create_dir_all(&downloads)?;
    let stem = format!("CraftDock-{}", safe_file_stem(name));
    let dest = unique_mrpack_path(&downloads, &stem);
    let tmp = temp_sibling(&dest);
    let write_res = (|| -> ApiResult<()> {
        let file = File::create(&tmp)?;
        let mut zf = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let index_txt =
            serde_json::to_string_pretty(&index).map_err(|e| ApiError::internal(e.to_string()))?;
        zf.start_file("modrinth.index.json", deflated)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        use std::io::Write;
        zf.write_all(index_txt.as_bytes())?;
        for (path, data) in &overrides {
            zf.start_file(path.as_str(), opts)
                .map_err(|e| ApiError::internal(e.to_string()))?;
            zf.write_all(data)?;
        }
        zf.finish().map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if fs::rename(&tmp, &dest).is_err() {
        let _ = fs::copy(&tmp, &dest);
        let _ = fs::remove_file(&tmp);
    }
    let file_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let n_modrinth = index_files.len();
    let n_overrides = overrides.len();
    let mut out = json!({
        "ok": true,
        "file": file_name,
        "path": dest.to_string_lossy(),
        "name": format!("{name} (CraftDock)"),
        "modrinth": n_modrinth,
        "overrides": n_overrides,
        "total": n_modrinth + n_overrides,
    });
    if let Some(w) = warning {
        out["warning"] = json!(w);
    }
    if loader_missing {
        out["loader_missing"] = json!(true);
    }
    core.diag(&format!(
        "Exported .mrpack of \"{name}\": {n_modrinth} from Modrinth, {n_overrides} overrides ({file_name})"
    ));
    Ok(out)
}

// Keeps the compiler happy about the Sha256 import used by helper users of this module.
#[cfg(test)]
fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex(&h.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_stem_and_loader_detection() {
        assert_eq!(safe_file_stem("Meu Servidor: 1.21"), "Meu Servidor_ 1_21");
        assert_eq!(safe_file_stem("???"), "___");
        assert_eq!(safe_file_stem(""), "server");

        let dir =
            std::env::temp_dir().join(format!("craftdock_mrpack_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("libraries/net/fabricmc/fabric-loader/0.16.10")).unwrap();
        assert_eq!(
            detect_loader(&dir, "fabric", "1.21.4"),
            Some(("fabric-loader", "0.16.10".to_string()))
        );
        fs::create_dir_all(dir.join("libraries/net/neoforged/neoforge/21.4.123")).unwrap();
        assert_eq!(
            detect_loader(&dir, "neoforge", "1.21.4"),
            Some(("neoforge", "21.4.123".to_string()))
        );
        fs::create_dir_all(dir.join("libraries/net/minecraftforge/forge/1.20.1-47.2.0")).unwrap();
        assert_eq!(
            detect_loader(&dir, "forge", "1.20.1"),
            Some(("forge", "47.2.0".to_string()))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hashes_are_hex() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(sha256_hex(b"abc").len(), 64);
        assert_eq!(sha512_hex(b"abc").len(), 128);
    }
}
