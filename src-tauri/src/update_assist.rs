//! Server update assistant: checks whether a newer build of the installed server software
//! (Paper, Purpur, Fabric, Forge, NeoForge) is available for the current Minecraft version
//! and installs it after creating a safety backup.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::read_meta;
use crate::servertypes::{install, neoforge_mc_from_version, normalize_type, type_label};
use crate::util::quote_uri;

static XML_VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<version>([^<]+)</version>").unwrap());

fn version_key(v: &str) -> Vec<i64> {
    v.split(['.', '-', '_', '+'])
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<i64>().unwrap_or(-1)
        })
        .collect()
}

/// Extracts the build number from text like `git-Paper-196 (MC: 1.21.4)` or
/// `This server is running Paper version 1.21.4-196-master@...`.
pub fn extract_build_number(text: &str, label: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let lab = label.to_lowercase();
    // "git-Paper-196" / "git-Purpur-2062"
    let tagged = format!("{lab}-");
    for (idx, _) in lower.match_indices(&tagged) {
        let rest = &text[idx + tagged.len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(digits);
        }
    }
    // "Paper version 1.21.4-196-master" / "Purpur version 1.21.4-2062-..."
    let version_marker = format!("{lab} version ");
    if let Some(idx) = lower.find(&version_marker) {
        let rest = &text[idx + version_marker.len()..];
        let token = rest.split_whitespace().next().unwrap_or("");
        let mut parts = token.split('-');
        let _mc = parts.next();
        if let Some(build) = parts.next() {
            if !build.is_empty() && build.chars().all(|c| c.is_ascii_digit()) {
                return Some(build.to_string());
            }
        }
    }
    None
}

fn read_log_text(sd: &Path) -> String {
    fs::read_to_string(sd.join("logs").join("latest.log")).unwrap_or_default()
}

fn current_paper_like(sd: &Path, label: &str) -> Option<String> {
    if let Ok(txt) = fs::read_to_string(sd.join("version_history.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
            if let Some(cur) = v.get("currentVersion").and_then(|c| c.as_str()) {
                if let Some(n) = extract_build_number(cur, label) {
                    return Some(n);
                }
            }
        }
        if let Some(n) = extract_build_number(&txt, label) {
            return Some(n);
        }
    }
    let log = read_log_text(sd);
    for line in log.lines() {
        if let Some(n) = extract_build_number(line, label) {
            return Some(n);
        }
    }
    None
}

fn latest_paper(core: &Core, mc: &str) -> ApiResult<String> {
    let mc_q = quote_uri(mc);
    let v3 = format!("https://fill.papermc.io/v3/projects/paper/versions/{mc_q}/builds/latest");
    if let Ok(v) = core.http_get_json(&v3, 20) {
        if let Some(id) = v.get("id") {
            let s = match id {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            if !s.is_empty() {
                return Ok(s);
            }
        }
    }
    let v2 = format!("https://api.papermc.io/v2/projects/paper/versions/{mc_q}/builds");
    let d = core.http_get_json(&v2, 20)?;
    let build = d
        .get("builds")
        .and_then(|b| b.as_array())
        .and_then(|a| a.last())
        .and_then(|b| b.get("build"))
        .map(|b| match b {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .ok_or_else(|| ApiError::internal("Unexpected response from the Paper API."))?;
    Ok(build)
}

fn latest_purpur(core: &Core, mc: &str) -> ApiResult<String> {
    let url = format!(
        "https://api.purpurmc.org/v2/purpur/{}/latest",
        quote_uri(mc)
    );
    let d = core.http_get_json(&url, 20)?;
    d.get("build")
        .map(|b| match b {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .filter(|s| !s.is_empty() && s != "null")
        .ok_or_else(|| ApiError::internal("Unexpected response from the Purpur API."))
}

fn latest_fabric(core: &Core, mc: &str) -> ApiResult<String> {
    let url = format!(
        "https://meta.fabricmc.net/v2/versions/loader/{}",
        quote_uri(mc)
    );
    let d = core.http_get_json(&url, 20)?;
    let arr = d
        .as_array()
        .ok_or_else(|| ApiError::internal("Unexpected response from the Fabric API."))?;
    let pick = |want_stable: bool| -> Option<String> {
        arr.iter().find_map(|it| {
            let loader = it.get("loader")?;
            let stable = loader
                .get("stable")
                .and_then(|s| s.as_bool())
                .unwrap_or(false);
            if stable != want_stable {
                return None;
            }
            loader
                .get("version")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
    };
    pick(true)
        .or_else(|| pick(false))
        .ok_or_else(|| ApiError::new(format!("Fabric has no version {mc}.")))
}

fn latest_forge(core: &Core, mc: &str) -> ApiResult<String> {
    let d = core.http_get_json(
        "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
        20,
    )?;
    let promos = d
        .get("promos")
        .and_then(|p| p.as_object())
        .ok_or_else(|| ApiError::internal("Unexpected response from the Forge API."))?;
    for kind in ["recommended", "latest"] {
        if let Some(v) = promos
            .get(&format!("{mc}-{kind}"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            return Ok(v.to_string());
        }
    }
    Err(ApiError::new(format!("Forge has no version {mc}.")))
}

fn latest_neoforge(core: &Core, mc: &str) -> ApiResult<String> {
    let modern_url =
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml";
    let modern = core.http_get_text(modern_url, 20);
    if let Ok(xml) = &modern {
        if let Some(best) = XML_VERSION_RE
            .captures_iter(xml)
            .map(|c| c[1].to_string())
            .filter(|v| neoforge_mc_from_version(v).as_deref() == Some(mc))
            .max_by_key(|v| version_key(v))
        {
            return Ok(best);
        }
    }
    if mc == "1.20.1" {
        let legacy_url =
            "https://maven.neoforged.net/releases/net/neoforged/forge/maven-metadata.xml";
        if let Ok(xml) = core.http_get_text(legacy_url, 20) {
            let prefix = "1.20.1-";
            if let Some(best) = XML_VERSION_RE
                .captures_iter(&xml)
                .map(|c| c[1].to_string())
                .filter_map(|v| v.strip_prefix(prefix).map(|r| r.to_string()))
                .max_by_key(|v| version_key(v))
            {
                return Ok(best);
            }
        }
    }
    match modern {
        Err(e) if e.http_status == Some(0) => Err(e),
        _ => Err(ApiError::new(format!("NeoForge has no version {mc}."))),
    }
}

fn installed_version(sd: &Path, stype: &str, mc: &str) -> Option<String> {
    match stype {
        "paper" => current_paper_like(sd, "Paper"),
        "purpur" => current_paper_like(sd, "Purpur"),
        "fabric" | "forge" | "neoforge" => {
            crate::mrpack::detect_loader(sd, stype, mc).map(|(_, v)| v)
        }
        _ => None,
    }
}

fn latest_version(core: &Core, stype: &str, mc: &str) -> ApiResult<String> {
    match stype {
        "paper" => latest_paper(core, mc),
        "purpur" => latest_purpur(core, mc),
        "fabric" => latest_fabric(core, mc),
        "forge" => latest_forge(core, mc),
        "neoforge" => latest_neoforge(core, mc),
        _ => Err(ApiError::new("Unsupported server type.")),
    }
}

/// `GET /servers/{name}/update-check`
pub fn update_check(core: &Core, name: &str, sd: &Path) -> ApiResult<Value> {
    let meta = read_meta(sd)?;
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    let current = installed_version(sd, &stype, &meta.mc_version);
    let latest = latest_version(core, &stype, &meta.mc_version)?;
    let update_available = match &current {
        Some(c) => c != &latest,
        None => true,
    };
    let up_to_date = current.is_some() && !update_available;
    let note = if current.is_none() {
        format!(
            "{} is not installed yet for Minecraft {}.",
            type_label(&stype),
            meta.mc_version
        )
    } else if up_to_date {
        format!("{} is already up to date.", type_label(&stype))
    } else {
        format!(
            "A newer {} build is available (current: {}, latest: {latest}).",
            type_label(&stype),
            current.as_deref().unwrap_or("?")
        )
    };
    core.diag(&format!("Update check for \"{name}\": {note}"));
    Ok(json!({
        "server_type": stype,
        "label": type_label(&stype),
        "mc_version": meta.mc_version,
        "current": current,
        "latest": latest,
        "installed": current.is_some(),
        "update_available": update_available,
        "up_to_date": up_to_date,
        "note": note,
    }))
}

/// `POST /servers/{name}/update`: creates a backup tagged `before-update` then installs the
/// latest build of the same server type and Minecraft version.
pub fn update_server(core: &Core, name: &str, sd: &Path) -> ApiResult<Value> {
    let meta = read_meta(sd)?;
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    let lock = core.server_lock(name);
    let _g = lock.lock();
    if core.status_of(name) != "stopped" {
        return Err(ApiError::new(format!(
            "Stop the server before updating {}.",
            type_label(&stype)
        )));
    }
    let backup = core.backup_create(name, sd, "before-update")?;
    let backup_file = backup
        .get("file")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let label = install(core, sd, &stype, &meta.mc_version)?;
    core.diag(&format!(
        "Updated server \"{name}\" to {label} (backup: {backup_file})"
    ));
    Ok(json!({
        "ok": true,
        "msg": format!("Updated: {label}"),
        "backup": backup_file,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_numbers_from_common_formats() {
        assert_eq!(
            extract_build_number("git-Paper-196 (MC: 1.21.4)", "Paper"),
            Some("196".to_string())
        );
        assert_eq!(
            extract_build_number(
                "[00:00:00 INFO]: This server is running Paper version 1.21.4-196-master@abc (2024-12-03)",
                "Paper"
            ),
            Some("196".to_string())
        );
        assert_eq!(
            extract_build_number("git-Purpur-2062 (MC: 1.21.4)", "Purpur"),
            Some("2062".to_string())
        );
        assert_eq!(
            extract_build_number(
                "This server is running Purpur version 1.21.4-2062-master@xyz",
                "Purpur"
            ),
            Some("2062".to_string())
        );
        assert_eq!(extract_build_number("nothing here", "Paper"), None);
    }

    #[test]
    fn version_ordering() {
        assert!(version_key("0.16.10") > version_key("0.16.9"));
        assert!(version_key("21.4.123") > version_key("21.4.99"));
    }

    #[test]
    fn reads_current_paper_build_from_version_history() {
        let dir = std::env::temp_dir().join(format!("craftdock_upd_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("version_history.json"),
            r#"{"currentVersion":"git-Paper-130 (MC: 1.21.4)"}"#,
        )
        .unwrap();
        assert_eq!(current_paper_like(&dir, "Paper"), Some("130".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }
}
