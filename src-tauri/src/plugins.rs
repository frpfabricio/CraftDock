use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use serde_json::{json, Map, Value};
use url::form_urlencoded::Serializer as UrlEnc;
use zip::ZipArchive;

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::paths::{read_meta, safe_id, safe_jar, write_meta, PluginMeta};
use crate::servertypes::{content_folder, is_modded, mod_loaders, normalize_type};
use crate::util::{
    clean_icon, clean_multiline, clean_text, is_safe_id, is_symlink, truncate_chars, LOADERS,
    MAX_UPLOAD_BYTES, SAFE_ID_CHARS_RE, SORTS, URL_HANGAR_RE, URL_MODRINTH_RE, URL_PROJECT_RE,
};

fn clean_value(v: Option<&Value>, n: usize) -> String {
    match v {
        Some(Value::String(s)) => clean_text(s, n),
        Some(Value::Number(num)) => clean_text(&num.to_string(), n),
        Some(Value::Bool(b)) => clean_text(&b.to_string(), n),
        _ => String::new(),
    }
}

fn clean_icon_value(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => clean_icon(s),
        _ => String::new(),
    }
}

fn get_path<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for key in path {
        cur = cur.get(*key)?;
    }
    Some(cur)
}

fn server_type_of(sdir: &Path) -> String {
    read_meta(sdir)
        .ok()
        .map(|m| normalize_type(&m.server_type).unwrap_or_else(|_| "paper".to_string()))
        .unwrap_or_else(|| "paper".to_string())
}

/// Folder that holds installed content (`mods` or `plugins`) for the server's type.
fn content_path(sdir: &Path) -> std::path::PathBuf {
    sdir.join(content_folder(&server_type_of(sdir)))
}

fn noun(stype: &str) -> &'static str {
    if is_modded(stype) {
        "mod"
    } else {
        "plugin"
    }
}

fn noun_title(stype: &str) -> &'static str {
    if is_modded(stype) {
        "Mod"
    } else {
        "Plugin"
    }
}

/// Tag used for safety backups created before plugin/mod changes.
fn backup_tag(sdir: &Path) -> &'static str {
    if is_modded(&server_type_of(sdir)) {
        "before-mod-change"
    } else {
        "before-plugin-change"
    }
}

fn is_loader_tag(c: &str) -> bool {
    LOADERS.contains(&c)
        || matches!(
            c,
            "fabric" | "forge" | "neoforge" | "quilt" | "liteloader" | "rift"
        )
}

/// Hangar only distributes Paper plugins (Paper and Purpur servers).
pub(crate) fn hangar_allowed(stype: &str) -> bool {
    matches!(stype, "paper" | "purpur")
}

fn hangar_rejected() -> ApiError {
    ApiError::new("Hangar is only available for Paper and Purpur servers.")
}

fn parallel_map<T: Sync, R: Send, F: Fn(&T) -> R + Sync>(items: &[T], f: F) -> Vec<R> {
    if items.is_empty() {
        return Vec::new();
    }
    let workers = items.len().clamp(1, 6);
    let idx = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = idx.fetch_add(1, Ordering::SeqCst);
                if i >= items.len() {
                    break;
                }
                let r = f(&items[i]);
                results.lock().unwrap()[i] = Some(r);
            });
        }
    });
    results
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|x| x.expect("parallel result"))
        .collect()
}

// ------------------------------------------------------------ Modrinth / Hangar

pub fn modrinth_search(
    core: &Core,
    q: &str,
    mc: &str,
    sort: &str,
    offset: i64,
    limit: i64,
    stype: &str,
) -> ApiResult<Value> {
    let modded = is_modded(stype);
    let loaders: Vec<&str> = if modded {
        mod_loaders(stype, mc)
    } else {
        LOADERS.to_vec()
    };
    let mut facets: Vec<Vec<String>> = vec![
        vec![format!(
            "project_type:{}",
            if modded { "mod" } else { "plugin" }
        )],
        loaders.iter().map(|l| format!("categories:{l}")).collect(),
    ];
    if !mc.is_empty() {
        facets.push(vec![format!("versions:{mc}")]);
    }
    if modded {
        // Hide client-only mods (they cannot be installed on a server).
        facets.push(vec![
            "server_side:required".to_string(),
            "server_side:optional".to_string(),
        ]);
    }
    let facets_json =
        serde_json::to_string(&facets).map_err(|e| ApiError::internal(e.to_string()))?;
    let index = if SORTS.contains(&sort) {
        sort
    } else {
        "relevance"
    };
    let mut enc = UrlEnc::new(String::new());
    enc.append_pair("query", q)
        .append_pair("limit", &limit.to_string())
        .append_pair("offset", &offset.to_string())
        .append_pair("facets", &facets_json)
        .append_pair("index", index);
    let url = format!("https://api.modrinth.com/v2/search?{}", enc.finish());
    let d = core.http_get_json(&url, 30)?;
    let total = d.get("total_hits").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut results = Vec::new();
    if let Some(hits) = d.get("hits").and_then(|h| h.as_array()) {
        for hit in hits {
            let display_cats: Vec<&str> = hit
                .get("display_categories")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                .unwrap_or_default();
            let cats: Vec<String> = if !display_cats.is_empty() {
                display_cats
                    .iter()
                    .filter(|c| !is_loader_tag(c))
                    .map(|s| s.to_string())
                    .collect()
            } else {
                hit.get("categories")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str())
                            .filter(|c| !is_loader_tag(c))
                            .map(|s| s.to_string())
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let tags: Vec<String> = cats
                .iter()
                .take(4)
                .map(|c| truncate_chars(&clean_text(c, 30), 30))
                .collect();
            results.push(json!({
                "source": "modrinth",
                "id": hit.get("project_id").and_then(|v| v.as_str()).unwrap_or(""),
                "title": clean_value(hit.get("title"), 80),
                "description": clean_value(hit.get("description"), 300),
                "icon": clean_icon_value(hit.get("icon_url")),
                "downloads": hit.get("downloads").and_then(|v| v.as_i64()).unwrap_or(0),
                "follows": hit.get("follows").and_then(|v| v.as_i64()).unwrap_or(0),
                "updated": clean_value(hit.get("date_modified"), 40),
                "author": clean_value(hit.get("author"), 40),
                "tags": tags,
            }));
        }
    }
    Ok(json!({ "total": total, "results": results }))
}

/// A required dependency declared by a Modrinth version. Modrinth usually pins a specific
/// `version_id` (and also includes the `project_id`); older versions may only carry one of them.
#[derive(Debug, Clone)]
pub struct ModDep {
    pub project_id: Option<String>,
    pub version_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PluginInfo {
    pub version_id: String,
    pub version: String,
    pub url: String,
    pub filename: String,
    pub algo: String,
    pub hash: Option<String>,
    pub deps: Vec<ModDep>,
}

fn parse_modrinth_version(v: &Value) -> ApiResult<PluginInfo> {
    let files = v
        .get("files")
        .and_then(|f| f.as_array())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| ApiError::internal("Unexpected response from Modrinth."))?;
    let f = files
        .iter()
        .find(|x| x.get("primary").and_then(|p| p.as_bool()) == Some(true))
        .unwrap_or(&files[0]);
    let mut deps = Vec::new();
    if let Some(deps_arr) = v.get("dependencies").and_then(|d| d.as_array()) {
        for d in deps_arr {
            if d.get("dependency_type").and_then(|t| t.as_str()) != Some("required") {
                continue;
            }
            let project_id = d
                .get("project_id")
                .and_then(|p| p.as_str())
                .filter(|s| is_safe_id(s))
                .map(|s| s.to_string());
            let version_id = d
                .get("version_id")
                .and_then(|p| p.as_str())
                .filter(|s| is_safe_id(s))
                .map(|s| s.to_string());
            if project_id.is_some() || version_id.is_some() {
                deps.push(ModDep {
                    project_id,
                    version_id,
                });
            }
        }
    }
    let version_id = match v.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => return Err(ApiError::internal("Unexpected response from Modrinth.")),
    };
    let version = match v.get("version_number") {
        Some(Value::String(s)) => s.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => return Err(ApiError::internal("Unexpected response from Modrinth.")),
    };
    let url = f
        .get("url")
        .and_then(|x| x.as_str())
        .ok_or_else(|| ApiError::internal("Unexpected response from Modrinth."))?
        .to_string();
    let filename = f
        .get("filename")
        .and_then(|x| x.as_str())
        .ok_or_else(|| ApiError::internal("Unexpected response from Modrinth."))?
        .to_string();
    let hash = f
        .get("hashes")
        .and_then(|h| h.get("sha512"))
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());
    Ok(PluginInfo {
        version_id,
        version,
        url,
        filename,
        algo: "sha512".to_string(),
        hash,
        deps,
    })
}

/// Fetches one specific Modrinth version (used for pinned required dependencies).
/// Version references (Modrinth IDs or Hangar version names such as `5.4.0+1.21`) are only used
/// as URL path segments, so reject control characters, whitespace and slashes.
fn sanitize_version_ref(raw: &str) -> ApiResult<String> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 80
        || s == "."
        || s == ".."
        || s.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || c == '/'
                || c == '\\'
                || c == '?'
                || c == '#'
                || c == '%'
        })
    {
        return Err(ApiError::new("Invalid version."));
    }
    Ok(s.to_string())
}

/// True when a Modrinth version lists `game_versions` that includes the server's `mc`.
/// If the server has no `mc` (not expected for servers), the field is not checked.
fn modrinth_mc_ok(v: &Value, mc: &str) -> bool {
    if mc.is_empty() {
        return true;
    }
    match v.get("game_versions").and_then(|g| g.as_array()) {
        Some(arr) => arr.iter().filter_map(|x| x.as_str()).any(|g| g == mc),
        None => false,
    }
}

/// True when the Modrinth `loaders` list matches the server type.
fn modrinth_loader_ok(v: &Value, stype: &str, mc: &str) -> bool {
    let Some(arr) = v.get("loaders").and_then(|l| l.as_array()) else {
        return false;
    };
    let names: Vec<&str> = arr.iter().filter_map(|x| x.as_str()).collect();
    if is_modded(stype) {
        let allowed = mod_loaders(stype, mc);
        names.iter().any(|n| allowed.contains(n))
    } else {
        names.iter().any(|n| LOADERS.contains(n))
    }
}

fn modrinth_version_compatible(v: &Value, mc: &str, stype: &str) -> bool {
    modrinth_mc_ok(v, mc) && modrinth_loader_ok(v, stype, mc)
}

fn hangar_version_compatible(v: &Value, mc: &str) -> bool {
    if mc.is_empty() {
        return true;
    }
    match v.get("platformDependencies") {
        Some(Value::Object(map)) => map
            .get("PAPER")
            .and_then(|a| a.as_array())
            .map(|arr| arr.iter().filter_map(|x| x.as_str()).any(|x| x == mc))
            .unwrap_or(false),
        _ => false,
    }
}

fn modrinth_version(
    core: &Core,
    vid: &str,
    mc: &str,
    stype: &str,
) -> ApiResult<(String, PluginInfo)> {
    let vid = sanitize_version_ref(vid)?;
    let url = format!("https://api.modrinth.com/v2/version/{}", urlencoding(&vid));
    let v = core.http_get_json(&url, 30)?;
    if !modrinth_version_compatible(&v, mc, stype) {
        return Err(ApiError::new(format!(
            "This {} version is not compatible with Minecraft {mc} on this server type.",
            noun(stype)
        )));
    }
    let project_id = v.get("project_id").and_then(|p| p.as_str()).unwrap_or("");
    let project_id = safe_id(project_id)?;
    let info = parse_modrinth_version(&v)?;
    Ok((project_id, info))
}

fn normalize_channel(raw: &str) -> ApiResult<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "release" => Ok("release"),
        "beta" => Ok("beta"),
        "alpha" => Ok("alpha"),
        _ => Err(ApiError::new(
            "Invalid release channel (use release, beta or alpha).",
        )),
    }
}

/// `release` accepts only stable releases, `beta` accepts releases and betas, `alpha` accepts all.
fn channel_allows(channel: &str, version_type: &str) -> bool {
    match channel {
        "release" => version_type == "release",
        "beta" => version_type == "release" || version_type == "beta",
        _ => true,
    }
}

fn modrinth_hangar_channel(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "release" => "release",
        "beta" => "beta",
        _ => "alpha",
    }
}

fn modrinth_fetch_versions(core: &Core, pid: &str, mc: &str, stype: &str) -> ApiResult<Vec<Value>> {
    let pid = safe_id(pid)?;
    let loaders: Vec<&str> = if is_modded(stype) {
        mod_loaders(stype, mc)
    } else {
        LOADERS.to_vec()
    };
    let mut enc = UrlEnc::new(String::new());
    enc.append_pair("loaders", &serde_json::to_string(&loaders).unwrap());
    if !mc.is_empty() {
        enc.append_pair("game_versions", &serde_json::to_string(&[mc]).unwrap());
    }
    let url = format!(
        "https://api.modrinth.com/v2/project/{}/version?{}",
        urlencoding(&pid),
        enc.finish()
    );
    let vers = core.http_get_json(&url, 30)?;
    let mut arr = vers.as_array().cloned().unwrap_or_default();
    // Only keep versions that really support the server's Minecraft version and loader.
    arr.retain(|v| modrinth_version_compatible(v, mc, stype));
    Ok(arr)
}

pub fn modrinth_latest_channel(
    core: &Core,
    pid: &str,
    mc: &str,
    stype: &str,
    channel: &str,
) -> ApiResult<PluginInfo> {
    let channel = normalize_channel(channel)?;
    let arr = modrinth_fetch_versions(core, pid, mc, stype)?;
    if arr.is_empty() {
        return Err(ApiError::new(format!(
            "No version of this {} is compatible with Minecraft {mc}.",
            noun(stype)
        )));
    }
    let v = arr
        .iter()
        .find(|x| {
            let vt = x
                .get("version_type")
                .and_then(|t| t.as_str())
                .unwrap_or("release");
            channel_allows(channel, vt)
        })
        .ok_or_else(|| {
            ApiError::new(format!(
                "No {channel} version of this {} is compatible with Minecraft {mc}.",
                noun(stype)
            ))
        })?;
    parse_modrinth_version(v)
}

pub fn modrinth_latest(core: &Core, pid: &str, mc: &str, stype: &str) -> ApiResult<PluginInfo> {
    modrinth_latest_channel(core, pid, mc, stype, "release")
}

fn urlencoding(s: &str) -> String {
    crate::util::quote_uri(s)
}

pub fn modrinth_project(core: &Core, pid: &str) -> (String, String) {
    let fallback = |p: &str| {
        let t = clean_text(p, 80);
        (
            if t.is_empty() {
                "Unknown".to_string()
            } else {
                t
            },
            String::new(),
        )
    };
    let pid = match safe_id(pid) {
        Ok(p) => p,
        Err(_) => return fallback(pid),
    };
    let url = format!("https://api.modrinth.com/v2/project/{}", urlencoding(&pid));
    match core.http_get_json(&url, 30) {
        Ok(d) => {
            let title = clean_value(d.get("title"), 80);
            (
                if title.is_empty() { pid.clone() } else { title },
                clean_icon_value(d.get("icon_url")),
            )
        }
        Err(_) => fallback(&pid),
    }
}

fn hangar_sort(sort: &str) -> Option<&'static str> {
    match sort {
        "downloads" => Some("-downloads"),
        "follows" => Some("-stars"),
        "newest" => Some("-newest"),
        "updated" => Some("-updated"),
        _ => None,
    }
}

pub fn hangar_search(
    core: &Core,
    q: &str,
    mc: &str,
    sort: &str,
    offset: i64,
    limit: i64,
) -> ApiResult<Value> {
    let build_url = |with_sort: bool| -> String {
        let mut enc = UrlEnc::new(String::new());
        enc.append_pair("q", q)
            .append_pair("limit", &limit.to_string())
            .append_pair("offset", &offset.to_string())
            .append_pair("platform", "PAPER");
        if !mc.is_empty() {
            enc.append_pair("version", mc);
        }
        if with_sort {
            if let Some(s) = hangar_sort(sort) {
                enc.append_pair("sort", s);
            }
        }
        format!("https://hangar.papermc.io/api/v1/projects?{}", enc.finish())
    };
    let with_sort = hangar_sort(sort).is_some();
    let d = match core.http_get_json(&build_url(true), 30) {
        Ok(d) => d,
        Err(e) if e.http_status == Some(400) && with_sort => {
            core.http_get_json(&build_url(false), 30)?
        }
        Err(e) => return Err(e),
    };
    let results_arr = d
        .get("result")
        .and_then(|r| r.as_array())
        .cloned()
        .unwrap_or_default();
    let total = get_path(&d, &["pagination", "count"])
        .and_then(|v| v.as_i64())
        .unwrap_or(results_arr.len() as i64);
    let mut results = Vec::new();
    for p in &results_arr {
        let id = get_path(p, &["namespace", "slug"])
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let author = clean_value(get_path(p, &["namespace", "owner"]), 40);
        let mut tags = Vec::new();
        if let Some(cat) = p.get("category").and_then(|c| c.as_str()) {
            if !cat.is_empty() {
                tags.push(truncate_chars(&clean_text(&cat.replace('_', " "), 30), 30));
            }
        }
        results.push(json!({
            "source": "hangar",
            "id": id,
            "title": clean_value(p.get("name"), 80),
            "description": clean_value(p.get("description"), 300),
            "icon": clean_icon_value(p.get("avatarUrl")),
            "downloads": get_path(p, &["stats", "downloads"]).and_then(|v| v.as_i64()).unwrap_or(0),
            "follows": get_path(p, &["stats", "stars"]).and_then(|v| v.as_i64()).unwrap_or(0),
            "updated": clean_value(p.get("lastUpdated"), 40),
            "author": author,
            "tags": tags,
        }));
    }
    Ok(json!({ "total": total, "results": results }))
}

fn parse_hangar_version(v: &Value, slug: &str) -> ApiResult<PluginInfo> {
    let downloads = v
        .get("downloads")
        .and_then(|d| d.as_object())
        .ok_or_else(|| ApiError::internal("Unexpected response from Hangar."))?;
    // Only Paper downloads are valid for Paper/Purpur servers.
    let dl = downloads
        .get("PAPER")
        .ok_or_else(|| ApiError::new("This plugin has no Paper download on Hangar."))?;
    let dl_url = dl
        .get("downloadUrl")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            dl.get("externalUrl")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
        });
    let url = match dl_url {
        Some(u) => u.to_string(),
        None => {
            return Err(ApiError::new(
                "This plugin has no direct download on Hangar.",
            ))
        }
    };
    let vname = match v.get("name") {
        Some(Value::String(s)) => s.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => return Err(ApiError::internal("Unexpected response from Hangar.")),
    };
    let fname = dl
        .get("fileInfo")
        .and_then(|f| f.get("name"))
        .and_then(|n| n.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{slug}-{vname}.jar"));
    let sha = dl
        .get("fileInfo")
        .and_then(|f| f.get("sha256Hash"))
        .and_then(|h| h.as_str())
        .map(|s| s.to_string());
    Ok(PluginInfo {
        version_id: vname.clone(),
        version: vname,
        url,
        filename: fname,
        algo: "sha256".to_string(),
        hash: sha,
        deps: Vec::new(),
    })
}

fn hangar_versions_url(slug: &str, mc: &str, limit: u32) -> String {
    let mut enc = UrlEnc::new(String::new());
    enc.append_pair("platform", "PAPER")
        .append_pair("limit", &limit.to_string());
    if !mc.is_empty() {
        enc.append_pair("platformVersion", mc);
    }
    format!(
        "https://hangar.papermc.io/api/v1/projects/{}/versions?{}",
        urlencoding(slug),
        enc.finish()
    )
}

fn hangar_fetch_list(core: &Core, slug: &str, mc: &str, limit: u32) -> ApiResult<Vec<Value>> {
    let slug = safe_id(slug)?;
    let d = core.http_get_json(&hangar_versions_url(&slug, mc, limit), 30)?;
    let mut arr = d
        .get("result")
        .and_then(|r| r.as_array())
        .cloned()
        .unwrap_or_default();
    arr.retain(|v| hangar_version_compatible(v, mc));
    Ok(arr)
}

pub fn hangar_latest(core: &Core, slug: &str, mc: &str) -> ApiResult<PluginInfo> {
    let slug = safe_id(slug)?;
    let arr = hangar_fetch_list(core, &slug, mc, 25)?;
    let v = match arr.first() {
        Some(v) => v,
        None => {
            return Err(ApiError::new(format!(
                "No version of this plugin is compatible with Minecraft {mc}."
            )))
        }
    };
    parse_hangar_version(v, &slug)
}

fn hangar_latest_channel(
    core: &Core,
    slug: &str,
    mc: &str,
    channel: &str,
) -> ApiResult<PluginInfo> {
    let channel = normalize_channel(channel)?;
    let slug = safe_id(slug)?;
    let arr = hangar_fetch_list(core, &slug, mc, 25)?;
    if arr.is_empty() {
        return Err(ApiError::new(format!(
            "No version of this plugin is compatible with Minecraft {mc}."
        )));
    }
    let v = arr
        .iter()
        .find(|x| {
            let ch = get_path(x, &["channel", "name"])
                .and_then(|c| c.as_str())
                .unwrap_or("Release");
            let mapped = modrinth_hangar_channel(ch);
            mapped == "release" && channel_allows(channel, "release")
                || mapped == "beta" && channel_allows(channel, "beta")
                || mapped == "alpha" && channel_allows(channel, "alpha")
        })
        .ok_or_else(|| {
            ApiError::new(format!(
                "No {channel} version of this plugin is compatible with Minecraft {mc}."
            ))
        })?;
    parse_hangar_version(v, &slug)
}

fn hangar_version_info(
    core: &Core,
    slug: &str,
    version_name: &str,
    mc: &str,
) -> ApiResult<PluginInfo> {
    let slug = safe_id(slug)?;
    let vname = clean_text(version_name, 80);
    if vname.is_empty() {
        return Err(ApiError::new("Invalid version."));
    }
    let vname = sanitize_version_ref(&vname)?;
    let url = format!(
        "https://hangar.papermc.io/api/v1/projects/{}/versions/{}",
        urlencoding(&slug),
        urlencoding(&vname)
    );
    let d = core.http_get_json(&url, 30)?;
    if !hangar_version_compatible(&d, mc) {
        return Err(ApiError::new(format!(
            "This plugin version is not compatible with Minecraft {mc}."
        )));
    }
    parse_hangar_version(&d, &slug)
}

fn latest_channel(
    core: &Core,
    source: &str,
    pid: &str,
    mc: &str,
    stype: &str,
    channel: &str,
) -> ApiResult<PluginInfo> {
    match source {
        "modrinth" => modrinth_latest_channel(core, pid, mc, stype, channel),
        "hangar" => {
            if !hangar_allowed(stype) {
                return Err(hangar_rejected());
            }
            hangar_latest_channel(core, pid, mc, channel)
        }
        _ => Err(ApiError::new("Unknown source.")),
    }
}

/// Lists the compatible versions of a project filtered by release channel.
pub fn list_versions(
    core: &Core,
    source: &str,
    pid: &str,
    mc: &str,
    stype: &str,
    channel: &str,
    limit: usize,
) -> ApiResult<Value> {
    let channel = normalize_channel(channel)?;
    let pid = safe_id(pid)?;
    let mut items: Vec<Value> = Vec::new();
    if source == "modrinth" {
        let arr = modrinth_fetch_versions(core, &pid, mc, stype)?;
        for v in &arr {
            let vt = v
                .get("version_type")
                .and_then(|t| t.as_str())
                .unwrap_or("release");
            if !channel_allows(channel, vt) {
                continue;
            }
            let files = v.get("files").and_then(|f| f.as_array());
            let primary = files.and_then(|f| {
                f.iter()
                    .find(|x| x.get("primary").and_then(|p| p.as_bool()) == Some(true))
                    .or_else(|| f.first())
            });
            items.push(json!({
                "id": clean_value(v.get("id"), 64),
                "version": clean_value(v.get("version_number"), 64),
                "name": clean_value(v.get("name"), 120),
                "type": clean_value(Some(&json!(vt)), 16),
                "date": clean_value(v.get("date_published"), 40),
                "downloads": v.get("downloads").and_then(|d| d.as_i64()).unwrap_or(0),
                "filename": clean_value(primary.and_then(|f| f.get("filename")), 120),
            }));
            if items.len() >= limit {
                break;
            }
        }
    } else if source == "hangar" {
        if !hangar_allowed(stype) {
            return Err(hangar_rejected());
        }
        let arr = hangar_fetch_list(core, &pid, mc, 25)?;
        for v in &arr {
            let ch_name = get_path(v, &["channel", "name"])
                .and_then(|c| c.as_str())
                .unwrap_or("Release");
            let mapped = modrinth_hangar_channel(ch_name);
            if !channel_allows(channel, mapped) {
                continue;
            }
            let dl = get_path(v, &["downloads", "PAPER"]).or_else(|| {
                v.get("downloads")
                    .and_then(|d| d.as_object())
                    .and_then(|m| m.values().next())
            });
            items.push(json!({
                "id": clean_value(v.get("name"), 80),
                "version": clean_value(v.get("name"), 80),
                "name": clean_value(v.get("name"), 120),
                "type": mapped,
                "channel": clean_text(ch_name, 30),
                "date": clean_value(v.get("createdAt"), 40),
                "downloads": 0,
                "filename": clean_value(dl.and_then(|d| get_path(d, &["fileInfo", "name"])), 120),
            }));
            if items.len() >= limit {
                break;
            }
        }
    } else {
        return Err(ApiError::new("Unknown source."));
    }
    Ok(json!({ "versions": items, "channel": channel }))
}

pub fn latest(
    core: &Core,
    source: &str,
    pid: &str,
    mc: &str,
    stype: &str,
) -> ApiResult<PluginInfo> {
    match source {
        "modrinth" => modrinth_latest(core, pid, mc, stype),
        "hangar" => {
            if !hangar_allowed(stype) {
                return Err(hangar_rejected());
            }
            hangar_latest(core, pid, mc)
        }
        _ => Err(ApiError::new("Unknown source.")),
    }
}

// ------------------------------------------------------------ installed plugins

pub fn project_url(source: &str, pid: &str, author: &str) -> String {
    if source == "modrinth" && SAFE_ID_CHARS_RE.is_match(pid) && pid != "." && pid != ".." {
        return format!("https://modrinth.com/project/{pid}");
    }
    if source == "hangar"
        && SAFE_ID_CHARS_RE.is_match(pid)
        && pid != "."
        && pid != ".."
        && SAFE_ID_CHARS_RE.is_match(author)
        && author != "."
        && author != ".."
    {
        return format!("https://hangar.papermc.io/{author}/{pid}");
    }
    String::new()
}

pub fn plugin_path(sd: &Path, file: &str) -> Option<std::path::PathBuf> {
    let pdir = content_path(sd);
    for name in [file.to_string(), format!("{file}.disabled")] {
        let p = pdir.join(name);
        if p.exists() && !is_symlink(&p) {
            return Some(p);
        }
    }
    None
}

fn base_name(file: &str) -> String {
    Path::new(file)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| file.to_string())
}

fn extra_string(extra: Option<&Map<String, Value>>, key: &str) -> String {
    extra
        .and_then(|m| m.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

const MAX_PLUGIN_BACKUPS: usize = 3;

fn old_dir(sdir: &Path) -> std::path::PathBuf {
    content_path(sdir).join(".old")
}

fn backups_vec(extra: &Map<String, Value>) -> Vec<Value> {
    extra
        .get("backups")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
}

fn save_plugin_backup(
    sdir: &Path,
    src: &Path,
    orig_name: &str,
    version: &str,
    version_id: &str,
) -> Option<Value> {
    if !src.is_file() || is_symlink(src) {
        return None;
    }
    let od = old_dir(sdir);
    fs::create_dir_all(&od).ok()?;
    let stored = format!(
        "{}-{}.jar",
        crate::util::now_unix(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let dest = od.join(&stored);
    let data = fs::read(src).ok()?;
    crate::util::atomic_write_bytes(&dest, &data).ok()?;
    Some(json!({
        "file": stored,
        "orig": orig_name,
        "version": version,
        "version_id": version_id,
        "saved_at": crate::util::now_unix(),
        "size": data.len(),
    }))
}

fn trim_backups(sdir: &Path, backups: &mut Vec<Value>) {
    while backups.len() > MAX_PLUGIN_BACKUPS {
        let old = backups.remove(0);
        if let Some(f) = old.get("file").and_then(|v| v.as_str()) {
            if let Ok(name) = safe_jar(f) {
                let _ = fs::remove_file(old_dir(sdir).join(name));
            }
        }
    }
}

fn find_meta_by_file<'a>(
    meta: &'a crate::paths::Meta,
    file: &str,
) -> Option<(&'a String, &'a PluginMeta)> {
    let norm = file.strip_suffix(".disabled").unwrap_or(file);
    meta.plugins.iter().find(|(_, p)| p.file == norm)
}

pub fn install_plugin(
    core: &Core,
    sdir: &Path,
    source: &str,
    pid: &str,
    extra: Option<&Map<String, Value>>,
    info_override: Option<PluginInfo>,
) -> ApiResult<Value> {
    let sname = sdir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    core.safety_backup(&sname, sdir, backup_tag(sdir))?;
    let mut visited = HashSet::new();
    install_plugin_inner(core, sdir, source, pid, extra, info_override, &mut visited)
}

fn install_plugin_inner(
    core: &Core,
    sdir: &Path,
    source: &str,
    pid: &str,
    extra: Option<&Map<String, Value>>,
    info_override: Option<PluginInfo>,
    visited: &mut HashSet<String>,
) -> ApiResult<Value> {
    let pid = safe_id(pid)?;
    if source != "modrinth" && source != "hangar" {
        return Err(ApiError::new("Unknown source."));
    }
    let sname = sdir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let (mc_version, stype) = {
        let lock = core.server_lock(&sname);
        let _g = lock.lock();
        let mt = read_meta(sdir)?;
        (
            mt.mc_version,
            normalize_type(&mt.server_type).unwrap_or_else(|_| "paper".to_string()),
        )
    };
    if source == "hangar" && !hangar_allowed(&stype) {
        return Err(hangar_rejected());
    }
    let info = match info_override {
        Some(i) => i,
        None => {
            let explicit_version = clean_text(&extra_string(extra, "version_id"), 64);
            let has_channel = extra
                .and_then(|m| m.get("channel"))
                .and_then(|v| v.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            if !explicit_version.is_empty() {
                let vid = sanitize_version_ref(&explicit_version)?;
                if source == "modrinth" {
                    let (vpid, found) = modrinth_version(core, &vid, &mc_version, &stype)?;
                    if vpid != pid {
                        return Err(ApiError::new(
                            "This version does not belong to the selected project.",
                        ));
                    }
                    found
                } else {
                    hangar_version_info(core, &pid, &vid, &mc_version)?
                }
            } else if has_channel {
                let channel_raw = extra_string(extra, "channel");
                latest_channel(core, source, &pid, &mc_version, &stype, &channel_raw)?
            } else {
                latest(core, source, &pid, &mc_version, &stype)?
            }
        }
    };
    let fname = safe_jar(&info.filename)?;
    let key = format!("{source}:{pid}");
    visited.insert(key.clone());
    let pdir = sdir.join(content_folder(&stype));
    fs::create_dir_all(&pdir)?;
    let was_disabled = {
        let lock = core.server_lock(&sname);
        let _g = lock.lock();
        let mt = read_meta(sdir)?;
        match mt.plugins.get(&key) {
            Some(old) => pdir
                .join(format!("{}.disabled", base_name(&old.file)))
                .exists(),
            None => false,
        }
    };
    let dest_name = if was_disabled {
        format!("{fname}.disabled")
    } else {
        fname.clone()
    };
    let dest_file = pdir.join(&dest_name);
    let (old_meta, mut backups) = {
        let lock = core.server_lock(&sname);
        let _g = lock.lock();
        let mt = read_meta(sdir)?;
        let om = mt.plugins.get(&key).cloned();
        let bk = om
            .as_ref()
            .map(|o| backups_vec(&o.extra))
            .unwrap_or_default();
        (om, bk)
    };
    // Keep the jar that is about to be replaced so the update can be rolled back.
    let mut added_backup = false;
    if let Some(old) = &old_meta {
        let old_base = base_name(&old.file);
        let changed = old.version_id != info.version_id || old.file != fname;
        if changed {
            let disabled_src = pdir.join(format!("{old_base}.disabled"));
            let src = if disabled_src.is_file() {
                disabled_src
            } else {
                pdir.join(&old_base)
            };
            if let Some(entry) =
                save_plugin_backup(sdir, &src, &old_base, &old.version, &old.version_id)
            {
                backups.push(entry);
                added_backup = true;
            }
        }
    }
    trim_backups(sdir, &mut backups);
    if let Err(e) = core.download(
        &info.url,
        &dest_file,
        Some(info.algo.as_str()),
        info.hash.as_deref(),
    ) {
        if added_backup {
            if let Some(last) = backups.pop() {
                if let Some(f) = last.get("file").and_then(|v| v.as_str()) {
                    if let Ok(name) = safe_jar(f) {
                        let _ = fs::remove_file(old_dir(sdir).join(name));
                    }
                }
            }
        }
        return Err(e);
    }
    let mut title = match &old_meta {
        Some(old) => old.title.clone(),
        None => clean_text(&extra_string(extra, "title"), 80),
    };
    let mut icon = old_meta
        .as_ref()
        .map(|o| o.icon.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| clean_icon(&extra_string(extra, "icon")));
    let author = old_meta
        .as_ref()
        .map(|o| o.author.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| clean_text(&extra_string(extra, "author"), 40));
    if title.is_empty() || (source == "modrinth" && icon.is_empty()) {
        let (ptitle, picon) = if source == "modrinth" {
            modrinth_project(core, &pid)
        } else {
            (pid.clone(), String::new())
        };
        if title.is_empty() {
            title = ptitle;
        }
        if icon.is_empty() {
            icon = picon;
        }
    }
    {
        let lock = core.server_lock(&sname);
        let _g = lock.lock();
        let mut meta = read_meta(sdir)?;
        if let Some(old) = meta.plugins.get(&key).cloned() {
            let old_base = base_name(&old.file);
            for v in [old_base.clone(), format!("{old_base}.disabled")] {
                if v != dest_name {
                    let p_old = pdir.join(&v);
                    if !is_symlink(&p_old) {
                        let _ = fs::remove_file(&p_old);
                    }
                }
            }
        }
        let mut new_extra = Map::new();
        if !backups.is_empty() {
            new_extra.insert("backups".to_string(), Value::Array(backups.clone()));
        }
        meta.plugins.insert(
            key.clone(),
            PluginMeta {
                source: source.to_string(),
                id: pid.clone(),
                title: title.clone(),
                file: fname.clone(),
                icon: icon.clone(),
                author: author.clone(),
                url: project_url(source, &pid, &author),
                version: truncate_chars(&clean_text(&info.version, 40), 40),
                version_id: truncate_chars(&clean_text(&info.version_id, 64), 64),
                pinned: old_meta.as_ref().map(|o| o.pinned).unwrap_or(false),
                extra: new_extra,
            },
        );
        write_meta(sdir, &meta)?;
    }
    let mut notes: Vec<String> = Vec::new();
    if source == "modrinth" {
        // Install required dependencies too (recursively), pinning the exact version when
        // Modrinth provides one and otherwise picking the latest compatible version.
        for dep in &info.deps {
            let (dep_pid, dep_info) = if let Some(vid) = &dep.version_id {
                match modrinth_version(core, vid, &mc_version, &stype) {
                    Ok((dep_pid, dep_info)) => (dep_pid, Some(dep_info)),
                    Err(e) => {
                        if let Some(dep_pid) = &dep.project_id {
                            (dep_pid.clone(), None)
                        } else {
                            notes.push(format!("could not install dependency: {e}"));
                            continue;
                        }
                    }
                }
            } else if let Some(dep_pid) = &dep.project_id {
                (dep_pid.clone(), None)
            } else {
                continue;
            };
            let dep_key = format!("modrinth:{dep_pid}");
            if visited.contains(&dep_key) {
                continue;
            }
            let already = {
                let lock = core.server_lock(&sname);
                let _g = lock.lock();
                read_meta(sdir)?.plugins.contains_key(&dep_key)
            };
            if already {
                continue;
            }
            visited.insert(dep_key.clone());
            match install_plugin_inner(core, sdir, "modrinth", &dep_pid, None, dep_info, visited) {
                Ok(r) => {
                    let t = r
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&dep_pid)
                        .to_string();
                    notes.push(format!("dependency installed: {t}"));
                    if let Some(child_notes) = r.get("notes").and_then(|v| v.as_array()) {
                        for n in child_notes {
                            if let Some(s) = n.as_str() {
                                notes.push(s.to_string());
                            }
                        }
                    }
                }
                Err(e) => notes.push(format!("could not install dependency {dep_pid}: {e}")),
            }
        }
    }
    Ok(json!({
        "title": title,
        "version": info.version,
        "file": fname,
        "notes": notes,
    }))
}

pub fn update_plugins(
    core: &Core,
    sdir: &Path,
    files: Option<HashSet<String>>,
) -> ApiResult<Vec<Value>> {
    let sname = sdir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let meta = {
        let lock = core.server_lock(&sname);
        let _g = lock.lock();
        read_meta(sdir)?
    };
    let mc = meta.mc_version.clone();
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    let targets: Vec<PluginMeta> = meta
        .plugins
        .values()
        .filter(|p| {
            // Pinned content is skipped by "Update all"; updating an explicit file still works.
            p.source != "local"
                && match &files {
                    Some(f) => f.contains(&p.file),
                    None => !p.pinned,
                }
        })
        .cloned()
        .collect();
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let checked = parallel_map(&targets, |p| {
        let res = latest(core, &p.source, &p.id, &mc, &stype);
        (p.clone(), res)
    });
    let mut results = Vec::new();
    for (p, res) in checked {
        let info = match res {
            Ok(info) => info,
            Err(e) => {
                results.push(json!({
                    "title": p.title,
                    "status": format!("error: {e}"),
                    "version": p.version,
                }));
                continue;
            }
        };
        if info.version_id == p.version_id && plugin_path(sdir, &p.file).is_some() {
            results.push(json!({
                "title": p.title,
                "status": "already up to date",
                "version": p.version,
            }));
            continue;
        }
        match install_plugin(core, sdir, &p.source, &p.id, None, Some(info)) {
            Ok(r) => results.push(json!({
                "title": p.title,
                "status": "updated",
                "version": r.get("version").cloned().unwrap_or(Value::Null),
            })),
            Err(e) => results.push(json!({
                "title": p.title,
                "status": format!("error: {e}"),
                "version": p.version,
            })),
        }
    }
    Ok(results)
}

pub fn check_updates(core: &Core, sdir: &Path) -> ApiResult<Map<String, Value>> {
    let sname = sdir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let meta = {
        let lock = core.server_lock(&sname);
        let _g = lock.lock();
        read_meta(sdir)?
    };
    let items: Vec<PluginMeta> = meta
        .plugins
        .values()
        .filter(|p| p.source != "local")
        .cloned()
        .collect();
    if items.is_empty() {
        return Ok(Map::new());
    }
    let mc = meta.mc_version.clone();
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    let results = parallel_map(&items, |p| {
        let val = match latest(core, &p.source, &p.id, &mc, &stype) {
            Ok(info) => json!({
                "latest": info.version,
                "update": info.version_id != p.version_id,
                "pinned": p.pinned,
            }),
            Err(e) => json!({ "error": e.to_string(), "pinned": p.pinned }),
        };
        (p.file.clone(), val)
    });
    let mut out = Map::new();
    for (file, v) in results {
        out.insert(file, v);
    }
    Ok(out)
}

pub fn list_plugins(core: &Core, sdir: &Path) -> ApiResult<Value> {
    let sname = sdir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let meta = {
        let lock = core.server_lock(&sname);
        let _g = lock.lock();
        read_meta(sdir)?
    };
    let pdir = content_path(sdir);
    fs::create_dir_all(&pdir)?;
    let by_file: HashMap<String, PluginMeta> = meta
        .plugins
        .values()
        .map(|p| (p.file.clone(), p.clone()))
        .collect();
    // key: plugin file name without ".disabled" -> (actual file name, enabled)
    let mut found: HashMap<String, (String, bool)> = HashMap::new();
    if let Ok(rd) = fs::read_dir(&pdir) {
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            let n = entry.file_name().to_string_lossy().to_string();
            let nl = n.to_lowercase();
            if nl.ends_with(".jar") {
                found.insert(n.clone(), (n.clone(), true));
            } else if nl.ends_with(".jar.disabled") {
                let base = n[..n.len() - ".disabled".len()].to_string();
                found.entry(base).or_insert((n.clone(), false));
            }
        }
    }
    let mut keys: Vec<String> = found.keys().cloned().collect();
    keys.sort_by_key(|k| k.to_lowercase());
    let mut out = Vec::new();
    for name in keys {
        let (actual, enabled) = found.get(&name).unwrap();
        let p = by_file.get(&name);
        let size = fs::symlink_metadata(pdir.join(actual))
            .map(|m| m.len())
            .unwrap_or(0);
        let stem = Path::new(&name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| name.clone());
        out.push(json!({
            "file": name,
            "enabled": enabled,
            "size": size,
            "title": p.map(|x| x.title.clone()).unwrap_or(stem),
            "version": p.map(|x| x.version.clone()).unwrap_or_default(),
            "source": p.map(|x| if x.source.is_empty() { "manual".to_string() } else { x.source.clone() }).unwrap_or_else(|| "manual".to_string()),
            "id": p.map(|x| x.id.clone()).unwrap_or_default(),
            "icon": p.map(|x| x.icon.clone()).unwrap_or_default(),
            "author": p.map(|x| x.author.clone()).unwrap_or_default(),
            "url": p.map(|x| x.url.clone()).unwrap_or_default(),
            "pinned": p.map(|x| x.pinned).unwrap_or(false),
        }));
    }
    Ok(json!({ "plugins": out }))
}

pub fn toggle_plugin(sd: &Path, file: &str) -> ApiResult<bool> {
    let f = safe_jar(file)?;
    let stype = server_type_of(sd);
    let pdir = sd.join(content_folder(&stype));
    let on = pdir.join(&f);
    let off = pdir.join(format!("{f}.disabled"));
    if is_symlink(&on) || is_symlink(&off) {
        return Err(ApiError::new("Refusing to operate on a symbolic link."));
    }
    if on.exists() {
        fs::rename(&on, &off)?;
        return Ok(false);
    }
    if off.exists() {
        fs::rename(&off, &on)?;
        return Ok(true);
    }
    Err(ApiError::not_found(format!(
        "{} not found.",
        noun_title(&stype)
    )))
}

pub fn remove_plugin(core: &Core, sd: &Path, file: &str) -> ApiResult<()> {
    let f = safe_jar(file)?;
    let sname = sd
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let pdir = content_path(sd);
    core.safety_backup(&sname, sd, backup_tag(sd))?;
    for p in [pdir.join(&f), pdir.join(format!("{f}.disabled"))] {
        if !is_symlink(&p) {
            match fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    let lock = core.server_lock(&sname);
    let _g = lock.lock();
    let mut mt = read_meta(sd)?;
    let mut orphan_backups: Vec<Value> = Vec::new();
    mt.plugins.retain(|_, v| {
        if v.file == f {
            orphan_backups.extend(backups_vec(&v.extra));
            false
        } else {
            true
        }
    });
    for b in orphan_backups {
        if let Some(name) = b.get("file").and_then(|v| v.as_str()) {
            if let Ok(name) = safe_jar(name) {
                let p = old_dir(sd).join(name);
                if p.is_file() && !is_symlink(&p) {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }
    write_meta(sd, &mt)
}

pub fn upload_plugin(core: &Core, sd: &Path, filename: &str, data: &[u8]) -> ApiResult<Value> {
    let f = safe_jar(filename)?;
    if data.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(ApiError::with_code("Request body too large.", 413));
    }
    let sname = sd
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let pdir = content_path(sd);
    fs::create_dir_all(&pdir)?;
    let dest = pdir.join(&f);
    let disabled = pdir.join(format!("{f}.disabled"));
    if is_symlink(&disabled) || is_symlink(&dest) {
        return Err(ApiError::new("Refusing to operate on a symbolic link."));
    }
    // Back up the current jar (and its rollback list) before replacing it.
    let (old_local, mut backups) = {
        let lock = core.server_lock(&sname);
        let _g = lock.lock();
        let mt = read_meta(sd)?;
        let old = mt
            .plugins
            .values()
            .find(|p| p.file.to_lowercase() == f.to_lowercase())
            .cloned();
        let bk = old
            .as_ref()
            .map(|o| backups_vec(&o.extra))
            .unwrap_or_default();
        (old, bk)
    };
    let old_base = f.clone();
    let src = if pdir.join(format!("{old_base}.disabled")).is_file() {
        pdir.join(format!("{old_base}.disabled"))
    } else {
        pdir.join(&old_base)
    };
    if src.is_file() {
        let old_md = fs::read(&src).ok();
        if old_md.as_deref() != Some(data) {
            if let Some(entry) = save_plugin_backup(
                sd,
                &src,
                &old_base,
                old_local.as_ref().map(|o| o.version.as_str()).unwrap_or(""),
                old_local
                    .as_ref()
                    .map(|o| o.version_id.as_str())
                    .unwrap_or(""),
            ) {
                backups.push(entry);
            }
        }
    }
    trim_backups(sd, &mut backups);
    core.safety_backup(&sname, sd, backup_tag(sd))?;
    crate::util::atomic_write_bytes(&dest, data)?;
    if !is_symlink(&disabled) {
        let _ = fs::remove_file(&disabled);
    }
    let lock = core.server_lock(&sname);
    let _g = lock.lock();
    let mut mt = read_meta(sd)?;
    mt.plugins
        .retain(|_, v| v.file.to_lowercase() != f.to_lowercase());
    let stem = Path::new(&f)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| f.clone());
    let mut extra_map = Map::new();
    if !backups.is_empty() {
        extra_map.insert("backups".to_string(), Value::Array(backups));
    }
    mt.plugins.insert(
        format!("local:{f}"),
        PluginMeta {
            source: "local".to_string(),
            id: f.clone(),
            title: stem,
            file: f.clone(),
            icon: String::new(),
            author: String::new(),
            url: String::new(),
            version: String::new(),
            version_id: String::new(),
            pinned: false,
            extra: extra_map,
        },
    );
    write_meta(sd, &mt)?;
    Ok(json!({ "ok": true }))
}

fn meta_lock_read(core: &Core, sdir: &Path) -> ApiResult<crate::paths::Meta> {
    let sname = sdir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let lock = core.server_lock(&sname);
    let _g = lock.lock();
    read_meta(sdir)
}

/// List of previous jar versions kept for a plugin (newest last).
pub fn plugin_rollbacks(core: &Core, sdir: &Path, file: &str) -> ApiResult<Value> {
    let f = safe_jar(file)?;
    let meta = meta_lock_read(core, sdir)?;
    let mut out = Vec::new();
    if let Some((_, p)) = find_meta_by_file(&meta, &f) {
        let od = old_dir(sdir);
        for b in backups_vec(&p.extra) {
            let stored = b.get("file").and_then(|v| v.as_str()).unwrap_or("");
            let Ok(stored_name) = safe_jar(stored) else {
                continue;
            };
            let path = od.join(&stored_name);
            if !path.is_file() || is_symlink(&path) {
                continue;
            }
            let saved_at = b.get("saved_at").and_then(|v| v.as_i64()).unwrap_or(0);
            out.push(json!({
                "file": stored_name,
                "orig": b.get("orig").and_then(|v| v.as_str()).unwrap_or(""),
                "version": b.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                "version_id": b.get("version_id").and_then(|v| v.as_str()).unwrap_or(""),
                "size": b.get("size").and_then(|v| v.as_i64()).unwrap_or(0),
                "saved_at": saved_at,
                "date": crate::util::local_strftime(saved_at, "%d/%m/%Y %H:%M"),
            }));
        }
    }
    Ok(json!({ "backups": out }))
}

/// Restores a previous jar version saved before an update.
pub fn rollback_plugin(
    core: &Core,
    sdir: &Path,
    file: &str,
    backup_file: &str,
) -> ApiResult<Value> {
    let f = safe_jar(file)?;
    let bf = safe_jar(backup_file)?;
    let sname = sdir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let pdir = content_path(sdir);
    let od = old_dir(sdir);
    let old_path = od.join(&bf);
    if !old_path.is_file() || is_symlink(&old_path) {
        return Err(ApiError::not_found("Previous version not found."));
    }
    let lock = core.server_lock(&sname);
    let _g = lock.lock();
    let mut mt = read_meta(sdir)?;
    let key = {
        let (k, _) = find_meta_by_file(&mt, &f).ok_or_else(|| {
            ApiError::not_found(format!("{} not found.", noun_title(&server_type_of(sdir))))
        })?;
        k.clone()
    };
    let pmeta = mt.plugins.get(&key).cloned().unwrap();
    let mut backups = backups_vec(&pmeta.extra);
    let idx = backups
        .iter()
        .position(|b| b.get("file").and_then(|v| v.as_str()) == Some(bf.as_str()))
        .ok_or_else(|| ApiError::not_found("Previous version not found."))?;
    let entry = backups.remove(idx);
    let orig_raw = entry
        .get("orig")
        .and_then(|v| v.as_str())
        .unwrap_or(&pmeta.file);
    let orig = safe_jar(orig_raw).unwrap_or_else(|_| base_name(&pmeta.file));
    let version = entry
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let version_id = entry
        .get("version_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let old_base = base_name(&pmeta.file);
    let was_disabled = pdir.join(format!("{old_base}.disabled")).exists();
    let dest_name = if was_disabled {
        format!("{orig}.disabled")
    } else {
        orig.clone()
    };
    let data = fs::read(&old_path)?;
    let dest = pdir.join(&dest_name);
    if is_symlink(&dest) {
        return Err(ApiError::new("Refusing to operate on a symbolic link."));
    }
    core.safety_backup(&sname, sdir, backup_tag(sdir))?;
    crate::util::atomic_write_bytes(&dest, &data)?;
    for v in [old_base.clone(), format!("{old_base}.disabled")] {
        if v != dest_name {
            let p_old = pdir.join(&v);
            if p_old.is_file() && !is_symlink(&p_old) {
                let _ = fs::remove_file(&p_old);
            }
        }
    }
    if let Some(pm) = mt.plugins.get_mut(&key) {
        pm.file = orig.clone();
        pm.version = version.clone();
        pm.version_id = version_id;
        if backups.is_empty() {
            pm.extra.remove("backups");
        } else {
            pm.extra
                .insert("backups".to_string(), Value::Array(backups));
        }
    }
    write_meta(sdir, &mt)?;
    let _ = fs::remove_file(&old_path);
    Ok(json!({ "ok": true, "title": pmeta.title, "version": version }))
}

/// Fetches the changelog of the installed version of a plugin.
pub fn plugin_changelog(core: &Core, sdir: &Path, file: &str) -> ApiResult<Value> {
    let f = safe_jar(file)?;
    let meta = meta_lock_read(core, sdir)?;
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    let noun = noun(&stype);
    let (_, p) = find_meta_by_file(&meta, &f).ok_or_else(|| {
        ApiError::new(format!(
            "This {noun} has no changelog source (manually uploaded)."
        ))
    })?;
    let (changelog, date) = if p.source == "modrinth" {
        let vid = safe_id(p.version_id.trim())?;
        let url = format!("https://api.modrinth.com/v2/version/{}", urlencoding(&vid));
        let d = core.http_get_json(&url, 30)?;
        (
            d.get("changelog")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            d.get("date_published")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(&clean_text(s, 10), 10))
                .unwrap_or_default(),
        )
    } else if p.source == "hangar" {
        if p.version_id.trim().is_empty() {
            return Err(ApiError::new(format!(
                "No version information for this {noun}."
            )));
        }
        let url = format!(
            "https://hangar.papermc.io/api/v1/projects/{}/versions/{}",
            urlencoding(&safe_id(&p.id)?),
            urlencoding(&clean_text(&p.version_id, 64))
        );
        let d = core.http_get_json(&url, 30)?;
        (
            d.get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            d.get("createdAt")
                .and_then(|v| v.as_str())
                .map(|s| truncate_chars(&clean_text(s, 10), 10))
                .unwrap_or_default(),
        )
    } else {
        return Err(ApiError::new(format!(
            "This {noun} has no changelog source."
        )));
    };
    let cleaned = clean_multiline(&changelog, 8000);
    Ok(json!({
        "title": p.title,
        "version": p.version,
        "source": p.source,
        "changelog": if cleaned.is_empty() { "No changelog was published for this version." } else { &cleaned },
        "date": date,
        "url": p.url,
    }))
}

/// Reads the plugin name from plugin.yml / paper-plugin.yml inside the jar.
fn jar_plugin_name(jar: &Path) -> Option<String> {
    let file = File::open(jar).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    for candidate in ["plugin.yml", "paper-plugin.yml"] {
        if let Ok(f) = archive.by_name(candidate) {
            let mut txt = String::new();
            let _ = f.take(128 * 1024).read_to_string(&mut txt);
            for line in txt.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("name:") {
                    let v = rest.trim().trim_matches(|c| c == '"' || c == '\'').trim();
                    if !v.is_empty() {
                        return Some(truncate_chars(v, 60));
                    }
                }
            }
        }
    }
    None
}

/// Finds the data/config folder of a plugin under plugins/.
pub fn plugin_config_folder(core: &Core, sdir: &Path, file: &str) -> ApiResult<Value> {
    let f = safe_jar(file)?;
    let stype = server_type_of(sdir);
    if is_modded(&stype) {
        // Mods usually keep their settings in the shared config/ folder at the server root.
        let found = if sdir.join("config").is_dir() {
            "config".to_string()
        } else {
            String::new()
        };
        return Ok(json!({ "folder": found }));
    }
    let pdir = sdir.join("plugins");
    let mut names: Vec<String> = Vec::new();
    if let Some(jar) = plugin_path(sdir, &f) {
        if let Some(n) = jar_plugin_name(&jar) {
            names.push(n);
        }
        let fname = jar
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| f.clone());
        let base = base_name(&fname);
        let stem = Path::new(&base)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| base.clone());
        names.push(stem.clone());
        // Strip common trailing version tokens (e.g. "EssentialsX-2.20.1" -> "EssentialsX").
        if let Some((head, _)) = stem.rsplit_once('-') {
            if !head.is_empty() {
                names.push(head.to_string());
            }
        }
        if let Ok(p) = meta_lock_read(core, sdir) {
            if let Some((_, pm)) = find_meta_by_file(&p, &f) {
                if !pm.title.trim().is_empty() {
                    names.push(pm.title.trim().to_string());
                }
            }
        }
    }
    let mut found = String::new();
    if let Ok(rd) = fs::read_dir(&pdir) {
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let dir_name = e.file_name().to_string_lossy().to_string();
            if dir_name.starts_with('.') {
                continue;
            }
            let low = dir_name.to_lowercase();
            if names
                .iter()
                .any(|n| !n.is_empty() && n.to_lowercase() == low)
            {
                found = format!("plugins/{dir_name}");
                break;
            }
        }
    }
    Ok(json!({ "folder": found }))
}

/// Pins or unpins an installed mod/plugin so "Update all" leaves it alone.
pub fn set_pinned(core: &Core, sdir: &Path, file: &str, pinned: bool) -> ApiResult<bool> {
    let f = safe_jar(file)?;
    let sname = sdir
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let lock = core.server_lock(&sname);
    let _g = lock.lock();
    let mut mt = read_meta(sdir)?;
    let key = find_meta_by_file(&mt, &f)
        .map(|(k, _)| k.clone())
        .ok_or_else(|| {
            ApiError::not_found(format!("{} not found.", noun_title(&server_type_of(sdir))))
        })?;
    if let Some(p) = mt.plugins.get_mut(&key) {
        p.pinned = pinned;
    }
    write_meta(sdir, &mt)?;
    Ok(pinned)
}

/// Lists the required Modrinth dependencies (recursively) of a project/version before installing.
pub fn preview_dependencies(
    core: &Core,
    sdir: &Path,
    source: &str,
    pid: &str,
    version_id: Option<&str>,
    channel: Option<&str>,
) -> ApiResult<Value> {
    if source != "modrinth" && source != "hangar" {
        return Err(ApiError::new("Unknown source."));
    }
    let pid = safe_id(pid)?;
    let meta = meta_lock_read(core, sdir)?;
    let mc = meta.mc_version.clone();
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    if source == "hangar" {
        if !hangar_allowed(&stype) {
            return Err(hangar_rejected());
        }
        return Ok(json!({ "dependencies": [] }));
    }
    let root = match version_id.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(vid) => {
            let vid = sanitize_version_ref(vid)?;
            let (vpid, info) = modrinth_version(core, &vid, &mc, &stype)?;
            if vpid != pid {
                return Err(ApiError::new(
                    "This version does not belong to the selected project.",
                ));
            }
            info
        }
        None => modrinth_latest_channel(core, &pid, &mc, &stype, channel.unwrap_or("release"))?,
    };
    let mut out: Vec<Value> = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(pid.clone());
    let mut queue: Vec<ModDep> = root.deps.clone();
    let mut qi = 0usize;
    while qi < queue.len() && out.len() < 50 {
        let dep = queue[qi].clone();
        qi += 1;
        let (dep_pid, resolved) = if let Some(vid) = &dep.version_id {
            match modrinth_version(core, vid, &mc, &stype) {
                Ok((dp, inf)) => (dp, Some(inf)),
                Err(_) => match &dep.project_id {
                    Some(dp) => (dp.clone(), None),
                    None => continue,
                },
            }
        } else if let Some(dp) = &dep.project_id {
            (dp.clone(), None)
        } else {
            continue;
        };
        if !visited.insert(dep_pid.clone()) {
            continue;
        }
        let info = match resolved {
            Some(i) => i,
            None => match modrinth_latest_channel(core, &dep_pid, &mc, &stype, "release") {
                Ok(i) => i,
                Err(_) => match modrinth_latest_channel(core, &dep_pid, &mc, &stype, "alpha") {
                    Ok(i) => i,
                    Err(_) => continue,
                },
            },
        };
        for child in &info.deps {
            queue.push(child.clone());
        }
        let key = format!("modrinth:{dep_pid}");
        let installed_entry = meta.plugins.get(&key);
        let (title, _) = modrinth_project(core, &dep_pid);
        out.push(json!({
            "project_id": dep_pid,
            "version_id": info.version_id,
            "version": info.version,
            "title": title,
            "installed": installed_entry.is_some(),
            "installed_version": installed_entry.map(|p| p.version.clone()).unwrap_or_default(),
        }));
    }
    Ok(json!({ "dependencies": out }))
}

/// Allowed external links from the UI (EULA and project pages).
pub fn is_allowed_link(url: &str) -> bool {
    if url == "https://aka.ms/MinecraftEULA" {
        return true;
    }
    if let Some(c) = URL_MODRINTH_RE.captures(url) {
        let slug = c.get(1).map(|m| m.as_str()).unwrap_or("");
        return slug != "." && slug != "..";
    }
    if let Some(c) = URL_HANGAR_RE.captures(url) {
        let a = c.get(1).map(|m| m.as_str()).unwrap_or("");
        let b = c.get(2).map(|m| m.as_str()).unwrap_or("");
        return a != "." && a != ".." && b != "." && b != "..";
    }
    if URL_PROJECT_RE.is_match(url) {
        return !url.split('/').any(|s| s == "." || s == "..");
    }
    false
}
