use std::collections::BTreeSet;
use std::fs;
use std::net::{ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::thread;
use std::time::Duration;

use md5::{Digest as Md5Digest, Md5};
use serde_json::{json, Value};
use uuid::Uuid;

use std::collections::BTreeMap;
use std::time::UNIX_EPOCH;

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::{check_player, read_meta};
use crate::util::{
    atomic_write_text, clean_reason, is_valid_player, local_strftime, now_unix, truncate_chars,
    IP_TEXT_RE,
};

fn read_json_array(path: &Path) -> Vec<Value> {
    match fs::read_to_string(path) {
        Ok(txt) => match serde_json::from_str::<Value>(&txt) {
            Ok(Value::Array(a)) => a,
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    }
}

pub fn read_bans(sd: &Path) -> Vec<Value> {
    read_json_array(&sd.join("banned-players.json"))
}

pub fn read_whitelist(sd: &Path) -> Vec<Value> {
    read_json_array(&sd.join("whitelist.json"))
        .into_iter()
        .filter(|e| {
            e.as_object()
                .map(|o| {
                    o.get("name")
                        .and_then(|n| n.as_str())
                        .map(|s| !s.is_empty())
                        .unwrap_or(false)
                })
                .unwrap_or(false)
        })
        .collect()
}

fn value_to_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn whitelist_names(sd: &Path) -> Vec<String> {
    let mut names: Vec<String> = read_whitelist(sd)
        .iter()
        .filter_map(|e| {
            e.get("name")
                .and_then(|n| n.as_str())
                .map(|s| s.to_string())
        })
        .collect();
    names.sort_by_key(|s| s.to_lowercase());
    names
}

pub fn players_info(core: &Core, name: &str, sd: &Path) -> Value {
    let pr = core.running_proc(name);
    let running = pr.as_ref().map(|p| p.running()).unwrap_or(false);
    let online: Vec<String> = if running {
        pr.as_ref().unwrap().online_players()
    } else {
        Vec::new()
    };
    let banned: Vec<Value> = read_bans(sd)
        .iter()
        .filter_map(|b| {
            let obj = b.as_object()?;
            let bname = obj.get("name").and_then(|n| n.as_str()).unwrap_or("?");
            let reason = obj.get("reason").and_then(|r| r.as_str()).unwrap_or("");
            let created = match obj.get("created") {
                Some(Value::String(s)) => truncate_chars(s, 10),
                Some(Value::Null) | None => String::new(),
                Some(other) => truncate_chars(&other.to_string(), 10),
            };
            Some(json!({ "name": bname, "reason": reason, "date": created }))
        })
        .collect();
    let ready = pr
        .as_ref()
        .map(|p| p.ready.load(std::sync::atomic::Ordering::SeqCst) && running)
        .unwrap_or(false);
    let ops: Vec<Value> = read_ops(sd)
        .iter()
        .filter_map(|o| {
            let obj = o.as_object()?;
            let name = obj.get("name").and_then(|n| n.as_str()).unwrap_or("");
            if name.is_empty() {
                return None;
            }
            let level = obj.get("level").and_then(|n| n.as_i64()).unwrap_or(4);
            Some(json!({ "name": name, "level": level }))
        })
        .collect();
    let ip_banned: Vec<Value> = read_ip_bans(sd)
        .iter()
        .filter_map(|b| {
            let obj = b.as_object()?;
            let ip = obj.get("ip").and_then(|n| n.as_str()).unwrap_or("");
            if ip.is_empty() {
                return None;
            }
            let reason = obj.get("reason").and_then(|r| r.as_str()).unwrap_or("");
            let created = match obj.get("created") {
                Some(Value::String(s)) => truncate_chars(s, 10),
                _ => String::new(),
            };
            Some(json!({ "ip": ip, "reason": reason, "date": created }))
        })
        .collect();
    json!({
        "running": running,
        "ready": ready,
        "online": online,
        "banned": banned,
        "ops": ops,
        "ip_banned": ip_banned,
    })
}

pub fn read_ops(sd: &Path) -> Vec<Value> {
    read_json_array(&sd.join("ops.json"))
}

pub fn read_ip_bans(sd: &Path) -> Vec<Value> {
    read_json_array(&sd.join("banned-ips.json"))
}

fn write_json_file(path: &Path, val: &Value) -> ApiResult<()> {
    let txt = serde_json::to_string_pretty(val).map_err(|e| ApiError::internal(e.to_string()))?;
    atomic_write_text(path, &txt)
}

/// Grants or removes operator status. Uses server commands when running, edits ops.json when stopped.
pub fn ops_action(
    core: &Core,
    name: &str,
    sd: &Path,
    action: &str,
    player_value: Option<&Value>,
    level_value: Option<&Value>,
) -> ApiResult<()> {
    let player = match player_value {
        Some(Value::String(s)) => check_player(s)?,
        _ => return Err(ApiError::new("Invalid player name.")),
    };
    if action != "add" && action != "remove" {
        return Err(ApiError::new("Invalid action."));
    }
    let level = match level_value {
        Some(v) => crate::core::parse_int_value(v, "level", 1, 4)?,
        None => 4,
    };
    let status = core.status_of(name);
    if status == "starting" {
        return Err(ApiError::new("Wait until the server finishes starting."));
    }
    if status == "ready" {
        let cmd = if action == "add" {
            format!("op {player}")
        } else {
            format!("deop {player}")
        };
        core.send_cmd(name, &cmd)?;
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(200));
            let now = read_ops(sd).iter().any(|o| {
                o.get("name")
                    .and_then(|n| n.as_str())
                    .map(|s| s.eq_ignore_ascii_case(&player))
                    .unwrap_or(false)
            });
            if now == (action == "add") {
                break;
            }
        }
        return Ok(());
    }
    let (mut ops, online_mode) = {
        let lock = core.server_lock(name);
        let _g = lock.lock();
        (read_ops(sd), read_meta(sd)?.online_mode)
    };
    let exists = ops.iter().any(|o| {
        o.get("name")
            .and_then(|n| n.as_str())
            .map(|s| s.eq_ignore_ascii_case(&player))
            .unwrap_or(false)
    });
    if action == "add" {
        if exists {
            // Already an operator: update the level if it changed.
            let mut changed = false;
            for o in ops.iter_mut() {
                let same = o
                    .get("name")
                    .and_then(|n| n.as_str())
                    .map(|s| s.eq_ignore_ascii_case(&player))
                    .unwrap_or(false);
                if same {
                    if let Some(obj) = o.as_object_mut() {
                        let cur = obj.get("level").and_then(|v| v.as_u64());
                        if cur != Some(level as u64) {
                            obj.insert("level".to_string(), json!(level));
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                return Ok(());
            }
            let lock = core.server_lock(name);
            let _g = lock.lock();
            return write_json_file(&sd.join("ops.json"), &Value::Array(ops));
        }
        let (uid, real) = if online_mode {
            mojang_uuid(core, &player)?
        } else {
            (offline_uuid(&player), player.clone())
        };
        ops.push(json!({
            "uuid": uid,
            "name": real,
            "level": level,
            "bypassesPlayerLimit": false
        }));
    } else {
        ops.retain(|o| {
            !o.get("name")
                .and_then(|n| n.as_str())
                .map(|s| s.eq_ignore_ascii_case(&player))
                .unwrap_or(false)
        });
    }
    let lock = core.server_lock(name);
    let _g = lock.lock();
    write_json_file(&sd.join("ops.json"), &Value::Array(ops))
}

/// Bans or pardons an IP address (banned-ips.json / ban-ip / pardon-ip).
pub fn ip_ban_action(
    core: &Core,
    name: &str,
    sd: &Path,
    action: &str,
    ip_value: Option<&Value>,
    reason_value: Option<&Value>,
) -> ApiResult<()> {
    let ip = match ip_value {
        Some(Value::String(s)) => {
            let t = s.trim();
            if !IP_TEXT_RE.is_match(t) {
                return Err(ApiError::new("Enter a valid IP address."));
            }
            t.to_string()
        }
        _ => return Err(ApiError::new("Enter a valid IP address.")),
    };
    if action != "ban" && action != "unban" {
        return Err(ApiError::new("Invalid action."));
    }
    let reason_raw = match reason_value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    };
    let reason = truncate_chars(&clean_reason(&reason_raw), 100);
    let status = core.status_of(name);
    if status == "starting" {
        return Err(ApiError::new("Wait until the server finishes starting."));
    }
    if status == "ready" {
        let cmd = if action == "ban" {
            format!("ban-ip {ip} {reason}").trim().to_string()
        } else {
            format!("pardon-ip {ip}")
        };
        core.send_cmd(name, &cmd)?;
        return Ok(());
    }
    let lock = core.server_lock(name);
    let _g = lock.lock();
    let mut bans = read_ip_bans(sd);
    if action == "ban" {
        if bans.iter().any(|b| {
            b.get("ip")
                .and_then(|v| v.as_str())
                .map(|s| s == ip)
                .unwrap_or(false)
        }) {
            return Ok(());
        }
        bans.push(json!({
            "ip": ip,
            "created": local_strftime(now_unix(), "%Y-%m-%d %H:%M:%S +0000"),
            "source": "CraftDock",
            "expires": "forever",
            "reason": reason,
        }));
    } else {
        bans.retain(|b| {
            b.get("ip")
                .and_then(|v| v.as_str())
                .map(|s| s != ip)
                .unwrap_or(true)
        });
    }
    write_json_file(&sd.join("banned-ips.json"), &Value::Array(bans))
}

fn file_mtime_secs(p: &Path) -> Option<f64> {
    fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
}

/// List of known players (from usercache.json, whitelist/ops/bans) with the last time their
/// player data was written under world/playerdata or world/stats.
pub fn players_history(core: &Core, sd: &Path) -> Value {
    let _ = core;
    let mut entries: BTreeMap<String, (String, String, f64)> = BTreeMap::new(); // key lower uuid
    let cache = read_json_array(&sd.join("usercache.json"));
    for e in &cache {
        let Some(obj) = e.as_object() else { continue };
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let uuid = obj
            .get("uuid")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() || uuid.is_empty() {
            continue;
        }
        entries.insert(uuid.to_lowercase(), (name, uuid, 0.0));
    }
    for src in [read_whitelist(sd), read_bans(sd), read_ops(sd)] {
        for e in &src {
            let Some(obj) = e.as_object() else { continue };
            let name = obj
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let uuid = obj
                .get("uuid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() || uuid.is_empty() {
                continue;
            }
            entries
                .entry(uuid.to_lowercase())
                .or_insert((name, uuid, 0.0));
        }
    }
    // Scan world/playerdata and world/stats for last activity per player UUID.
    let mut last_seen: BTreeMap<String, f64> = BTreeMap::new();
    for dir_rel in ["world/playerdata", "world/stats"] {
        let dir = sd.join(dir_rel);
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let fname = e.file_name().to_string_lossy().to_string();
            let stem = fname.split('.').next().unwrap_or("").to_lowercase();
            if stem.len() < 32 {
                continue;
            }
            if let Some(mt) = file_mtime_secs(&e.path()) {
                let slot = last_seen.entry(stem).or_insert(0.0);
                if mt > *slot {
                    *slot = mt;
                }
            }
        }
    }
    for (uuid, mt) in &last_seen {
        if let Some(entry) = entries.get_mut(uuid) {
            entry.2 = *mt;
        }
    }
    let mut list: Vec<Value> = entries
        .into_values()
        .map(|(name, uuid, seen)| {
            json!({
                "name": name,
                "uuid": uuid,
                "last_seen": seen,
                "date": if seen > 0.0 { local_strftime(seen as i64, "%d/%m/%Y %H:%M") } else { String::new() },
            })
        })
        .collect();
    list.sort_by(|a, b| {
        let av = a["last_seen"].as_f64().unwrap_or(0.0);
        let bv = b["last_seen"].as_f64().unwrap_or(0.0);
        bv.partial_cmp(&av)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a["name"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase()
                    .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
            })
    });
    list.truncate(500);
    json!({ "players": list })
}

/// Adds or removes several whitelist entries at once (names separated by comma, space or newline).
pub fn whitelist_bulk(
    core: &Core,
    name: &str,
    sd: &Path,
    names_value: Option<&Value>,
    action: &str,
) -> ApiResult<Value> {
    if action != "add" && action != "remove" {
        return Err(ApiError::new("Invalid action."));
    }
    let raw: Vec<String> = match names_value {
        Some(Value::String(s)) => s
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .filter(|x| !x.trim().is_empty())
            .map(|x| x.trim().to_string())
            .collect(),
        Some(Value::Array(arr)) => {
            let mut v = Vec::new();
            for item in arr {
                match item {
                    Value::String(s) => v.push(s.trim().to_string()),
                    _ => return Err(ApiError::new("Invalid player name.")),
                }
            }
            v
        }
        _ => return Err(ApiError::new("Enter at least one player name.")),
    };
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut valid: Vec<String> = Vec::new();
    let mut results: Vec<Value> = Vec::new();
    for n in raw {
        if n.is_empty() {
            continue;
        }
        let key = n.to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        if seen.len() > 200 {
            return Err(ApiError::new("Too many names at once (200 max)."));
        }
        if !is_valid_player(&n) {
            results.push(json!({ "name": n, "ok": false, "error": "Invalid player name." }));
            continue;
        }
        valid.push(n);
    }
    if valid.is_empty() && results.is_empty() {
        return Err(ApiError::new("Enter at least one player name."));
    }
    if valid.is_empty() {
        return Ok(json!({ "results": results }));
    }
    let status = core.status_of(name);
    if status == "starting" {
        return Err(ApiError::new("Wait until the server finishes starting."));
    }
    if status == "ready" {
        for n in &valid {
            if let Err(e) = core.send_cmd(name, &format!("whitelist {action} {n}")) {
                results.push(json!({ "name": n, "ok": false, "error": e.to_string() }));
            }
        }
        let mut pending: BTreeSet<String> = results
            .iter()
            .filter_map(|r| {
                r.get("name")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .collect();
        for n in &valid {
            if !results
                .iter()
                .any(|r| r.get("name").and_then(|v| v.as_str()) == Some(n.as_str()))
            {
                pending.insert(n.clone());
            }
        }
        let confirm_until = std::time::Instant::now() + Duration::from_secs(6);
        loop {
            let names_lower: Vec<String> = whitelist_names(sd)
                .into_iter()
                .map(|x| x.to_lowercase())
                .collect();
            pending.retain(|p| {
                let has = names_lower.contains(&p.to_lowercase());
                has != (action == "add")
            });
            if pending.is_empty() || std::time::Instant::now() >= confirm_until {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
        for n in &valid {
            if results
                .iter()
                .any(|r| r.get("name").and_then(|v| v.as_str()) == Some(n.as_str()))
            {
                continue;
            }
            if pending.contains(n) {
                results.push(json!({ "name": n, "ok": false, "error": "The server did not confirm this change." }));
            } else {
                results.push(json!({ "name": n, "ok": true }));
            }
        }
        return Ok(json!({ "results": results }));
    }
    // Server stopped: edit whitelist.json directly (needs UUID lookups in online mode).
    let online_mode = {
        let lock = core.server_lock(name);
        let _g = lock.lock();
        read_meta(sd)?.online_mode
    };
    let mut existing = whitelist_names(sd);
    let mut to_add: Vec<(String, String, String)> = Vec::new(); // (lower, uuid, real)
    for n in &valid {
        let lower = n.to_lowercase();
        if action == "add" {
            if existing.iter().any(|x| x.to_lowercase() == lower) {
                results.push(json!({ "name": n, "ok": true }));
                continue;
            }
            if online_mode {
                match mojang_uuid(core, n) {
                    Ok((u, r)) => to_add.push((lower.clone(), u, r)),
                    Err(e) => {
                        results.push(json!({ "name": n, "ok": false, "error": e.to_string() }));
                        continue;
                    }
                }
            } else {
                to_add.push((lower.clone(), offline_uuid(n), n.clone()));
            }
            existing.push(n.clone());
        }
        results.push(json!({ "name": n, "ok": true }));
    }
    let lock = core.server_lock(name);
    let _g = lock.lock();
    let mut entries = read_whitelist(sd);
    if action == "add" {
        for (lower, uid, real) in to_add {
            let exists = entries.iter().any(|e| {
                e.get("name")
                    .and_then(|n| n.as_str())
                    .map(|s| s.to_lowercase() == lower)
                    .unwrap_or(false)
            });
            if !exists {
                entries.push(json!({ "uuid": uid, "name": real }));
            }
        }
    } else {
        let remove: BTreeSet<String> = valid.iter().map(|x| x.to_lowercase()).collect();
        entries.retain(|e| {
            !e.get("name")
                .and_then(|n| n.as_str())
                .map(|s| remove.contains(&s.to_lowercase()))
                .unwrap_or(false)
        });
    }
    write_json_file(&sd.join("whitelist.json"), &Value::Array(entries))?;
    Ok(json!({ "results": results }))
}

pub fn player_action_with_reason(
    core: &Core,
    name: &str,
    sd: &Path,
    action: &str,
    player: Option<&Value>,
    reason_value: Option<&Value>,
) -> ApiResult<()> {
    let player = match player {
        Some(Value::String(s)) if is_valid_player(s) => s.clone(),
        _ => return Err(ApiError::new("Invalid player name.")),
    };
    let reason = truncate_chars(&clean_reason(&value_to_text(reason_value)), 100);
    player_action_inner(core, name, sd, action, &player, &reason)
}

fn player_action_inner(
    core: &Core,
    name: &str,
    sd: &Path,
    action: &str,
    player: &str,
    reason: &str,
) -> ApiResult<()> {
    let running = core.status_of(name) != "stopped";
    match action {
        "kick" => {
            if !running {
                return Err(ApiError::new("The server must be running to kick or ban."));
            }
            let cmd = format!("kick {player} {reason}").trim().to_string();
            core.send_cmd(name, &cmd)?;
        }
        "ban" => {
            if !running {
                return Err(ApiError::new("The server must be running to kick or ban."));
            }
            let cmd = format!("ban {player} {reason}").trim().to_string();
            core.send_cmd(name, &cmd)?;
        }
        "unban" => {
            if running {
                let cmd = format!("pardon {player}");
                core.send_cmd(name, &cmd)?;
            } else {
                let lock = core.server_lock(name);
                let _g = lock.lock();
                let bans: Vec<Value> = read_bans(sd)
                    .into_iter()
                    .filter(|b| {
                        let bn = b
                            .get("name")
                            .and_then(|n| n.as_str())
                            .unwrap_or("")
                            .to_lowercase();
                        bn != player.to_lowercase()
                    })
                    .collect();
                let txt = serde_json::to_string_pretty(&bans)
                    .map_err(|e| ApiError::internal(e.to_string()))?;
                atomic_write_text(&sd.join("banned-players.json"), &txt)?;
            }
        }
        _ => return Err(ApiError::new("Invalid action.")),
    }
    Ok(())
}

pub fn offline_uuid(player: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(format!("OfflinePlayer:{player}").as_bytes());
    let mut bytes: [u8; 16] = hasher.finalize().into();
    bytes[6] = (bytes[6] & 0x0f) | 0x30; // version 3
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

fn quote_username(player: &str) -> String {
    let mut out = String::new();
    for b in player.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn mojang_uuid(core: &Core, player: &str) -> ApiResult<(String, String)> {
    let url = format!(
        "https://api.mojang.com/users/profiles/minecraft/{}",
        quote_username(player)
    );
    match core.http_get_json(&url, 10) {
        Ok(d) => {
            let id = match d.get("id").and_then(|v| v.as_str()) {
                Some(s) => s,
                None => {
                    return Err(ApiError::new(
                        "Could not look up the player. Check your internet connection, or start the server to add them.",
                    ))
                }
            };
            let uid = match Uuid::parse_str(id) {
                Ok(u) => u.to_string(),
                Err(_) => {
                    return Err(ApiError::new(
                        "Could not look up the player. Check your internet connection, or start the server to add them.",
                    ))
                }
            };
            let name = d
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(player)
                .to_string();
            Ok((uid, name))
        }
        Err(e) => {
            if e.http_status == Some(204) || e.http_status == Some(404) {
                Err(ApiError::new(format!(
                    "No Minecraft account found with the name \"{player}\"."
                )))
            } else if let Some(st) = e.http_status {
                if st == 0 {
                    Err(ApiError::new(
                        "Could not look up the player. Check your internet connection, or start the server to add them.",
                    ))
                } else {
                    Err(ApiError::new(
                        "Could not look up the player (Mojang returned an error). Start the server to add them instead.",
                    ))
                }
            } else {
                Err(ApiError::new(
                    "Could not look up the player. Check your internet connection, or start the server to add them.",
                ))
            }
        }
    }
}

pub fn whitelist_info(core: &Core, name: &str, sd: &Path) -> Value {
    json!({
        "names": whitelist_names(sd),
        "running": core.status_of(name) != "stopped",
    })
}

pub fn whitelist_action(
    core: &Core,
    name: &str,
    sd: &Path,
    action: &str,
    player_value: Option<&Value>,
) -> ApiResult<()> {
    let player = match player_value {
        Some(Value::String(s)) => check_player(s)?,
        _ => return Err(ApiError::new("Invalid player name.")),
    };
    if action != "add" && action != "remove" {
        return Err(ApiError::new("Invalid action."));
    }
    let status = core.status_of(name);
    if status == "starting" {
        return Err(ApiError::new("Wait until the server finishes starting."));
    }
    if status == "ready" {
        // the server itself resolves the player and rewrites whitelist.json
        let cmd = format!("whitelist {action} {player}");
        core.send_cmd(name, &cmd)?;
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(250));
            let now: Vec<String> = whitelist_names(sd)
                .into_iter()
                .map(|n| n.to_lowercase())
                .collect();
            if now.contains(&player.to_lowercase()) == (action == "add") {
                break;
            }
        }
        return Ok(());
    }
    let (entries, online_mode) = {
        let lock = core.server_lock(name);
        let _g = lock.lock();
        let entries = read_whitelist(sd);
        let online_mode = read_meta(sd)?.online_mode;
        (entries, online_mode)
    };
    let before: Vec<String> = entries
        .iter()
        .filter_map(|e| {
            e.get("name")
                .and_then(|n| n.as_str())
                .map(|s| s.to_lowercase())
        })
        .collect();
    let mut uid = String::new();
    let mut real = String::new();
    if action == "add" {
        if before.contains(&player.to_lowercase()) {
            return Ok(());
        }
        if online_mode {
            let (u, r) = mojang_uuid(core, &player)?;
            uid = u;
            real = r;
        } else {
            uid = offline_uuid(&player);
            real = player.clone();
        }
    }
    let lock = core.server_lock(name);
    let _g = lock.lock();
    let mut entries = read_whitelist(sd);
    if action == "add" {
        let exists = entries.iter().any(|e| {
            e.get("name")
                .and_then(|n| n.as_str())
                .map(|s| s.to_lowercase() == player.to_lowercase())
                .unwrap_or(false)
        });
        if exists {
            return Ok(());
        }
        entries.push(json!({ "uuid": uid, "name": real }));
    } else {
        entries.retain(|e| {
            e.get("name")
                .and_then(|n| n.as_str())
                .map(|s| s.to_lowercase() != player.to_lowercase())
                .unwrap_or(true)
        });
    }
    let txt =
        serde_json::to_string_pretty(&entries).map_err(|e| ApiError::internal(e.to_string()))?;
    atomic_write_text(&sd.join("whitelist.json"), &txt)?;
    Ok(())
}

pub fn local_ips() -> Vec<String> {
    let mut ips: BTreeSet<String> = BTreeSet::new();
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("10.255.255.255:1").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                ips.insert(addr.ip().to_string());
            }
        }
    }
    let hostname = gethostname::gethostname().to_string_lossy().to_string();
    if let Ok(addrs) = (hostname.as_str(), 0u16).to_socket_addrs() {
        for a in addrs {
            // Like the old backend (gethostbyname_ex), only IPv4 addresses are listed.
            if let std::net::SocketAddr::V4(v4) = a {
                ips.insert(v4.ip().to_string());
            }
        }
    }
    ips.into_iter()
        .filter(|ip| !ip.starts_with("127."))
        .collect()
}

pub fn share_info(_core: &Core, name: &str, sd: &Path) -> ApiResult<Value> {
    let _ = name;
    let mt = read_meta(sd)?;
    Ok(json!({
        "port": mt.port,
        "ips": local_ips(),
        "online_mode": mt.online_mode,
    }))
}

pub fn public_ip(core: &Core) -> ApiResult<String> {
    let text = core.http_get_text("https://api.ipify.org", 10)?;
    let ip = text.trim().to_string();
    if !IP_TEXT_RE.is_match(&ip) {
        return Err(ApiError::new("Could not determine the public IP."));
    }
    Ok(ip)
}
