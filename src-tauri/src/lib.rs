mod backup;
mod config;
mod core;
mod crash;
mod customize;
mod dashboard;
mod error;
mod files;
mod history;
mod import;
mod java;
mod modcheck;
mod monitor;
mod mrpack;
mod net;
mod packs;
#[cfg(test)]
mod paper;
mod paths;
mod players;
mod plugins;
mod presence;
mod proc;
mod server;
mod servertypes;
#[cfg(test)]
mod tests;
mod trash;
mod update_assist;
mod util;
mod win;
mod worldtools;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use serde_json::{json, Map, Value};
use tauri::ipc::{InvokeBody, Request};
use tauri::{Emitter, Manager, RunEvent, State, WindowEvent};

use crate::core::{parse_int_value, Core};
use crate::error::{ApiError, ApiResult};
use crate::net::HttpTransport;
use crate::paths::{entry_name, read_meta, rel_path, safe_id, safe_jar, safe_zip};
use crate::plugins::{
    check_updates, install_plugin, is_allowed_link, list_plugins, remove_plugin, toggle_plugin,
    update_plugins,
};
use crate::util::{MAX_JSON_BYTES, VER_RE};

struct CloseState(AtomicBool);

fn decode_header(headers: &tauri::http::HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .to_string()
        })
        .unwrap_or_default()
}

fn body_str<'a>(body: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    body.and_then(|b| b.get(key)).and_then(|v| v.as_str())
}

fn qs_get<'a>(qs: &'a HashMap<String, String>, key: &str, default: &'a str) -> &'a str {
    qs.get(key).map(|s| s.as_str()).unwrap_or(default)
}

impl Core {
    pub fn dispatch(
        &self,
        method: &str,
        seg: &[String],
        qs: &HashMap<String, String>,
        body: Option<&Map<String, Value>>,
    ) -> ApiResult<Value> {
        let empty = Map::new();
        let body_ref = body.unwrap_or(&empty);
        if seg.len() == 1 && seg[0] == "info" && method == "GET" {
            let jinfo = java::java_info(self);
            let has_java = !jinfo
                .get("effective_path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .is_empty();
            return Ok(json!({ "java": has_java, "java_info": jinfo }));
        }
        if seg.len() == 1 && seg[0] == "notices" && method == "GET" {
            return Ok(json!({ "notices": self.take_notices() }));
        }
        if seg.len() == 1 && seg[0] == "activity" {
            if method == "GET" {
                return Ok(json!({ "items": self.activity_list() }));
            }
            if method == "DELETE" {
                self.activity_clear();
                return Ok(json!({ "ok": true }));
            }
        }
        if seg.len() == 1 && seg[0] == "java" {
            if method == "GET" {
                return Ok(java::java_info(self));
            }
            if method == "PUT" || method == "POST" {
                return java::save_config(self, body_ref);
            }
        }
        if seg.len() == 2 && seg[0] == "java" && seg[1] == "install" && method == "POST" {
            let major = match body_ref.get("major") {
                None | Some(Value::Null) => 21,
                Some(Value::Number(n)) => n
                    .as_u64()
                    .filter(|n| *n <= 100)
                    .ok_or_else(|| ApiError::new("Invalid Java version."))?
                    as u32,
                Some(Value::String(s)) => s
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| ApiError::new("Invalid Java version."))?,
                Some(_) => return Err(ApiError::new("Invalid Java version.")),
            };
            return java::install_java_major(self, major);
        }
        if seg.len() == 2 && seg[0] == "java" && seg[1] == "validate" && method == "POST" {
            let path = body_str(Some(body_ref), "path").unwrap_or("");
            return Ok(java::validate_java(self, path));
        }
        if seg.len() == 2 && seg[0] == "java" && seg[1] == "detect" && method == "POST" {
            return Ok(java::detect_java(self));
        }
        if seg.len() == 1 && seg[0] == "port" && method == "GET" {
            let port =
                parse_int_value(&json!(qs_get(qs, "port", "25565")), "port", 1, 65535)? as u16;
            let in_use = server::port_in_use(port);
            let free = if in_use {
                Some(server::suggest_free_port(port.saturating_add(1)))
            } else {
                Some(port)
            };
            return Ok(json!({ "port": port, "in_use": in_use, "free": free }));
        }
        if seg.len() == 1 && seg[0] == "open-url" && method == "POST" {
            let url = body_str(Some(body_ref), "url").unwrap_or("");
            if !is_allowed_link(url) {
                return Err(ApiError::new("Address not allowed."));
            }
            open::that_detached(url).map_err(|_| ApiError::internal("Could not open the link."))?;
            return Ok(json!({ "ok": true }));
        }
        if seg.len() == 1 && seg[0] == "servertypes" && method == "GET" {
            return Ok(servertypes::server_types_meta());
        }
        if seg.len() == 1 && seg[0] == "mcversions" && method == "GET" {
            let stype = qs_get(qs, "type", "paper");
            let stype = servertypes::normalize_type(stype)?;
            let versions = servertypes::versions(self, &stype, false)?;
            return Ok(json!({ "type": stype, "versions": versions }));
        }
        if seg.len() == 1 && seg[0] == "config" {
            if method == "GET" {
                let cfg = config::read_config(&self.paths);
                let lang = normalize_language(&cfg.language).unwrap_or_else(|_| "en".to_string());
                return Ok(json!({
                    "java_path": cfg.java_path,
                    "jvm_flags": cfg.jvm_flags,
                    "default_ram": cfg.default_ram,
                    "language": lang,
                    "notifications": cfg.notifications,
                    "close_to_tray": cfg.close_to_tray,
                    "discord_presence": cfg.discord_presence,
                    "discord_presence_available": presence::app_id().is_some(),
                    "theme": cfg.theme,
                    "ui_scale": cfg.ui_scale,
                }));
            }
            if method == "PUT" || method == "POST" {
                let mut cfg = config::read_config(&self.paths);
                if let Some(v) = body_ref.get("language") {
                    let s = match v {
                        Value::String(s) => s,
                        _ => return Err(ApiError::new("Unsupported language.")),
                    };
                    cfg.language = normalize_language(s)?;
                }
                if let Some(v) = body_ref.get("notifications") {
                    if let Some(b) = v.as_bool() {
                        cfg.notifications = b;
                    } else {
                        return Err(ApiError::new("Invalid value for notifications."));
                    }
                }
                if let Some(v) = body_ref.get("close_to_tray") {
                    if let Some(b) = v.as_bool() {
                        cfg.close_to_tray = b;
                    } else {
                        return Err(ApiError::new("Invalid value for close_to_tray."));
                    }
                }
                if let Some(v) = body_ref.get("discord_presence") {
                    if let Some(b) = v.as_bool() {
                        cfg.discord_presence = b;
                    } else {
                        return Err(ApiError::new("Invalid value for discord_presence."));
                    }
                }
                if let Some(v) = body_ref.get("theme") {
                    match v.as_str() {
                        Some(s)
                            if matches!(
                                s.trim().to_ascii_lowercase().as_str(),
                                "system" | "light" | "dark"
                            ) =>
                        {
                            cfg.theme = s.trim().to_ascii_lowercase();
                        }
                        _ => {
                            return Err(ApiError::new("Invalid theme (use system, light or dark)."))
                        }
                    }
                }
                if let Some(v) = body_ref.get("ui_scale") {
                    cfg.ui_scale = parse_int_value(v, "ui_scale", 80, 140)?;
                }
                config::write_config(&self.paths, &cfg)?;
                self.diag(&format!("Config updated (language: {})", cfg.language));
                // Apply the Discord setting right away instead of waiting for the next tick.
                self.presence_tick();
                return Ok(json!({
                    "ok": true,
                    "language": cfg.language,
                    "notifications": cfg.notifications,
                    "close_to_tray": cfg.close_to_tray,
                    "discord_presence": cfg.discord_presence,
                    "theme": cfg.theme,
                    "ui_scale": cfg.ui_scale,
                }));
            }
        }
        if seg.len() == 1 && seg[0] == "trash" && method == "GET" {
            return Ok(self.trash_list());
        }
        if seg.len() == 2 && seg[0] == "trash" && method == "POST" {
            if seg[1] == "empty" {
                return self.trash_empty();
            }
            if seg[1] == "restore" || seg[1] == "delete" {
                let id = match body_ref.get("id") {
                    Some(Value::String(s)) => s.clone(),
                    _ => return Err(ApiError::new("Invalid trash item.")),
                };
                if seg[1] == "restore" {
                    return self.trash_restore(&id);
                }
                self.trash_delete(&id)?;
                return Ok(json!({ "ok": true }));
            }
        }
        if seg.len() == 1 && seg[0] == "dashboard" && method == "GET" {
            return dashboard::dashboard(self);
        }
        if seg.len() == 1 && seg[0] == "diagnostics" && method == "GET" {
            let lines =
                parse_int_value(&json!(qs_get(qs, "lines", "400")), "lines", 50, 2000)? as usize;
            return Ok(json!({
                "path": self.diag_path().to_string_lossy(),
                "lines": self.diag_tail(lines),
            }));
        }
        if seg.len() == 2 && seg[0] == "diagnostics" && seg[1] == "open" && method == "POST" {
            std::fs::create_dir_all(&self.paths.logs)?;
            open::that_detached(&self.paths.logs)
                .map_err(|_| ApiError::internal("Could not open the folder."))?;
            return Ok(json!({ "ok": true }));
        }
        if seg.len() == 2 && seg[0] == "servers" && seg[1] == "import" && method == "POST" {
            return import::import_folder(self, body_ref);
        }
        if seg.len() == 3
            && seg[0] == "servers"
            && seg[1] == "import"
            && seg[2] == "inspect"
            && method == "POST"
        {
            return import::inspect(self, body_ref.get("path"));
        }
        if seg.len() == 1 && seg[0] == "search" && method == "GET" {
            let q = qs_get(qs, "q", "");
            let mc = qs_get(qs, "mc", "");
            let src = qs_get(qs, "source", "modrinth");
            let stype = crate::servertypes::normalize_type(qs_get(qs, "type", "paper"))?;
            if !mc.is_empty() && !VER_RE.is_match(mc) {
                return Err(ApiError::new("Invalid version."));
            }
            let sort = qs_get(qs, "sort", "relevance");
            let offset = parse_int_value(&json!(qs_get(qs, "offset", "0")), "offset", 0, 100000)?;
            let mut limit = parse_int_value(&json!(qs_get(qs, "limit", "20")), "limit", 1, 50)?;
            if !matches!(limit, 10 | 20 | 50) {
                limit = 20;
            }
            return if src == "hangar" {
                if !plugins::hangar_allowed(&stype) {
                    return Err(ApiError::new(
                        "Hangar is only available for Paper and Purpur servers.",
                    ));
                }
                plugins::hangar_search(self, q, mc, sort, offset, limit)
            } else {
                plugins::modrinth_search(self, q, mc, sort, offset, limit, &stype)
            };
        }
        if seg.is_empty() || seg[0] != "servers" {
            return Err(ApiError::not_found("Route not found."));
        }

        if seg.len() == 1 {
            if method == "GET" {
                return self.list_servers();
            }
            if method == "POST" {
                let name_v = body_ref.get("name").cloned().unwrap_or(Value::Null);
                let name = match &name_v {
                    Value::String(s) => paths::safe_name(s)?,
                    _ => {
                        return Err(ApiError::new(
                            "Invalid name (use letters, numbers, spaces, - _ .).",
                        ))
                    }
                };
                let mc_v = body_ref.get("mc_version");
                let mc = match mc_v {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => other.to_string(),
                };
                let server_type = match body_ref.get("server_type") {
                    Some(Value::String(s)) => s.trim().to_string(),
                    Some(Value::Null) | None => "paper".to_string(),
                    Some(_) => return Err(ApiError::new("Invalid server type.")),
                };
                let res = self.create_server(&name, &mc, &server_type)?;
                self.log_activity("server_created", Some(&name), &mc);
                return Ok(res);
            }
            return Err(ApiError::not_found("Route not found."));
        }

        let name = seg[1].clone();
        let sd = self.sdir_of(&name)?;
        let act = seg.get(2).map(|s| s.as_str()).unwrap_or("");

        if seg.len() == 2 {
            match method {
                "GET" => return self.server_info(&name),
                "DELETE" => {
                    let res = self.delete_server(&name)?;
                    self.log_activity("server_deleted", Some(&name), "");
                    return Ok(res);
                }
                "PUT" => return self.update_server(&name, body_ref),
                _ => return Err(ApiError::not_found("Route not found.")),
            }
        }

        let sub = seg.get(3).map(|s| s.as_str()).unwrap_or("");
        match (act, method) {
            ("version", "POST") => {
                let new_v = body_ref.get("mc_version");
                let new = match new_v {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => other.to_string(),
                };
                let res = self.change_version(&name, &new)?;
                self.log_activity("version_changed", Some(&name), &new);
                return Ok(res);
            }
            ("duplicate", "POST") => {
                let res = self.duplicate_server(&name, body_ref)?;
                let new_name = res["name"].as_str().unwrap_or("").to_string();
                self.log_activity("server_duplicated", Some(&new_name), &name);
                return Ok(res);
            }
            ("history", "GET") => {
                let range = qs_get(qs, "range", "day");
                return history::server_history(self, &name, range);
            }
            ("properties", "GET") => {
                return Ok(json!({ "props": server::get_props(&sd) }));
            }
            ("properties", "PUT") => {
                if self.status_of(&name) != "stopped" {
                    return Err(ApiError::new(
                        "Stop the server to change these options (they apply on the next start).",
                    ));
                }
                self.save_props_for_server(&name, &sd, body_ref)?;
                return Ok(json!({ "ok": true }));
            }
            ("paper", "POST") => {
                let res = self.paper_download(&name)?;
                let msg = res["msg"].as_str().unwrap_or("").to_string();
                self.log_activity("server_downloaded", Some(&name), &msg);
                return Ok(res);
            }
            ("export", "POST") => return import::export(self, &name, body_ref.get("dest")),
            ("start", "POST") => {
                let safe_mode = body_ref
                    .get("safe_mode")
                    .map(crate::core::value_truthy)
                    .unwrap_or(false);
                self.start_server_with_mode(&name, safe_mode)?;
                self.log_activity(
                    if safe_mode {
                        "server_started_safe"
                    } else {
                        "server_started"
                    },
                    Some(&name),
                    "",
                );
                return Ok(json!({ "ok": true, "safe_mode": safe_mode }));
            }
            ("stop", "POST") => {
                self.stop_server(&name)?;
                self.log_activity("server_stopped", Some(&name), "");
                return Ok(json!({ "ok": true }));
            }
            ("restart", "POST") => {
                self.restart_server(&name)?;
                self.log_activity("server_restarted", Some(&name), "");
                return Ok(json!({ "ok": true }));
            }
            ("orphan-stop", "POST") => {
                return java::kill_orphan(self, &name);
            }
            ("stats", "GET") => {
                return self.server_stats(&name);
            }
            ("command", "POST") => {
                let cmd = match body_ref.get("cmd") {
                    None => "",
                    Some(Value::String(s)) => s.as_str(),
                    Some(_) => return Err(ApiError::new("Invalid command.")),
                };
                self.send_cmd(&name, cmd)?;
                return Ok(json!({ "ok": true }));
            }
            ("log", "GET") => {
                let since =
                    parse_int_value(&json!(qs_get(qs, "since", "0")), "since", 0, 1_000_000_000)?;
                return Ok(self.log_since(&name, since as u64));
            }
            ("open-folder", "POST") => {
                let which = body_str(Some(body_ref), "which").unwrap_or("");
                let rel = match body_ref.get("path") {
                    None | Some(Value::Null) => "",
                    Some(Value::String(s)) => s.as_str(),
                    Some(_) => return Err(ApiError::new("Invalid path.")),
                };
                self.open_server_folder(&name, which, rel)?;
                return Ok(json!({ "ok": true }));
            }
            ("players", "GET") if sub.is_empty() => {
                return Ok(players::players_info(self, &name, &sd));
            }
            ("players", "POST") if matches!(sub, "kick" | "ban" | "unban") => {
                players::player_action_with_reason(
                    self,
                    &name,
                    &sd,
                    sub,
                    body_ref.get("name"),
                    body_ref.get("reason"),
                )?;
                return Ok(json!({ "ok": true }));
            }
            ("players", "POST") if sub == "refresh" => {
                if self.status_of(&name) == "ready" {
                    self.send_cmd(&name, "list")?;
                }
                return Ok(json!({ "ok": true }));
            }
            ("whitelist", "GET") if sub.is_empty() => {
                return Ok(players::whitelist_info(self, &name, &sd));
            }
            ("whitelist", "POST") if matches!(sub, "add" | "remove") => {
                players::whitelist_action(self, &name, &sd, sub, body_ref.get("name"))?;
                return Ok(json!({ "ok": true }));
            }
            ("whitelist", "POST") if sub == "bulk" => {
                let action = body_str(Some(body_ref), "action").unwrap_or("add");
                return players::whitelist_bulk(self, &name, &sd, body_ref.get("names"), action);
            }
            ("players", "GET") if sub == "history" => {
                return Ok(players::players_history(self, &sd));
            }
            ("players", "POST") if sub == "ops" => {
                let action = body_str(Some(body_ref), "action").unwrap_or("");
                players::ops_action(
                    self,
                    &name,
                    &sd,
                    action,
                    body_ref.get("name"),
                    body_ref.get("level"),
                )?;
                return Ok(json!({ "ok": true }));
            }
            ("players", "POST") if sub == "ip-ban" => {
                let action = body_str(Some(body_ref), "action").unwrap_or("");
                players::ip_ban_action(
                    self,
                    &name,
                    &sd,
                    action,
                    body_ref.get("ip"),
                    body_ref.get("reason"),
                )?;
                return Ok(json!({ "ok": true }));
            }
            ("backups", "GET") if sub.is_empty() => {
                return Ok(json!({ "backups": self.backup_list(&name) }));
            }
            ("backups", "POST") if sub == "create" => {
                return self.backup_create(&name, &sd, "");
            }
            ("backups", "POST") if sub == "restore" => {
                let file = match body_ref.get("file") {
                    Some(Value::String(s)) => safe_zip(s)?,
                    _ => return Err(ApiError::new("Invalid backup name.")),
                };
                self.backup_restore(&name, &sd, &file)?;
                return Ok(json!({ "ok": true }));
            }
            ("backups", "POST") if sub == "delete" => {
                let file = match body_ref.get("file") {
                    Some(Value::String(s)) => safe_zip(s)?,
                    _ => return Err(ApiError::new("Invalid backup name.")),
                };
                self.backup_delete(&name, &file)?;
                return Ok(json!({ "ok": true }));
            }
            ("backups", "POST") if sub == "verify" => {
                let file = match body_ref.get("file") {
                    Some(Value::String(s)) => safe_zip(s)?,
                    _ => return Err(ApiError::new("Invalid backup name.")),
                };
                return self.backup_verify(&name, &file);
            }
            ("backups", "POST") if sub == "test" => {
                let file = match body_ref.get("file") {
                    Some(Value::String(s)) => safe_zip(s)?,
                    _ => return Err(ApiError::new("Invalid backup name.")),
                };
                return self.backup_test_restore(&name, &file);
            }
            ("files", "GET") if sub.is_empty() => {
                return files::files_list(&sd, qs_get(qs, "path", ""));
            }
            ("files", "GET") if sub == "read" => {
                return files::file_read(&sd, qs_get(qs, "path", ""));
            }
            ("files", "PUT") if sub == "write" => {
                let path = match body_ref.get("path") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid path.")),
                };
                // Serialize with backup restore / delete / start-stop on the same server.
                let lock = self.server_lock(&name);
                let _g = lock.lock();
                files::file_write(&sd, path, body_ref.get("text"))?;
                return Ok(json!({ "ok": true }));
            }
            ("files", "POST") if sub == "delete" => {
                let path = match body_ref.get("path") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid path.")),
                };
                files::file_delete(self, &name, &sd, path)?;
                return Ok(json!({ "ok": true }));
            }
            ("files", "POST") if sub == "mkdir" => {
                let path = match body_ref.get("path") {
                    None | Some(Value::Null) => "",
                    Some(Value::String(s)) => s.as_str(),
                    Some(_) => return Err(ApiError::new("Invalid path.")),
                };
                files::file_mkdir(&sd, path, body_ref.get("name"))?;
                return Ok(json!({ "ok": true }));
            }
            ("files", "POST") if sub == "revert" => {
                let path = match body_ref.get("path") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid path.")),
                };
                let lock = self.server_lock(&name);
                let _g = lock.lock();
                return files::file_revert(&sd, path);
            }
            ("files", "POST") if sub == "rename" => {
                let path = match body_ref.get("path") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid path.")),
                };
                let lock = self.server_lock(&name);
                let _g = lock.lock();
                return files::file_rename(self, &name, &sd, path, body_ref.get("name"));
            }
            ("files", "POST") if sub == "move" => {
                let path = match body_ref.get("path") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid path.")),
                };
                let lock = self.server_lock(&name);
                let _g = lock.lock();
                return files::file_move(self, &name, &sd, path, body_ref.get("dest"));
            }
            ("files", "POST") if sub == "extract" => {
                let path = match body_ref.get("path") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid path.")),
                };
                let lock = self.server_lock(&name);
                let _g = lock.lock();
                return files::file_extract(self, &name, &sd, path);
            }
            ("files", "POST") if sub == "export" => {
                let path = match body_ref.get("path") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid path.")),
                };
                return files::file_export(self, &name, &sd, path);
            }
            ("files", "GET") if sub == "search" => {
                return files::files_search(&sd, qs_get(qs, "q", ""));
            }
            ("worlds", "GET") if sub.is_empty() => {
                return files::worlds_list(&sd);
            }
            ("worlds", "GET") if sub == "details" => {
                return worldtools::worlds_details(&sd);
            }
            ("worlds", "POST") if sub == "delete" => {
                files::world_delete(self, &name, &sd, body_ref.get("name"))?;
                return Ok(json!({ "ok": true }));
            }
            ("worlds", "POST") if sub == "gameplay" => {
                return worldtools::set_world_gameplay(self, &name, &sd, body_ref);
            }
            ("worlds", "POST") if sub == "delete-dimension" => {
                return worldtools::delete_world_dimension(self, &name, &sd, body_ref);
            }
            ("packs", "GET") if sub.is_empty() => {
                return packs::packs_list(self, &sd);
            }
            ("packs", "POST") if sub == "toggle" => {
                return packs::toggle_pack(self, &name, &sd, body_ref);
            }
            ("packs", "POST") if sub == "delete" => {
                return packs::delete_pack(self, &name, &sd, body_ref);
            }
            ("packs", "POST") if sub == "resourcepack" => {
                return packs::set_resourcepack_config(self, &name, &sd, body_ref);
            }
            ("share", "GET") if sub.is_empty() => {
                return players::share_info(self, &name, &sd);
            }
            ("share", "POST") if sub == "public-ip" => {
                return Ok(json!({ "ip": players::public_ip(self)? }));
            }
            ("logs", "GET") if sub == "files" => {
                return Ok(json!({ "files": files::logs_files(&sd) }));
            }
            ("logs", "GET") if sub == "read" => {
                return files::logs_read(&sd, qs_get(qs, "file", ""), 3000);
            }
            ("logs", "POST") if sub == "save" => {
                return files::logs_save(&sd, body_ref.get("text"));
            }
            ("plugins", "GET") if sub.is_empty() => {
                return list_plugins(self, &sd);
            }
            ("plugins", "GET") if sub == "versions" => {
                let source = qs_get(qs, "source", "modrinth");
                if source != "modrinth" && source != "hangar" {
                    return Err(ApiError::new("Unknown source."));
                }
                let pid = safe_id(qs_get(qs, "id", ""))?;
                let channel = qs_get(qs, "channel", "release");
                let limit =
                    parse_int_value(&json!(qs_get(qs, "limit", "25")), "limit", 1, 50)? as usize;
                let meta = crate::paths::read_meta(&sd)?;
                let stype = crate::servertypes::normalize_type(&meta.server_type)
                    .unwrap_or_else(|_| "paper".to_string());
                return plugins::list_versions(
                    self,
                    source,
                    &pid,
                    &meta.mc_version,
                    &stype,
                    channel,
                    limit,
                );
            }
            ("plugins", "POST") if sub == "dependencies" => {
                let source = body_str(Some(body_ref), "source").unwrap_or("");
                if source != "modrinth" && source != "hangar" {
                    return Err(ApiError::new("Unknown source."));
                }
                let pid = match body_ref.get("id") {
                    Some(Value::String(s)) => safe_id(s)?,
                    _ => return Err(ApiError::new("Invalid project ID.")),
                };
                let version_id = match body_ref.get("version_id") {
                    Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
                    _ => None,
                };
                let channel = match body_ref.get("channel") {
                    Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
                    _ => None,
                };
                return plugins::preview_dependencies(self, &sd, source, &pid, version_id, channel);
            }
            ("plugins", "POST") if sub == "pin" => {
                let file = match body_ref.get("file") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid file name.")),
                };
                let pinned = body_ref
                    .get("pinned")
                    .map(crate::core::value_truthy)
                    .unwrap_or(false);
                let result = plugins::set_pinned(self, &sd, file, pinned)?;
                return Ok(json!({ "pinned": result }));
            }
            ("plugins", "POST") if sub == "install" => {
                let source = body_str(Some(body_ref), "source").unwrap_or("");
                if source != "modrinth" && source != "hangar" {
                    return Err(ApiError::new("Unknown source."));
                }
                let pid = match body_ref.get("id") {
                    Some(Value::String(s)) => safe_id(s)?,
                    _ => return Err(ApiError::new("Invalid project ID.")),
                };
                let res = install_plugin(self, &sd, source, &pid, Some(body_ref), None)?;
                let title = res["title"]
                    .as_str()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| pid.clone());
                self.log_activity("content_installed", Some(&name), &title);
                return Ok(res);
            }
            ("plugins", "POST") if sub == "update" => {
                let files_filter: Option<HashSet<String>> = match body_ref.get("files") {
                    None | Some(Value::Null) => None,
                    Some(Value::Array(arr)) => {
                        let mut set = HashSet::new();
                        for f in arr {
                            match f {
                                Value::String(s) => {
                                    set.insert(safe_jar(s)?);
                                }
                                _ => return Err(ApiError::new("Invalid file name.")),
                            }
                        }
                        Some(set)
                    }
                    Some(_) => return Err(ApiError::new("Invalid file list.")),
                };
                let results = update_plugins(self, &sd, files_filter)?;
                let updated = results
                    .iter()
                    .filter(|r| r["status"].as_str() == Some("updated"))
                    .count();
                if updated > 0 {
                    self.log_activity("content_updated", Some(&name), &updated.to_string());
                }
                return Ok(json!({ "results": results }));
            }
            ("plugins", "POST") if sub == "check" => {
                let updates = check_updates(self, &sd)?;
                return Ok(json!({ "updates": updates }));
            }
            ("plugins", "POST") if sub == "toggle" => {
                let file = match body_ref.get("file") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid file name.")),
                };
                let enabled = toggle_plugin(&sd, file)?;
                return Ok(json!({ "enabled": enabled }));
            }
            ("plugins", "POST") if sub == "remove" => {
                let file = match body_ref.get("file") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid file name.")),
                };
                remove_plugin(self, &sd, file)?;
                self.log_activity("content_removed", Some(&name), file);
                return Ok(json!({ "ok": true }));
            }
            ("plugins", "GET") if sub == "rollbacks" => {
                let file = qs_get(qs, "file", "");
                return plugins::plugin_rollbacks(self, &sd, file);
            }
            ("plugins", "POST") if sub == "rollback" => {
                let file = body_str(Some(body_ref), "file").unwrap_or("");
                let backup_file = body_str(Some(body_ref), "backup").unwrap_or("");
                return plugins::rollback_plugin(self, &sd, file, backup_file);
            }
            ("plugins", "GET") if sub == "changelog" => {
                let file = qs_get(qs, "file", "");
                return plugins::plugin_changelog(self, &sd, file);
            }
            ("plugins", "GET") if sub == "config" => {
                let file = qs_get(qs, "file", "");
                return plugins::plugin_config_folder(self, &sd, file);
            }
            ("icon", "GET") => return customize::get_server_icon(self, &name),
            ("icon", "POST") => {
                let b64 = match body_ref.get("data_base64") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => return Err(ApiError::new("Invalid image data.")),
                };
                let data = customize::b64_decode(b64)
                    .ok_or_else(|| ApiError::new("Invalid image data."))?;
                return customize::set_server_icon_upload(self, &name, &data);
            }
            ("icon", "DELETE") => return customize::delete_server_icon(self, &name),
            ("health", "GET") => return modcheck::health(self, &name, &sd),
            ("mrpack", "POST") => return mrpack::export_mrpack(self, &name, &sd),
            ("diagnosis", "GET") => return Ok(crash::get_diagnosis(self, &name)),
            ("diagnose", "POST") => return crash::diagnose_now(self, &name, &sd),
            ("update-check", "GET") => return update_assist::update_check(self, &name, &sd),
            ("update", "POST") => return update_assist::update_server(self, &name, &sd),
            ("players", "GET") if sub == "stats" => return dashboard::player_stats(self, &sd),
            _ => {}
        }
        Err(ApiError::not_found("Route not found."))
    }
}

#[tauri::command]
async fn api(
    state: State<'_, Arc<Core>>,
    method: String,
    seg: Vec<String>,
    query: Option<Value>,
    body: Option<Value>,
) -> Result<Value, ApiError> {
    // Path segments arrive percent-encoded from the frontend helpers; decode them the same
    // way the old local HTTP server did.
    let seg: Vec<String> = seg
        .iter()
        .map(|s| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .to_string()
        })
        .collect();
    let mut qs: HashMap<String, String> = HashMap::new();
    if let Some(Value::Object(m)) = query {
        for (k, v) in m {
            let s = match v {
                Value::String(s) => s,
                Value::Null => String::new(),
                other => other.to_string(),
            };
            qs.insert(k, s);
        }
    }
    let body_map: Option<Map<String, Value>> = match body {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => return Err(ApiError::with_code("JSON body must be an object.", 400)),
    };
    // Guard against oversized JSON requests (limits are kept in sync with the old backend).
    let est = serde_json::to_vec(
        body_map
            .as_ref()
            .map(|m| Value::Object(m.clone()))
            .as_ref()
            .unwrap_or(&Value::Null),
    )
    .map(|v| v.len())
    .unwrap_or(0);
    if est > MAX_JSON_BYTES {
        return Err(ApiError::with_code("Request body too large.", 413));
    }
    let core = state.inner().clone();
    let core_log = core.clone();
    let log_method = method.clone();
    let log_seg = seg.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        core.dispatch(&method, &seg, &qs, body_map.as_ref())
    })
    .await
    .map_err(|e| ApiError::internal(format!("Task failed: {e}")))?;
    if let Err(e) = &res {
        core_log.diag(&format!(
            "ERROR {} /{}: {}",
            log_method,
            log_seg.join("/"),
            e.message
        ));
    }
    res
}

fn normalize_language(v: &str) -> ApiResult<String> {
    let t = v.trim();
    if t.eq_ignore_ascii_case("en") || t.eq_ignore_ascii_case("en-us") {
        Ok("en".to_string())
    } else if t.eq_ignore_ascii_case("pt-br")
        || t.eq_ignore_ascii_case("pt_br")
        || t.eq_ignore_ascii_case("pt")
    {
        Ok("pt-BR".to_string())
    } else {
        Err(ApiError::new("Unsupported language."))
    }
}

#[tauri::command]
async fn upload_file(state: State<'_, Arc<Core>>, request: Request<'_>) -> Result<Value, ApiError> {
    let server = decode_header(request.headers(), "x-server");
    let parent = decode_header(request.headers(), "x-path");
    let filename = decode_header(request.headers(), "x-filename");
    let data: Vec<u8> = match request.body() {
        InvokeBody::Raw(b) => b.clone(),
        _ => return Err(ApiError::new("Invalid upload.")),
    };
    let core = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sd = core.sdir_of(&server)?;
        // Serialize with backup restore / delete / start-stop on the same server.
        let lock = core.server_lock(&server);
        let _g = lock.lock();
        files::file_upload(&sd, &parent, &filename, &data)
    })
    .await
    .map_err(|e| ApiError::internal(format!("Task failed: {e}")))?
}

#[tauri::command]
async fn upload_plugin(
    state: State<'_, Arc<Core>>,
    request: Request<'_>,
) -> Result<Value, ApiError> {
    let server = decode_header(request.headers(), "x-server");
    let filename = decode_header(request.headers(), "x-filename");
    let data: Vec<u8> = match request.body() {
        InvokeBody::Raw(b) => b.clone(),
        _ => return Err(ApiError::new("Invalid upload.")),
    };
    let core = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sd = core.sdir_of(&server)?;
        plugins::upload_plugin(&core, &sd, &filename, &data)
    })
    .await
    .map_err(|e| ApiError::internal(format!("Task failed: {e}")))?
}

#[tauri::command]
async fn upload_pack(state: State<'_, Arc<Core>>, request: Request<'_>) -> Result<Value, ApiError> {
    let server = decode_header(request.headers(), "x-server");
    let kind = decode_header(request.headers(), "x-kind");
    let filename = decode_header(request.headers(), "x-filename");
    let data: Vec<u8> = match request.body() {
        InvokeBody::Raw(b) => b.clone(),
        _ => return Err(ApiError::new("Invalid upload.")),
    };
    let core = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sd = core.sdir_of(&server)?;
        packs::upload_pack(&core, &sd, &kind, &filename, &data)
    })
    .await
    .map_err(|e| ApiError::internal(format!("Task failed: {e}")))?
}

#[tauri::command]
async fn upload_world_zip(
    state: State<'_, Arc<Core>>,
    request: Request<'_>,
) -> Result<Value, ApiError> {
    let server = decode_header(request.headers(), "x-server");
    let filename = decode_header(request.headers(), "x-filename");
    let data: Vec<u8> = match request.body() {
        InvokeBody::Raw(b) => b.clone(),
        _ => return Err(ApiError::new("Invalid upload.")),
    };
    let core = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sd = core.sdir_of(&server)?;
        worldtools::world_import_zip(&core, &server, &sd, &filename, &data)
    })
    .await
    .map_err(|e| ApiError::internal(format!("Task failed: {e}")))?
}

#[tauri::command]
async fn upload_server_zip(
    state: State<'_, Arc<Core>>,
    request: Request<'_>,
) -> Result<Value, ApiError> {
    let name = decode_header(request.headers(), "x-name");
    let stype = decode_header(request.headers(), "x-type");
    let version = decode_header(request.headers(), "x-version");
    let filename = decode_header(request.headers(), "x-filename");
    let data: Vec<u8> = match request.body() {
        InvokeBody::Raw(b) => b.clone(),
        _ => return Err(ApiError::new("Invalid upload.")),
    };
    let core = state.inner().clone();
    let core_log = core.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        import::import_zip(&core, &name, &stype, &version, &filename, &data)
    })
    .await
    .map_err(|e| ApiError::internal(format!("Task failed: {e}")))?;
    if let Err(e) = &res {
        core_log.diag(&format!("ERROR uploading server ZIP: {}", e.message));
    }
    res
}

#[tauri::command]
fn confirm_close(
    window: tauri::Window,
    close_state: State<'_, CloseState>,
) -> Result<(), ApiError> {
    close_state.0.store(true, Ordering::SeqCst);
    window
        .close()
        .map_err(|e| ApiError::internal(format!("Could not close the window: {e}")))
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    let open_item = MenuItem::with_id(app, "tray-open", "Open CraftDock", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "tray-quit", "Quit CraftDock", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open_item, &quit_item])?;
    let mut builder = TrayIconBuilder::with_id("craftdock-tray")
        .tooltip("CraftDock")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "tray-open" => show_main_window(app),
            "tray-quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Only one CraftDock may run at a time; a second launch just brings the window forward.
    if !win::acquire_single_instance() {
        win::focus_window("CraftDock");
        return;
    }
    let base = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let core = Core::new(base, Arc::new(HttpTransport::new()));
    let _ = core.init();
    core.start_background();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(core.clone())
        .manage(CloseState(AtomicBool::new(false)))
        .invoke_handler(tauri::generate_handler![
            api,
            upload_file,
            upload_plugin,
            upload_pack,
            upload_world_zip,
            upload_server_zip,
            confirm_close
        ])
        .setup(|app| {
            let core = app.state::<Arc<Core>>().inner().clone();
            core.set_app_handle(app.handle().clone());
            let _ = build_tray(app);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let close_state = window.state::<CloseState>();
                if close_state.0.swap(false, Ordering::SeqCst) {
                    // Confirmed by the user: exit for real (RunEvent::Exit stops the servers).
                    api.prevent_close();
                    let app = window.app_handle().clone();
                    thread::spawn(move || app.exit(0));
                    return;
                }
                let core = window.state::<Arc<Core>>().inner().clone();
                if core.has_running_servers() {
                    api.prevent_close();
                    let _ = window.emit("close-requested", ());
                    return;
                }
                if crate::config::read_config(&core.paths).close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                    core.os_notify(
                        "CraftDock",
                        "CraftDock is still running in the system tray. Click the icon to open it again.",
                    );
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building CraftDock");

    app.run(move |app_handle, event| {
        if let RunEvent::Exit = event {
            let core = app_handle.state::<Arc<Core>>().inner().clone();
            core.presence_shutdown();
            core.shutdown_all();
        }
    });
}

// keep imports used by dispatch helpers
#[allow(dead_code)]
fn _unused_helpers(sd: &std::path::Path) {
    let _ = read_meta(sd);
    let _ = entry_name("x");
    let _ = rel_path(sd, "");
}
