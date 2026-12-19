//! Server health check: reads mod/plugin metadata from installed jars and points out
//! common problems (wrong loader, client-only mod, missing dependency, duplicates...).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;

use serde_json::{json, Value};
use zip::ZipArchive;

use crate::core::Core;
use crate::error::ApiResult;
use crate::paths::read_meta;
use crate::servertypes::{content_folder, normalize_type, type_label};

const META_READ_LIMIT: u64 = 1024 * 1024;

struct JarInfo {
    file: String,
    id: String,
    name: String,
    version: String,
    loader: String,
    client_only: bool,
    provides: Vec<String>,
    depends: Vec<String>,
    mc_dep: Option<String>,
}

/// Reads the wanted text entries (lowercase names) from a jar. `Err` when the file
/// is not a readable ZIP archive.
fn read_jar_texts(path: &Path, wanted: &[&str]) -> Result<HashMap<String, String>, ()> {
    let f = fs::File::open(path).map_err(|_| ())?;
    let mut zip = ZipArchive::new(f).map_err(|_| ())?;
    let mut out = HashMap::new();
    for i in 0..zip.len() {
        let Ok(mut entry) = zip.by_index(i) else {
            continue;
        };
        let Ok(name) = entry.name() else {
            continue;
        };
        let low = name.to_lowercase();
        if !wanted.contains(&low.as_str()) || entry.size() > META_READ_LIMIT {
            continue;
        }
        let mut buf = String::new();
        if entry
            .by_ref()
            .take(META_READ_LIMIT)
            .read_to_string(&mut buf)
            .is_ok()
        {
            out.insert(low, buf);
        }
    }
    Ok(out)
}

fn strip_toml_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return &line[..i],
            None => {}
        }
    }
    line
}

fn unquote(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2 {
        let first = t.as_bytes()[0];
        let last = t.as_bytes()[t.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return t[1..t.len() - 1]
                .replace("\\\"", "\"")
                .replace("\\\\", "\\");
        }
    }
    t.to_string()
}

#[derive(Default)]
struct TomlMod {
    id: String,
    name: String,
    version: String,
}

#[derive(Default)]
struct TomlDep {
    id: String,
    mandatory: bool,
    side: String,
    range: Option<String>,
}

#[derive(Default)]
struct TomlInfo {
    mods: Vec<TomlMod>,
    deps: Vec<TomlDep>,
}

fn parse_mods_toml(text: &str) -> TomlInfo {
    let mut info = TomlInfo::default();
    let mut section = String::new();
    let mut cur_mod: Option<TomlMod> = None;
    let mut cur_dep: Option<TomlDep> = None;
    let flush_mod = |m: &mut Option<TomlMod>, mods: &mut Vec<TomlMod>| {
        if let Some(t) = m.take() {
            if !t.id.is_empty() {
                mods.push(t);
            }
        }
    };
    let flush_dep = |d: &mut Option<TomlDep>, deps: &mut Vec<TomlDep>| {
        if let Some(t) = d.take() {
            if !t.id.is_empty() {
                deps.push(t);
            }
        }
    };
    for raw in text.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("[[") {
            if let Some(name) = rest.strip_suffix("]]") {
                flush_mod(&mut cur_mod, &mut info.mods);
                flush_dep(&mut cur_dep, &mut info.deps);
                let name = name.trim().to_lowercase();
                if name == "mods" {
                    section = "mods".to_string();
                    cur_mod = Some(TomlMod::default());
                } else if name.starts_with("dependencies") {
                    section = "dep".to_string();
                    cur_dep = Some(TomlDep {
                        mandatory: true,
                        ..Default::default()
                    });
                } else {
                    section = String::new();
                }
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix('[') {
            if rest.ends_with(']') {
                flush_mod(&mut cur_mod, &mut info.mods);
                flush_dep(&mut cur_dep, &mut info.deps);
                section = String::new();
                continue;
            }
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = unquote(v);
        match section.as_str() {
            "mods" => {
                if let Some(m) = cur_mod.as_mut() {
                    match key {
                        "modId" => m.id = val,
                        "displayName" => m.name = val,
                        "version" => m.version = val,
                        _ => {}
                    }
                }
            }
            "dep" => {
                if let Some(d) = cur_dep.as_mut() {
                    match key {
                        "modId" => d.id = val,
                        "mandatory" => d.mandatory = val.eq_ignore_ascii_case("true"),
                        "side" => d.side = val.to_uppercase(),
                        "versionRange" => d.range = Some(val),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    flush_mod(&mut cur_mod, &mut info.mods);
    flush_dep(&mut cur_dep, &mut info.deps);
    info
}

fn parse_yaml_list(value: &str) -> Vec<String> {
    let t = value.trim();
    let inner = t
        .strip_prefix('[')
        .and_then(|s| s.split(']').next())
        .unwrap_or(t);
    inner
        .split(',')
        .map(|x| x.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

struct PluginYml {
    name: String,
    version: String,
    depend: Vec<String>,
}

fn parse_plugin_yml(text: &str) -> PluginYml {
    let mut out = PluginYml {
        name: String::new(),
        version: String::new(),
        depend: Vec::new(),
    };
    let mut in_depend_list = false;
    for raw in text.lines() {
        if raw.trim().is_empty() || raw.trim_start().starts_with('#') {
            continue;
        }
        let indented = raw.starts_with(' ') || raw.starts_with('\t');
        let line = raw.trim();
        if in_depend_list {
            if let Some(item) = line.strip_prefix('-') {
                let item = item.trim().trim_matches(|c| c == '"' || c == '\'');
                if !item.is_empty() {
                    out.depend.push(item.to_string());
                }
                continue;
            }
            if indented {
                continue;
            }
            in_depend_list = false;
        }
        if indented {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "name" => out.name = unquote(val),
            "version" => out.version = unquote(val),
            "depend" => {
                if val.is_empty() {
                    in_depend_list = true;
                } else {
                    out.depend = parse_yaml_list(val);
                }
            }
            _ => {}
        }
    }
    out
}

/// IDs that are provided by the server software itself, not by a mod/plugin file.
fn is_special_dep(id: &str) -> bool {
    matches!(
        id.to_lowercase().as_str(),
        "minecraft"
            | "java"
            | "fabricloader"
            | "fabric-loader"
            | "fabric"
            | "forge"
            | "neoforge"
            | "quilt_loader"
            | "quiltloader"
            | "quilt"
            | "paper"
            | "spigot"
            | "bukkit"
    )
}

fn fabric_from_json(txt: &str, file: &str) -> Option<JarInfo> {
    let v: Value = serde_json::from_str(txt).ok()?;
    let id = v
        .get("id")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if id.is_empty() {
        return None;
    }
    let name = v
        .get("name")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_string();
    let version = v
        .get("version")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let env = v
        .get("environment")
        .and_then(|x| x.as_str())
        .unwrap_or("*")
        .to_lowercase();
    let mut depends = Vec::new();
    let mut mc_dep = None;
    if let Some(map) = v.get("depends").and_then(|x| x.as_object()) {
        for (k, dv) in map {
            let low = k.to_lowercase();
            if low == "minecraft" {
                mc_dep = match dv {
                    Value::String(s) => Some(s.clone()),
                    Value::Array(a) if a.len() == 1 => a[0].as_str().map(|s| s.to_string()),
                    _ => None,
                };
                continue;
            }
            if !is_special_dep(&low) {
                depends.push(low);
            }
        }
    }
    Some(JarInfo {
        file: file.to_string(),
        id: id.to_lowercase(),
        name,
        version,
        loader: "fabric".to_string(),
        client_only: env == "client",
        provides: Vec::new(),
        depends,
        mc_dep,
    })
}

fn quilt_from_json(txt: &str, file: &str) -> Option<JarInfo> {
    let v: Value = serde_json::from_str(txt).ok()?;
    let loader = v.get("quilt_loader")?;
    let id = loader.get("id").and_then(|x| x.as_str()).unwrap_or("");
    if id.is_empty() {
        return None;
    }
    let version = loader
        .get("version")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let mut depends = Vec::new();
    if let Some(deps) = loader.get("depends").and_then(|d| d.as_array()) {
        for d in deps {
            let dep_id = if let Some(s) = d.get("id").and_then(|x| x.as_str()) {
                Some(s.to_string())
            } else {
                d.as_str().map(|s| s.to_string())
            };
            if let Some(dep_id) = dep_id {
                let low = dep_id.to_lowercase();
                if !is_special_dep(&low) {
                    depends.push(low);
                }
            }
        }
    }
    Some(JarInfo {
        file: file.to_string(),
        id: id.to_lowercase(),
        name: id.to_string(),
        version,
        loader: "quilt".to_string(),
        client_only: false,
        provides: Vec::new(),
        depends,
        mc_dep: None,
    })
}

fn single_mc_version(range: &str) -> Option<String> {
    // Accepts "1.20.1", "[1.20.1]", "[1.20.1,1.20.1]" and similar exact pins.
    let inner = range
        .trim()
        .trim_matches(|c| c == '[' || c == ']' || c == '(' || c == ')');
    let mut parts = inner.split(',').map(|s| s.trim()).filter(|s| !s.is_empty());
    let first = parts.next()?;
    if parts.any(|p| p != first) {
        return None;
    }
    if first.is_empty()
        || !first
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
        || !first
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c == '_')
        || first.matches('.').count() < 1
    {
        return None;
    }
    Some(first.to_string())
}

fn forge_from_toml(txt: &str, file: &str, loader: &str) -> Option<JarInfo> {
    let parsed = parse_mods_toml(txt);
    let first = parsed.mods.first()?;
    let mut depends = Vec::new();
    let mut mc_dep = None;
    for dep in &parsed.deps {
        let low = dep.id.to_lowercase();
        if low == "minecraft" {
            if mc_dep.is_none() {
                mc_dep = dep.range.as_deref().and_then(single_mc_version);
            }
            continue;
        }
        if !dep.mandatory || dep.side == "CLIENT" || is_special_dep(&low) {
            continue;
        }
        depends.push(low);
    }
    let provides: Vec<String> = parsed
        .mods
        .iter()
        .skip(1)
        .map(|m| m.id.to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let name = if first.name.is_empty() {
        first.id.clone()
    } else {
        first.name.clone()
    };
    Some(JarInfo {
        file: file.to_string(),
        id: first.id.to_lowercase(),
        name,
        version: first.version.clone(),
        loader: loader.to_string(),
        client_only: false,
        provides,
        depends,
        mc_dep,
    })
}

fn inspect_jar(path: &Path, file: &str, stype: &str) -> Result<Option<JarInfo>, ()> {
    let modded = stype != "paper" && stype != "purpur";
    let wanted: &[&str] = if modded {
        &[
            "fabric.mod.json",
            "quilt.mod.json",
            "meta-inf/mods.toml",
            "meta-inf/neoforge.mods.toml",
        ]
    } else {
        &["plugin.yml", "paper-plugin.yml", "bungee.yml"]
    };
    let texts = read_jar_texts(path, wanted)?;
    if modded {
        if let Some(txt) = texts.get("fabric.mod.json") {
            if let Some(mut info) = fabric_from_json(txt, file) {
                if info.id == "fabric-api" {
                    // Old mods depend on the legacy "fabric" id provided by Fabric API.
                    info.provides.push("fabric".to_string());
                }
                return Ok(Some(info));
            }
        }
        if let Some(txt) = texts.get("quilt.mod.json") {
            if let Some(info) = quilt_from_json(txt, file) {
                return Ok(Some(info));
            }
        }
        if let Some(txt) = texts.get("meta-inf/neoforge.mods.toml") {
            return Ok(forge_from_toml(txt, file, "neoforge"));
        }
        if let Some(txt) = texts.get("meta-inf/mods.toml") {
            return Ok(forge_from_toml(txt, file, "forge"));
        }
        return Ok(None);
    }
    let plugin = texts
        .get("paper-plugin.yml")
        .or_else(|| texts.get("plugin.yml"))
        .or_else(|| texts.get("bungee.yml"));
    let Some(txt) = plugin else {
        return Ok(None);
    };
    let parsed = parse_plugin_yml(txt);
    if parsed.name.is_empty() {
        return Ok(None);
    }
    let loader = if texts.contains_key("paper-plugin.yml") {
        "paper"
    } else {
        "bukkit"
    };
    let depends = parsed
        .depend
        .into_iter()
        .map(|d| d.to_lowercase())
        .filter(|d| !d.is_empty() && !is_special_dep(d))
        .collect();
    Ok(Some(JarInfo {
        file: file.to_string(),
        id: parsed.name.to_lowercase(),
        name: parsed.name,
        version: parsed.version,
        loader: loader.to_string(),
        client_only: false,
        provides: Vec::new(),
        depends,
        mc_dep: None,
    }))
}

/// Checks the installed mods/plugins of a server and returns a list of problems.
pub fn health(core: &Core, name: &str, sd: &Path) -> ApiResult<Value> {
    let meta = read_meta(sd)?;
    let stype = normalize_type(&meta.server_type).unwrap_or_else(|_| "paper".to_string());
    let modded = crate::servertypes::is_modded(&stype);
    let folder = sd.join(content_folder(&stype));

    let mut issues: Vec<Value> = Vec::new();
    let mut push = |severity: &str, kind: &str, file: &str, message: String| {
        issues.push(json!({
            "severity": severity,
            "kind": kind,
            "file": file,
            "message": message,
        }));
    };

    let mut files: Vec<(String, bool, std::path::PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&folder) {
        for e in rd.flatten() {
            if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let fname = e.file_name().to_string_lossy().to_string();
            let low = fname.to_lowercase();
            if low.ends_with(".jar") {
                files.push((fname, true, e.path()));
            } else if low.ends_with(".jar.disabled") {
                files.push((fname, false, e.path()));
            }
        }
    }
    files.sort_by_key(|f| f.0.to_lowercase());

    let mut enabled: Vec<JarInfo> = Vec::new();
    let mut disabled: Vec<JarInfo> = Vec::new();
    let mut disabled_count = 0usize;
    let mut invalid: Vec<String> = Vec::new();

    for (fname, is_enabled, path) in &files {
        if !is_enabled {
            disabled_count += 1;
        }
        match inspect_jar(path, fname, &stype) {
            Err(()) => {
                if *is_enabled {
                    invalid.push(fname.clone());
                    push(
                        "warning",
                        "invalid_jar",
                        fname,
                        format!(
                            "\"{fname}\" is not a valid .jar file and will probably be ignored."
                        ),
                    );
                }
            }
            Ok(None) => {
                if *is_enabled {
                    if modded {
                        push(
                            "warning",
                            "no_metadata",
                            fname,
                            format!(
                                "\"{fname}\" has no mod information (fabric.mod.json or mods.toml). It may be a library or a file in the wrong folder."
                            ),
                        );
                    } else {
                        push(
                            "warning",
                            "no_metadata",
                            fname,
                            format!(
                                "\"{fname}\" has no plugin.yml, so it is not a Paper/Spigot plugin (it may be a mod or a library)."
                            ),
                        );
                    }
                }
            }
            Ok(Some(info)) => {
                if *is_enabled {
                    enabled.push(info);
                } else {
                    disabled.push(info);
                }
            }
        }
    }

    if modded {
        let label = type_label(&stype);
        for it in &enabled {
            let loader_ok = match stype.as_str() {
                "fabric" => it.loader == "fabric",
                "forge" => it.loader == "forge",
                "neoforge" => it.loader == "neoforge" || it.loader == "forge",
                _ => true,
            };
            if !loader_ok {
                push(
                    "error",
                    "wrong_loader",
                    &it.file,
                    format!(
                        "\"{}\" is a {} mod, but this server is {label}. Install the {} version of this mod or remove it.",
                        it.name,
                        it.loader,
                        it.loader
                    ),
                );
            }
            if it.client_only {
                push(
                    "warning",
                    "client_only",
                    &it.file,
                    format!(
                        "\"{}\" is a client-only mod (environment: client). It is not needed on the server and may cause errors.",
                        it.name
                    ),
                );
            }
            if let Some(mc) = &it.mc_dep {
                if !meta.mc_version.is_empty() && mc != &meta.mc_version {
                    push(
                        "warning",
                        "mc_version",
                        &it.file,
                        format!(
                            "\"{}\" was built for Minecraft {mc}, but this server is {}.",
                            it.name, meta.mc_version
                        ),
                    );
                }
            }
        }

        // Available ids come from enabled mods plus the software itself.
        let mut provided: HashSet<String> = HashSet::new();
        for special in [
            "minecraft",
            "java",
            "fabricloader",
            "fabric-loader",
            "fabric",
            "forge",
            "neoforge",
            "quilt_loader",
            "quiltloader",
        ] {
            provided.insert(special.to_string());
        }
        for it in &enabled {
            provided.insert(it.id.clone());
            for p in &it.provides {
                provided.insert(p.clone());
            }
        }
        let mut disabled_ids: HashSet<String> = HashSet::new();
        for it in &disabled {
            disabled_ids.insert(it.id.clone());
            for p in &it.provides {
                disabled_ids.insert(p.clone());
            }
        }

        let mut by_id: HashMap<String, Vec<String>> = HashMap::new();
        for it in &enabled {
            by_id
                .entry(it.id.clone())
                .or_default()
                .push(it.file.clone());
        }
        for (id, list) in by_id {
            if list.len() > 1 {
                push(
                    "warning",
                    "duplicate",
                    &list[0],
                    format!(
                        "More than one mod provides \"{id}\": {}. Remove the extra copies.",
                        list.join(", ")
                    ),
                );
            }
        }

        for it in &enabled {
            let mut missing: Vec<String> = it
                .depends
                .iter()
                .filter(|d| !provided.contains(d.as_str()))
                .cloned()
                .collect();
            missing.sort();
            missing.dedup();
            for dep in missing {
                if disabled_ids.contains(&dep) {
                    push(
                        "error",
                        "dependency_disabled",
                        &it.file,
                        format!(
                            "\"{}\" needs \"{dep}\", which is installed but disabled. Enable \"{dep}\" or remove this mod.",
                            it.name
                        ),
                    );
                } else {
                    let hint = if dep == "fabric-api" || dep == "fabric" {
                        " Install Fabric API from the Content tab."
                    } else {
                        ""
                    };
                    push(
                        "error",
                        "missing_dependency",
                        &it.file,
                        format!(
                            "\"{}\" needs the mod \"{dep}\", which is not installed.{hint}",
                            it.name
                        ),
                    );
                }
            }
        }
    } else {
        let mut enabled_ids: HashSet<String> = HashSet::new();
        for it in &enabled {
            enabled_ids.insert(it.id.clone());
            enabled_ids.insert(it.name.to_lowercase());
        }
        let mut disabled_ids: HashSet<String> = HashSet::new();
        for it in &disabled {
            disabled_ids.insert(it.id.clone());
            disabled_ids.insert(it.name.to_lowercase());
        }
        let mut seen: HashMap<String, Vec<String>> = HashMap::new();
        for it in &enabled {
            seen.entry(it.id.clone()).or_default().push(it.file.clone());
        }
        for (id, list) in seen {
            if list.len() > 1 {
                push(
                    "warning",
                    "duplicate",
                    &list[0],
                    format!(
                        "More than one plugin provides \"{id}\": {}. Remove the extra copies.",
                        list.join(", ")
                    ),
                );
            }
        }
        for it in &enabled {
            let mut deps = it.depends.clone();
            deps.sort();
            deps.dedup();
            for dep in deps {
                if enabled_ids.contains(&dep) {
                    continue;
                }
                if disabled_ids.contains(&dep) {
                    push(
                        "error",
                        "dependency_disabled",
                        &it.file,
                        format!(
                            "\"{}\" needs \"{dep}\", which is installed but disabled. Enable \"{dep}\" or remove this plugin.",
                            it.name
                        ),
                    );
                } else {
                    push(
                        "error",
                        "missing_dependency",
                        &it.file,
                        format!(
                            "\"{}\" needs the plugin \"{dep}\", which is not installed.",
                            it.name
                        ),
                    );
                }
            }
        }
    }

    let errors = issues
        .iter()
        .filter(|i| i.get("severity").and_then(|s| s.as_str()) == Some("error"))
        .count();
    let warnings = issues.len() - errors;
    let mods_json: Vec<Value> = enabled
        .iter()
        .map(|i| {
            json!({
                "file": i.file,
                "id": i.id,
                "name": i.name,
                "version": i.version,
                "loader": i.loader,
                "client_only": i.client_only,
            })
        })
        .collect();
    core.diag(&format!(
        "Checked {} item(s) of \"{name}\": {errors} error(s), {warnings} warning(s)",
        enabled.len()
    ));
    Ok(json!({
        "ok": errors == 0,
        "errors": errors,
        "warnings": warnings,
        "checked": enabled.len(),
        "disabled": disabled_count,
        "invalid": invalid,
        "issues": issues,
        "mods": mods_json,
        "folder": content_folder(&stype),
        "modded": modded,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fabric_json_client_only_and_mc_dep() {
        let txt = r#"{"id":"pfm","name":"Past Filled Maps","version":"1.0","environment":"client","depends":{"minecraft":"1.21.4","fabricloader":">=0.15"}}"#;
        let info = fabric_from_json(txt, "pfm.jar").unwrap();
        assert_eq!(info.id, "pfm");
        assert!(info.client_only);
        assert_eq!(info.mc_dep.as_deref(), Some("1.21.4"));
        assert!(info.depends.is_empty());
        let api = fabric_from_json(
            r#"{"id":"fabric-api","name":"Fabric API","version":"0.1"}"#,
            "fabric-api.jar",
        )
        .unwrap();
        assert!(!api.client_only);
    }

    #[test]
    fn parses_forge_mods_toml_and_dependencies() {
        let txt = r#"
modLoader="javafml"
loaderVersion="[47,)"
[[mods]]
modId="examplemod"
displayName="Example Mod"
version="1.2.3"
[[dependencies.examplemod]]
    modId="forge"
    mandatory=true
    side="BOTH"
[[dependencies.examplemod]]
    modId="minecraft"
    mandatory=true
    versionRange="[1.20.1,1.20.2)"
[[dependencies.examplemod]]
    modId="jei"
    mandatory=true
    side="BOTH"
[[dependencies.examplemod]]
    modId="clientonly"
    mandatory=true
    side="CLIENT"
"#;
        let info = forge_from_toml(txt, "examplemod.jar", "forge").unwrap();
        assert_eq!(info.id, "examplemod");
        assert_eq!(info.name, "Example Mod");
        assert_eq!(info.version, "1.2.3");
        assert_eq!(info.mc_dep, None); // range, not an exact pin
        assert_eq!(info.depends, vec!["jei".to_string()]);
        let pinned = parse_mods_toml("[[mods]]\nmodId=\"a\"\n[[dependencies.a]]\nmodId=\"minecraft\"\nversionRange=\"[1.20.1]\"\n");
        assert_eq!(
            single_mc_version(pinned.deps[0].range.as_deref().unwrap()),
            Some("1.20.1".to_string())
        );
    }

    #[test]
    fn parses_plugin_yml_depend_list() {
        let yml = "name: Essentials\nversion: 2.19\nmain: com.example.Main\ndepend:\n  - Vault\n  - LuckPerms\nsoftdepend: [Other]\n";
        let parsed = parse_plugin_yml(yml);
        assert_eq!(parsed.name, "Essentials");
        assert_eq!(parsed.version, "2.19");
        assert_eq!(
            parsed.depend,
            vec!["Vault".to_string(), "LuckPerms".to_string()]
        );
        let inline = parse_plugin_yml("name: A\nversion: 1\ndepend: [B, C]\n");
        assert_eq!(inline.depend, vec!["B".to_string(), "C".to_string()]);
    }
}
