//! Support for the different Minecraft server software CraftDock can manage:
//! Paper, Purpur, Fabric, Forge, NeoForge, Quilt and Vanilla.
//! Handles version lists, installers and launch arguments.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::Instant;

use regex::Regex;
use serde_json::{json, Value};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::util::{is_symlink, quote_uri as quote, VERSIONS_CACHE_TTL_SECS, VER_RE};

pub const SERVER_TYPES: [&str; 7] = [
    "paper", "purpur", "fabric", "forge", "neoforge", "quilt", "vanilla",
];

static PLAIN_VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d+\.\d+(\.\d+)?$").unwrap());
static XML_VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<version>([^<]+)</version>").unwrap());

/// True for server types that load content from `mods/` instead of `plugins/`.
pub fn is_modded(stype: &str) -> bool {
    matches!(stype, "fabric" | "forge" | "neoforge" | "quilt")
}

/// Folder inside the server directory that holds installed content.
pub fn content_folder(stype: &str) -> &'static str {
    if is_modded(stype) {
        "mods"
    } else {
        "plugins"
    }
}

/// Modrinth loader names compatible with `stype` for Minecraft version `mc`.
/// Legacy NeoForge 1.20.1 mods are published under the `forge` loader on Modrinth.
pub fn mod_loaders(stype: &str, mc: &str) -> Vec<&'static str> {
    match stype {
        "fabric" => vec!["fabric"],
        "quilt" => vec!["quilt"],
        "forge" => vec!["forge"],
        "neoforge" => {
            if mc == "1.20.1" {
                vec!["neoforge", "forge"]
            } else {
                vec!["neoforge"]
            }
        }
        _ => Vec::new(),
    }
}

pub fn normalize_type(v: &str) -> ApiResult<String> {
    let t = v.trim().to_ascii_lowercase();
    if SERVER_TYPES.contains(&t.as_str()) {
        Ok(t)
    } else {
        Err(ApiError::new("Unsupported server type."))
    }
}

pub fn type_label(stype: &str) -> &'static str {
    match stype {
        "purpur" => "Purpur",
        "fabric" => "Fabric",
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        "quilt" => "Quilt",
        "vanilla" => "Vanilla",
        _ => "Paper",
    }
}

pub fn server_types_meta() -> Value {
    let mut types = Vec::new();
    for t in SERVER_TYPES {
        types.push(json!({
            "id": t,
            "label": type_label(t),
            "modded": is_modded(t),
            "installer": matches!(t, "fabric" | "forge" | "neoforge" | "quilt"),
        }));
    }
    json!({ "types": types })
}

// ------------------------------------------------------------------ version cache

fn cache_snapshot(core: &Core, key: &str, allow_stale: bool) -> Option<Vec<String>> {
    let cache = core.versions.lock().unwrap();
    let entry = cache.get(key)?;
    let data = entry.data.as_ref()?;
    if !allow_stale {
        let ts = entry.fetched_at?;
        if ts.elapsed().as_secs() >= VERSIONS_CACHE_TTL_SECS {
            return None;
        }
    }
    Some(data.clone())
}

fn cached_versions(
    core: &Core,
    key: &str,
    force: bool,
    fetch: impl FnOnce() -> ApiResult<Vec<String>>,
) -> ApiResult<Vec<String>> {
    if !force {
        if let Some(data) = cache_snapshot(core, key, false) {
            return Ok(data);
        }
    }
    match fetch() {
        Ok(vers) => {
            let mut cache = core.versions.lock().unwrap();
            let entry = cache
                .entry(key.to_string())
                .or_insert_with(|| crate::core::VersionCache {
                    fetched_at: None,
                    data: None,
                });
            entry.data = Some(vers.clone());
            entry.fetched_at = Some(Instant::now());
            Ok(vers)
        }
        Err(e) => {
            if let Some(stale) = cache_snapshot(core, key, true) {
                return Ok(stale);
            }
            Err(e)
        }
    }
}

// ------------------------------------------------------------------ version lists

fn collect_versions(d: &Value) -> Option<Vec<String>> {
    let versions = d.get("versions")?;
    let mut out = Vec::new();
    match versions {
        Value::Object(groups) => {
            for (_, group) in groups {
                if let Some(arr) = group.as_array() {
                    for v in arr {
                        if let Some(s) = v.as_str() {
                            out.push(s.to_string());
                        }
                    }
                }
            }
            Some(out)
        }
        Value::Array(items) => {
            for v in items {
                if let Some(s) = v.as_str() {
                    out.push(s.to_string());
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn ver_key(v: &str) -> Vec<i64> {
    v.split(['.', '-', '_'])
        .map(|part| {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<i64>().unwrap_or(-1)
        })
        .collect()
}

fn clean_versions(mut vers: Vec<String>, plain: bool) -> Vec<String> {
    vers.retain(|v| {
        if plain {
            PLAIN_VERSION_RE.is_match(v)
        } else {
            VER_RE.is_match(v)
        }
    });
    vers.sort_by(|a, b| ver_key(b).cmp(&ver_key(a)).then_with(|| b.cmp(a)));
    vers.dedup();
    vers
}

fn paper_like_versions(core: &Core, project: &str, force: bool) -> ApiResult<Vec<String>> {
    let plain = project == "paper";
    cached_versions(core, project, force, || {
        let label = type_label(project);
        let v3_url = format!("https://fill.papermc.io/v3/projects/{project}");
        (|| {
            let d3 = core.http_get_json(&v3_url, 30)?;
            if let Some(raw) = collect_versions(&d3) {
                return Ok(clean_versions(raw, plain));
            }
            Err(ApiError::internal(format!(
                "Unexpected response from the {label} API."
            )))
        })()
        .or_else(|_| {
            let v2_url = format!("https://api.papermc.io/v2/projects/{project}");
            let d2 = core.http_get_json(&v2_url, 30)?;
            let raw = collect_versions(&d2).ok_or_else(|| {
                ApiError::internal(format!("Unexpected response from the {label} API."))
            })?;
            Ok(clean_versions(raw, plain))
        })
    })
}

fn fetch_purpur_versions(core: &Core) -> ApiResult<Vec<String>> {
    let d = core.http_get_json("https://api.purpurmc.org/v2/purpur", 30)?;
    let arr = d
        .get("versions")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::internal("Unexpected response from the Purpur API."))?;
    let raw: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    Ok(clean_versions(raw, true))
}

fn fetch_fabric_versions(core: &Core) -> ApiResult<Vec<String>> {
    let d = core.http_get_json("https://meta.fabricmc.net/v2/versions/game", 30)?;
    let arr = d
        .as_array()
        .ok_or_else(|| ApiError::internal("Unexpected response from the Fabric API."))?;
    let mut raw = Vec::new();
    for it in arr {
        let stable = it.get("stable").and_then(|s| s.as_bool()).unwrap_or(false);
        if !stable {
            continue;
        }
        if let Some(v) = it.get("version").and_then(|v| v.as_str()) {
            raw.push(v.to_string());
        }
    }
    Ok(clean_versions(raw, true))
}

fn fetch_vanilla_versions(core: &Core) -> ApiResult<Vec<String>> {
    let d = core.http_get_json(
        "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        30,
    )?;
    let arr = d
        .get("versions")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::internal("Unexpected response from the Mojang API."))?;
    let mut raw = Vec::new();
    for it in arr {
        if it.get("type").and_then(|t| t.as_str()) != Some("release") {
            continue;
        }
        if let Some(v) = it.get("id").and_then(|v| v.as_str()) {
            raw.push(v.to_string());
        }
    }
    let vers = clean_versions(raw, true);
    if vers.is_empty() {
        return Err(ApiError::internal(
            "Unexpected response from the Mojang API.",
        ));
    }
    Ok(vers)
}

fn fetch_quilt_versions(core: &Core) -> ApiResult<Vec<String>> {
    let d = core.http_get_json("https://meta.quiltmc.org/v3/versions/game", 30)?;
    let arr = d
        .as_array()
        .ok_or_else(|| ApiError::internal("Unexpected response from the Quilt API."))?;
    let mut raw = Vec::new();
    for it in arr {
        let stable = it.get("stable").and_then(|s| s.as_bool()).unwrap_or(true);
        if !stable {
            continue;
        }
        if let Some(v) = it.get("version").and_then(|v| v.as_str()) {
            raw.push(v.to_string());
        }
    }
    if raw.is_empty() {
        // Some API revisions omit the `stable` flag: fall back to every plain release.
        for it in arr {
            if let Some(v) = it.get("version").and_then(|v| v.as_str()) {
                raw.push(v.to_string());
            }
        }
    }
    let vers = clean_versions(raw, true);
    if vers.is_empty() {
        return Err(ApiError::internal(
            "Unexpected response from the Quilt API.",
        ));
    }
    Ok(vers)
}

fn fetch_forge_versions(core: &Core) -> ApiResult<Vec<String>> {
    let d = core.http_get_json(
        "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
        30,
    )?;
    let promos = d
        .get("promos")
        .and_then(|p| p.as_object())
        .ok_or_else(|| ApiError::internal("Unexpected response from the Forge API."))?;
    let raw: Vec<String> = promos
        .keys()
        .filter_map(|k| {
            k.strip_suffix("-recommended")
                .or_else(|| k.strip_suffix("-latest"))
                .map(|s| s.to_string())
        })
        .collect();
    Ok(clean_versions(raw, true))
}

/// Maps a NeoForge version like `21.4.123` to its Minecraft version (`1.21.4`).
pub fn neoforge_mc_from_version(v: &str) -> Option<String> {
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let major: u32 = parts[0].parse().ok()?;
    let minor: u32 = parts[1].parse().ok()?;
    let _patch: u32 = parts[2].parse().ok()?;
    if minor == 0 {
        Some(format!("1.{major}"))
    } else {
        Some(format!("1.{major}.{minor}"))
    }
}

fn neoforge_metadata(core: &Core, path: &str) -> ApiResult<String> {
    core.http_get_text(&format!("https://maven.neoforged.net/releases/{path}"), 30)
}

fn fetch_neoforge_versions(core: &Core) -> ApiResult<Vec<String>> {
    let mut raw = Vec::new();
    let mut ok_any = false;
    let mut last_err: Option<ApiError> = None;
    match neoforge_metadata(core, "net/neoforged/neoforge/maven-metadata.xml") {
        Ok(xml) => {
            ok_any = true;
            for cap in XML_VERSION_RE.captures_iter(&xml) {
                if let Some(mc) = neoforge_mc_from_version(&cap[1]) {
                    raw.push(mc);
                }
            }
        }
        Err(e) => last_err = Some(e),
    }
    match neoforge_metadata(core, "net/neoforged/forge/maven-metadata.xml") {
        Ok(xml) => {
            ok_any = true;
            for cap in XML_VERSION_RE.captures_iter(&xml) {
                if let Some(mc) = cap[1].split('-').next() {
                    if PLAIN_VERSION_RE.is_match(mc) {
                        raw.push(mc.to_string());
                    }
                }
            }
        }
        Err(e) => {
            if last_err.is_none() {
                last_err = Some(e);
            }
        }
    }
    if !ok_any {
        return Err(last_err
            .unwrap_or_else(|| ApiError::internal("Could not reach the NeoForge repository.")));
    }
    let vers = clean_versions(raw, true);
    if vers.is_empty() {
        return Err(ApiError::internal(
            "Unexpected response from the NeoForge repository.",
        ));
    }
    Ok(vers)
}

/// Fetches (and caches per server type) the Minecraft/game version list.
pub fn versions(core: &Core, stype: &str, force: bool) -> ApiResult<Vec<String>> {
    match normalize_type(stype)?.as_str() {
        "paper" => paper_like_versions(core, "paper", force),
        "purpur" => cached_versions(core, "purpur", force, || fetch_purpur_versions(core)),
        "fabric" => cached_versions(core, "fabric", force, || fetch_fabric_versions(core)),
        "forge" => cached_versions(core, "forge", force, || fetch_forge_versions(core)),
        "neoforge" => cached_versions(core, "neoforge", force, || fetch_neoforge_versions(core)),
        "quilt" => cached_versions(core, "quilt", force, || fetch_quilt_versions(core)),
        "vanilla" => cached_versions(core, "vanilla", force, || fetch_vanilla_versions(core)),
        _ => Err(ApiError::new("Unsupported server type.")),
    }
}

// ------------------------------------------------------------------ installers

fn json_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

fn download_v3(
    core: &Core,
    sdir: &Path,
    project: &str,
    dest_name: &str,
    mc: &str,
    b: &Value,
) -> ApiResult<Option<String>> {
    let dl = match b.get("downloads").and_then(|d| d.get("server:default")) {
        Some(d) if d.is_object() => d,
        _ => return Ok(None),
    };
    let url = match json_str(dl, "url") {
        Some(u) => u,
        None => return Ok(None),
    };
    let sha = dl
        .get("checksums")
        .and_then(|c| c.get("sha256"))
        .and_then(|x| x.as_str());
    let dest = sdir.join(dest_name);
    match core.download(url, &dest, Some("sha256"), sha) {
        Ok(()) => {}
        Err(e) => {
            // Network/HTTP failures fall back to the old API; validation/checksum failures propagate.
            if e.http_status.is_some() {
                return Ok(None);
            }
            return Err(e);
        }
    }
    let id = match b.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => return Ok(Some(format!("{} {mc}", type_label(project)))),
    };
    Ok(Some(format!("{} {mc} build {id}", type_label(project))))
}

fn install_paper_like(
    core: &Core,
    sdir: &Path,
    project: &str,
    dest_name: &str,
    mc: &str,
) -> ApiResult<String> {
    if !VER_RE.is_match(mc) {
        return Err(ApiError::new("Invalid Minecraft version."));
    }
    let label = type_label(project);
    let mc_q = quote(mc);
    let url =
        format!("https://fill.papermc.io/v3/projects/{project}/versions/{mc_q}/builds/latest");
    match core.http_get_json(&url, 30) {
        Ok(b) => {
            if let Some(msg) = download_v3(core, sdir, project, dest_name, mc, &b)? {
                return Ok(msg);
            }
        }
        Err(e) => match e.http_status {
            Some(st) if st != 0 && st != 404 && st != 410 => return Err(e),
            Some(_) => {} // 404/410/network: try the old API
            None => return Err(e),
        },
    }
    let url = format!("https://api.papermc.io/v2/projects/{project}/versions/{mc_q}/builds");
    let d = core.http_get_json(&url, 30).map_err(|e| {
        if e.http_status == Some(404) {
            ApiError::new(format!("{label} has no version {mc}."))
        } else {
            e
        }
    })?;
    let builds = d
        .get("builds")
        .and_then(|b| b.as_array())
        .ok_or_else(|| ApiError::internal(format!("Unexpected response from the {label} API.")))?;
    let build = builds
        .last()
        .ok_or_else(|| ApiError::new(format!("{label} has no builds for version {mc}.")))?;
    let build_num = match build.get("build") {
        Some(Value::String(s)) => s.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => {
            return Err(ApiError::internal(format!(
                "Unexpected response from the {label} API."
            )))
        }
    };
    let app = build
        .get("downloads")
        .and_then(|d| d.get("application"))
        .and_then(|a| a.as_object())
        .ok_or_else(|| ApiError::internal(format!("Unexpected response from the {label} API.")))?;
    let name = app
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::internal(format!("Unexpected response from the {label} API.")))?;
    let sha = app.get("sha256").and_then(|v| v.as_str());
    let dl_url = format!(
        "https://api.papermc.io/v2/projects/{project}/versions/{mc_q}/builds/{build_num}/downloads/{}",
        quote(name)
    );
    core.download(&dl_url, &sdir.join(dest_name), Some("sha256"), sha)?;
    Ok(format!("{label} {mc} build {build_num}"))
}

fn install_purpur(core: &Core, sdir: &Path, mc: &str) -> ApiResult<String> {
    if !VER_RE.is_match(mc) {
        return Err(ApiError::new("Invalid Minecraft version."));
    }
    let mc_q = quote(mc);
    let url = format!("https://api.purpurmc.org/v2/purpur/{mc_q}/latest");
    let d = core.http_get_json(&url, 30).map_err(|e| {
        if e.http_status == Some(404) {
            ApiError::new(format!("Purpur has no version {mc}."))
        } else {
            e
        }
    })?;
    let build = match d.get("build") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => {
            return Err(ApiError::internal(
                "Unexpected response from the Purpur API.",
            ))
        }
    };
    if build.is_empty() {
        return Err(ApiError::internal(
            "Unexpected response from the Purpur API.",
        ));
    }
    let dl = format!(
        "https://api.purpurmc.org/v2/purpur/{mc_q}/{}/download",
        quote(&build)
    );
    core.download(&dl, &sdir.join("server.jar"), None, None)?;
    Ok(format!("Purpur {mc} build {build}"))
}

fn run_installer(
    core: &Core,
    sdir: &Path,
    jar_name: &str,
    args: &[&str],
    mc: &str,
) -> ApiResult<()> {
    let java = crate::java::resolve_java_for(core, "", mc)?;
    let mut cmd = Command::new(&java);
    cmd.arg("-jar")
        .arg(jar_name)
        .args(args)
        .current_dir(sdir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| {
        ApiError::with_code(format!("Could not run the installer with Java: {e}"), 500)
    })?;
    if !out.status.success() {
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let tail: String = {
            let trimmed = combined.trim();
            let chars: Vec<char> = trimmed.chars().collect();
            let start = chars.len().saturating_sub(400);
            chars[start..].iter().collect()
        };
        let code = out
            .status
            .code()
            .map(|c| format!("exit code {c}"))
            .unwrap_or_else(|| "no exit code".to_string());
        return Err(ApiError::internal(format!(
            "Installer failed ({code}). {tail}"
        )));
    }
    Ok(())
}

fn pick_fabric_version(list: &Value, nested: Option<&str>) -> Option<String> {
    let arr = list.as_array()?;
    for want_stable in [true, false] {
        for it in arr {
            let obj = match nested {
                Some(k) => match it.get(k) {
                    Some(o) => o,
                    None => continue,
                },
                None => it,
            };
            let stable = obj.get("stable").and_then(|s| s.as_bool()).unwrap_or(false);
            if stable == want_stable {
                if let Some(v) = obj.get("version").and_then(|v| v.as_str()) {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn install_fabric(core: &Core, sdir: &Path, mc: &str) -> ApiResult<String> {
    if !VER_RE.is_match(mc) {
        return Err(ApiError::new("Invalid Minecraft version."));
    }
    let mc_q = quote(mc);
    let loaders = core
        .http_get_json(
            &format!("https://meta.fabricmc.net/v2/versions/loader/{mc_q}"),
            30,
        )
        .map_err(|e| {
            if e.http_status == Some(400) || e.http_status == Some(404) {
                ApiError::new(format!("Fabric has no version {mc}."))
            } else {
                e
            }
        })?;
    let loader = pick_fabric_version(&loaders, Some("loader"))
        .filter(|v| VER_RE.is_match(v))
        .ok_or_else(|| {
            if loaders.as_array().map(|a| a.is_empty()).unwrap_or(false) {
                ApiError::new(format!("Fabric has no version {mc}."))
            } else {
                ApiError::internal("Unexpected response from the Fabric API.")
            }
        })?;
    let installers = core.http_get_json("https://meta.fabricmc.net/v2/versions/installer", 30)?;
    let installer = pick_fabric_version(&installers, None)
        .filter(|v| VER_RE.is_match(v))
        .ok_or_else(|| ApiError::internal("Unexpected response from the Fabric API."))?;
    let jar_name = format!(".fabric-installer-{installer}.jar");
    let url = format!(
        "https://maven.fabricmc.net/net/fabricmc/fabric-installer/{}/fabric-installer-{}.jar",
        quote(&installer),
        quote(&installer)
    );
    let dest = sdir.join(&jar_name);
    let res = (|| -> ApiResult<String> {
        core.download(&url, &dest, None, None)?;
        run_installer(
            core,
            sdir,
            &jar_name,
            &[
                "server",
                "-mcversion",
                mc,
                "-loader",
                &loader,
                "-downloadMinecraft",
                "-dir",
                ".",
            ],
            mc,
        )?;
        if !sdir.join("fabric-server-launch.jar").is_file() {
            return Err(ApiError::internal(
                "Fabric installer finished but fabric-server-launch.jar was not created.",
            ));
        }
        Ok(format!("Fabric {mc} (loader {loader})"))
    })();
    let _ = fs::remove_file(&dest);
    res
}

fn install_forge(core: &Core, sdir: &Path, mc: &str) -> ApiResult<String> {
    if !VER_RE.is_match(mc) {
        return Err(ApiError::new("Invalid Minecraft version."));
    }
    let d = core.http_get_json(
        "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
        30,
    )?;
    let promos = d
        .get("promos")
        .and_then(|p| p.as_object())
        .ok_or_else(|| ApiError::internal("Unexpected response from the Forge API."))?;
    let forge = ["recommended", "latest"]
        .iter()
        .find_map(|k| {
            promos
                .get(&format!("{mc}-{k}"))
                .and_then(|v| v.as_str())
                .filter(|s| VER_RE.is_match(s))
                .map(|s| s.to_string())
        })
        .ok_or_else(|| ApiError::new(format!("Forge has no version {mc}.")))?;
    let joint = format!("{mc}-{forge}");
    let jar_name = format!(".forge-{joint}-installer.jar");
    let url = format!(
        "https://maven.minecraftforge.net/net/minecraftforge/forge/{}/forge-{}-installer.jar",
        quote(&joint),
        quote(&joint)
    );
    let dest = sdir.join(&jar_name);
    let res = (|| -> ApiResult<String> {
        core.download(&url, &dest, None, None)?;
        run_installer(core, sdir, &jar_name, &["--installServer"], mc)?;
        if launch_args(sdir, "forge", mc).is_err() {
            return Err(ApiError::internal(
                "Forge installer finished but no launch files were found.",
            ));
        }
        Ok(format!("Forge {joint}"))
    })();
    let _ = fs::remove_file(&dest);
    let _ = fs::remove_file(sdir.join(format!("{jar_name}.log")));
    res
}

fn install_neoforge(core: &Core, sdir: &Path, mc: &str) -> ApiResult<String> {
    if !VER_RE.is_match(mc) {
        return Err(ApiError::new("Invalid Minecraft version."));
    }
    let modern_xml = neoforge_metadata(core, "net/neoforged/neoforge/maven-metadata.xml");
    let mut chosen: Option<(String, bool)> = None;
    if let Ok(xml) = &modern_xml {
        if let Some(best) = XML_VERSION_RE
            .captures_iter(xml)
            .map(|c| c[1].to_string())
            .filter(|v| neoforge_mc_from_version(v).as_deref() == Some(mc))
            .max_by_key(|v| ver_key(v))
        {
            chosen = Some((best, false));
        }
    }
    if chosen.is_none() && mc == "1.20.1" {
        if let Ok(xml) = neoforge_metadata(core, "net/neoforged/forge/maven-metadata.xml") {
            if let Some(best) = XML_VERSION_RE
                .captures_iter(&xml)
                .map(|c| c[1].to_string())
                .filter(|v| v.starts_with("1.20.1-"))
                .max_by_key(|v| ver_key(v))
            {
                chosen = Some((best, true));
            }
        }
    }
    let Some((ver, legacy)) = chosen else {
        return match modern_xml {
            Err(e) if e.http_status == Some(0) => Err(e),
            _ => Err(ApiError::new(format!("NeoForge has no version {mc}."))),
        };
    };
    if !VER_RE.is_match(&ver) {
        return Err(ApiError::internal(
            "Unexpected response from the NeoForge repository.",
        ));
    }
    let jar_name = format!(".neoforge-{ver}-installer.jar");
    let url = if legacy {
        format!("https://maven.neoforged.net/releases/net/neoforged/forge/{ver}/forge-{ver}-installer.jar")
    } else {
        format!("https://maven.neoforged.net/releases/net/neoforged/neoforge/{ver}/neoforge-{ver}-installer.jar")
    };
    let dest = sdir.join(&jar_name);
    let res = (|| -> ApiResult<String> {
        core.download(&url, &dest, None, None)?;
        run_installer(core, sdir, &jar_name, &["--installServer"], mc)?;
        if launch_args(sdir, "neoforge", mc).is_err() {
            return Err(ApiError::internal(
                "NeoForge installer finished but no launch files were found.",
            ));
        }
        Ok(format!("NeoForge {ver}"))
    })();
    let _ = fs::remove_file(&dest);
    res
}

fn install_vanilla(core: &Core, sdir: &Path, mc: &str) -> ApiResult<String> {
    if !VER_RE.is_match(mc) {
        return Err(ApiError::new("Invalid Minecraft version."));
    }
    let manifest = core.http_get_json(
        "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        30,
    )?;
    let entry = manifest
        .get("versions")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|it| it.get("id").and_then(|x| x.as_str()) == Some(mc))
        })
        .ok_or_else(|| ApiError::new(format!("Vanilla has no version {mc}.")))?;
    let meta_url = entry
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::internal("Unexpected response from the Mojang API."))?;
    let vj = core.http_get_json(meta_url, 30)?;
    let server = vj
        .get("downloads")
        .and_then(|d| d.get("server"))
        .ok_or_else(|| ApiError::new(format!("Vanilla has no server download for {mc}.")))?;
    let url = server
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::internal("Unexpected response from the Mojang API."))?;
    let sha1 = server.get("sha1").and_then(|v| v.as_str());
    core.download(url, &sdir.join("server.jar"), Some("sha1"), sha1)?;
    Ok(format!("Vanilla {mc}"))
}

fn install_quilt(core: &Core, sdir: &Path, mc: &str) -> ApiResult<String> {
    if !VER_RE.is_match(mc) {
        return Err(ApiError::new("Invalid Minecraft version."));
    }
    let mc_q = quote(mc);
    let loaders = core
        .http_get_json(
            &format!("https://meta.quiltmc.org/v3/versions/loader/{mc_q}"),
            30,
        )
        .map_err(|e| {
            if e.http_status == Some(400) || e.http_status == Some(404) {
                ApiError::new(format!("Quilt has no version {mc}."))
            } else {
                e
            }
        })?;
    let loader = loaders
        .as_array()
        .and_then(|arr| {
            arr.iter().find_map(|it| {
                it.get("loader")
                    .and_then(|l| l.get("version"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
        })
        .filter(|v| VER_RE.is_match(v))
        .ok_or_else(|| {
            if loaders.as_array().map(|a| a.is_empty()).unwrap_or(false) {
                ApiError::new(format!("Quilt has no version {mc}."))
            } else {
                ApiError::internal("Unexpected response from the Quilt API.")
            }
        })?;
    let installers = core.http_get_json("https://meta.quiltmc.org/v3/versions/installer", 30)?;
    let (installer, url) = installers
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|it| {
            let ver = it.get("version").and_then(|v| v.as_str())?.to_string();
            let url = it
                .get("url")
                .and_then(|v| v.as_str())
                .filter(|u| u.starts_with("https://"))
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    format!(
                        "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-installer/{}/quilt-installer-{}.jar",
                        quote(&ver),
                        quote(&ver)
                    )
                });
            Some((ver, url))
        })
        .filter(|(v, _)| VER_RE.is_match(v))
        .ok_or_else(|| ApiError::internal("Unexpected response from the Quilt API."))?;
    let jar_name = format!(".quilt-installer-{installer}.jar");
    let dest = sdir.join(&jar_name);
    let res = (|| -> ApiResult<String> {
        core.download(&url, &dest, None, None)?;
        run_installer(
            core,
            sdir,
            &jar_name,
            &[
                "install",
                "server",
                mc,
                &loader,
                "--install-dir=.",
                "--download-server",
                "--create-scripts",
            ],
            mc,
        )?;
        if !sdir.join("quilt-server-launch.jar").is_file() {
            return Err(ApiError::internal(
                "Quilt installer finished but quilt-server-launch.jar was not created.",
            ));
        }
        Ok(format!("Quilt {mc} (loader {loader})"))
    })();
    let _ = fs::remove_file(&dest);
    res
}

/// Installs the latest build of `stype` for Minecraft version `mc` into `sdir`.
pub fn install(core: &Core, sdir: &Path, stype: &str, mc: &str) -> ApiResult<String> {
    match normalize_type(stype)?.as_str() {
        "paper" => install_paper_like(core, sdir, "paper", "server.jar", mc),
        "purpur" => install_purpur(core, sdir, mc),
        "fabric" => install_fabric(core, sdir, mc),
        "forge" => install_forge(core, sdir, mc),
        "neoforge" => install_neoforge(core, sdir, mc),
        "quilt" => install_quilt(core, sdir, mc),
        "vanilla" => install_vanilla(core, sdir, mc),
        _ => Err(ApiError::new("Unsupported server type.")),
    }
}

// ------------------------------------------------------------------ launch plan

pub fn missing_message(stype: &str) -> String {
    let label = type_label(stype);
    format!("Download {label} first (use the 'Download {label}' button).")
}

fn existing_file(sdir: &Path, names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| {
        let p = sdir.join(n);
        if !is_symlink(&p) && p.is_file() {
            Some((*n).to_string())
        } else {
            None
        }
    })
}

fn find_library_args(sdir: &Path, stype: &str, mc: &str) -> Option<String> {
    let roots: &[&str] = if stype == "forge" {
        &["libraries/net/minecraftforge/forge"]
    } else {
        &[
            "libraries/net/neoforged/neoforge",
            "libraries/net/neoforged/forge",
        ]
    };
    let mut best: Option<(Vec<i64>, String)> = None;
    for root in roots {
        let dir = sdir.join(root);
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        let is_modern_neoforge = root.ends_with("/neoforge");
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !path.join("win_args.txt").is_file() {
                continue;
            }
            let matches_mc = if mc.is_empty() {
                true
            } else if is_modern_neoforge {
                neoforge_mc_from_version(&name).as_deref() == Some(mc)
            } else {
                name.starts_with(&format!("{mc}-"))
            };
            if !matches_mc {
                continue;
            }
            let key = ver_key(&name);
            let arg = format!("@{root}/{name}/win_args.txt");
            let better = match &best {
                Some((bk, _)) => key > *bk,
                None => true,
            };
            if better {
                best = Some((key, arg));
            }
        }
    }
    best.map(|(_, a)| a)
}

fn find_forge_jar(sdir: &Path, mc: &str) -> Option<String> {
    let rd = fs::read_dir(sdir).ok()?;
    let mut jars: Vec<String> = Vec::new();
    for entry in rd.flatten() {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let low = name.to_lowercase();
        if !low.ends_with(".jar")
            || !low.starts_with("forge-")
            || low.contains("installer")
            || low.contains("shim")
            || low.contains("universal")
            || low.contains("sources")
        {
            continue;
        }
        if !mc.is_empty()
            && !name.starts_with(&format!("forge-{mc}-"))
            && name != format!("forge-{mc}.jar")
        {
            continue;
        }
        jars.push(name);
    }
    jars.into_iter().max_by_key(|j| ver_key(j))
}

/// Arguments passed to Java after the JVM flags (`-Xmx`, extra flags) to launch the server.
pub fn launch_args(sdir: &Path, stype: &str, mc: &str) -> ApiResult<Vec<String>> {
    let missing = || ApiError::new(missing_message(stype));
    match stype {
        "fabric" => existing_file(sdir, &["fabric-server-launch.jar"])
            .map(|j| vec!["-jar".to_string(), j, "nogui".to_string()])
            .ok_or_else(missing),
        "quilt" => existing_file(sdir, &["quilt-server-launch.jar"])
            .map(|j| vec!["-jar".to_string(), j, "nogui".to_string()])
            .ok_or_else(missing),
        "forge" | "neoforge" => {
            if let Some(args) = find_library_args(sdir, stype, mc) {
                return Ok(vec![args, "nogui".to_string()]);
            }
            if let Some(jar) = find_forge_jar(sdir, mc) {
                return Ok(vec!["-jar".to_string(), jar, "nogui".to_string()]);
            }
            Err(missing())
        }
        _ => existing_file(sdir, &["server.jar"])
            .map(|j| vec!["-jar".to_string(), j, "nogui".to_string()])
            .ok_or_else(missing),
    }
}

pub fn launch_ready(sdir: &Path, stype: &str, mc: &str) -> bool {
    launch_args(sdir, stype, mc).is_ok()
}
