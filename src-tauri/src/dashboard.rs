//! Dashboard overview (all servers at a glance) and per-player world statistics read from
//! the Minecraft world files (`world/stats/<uuid>.json`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};

use crate::core::Core;
use crate::error::ApiResult;
use crate::paths::read_meta;
use crate::servertypes::{normalize_type, type_label};

fn mtime_unix(path: &Path) -> Option<i64> {
    let md = fs::metadata(path).ok()?;
    let t = md.modified().ok()?;
    t.duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
}

fn level_name(sd: &Path) -> String {
    let txt = fs::read_to_string(sd.join("server.properties")).unwrap_or_default();
    for line in txt.lines() {
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == "level-name" {
                let v = v.trim();
                if !v.is_empty()
                    && !v.contains('/')
                    && !v.contains('\\')
                    && !v.contains(':')
                    && v != "."
                    && v != ".."
                    && v.len() <= 100
                {
                    return v.to_string();
                }
            }
        }
    }
    "world".to_string()
}

fn uuid_key(u: &str) -> String {
    u.trim().trim_matches('{').trim_matches('}').to_lowercase()
}

fn read_usercache(sd: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(txt) = fs::read_to_string(sd.join("usercache.json")) else {
        return out;
    };
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&txt) else {
        return out;
    };
    for it in arr {
        let Some(name) = it.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(uuid) = it.get("uuid").and_then(|v| v.as_str()) else {
            continue;
        };
        out.insert(uuid_key(uuid), name.to_string());
    }
    out
}

fn stat_number(custom: Option<&Value>, root: &Value, keys: &[&str]) -> i64 {
    for k in keys {
        if let Some(c) = custom {
            if let Some(v) = c.get(*k) {
                if let Some(n) = v.as_i64() {
                    return n;
                }
                if let Some(n) = v.get("value").and_then(|x| x.as_i64()) {
                    return n;
                }
            }
        }
        if let Some(v) = root.get(*k) {
            if let Some(n) = v.as_i64() {
                return n;
            }
        }
    }
    0
}

/// `GET /servers/{name}/players/stats`
pub fn player_stats(core: &Core, sd: &Path) -> ApiResult<Value> {
    let world = level_name(sd);
    let world_dir = sd.join(&world);
    let stats_dir = world_dir.join("stats");
    let cache = read_usercache(sd);
    let online: Vec<String> = core
        .running_proc_by_dir(sd)
        .map(|p| {
            p.online_players()
                .into_iter()
                .map(|n| n.to_lowercase())
                .collect()
        })
        .unwrap_or_default();

    let mut players: Vec<Value> = Vec::new();
    if let Ok(rd) = fs::read_dir(&stats_dir) {
        for e in rd.flatten() {
            let path = e.path();
            if !path.is_file() {
                continue;
            }
            let fname = e.file_name().to_string_lossy().to_string();
            let Some(uuid_raw) = fname.strip_suffix(".json") else {
                continue;
            };
            let Ok(txt) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(&txt) else {
                continue;
            };
            let custom = v.get("minecraft:custom");
            let play_ticks = stat_number(
                custom,
                &v,
                &[
                    "minecraft:play_time",
                    "minecraft:play_one_minute",
                    "stat.playOneMinute",
                ],
            )
            .max(0);
            let deaths = stat_number(custom, &v, &["minecraft:deaths", "stat.deaths"]).max(0);
            let mob_kills =
                stat_number(custom, &v, &["minecraft:mob_kills", "stat.mobKills"]).max(0);
            let player_kills =
                stat_number(custom, &v, &["minecraft:player_kills", "stat.playerKills"]).max(0);
            let secs = play_ticks / 20;
            let hours = ((secs as f64 / 3600.0) * 10.0).round() / 10.0;
            let key = uuid_key(uuid_raw);
            let name = cache
                .get(&key)
                .cloned()
                .unwrap_or_else(|| "Unknown".to_string());
            // Vanilla player data uses the dashed UUID as file name.
            let playerdata = world_dir.join("playerdata").join(format!("{uuid_raw}.dat"));
            let last_seen = mtime_unix(&path)
                .into_iter()
                .chain(mtime_unix(&playerdata))
                .max();
            players.push(json!({
                "uuid": uuid_raw,
                "name": name,
                "online": online.contains(&name.to_lowercase()),
                "play_time_ticks": play_ticks,
                "play_time_secs": secs,
                "play_time_hours": hours,
                "deaths": deaths,
                "mob_kills": mob_kills,
                "player_kills": player_kills,
                "last_seen": last_seen,
            }));
        }
    }
    players.sort_by(|a, b| {
        let ta = a["play_time_secs"].as_i64().unwrap_or(0);
        let tb = b["play_time_secs"].as_i64().unwrap_or(0);
        tb.cmp(&ta).then_with(|| {
            let na = a["name"].as_str().unwrap_or("");
            let nb = b["name"].as_str().unwrap_or("");
            na.to_lowercase().cmp(&nb.to_lowercase())
        })
    });
    let total_secs: i64 = players
        .iter()
        .map(|p| p["play_time_secs"].as_i64().unwrap_or(0))
        .sum();
    Ok(json!({
        "available": stats_dir.is_dir(),
        "world": world,
        "players": players,
        "total_play_time_secs": total_secs,
    }))
}

fn maybe_last_diagnosis(core: &Core, name: &str) -> Value {
    match core.get_diagnosis(name) {
        Some(d) => json!({
            "available": true,
            "kind": d["kind"],
            "title": d["title"],
        }),
        None => json!({ "available": false }),
    }
}

/// `GET /dashboard`
pub fn dashboard(core: &Core) -> ApiResult<Value> {
    let mut servers: Vec<Value> = Vec::new();
    if let Ok(rd) = fs::read_dir(&core.paths.data) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let sd = entry.path();
            if !sd.is_dir() || !sd.join("meta.json").is_file() {
                continue;
            }
            let Ok(meta) = read_meta(&sd) else {
                continue;
            };
            let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
            let status = core.status_of(&name);
            let stats = if status != "stopped" {
                core.server_stats(&name)
                    .unwrap_or_else(|_| json!({ "running": false }))
            } else {
                json!({ "running": false })
            };
            let backups = core.backup_list(&name);
            let last_backup = backups.first().cloned().unwrap_or(Value::Null);
            servers.push(json!({
                "name": name,
                "status": status,
                "mc_version": &meta.mc_version,
                "server_type": stype,
                "label": type_label(&stype),
                "ram": meta.ram,
                "port": meta.port,
                "eula": meta.eula,
                "has_jar": crate::servertypes::launch_ready(&sd, &stype, &meta.mc_version),
                "auto_backup_mins": meta.auto_backup_mins,
                "worlds_count": crate::files::worlds_list(&sd)
                    .ok()
                    .and_then(|v| v["worlds"].as_array().map(|a| a.len()))
                    .unwrap_or(0),
                "has_icon": crate::customize::has_server_icon(&sd),
                "stats": stats,
                "last_backup": last_backup,
                "backups_count": backups.len(),
                "diagnosis": maybe_last_diagnosis(core, &name),
                "auto_restart_crash": meta.auto_restart_crash,
                "scheduled": !meta.auto_restart_time.is_empty()
                    || !meta.auto_stop_time.is_empty()
                    || meta.auto_restart_mins > 0,
            }));
        }
    }
    servers.sort_by(|a, b| {
        let na = a["name"].as_str().unwrap_or("");
        let nb = b["name"].as_str().unwrap_or("");
        na.to_lowercase().cmp(&nb.to_lowercase())
    });
    let running = servers
        .iter()
        .filter(|s| s["status"].as_str() != Some("stopped"))
        .count();
    let players_online: i64 = servers
        .iter()
        .map(|s| s["stats"]["players"].as_i64().unwrap_or(0))
        .sum();
    let total_ram: i64 = servers.iter().map(|s| s["ram"].as_i64().unwrap_or(0)).sum();
    let total_backups: i64 = servers
        .iter()
        .map(|s| s["backups_count"].as_i64().unwrap_or(0))
        .sum();
    Ok(json!({
        "servers": servers,
        "totals": {
            "servers": servers.len(),
            "running": running,
            "players_online": players_online,
            "ram_mb": total_ram,
            "backups": total_backups,
        },
        "generated_at": crate::util::now_unix_f64() as i64,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_number_reads_modern_and_legacy_formats() {
        let modern = json!({"minecraft:custom": {"minecraft:play_time": 24000, "minecraft:deaths": 3, "minecraft:mob_kills": {"value": 7}}});
        assert_eq!(
            stat_number(
                modern.get("minecraft:custom"),
                &modern,
                &["minecraft:play_time"]
            ),
            24000
        );
        assert_eq!(
            stat_number(
                modern.get("minecraft:custom"),
                &modern,
                &["minecraft:deaths"]
            ),
            3
        );
        assert_eq!(
            stat_number(
                modern.get("minecraft:custom"),
                &modern,
                &["minecraft:mob_kills"]
            ),
            7
        );
        let legacy = json!({"stat.playOneMinute": 1200, "stat.deaths": 1});
        assert_eq!(
            stat_number(
                legacy.get("minecraft:custom"),
                &legacy,
                &["minecraft:play_time", "stat.playOneMinute"]
            ),
            1200
        );
        assert_eq!(
            stat_number(
                legacy.get("minecraft:custom"),
                &legacy,
                &["minecraft:deaths", "stat.deaths"]
            ),
            1
        );
    }

    #[test]
    fn level_name_defaults_and_rejects_traversal() {
        let dir = std::env::temp_dir().join(format!("craftdock_dash_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(level_name(&dir), "world");
        fs::write(dir.join("server.properties"), "level-name=my_world\n").unwrap();
        assert_eq!(level_name(&dir), "my_world");
        fs::write(dir.join("server.properties"), "level-name=../evil\n").unwrap();
        assert_eq!(level_name(&dir), "world");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn uuid_key_normalizes_case_dashes_and_braces() {
        assert_eq!(uuid_key(" {ABC-def} "), "abc-def");
        assert_eq!(uuid_key("ABC-def"), "abc-def");
    }
}
