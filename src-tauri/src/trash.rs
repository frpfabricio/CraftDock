//! Recycle bin for deleted servers, worlds and backups.
//!
//! Each deleted item is moved to `<home>/Trash/<id>/payload` with a small `meta.json`
//! describing where it came from. Items can be restored or permanently deleted, and
//! anything older than 7 days is removed automatically when CraftDock starts.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::{entry_name, safe_name, safe_zip};
use crate::util::{is_symlink, local_strftime, now_unix};

/// Deleted items are kept for this many days.
pub const TRASH_KEEP_DAYS: i64 = 7;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashMeta {
    pub id: String,
    /// `server`, `world` or `backup`.
    pub kind: String,
    /// Name of the server that owned the item (same as `name` for servers).
    #[serde(default)]
    pub server: String,
    /// Server name, world name or backup file name.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub deleted_at: i64,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && id != "."
        && id != ".."
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    if is_symlink(src) {
        return Ok(());
    }
    if src.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_tree(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else if src.is_file() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst)?;
    }
    Ok(())
}

/// Moves a file/folder to `dest`, renaming when possible and copying otherwise (different drive).
fn move_path(src: &Path, dest: &Path) -> ApiResult<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(src, dest) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_tree(src, dest)?;
            if src.is_dir() {
                fs::remove_dir_all(src)?;
            } else {
                fs::remove_file(src)?;
            }
            Ok(())
        }
    }
}

impl Core {
    fn trash_item_dir(&self, id: &str) -> ApiResult<PathBuf> {
        if !valid_id(id) {
            return Err(ApiError::new("Invalid trash item."));
        }
        Ok(self.paths.trash.join(id))
    }

    fn trash_meta(&self, id: &str) -> ApiResult<TrashMeta> {
        let dir = self.trash_item_dir(id)?;
        let txt = fs::read_to_string(dir.join("meta.json"))
            .map_err(|_| ApiError::not_found("Trash item not found."))?;
        serde_json::from_str(&txt).map_err(|_| ApiError::internal("Corrupted trash item."))
    }

    /// Moves a deleted file/folder into the trash and returns its info.
    pub fn trash_add(&self, kind: &str, server: &str, name: &str, src: &Path) -> ApiResult<Value> {
        if !src.exists() {
            return Ok(Value::Null);
        }
        if is_symlink(src) {
            // Never follow symbolic links into other folders.
            if src.is_dir() {
                let _ = fs::remove_dir_all(src);
            } else {
                let _ = fs::remove_file(src);
            }
            return Ok(Value::Null);
        }
        let size = if src.is_dir() {
            crate::files::dir_size(src)
        } else {
            fs::metadata(src).map(|m| m.len()).unwrap_or(0)
        };
        fs::create_dir_all(&self.paths.trash)?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = self.paths.trash.join(&id);
        let meta = TrashMeta {
            id: id.clone(),
            kind: kind.to_string(),
            server: server.to_string(),
            name: name.to_string(),
            is_dir: src.is_dir(),
            size,
            deleted_at: now_unix(),
        };
        let payload = dir.join("payload");
        let res = (|| -> ApiResult<()> {
            fs::create_dir_all(&dir)?;
            move_path(src, &payload)?;
            let txt = serde_json::to_string_pretty(&meta)
                .map_err(|e| ApiError::internal(e.to_string()))?;
            crate::util::atomic_write_text(&dir.join("meta.json"), &txt)?;
            Ok(())
        })();
        if let Err(e) = res {
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        self.diag(&format!(
            "Moved {kind} \"{name}\" (server \"{server}\") to trash ({id})"
        ));
        Ok(serde_json::to_value(&meta).unwrap_or(Value::Null))
    }

    /// Lists trash items, newest first.
    pub fn trash_list(&self) -> Value {
        let mut items: Vec<TrashMeta> = Vec::new();
        if let Ok(rd) = fs::read_dir(&self.paths.trash) {
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if !ft.is_dir() || ft.is_symlink() {
                    continue;
                }
                let Ok(txt) = fs::read_to_string(e.path().join("meta.json")) else {
                    continue;
                };
                if let Ok(mut meta) = serde_json::from_str::<TrashMeta>(&txt) {
                    if meta.id.is_empty() || !valid_id(&meta.id) {
                        meta.id = e.file_name().to_string_lossy().to_string();
                    }
                    if meta.id != e.file_name().to_string_lossy() {
                        continue;
                    }
                    items.push(meta);
                }
            }
        }
        items.sort_by_key(|a| std::cmp::Reverse(a.deleted_at));
        let out: Vec<Value> = items
            .into_iter()
            .filter_map(|m| {
                let mut v = serde_json::to_value(&m).ok()?;
                let obj = v.as_object_mut()?;
                obj.insert(
                    "date".into(),
                    json!(local_strftime(m.deleted_at, "%d/%m/%Y %H:%M")),
                );
                let exp = m.deleted_at + TRASH_KEEP_DAYS * 86400;
                obj.insert("expires_at".into(), json!(exp));
                Some(v)
            })
            .collect();
        json!({ "items": out })
    }

    /// Restores a trash item to its original place.
    pub fn trash_restore(&self, id: &str) -> ApiResult<Value> {
        let meta = self.trash_meta(id)?;
        let dir = self.trash_item_dir(id)?;
        let payload = dir.join("payload");
        if !payload.exists() {
            return Err(ApiError::not_found("Trash item not found."));
        }
        let target = match meta.kind.as_str() {
            "server" => {
                let name = safe_name(&meta.name)?;
                let target = self.paths.data.join(&name);
                if target.exists() {
                    return Err(ApiError::new(format!(
                        "A server named \"{name}\" already exists. Rename or remove it before restoring."
                    )));
                }
                target
            }
            "world" => {
                let server = safe_name(&meta.server)?;
                let name = entry_name(&meta.name)?;
                let sdir = self.paths.data.join(&server);
                if is_symlink(&sdir) || !sdir.is_dir() {
                    return Err(ApiError::new(format!(
                        "The server \"{server}\" no longer exists, so this world cannot be restored."
                    )));
                }
                if self.status_of(&server) != "stopped" {
                    return Err(ApiError::new("Stop the server before restoring a world."));
                }
                let target = sdir.join(&name);
                if target.exists() {
                    return Err(ApiError::new(format!(
                        "A world named \"{name}\" already exists on this server."
                    )));
                }
                target
            }
            "backup" => {
                let server = safe_name(&meta.server)?;
                let name = safe_zip(&meta.name)?;
                let bdir = self.paths.backups.join(&server);
                fs::create_dir_all(&bdir)?;
                let target = bdir.join(&name);
                if target.exists() {
                    return Err(ApiError::new("This backup already exists."));
                }
                target
            }
            _ => return Err(ApiError::internal("Unknown trash item type.")),
        };
        move_path(&payload, &target)?;
        let _ = fs::remove_dir_all(&dir);
        self.diag(&format!(
            "Restored {} \"{}\" from trash",
            meta.kind, meta.name
        ));
        let log_server = if meta.kind == "server" {
            meta.name.as_str()
        } else {
            meta.server.as_str()
        };
        self.log_activity("trash_restored", Some(log_server), &meta.name);
        Ok(json!({
            "ok": true,
            "kind": meta.kind,
            "name": meta.name,
            "msg": format!("Restored \"{}\".", meta.name),
        }))
    }

    /// Permanently deletes one trash item.
    pub fn trash_delete(&self, id: &str) -> ApiResult<()> {
        let dir = self.trash_item_dir(id)?;
        if !dir.is_dir() {
            return Err(ApiError::not_found("Trash item not found."));
        }
        if is_symlink(&dir) {
            return Err(ApiError::new("Refusing to delete a symbolic link."));
        }
        fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Permanently deletes every trash item.
    pub fn trash_empty(&self) -> ApiResult<Value> {
        let mut removed = 0usize;
        if let Ok(rd) = fs::read_dir(&self.paths.trash) {
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() && !ft.is_symlink() && fs::remove_dir_all(e.path()).is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(json!({ "ok": true, "removed": removed }))
    }

    /// Removes trash items older than 7 days (called on startup).
    pub fn trash_purge_expired(&self) {
        let cutoff = now_unix() - TRASH_KEEP_DAYS * 86400;
        let Ok(rd) = fs::read_dir(&self.paths.trash) else {
            return;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let expired = fs::read_to_string(e.path().join("meta.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<TrashMeta>(&t).ok())
                .map(|m| m.deleted_at < cutoff)
                .unwrap_or(false);
            if expired {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
}
