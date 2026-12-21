//! World tools: read/write `level.dat` (gzip-compressed NBT) to edit gamerules, difficulty and
//! hardcore mode, import a world from a ZIP, and delete only the Nether or the End dimension.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Map, Value};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::files;
use crate::paths::{entry_name, rel_path, safe_zip};
use crate::util::{atomic_write_bytes, is_symlink, MAX_IMPORT_BYTES};

// ------------------------------------------------------------------ minimal NBT

#[derive(Debug, Clone)]
enum Tag {
    End,
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(u8, Vec<Tag>),
    Compound(Vec<(String, Tag)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> ApiResult<&'a [u8]> {
        if self
            .pos
            .checked_add(n)
            .map(|e| e > self.data.len())
            .unwrap_or(true)
        {
            return Err(ApiError::new(
                "Invalid level.dat file (NBT data is truncated).",
            ));
        }
        let out = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }
    fn u8(&mut self) -> ApiResult<u8> {
        Ok(self.take(1)?[0])
    }
    fn i8(&mut self) -> ApiResult<i8> {
        Ok(self.u8()? as i8)
    }
    fn u16(&mut self) -> ApiResult<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> ApiResult<i16> {
        let b = self.take(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }
    fn i32(&mut self) -> ApiResult<i32> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i64(&mut self) -> ApiResult<i64> {
        let b = self.take(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
    fn f32(&mut self) -> ApiResult<f32> {
        let b = self.take(4)?;
        Ok(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f64(&mut self) -> ApiResult<f64> {
        let b = self.take(8)?;
        Ok(f64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
    fn string(&mut self) -> ApiResult<String> {
        let len = self.u16()? as usize;
        let bytes = self.take(len)?;
        Ok(String::from_utf8_lossy(bytes).to_string())
    }
    fn payload(&mut self, tag_type: u8, depth: usize) -> ApiResult<Tag> {
        if depth > 512 {
            return Err(ApiError::new("Invalid level.dat file (NBT is too deep)."));
        }
        Ok(match tag_type {
            0 => Tag::End,
            1 => Tag::Byte(self.i8()?),
            2 => Tag::Short(self.i16()?),
            3 => Tag::Int(self.i32()?),
            4 => Tag::Long(self.i64()?),
            5 => Tag::Float(self.f32()?),
            6 => Tag::Double(self.f64()?),
            7 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(ApiError::new(
                        "Invalid level.dat file (negative array size).",
                    ));
                }
                let bytes = self.take(len as usize)?;
                Tag::ByteArray(bytes.iter().map(|b| *b as i8).collect())
            }
            8 => Tag::String(self.string()?),
            9 => {
                let elem = self.u8()?;
                let len = self.i32()?;
                if len < 0 {
                    return Err(ApiError::new(
                        "Invalid level.dat file (negative list size).",
                    ));
                }
                let mut items = Vec::with_capacity((len as usize).min(4096));
                for _ in 0..len {
                    items.push(self.payload(elem, depth + 1)?);
                }
                Tag::List(elem, items)
            }
            10 => {
                let mut items = Vec::new();
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let name = self.string()?;
                    let val = self.payload(t, depth + 1)?;
                    items.push((name, val));
                }
                Tag::Compound(items)
            }
            11 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(ApiError::new(
                        "Invalid level.dat file (negative array size).",
                    ));
                }
                let mut items = Vec::with_capacity((len as usize).min(4096));
                for _ in 0..len {
                    items.push(self.i32()?);
                }
                Tag::IntArray(items)
            }
            12 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(ApiError::new(
                        "Invalid level.dat file (negative array size).",
                    ));
                }
                let mut items = Vec::with_capacity((len as usize).min(4096));
                for _ in 0..len {
                    items.push(self.i64()?);
                }
                Tag::LongArray(items)
            }
            _ => return Err(ApiError::new("Invalid level.dat file (unknown NBT tag).")),
        })
    }
}

fn write_modified_utf8(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}

fn write_payload(out: &mut Vec<u8>, tag: &Tag) {
    match tag {
        Tag::End => {}
        Tag::Byte(v) => out.push(*v as u8),
        Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::ByteArray(v) => {
            out.extend_from_slice(&(v.len() as i32).to_be_bytes());
            for b in v {
                out.push(*b as u8);
            }
        }
        Tag::String(s) => write_modified_utf8(out, s),
        Tag::List(elem, items) => {
            out.push(*elem);
            out.extend_from_slice(&(items.len() as i32).to_be_bytes());
            for it in items {
                write_payload(out, it);
            }
        }
        Tag::Compound(items) => {
            for (name, val) in items {
                out.push(tag_id(val));
                write_modified_utf8(out, name);
                write_payload(out, val);
            }
            out.push(0);
        }
        Tag::IntArray(v) => {
            out.extend_from_slice(&(v.len() as i32).to_be_bytes());
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
        Tag::LongArray(v) => {
            out.extend_from_slice(&(v.len() as i32).to_be_bytes());
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
    }
}

fn tag_id(tag: &Tag) -> u8 {
    match tag {
        Tag::End => 0,
        Tag::Byte(_) => 1,
        Tag::Short(_) => 2,
        Tag::Int(_) => 3,
        Tag::Long(_) => 4,
        Tag::Float(_) => 5,
        Tag::Double(_) => 6,
        Tag::ByteArray(_) => 7,
        Tag::String(_) => 8,
        Tag::List(..) => 9,
        Tag::Compound(_) => 10,
        Tag::IntArray(_) => 11,
        Tag::LongArray(_) => 12,
    }
}

struct LevelNbt {
    root_name: String,
    root: Tag,
}

fn read_level(path: &Path) -> ApiResult<LevelNbt> {
    let raw = fs::read(path)?;
    let mut dec = GzDecoder::new(&raw[..]);
    let mut buf = Vec::new();
    dec.read_to_end(&mut buf)
        .map_err(|_| ApiError::new("Could not read level.dat (invalid gzip data)."))?;
    let mut r = Reader::new(&buf);
    let tag_type = r.u8()?;
    if tag_type != 10 {
        return Err(ApiError::new(
            "Invalid level.dat file (root is not a compound).",
        ));
    }
    let root_name = r.string()?;
    let root = r.payload(10, 0)?;
    Ok(LevelNbt { root_name, root })
}

/// Checks that a world's `level.dat` can be read as valid Minecraft NBT.
pub fn validate_level_dat(path: &Path) -> ApiResult<()> {
    let level = read_level(path)?;
    if data_ref(&level.root).is_none() {
        return Err(ApiError::new(
            "Invalid level.dat file (missing world data).",
        ));
    }
    Ok(())
}

fn write_level(path: &Path, level: &LevelNbt) -> ApiResult<()> {
    let mut raw = Vec::with_capacity(4096);
    raw.push(10u8);
    write_modified_utf8(&mut raw, &level.root_name);
    write_payload(&mut raw, &level.root);
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw)?;
    let gz = enc.finish()?;
    atomic_write_bytes(path, &gz)
}

fn compound_get<'a>(items: &'a [(String, Tag)], key: &str) -> Option<&'a Tag> {
    items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn compound_get_mut<'a>(items: &'a mut [(String, Tag)], key: &str) -> Option<&'a mut Tag> {
    items.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// The `Data` compound inside `level.dat` (some tools write its fields directly at the root).
fn data_ref(root: &Tag) -> Option<&[(String, Tag)]> {
    let items = match root {
        Tag::Compound(items) => items,
        _ => return None,
    };
    if let Some(Tag::Compound(data)) = compound_get(items, "Data") {
        return Some(data);
    }
    Some(items)
}

fn data_mut(root: &mut Tag) -> Option<&mut Vec<(String, Tag)>> {
    let items = match root {
        Tag::Compound(items) => items,
        _ => return None,
    };
    let has_data = items
        .iter()
        .any(|(k, v)| k == "Data" && matches!(v, Tag::Compound(_)));
    if has_data {
        match compound_get_mut(items, "Data") {
            Some(Tag::Compound(data)) => Some(data),
            _ => None,
        }
    } else {
        Some(items)
    }
}

fn byte_value(tag: Option<&Tag>) -> Option<i8> {
    match tag {
        Some(Tag::Byte(v)) => Some(*v),
        _ => None,
    }
}

fn difficulty_name(v: i8) -> &'static str {
    match v {
        0 => "peaceful",
        1 => "easy",
        2 => "normal",
        _ => "hard",
    }
}

fn difficulty_id(name: &str) -> Option<i8> {
    match name {
        "peaceful" => Some(0),
        "easy" => Some(1),
        "normal" => Some(2),
        "hard" => Some(3),
        _ => None,
    }
}

fn read_gameplay(root: &Tag) -> (Map<String, Value>, String, bool, bool) {
    let mut gamerules = Map::new();
    let mut difficulty = "normal".to_string();
    let mut hardcore = false;
    let Some(data) = data_ref(root) else {
        return (gamerules, difficulty, hardcore, false);
    };
    if let Some(Tag::Compound(rules)) = compound_get(data, "GameRules") {
        for (k, v) in rules {
            if let Tag::String(s) = v {
                gamerules.insert(k.clone(), Value::String(s.clone()));
            }
        }
    }
    let diff = byte_value(compound_get(data, "Difficulty"))
        .or_else(|| byte_value(compound_get(data, "difficulty")));
    if let Some(d) = diff {
        difficulty = difficulty_name(d).to_string();
    }
    let hc = byte_value(compound_get(data, "hardcore"))
        .or_else(|| byte_value(compound_get(data, "isHardcore")));
    if let Some(h) = hc {
        hardcore = h != 0;
    }
    (gamerules, difficulty, hardcore, true)
}

fn apply_gameplay(
    root: &mut Tag,
    gamerules: &Map<String, Value>,
    difficulty: Option<&str>,
    hardcore: Option<bool>,
) -> ApiResult<()> {
    let data = data_mut(root)
        .ok_or_else(|| ApiError::new("Invalid level.dat file (missing Data section)."))?;
    if !gamerules.is_empty() {
        let idx = data
            .iter()
            .position(|(k, v)| k == "GameRules" && matches!(v, Tag::Compound(_)));
        if idx.is_none() {
            data.push(("GameRules".to_string(), Tag::Compound(Vec::new())));
        }
        let rules = match data
            .iter_mut()
            .find(|(k, _)| k == "GameRules")
            .map(|(_, v)| v)
        {
            Some(Tag::Compound(r)) => r,
            _ => return Err(ApiError::internal("GameRules is not a compound.")),
        };
        for (key, value) in gamerules {
            let s = value_to_gamerule(key, value)?;
            if let Some(existing) = compound_get_mut(rules, key) {
                *existing = Tag::String(s);
            } else {
                rules.push((key.clone(), Tag::String(s)));
            }
        }
    }
    if let Some(diff) = difficulty {
        let id = difficulty_id(diff).ok_or_else(|| {
            ApiError::new("Invalid difficulty (use peaceful, easy, normal or hard).")
        })?;
        if let Some(tag) = compound_get_mut(data, "Difficulty") {
            *tag = Tag::Byte(id);
        } else if let Some(tag) = compound_get_mut(data, "difficulty") {
            *tag = Tag::Byte(id);
        } else {
            data.push(("Difficulty".to_string(), Tag::Byte(id)));
        }
    }
    if let Some(hc) = hardcore {
        let byte = Tag::Byte(if hc { 1 } else { 0 });
        if let Some(tag) = compound_get_mut(data, "hardcore") {
            *tag = byte;
        } else if let Some(tag) = compound_get_mut(data, "isHardcore") {
            *tag = byte;
        } else {
            data.push(("hardcore".to_string(), byte));
        }
    }
    Ok(())
}

fn valid_gamerule_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.as_bytes()[0].is_ascii_alphabetic()
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn value_to_gamerule(key: &str, value: &Value) -> ApiResult<String> {
    if !valid_gamerule_key(key) {
        return Err(ApiError::new(format!("Invalid gamerule name: {key}")));
    }
    let raw = match value {
        Value::Bool(b) => return Ok(if *b { "true".into() } else { "false".into() }),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_string(),
        _ => return Err(ApiError::new(format!("Invalid value for gamerule {key}."))),
    };
    let low = raw.to_ascii_lowercase();
    if low == "true" || low == "false" {
        return Ok(low);
    }
    if raw.len() <= 10 && raw.bytes().all(|b| b.is_ascii_digit()) {
        let n: u64 = raw
            .parse()
            .map_err(|_| ApiError::new(format!("Invalid value for gamerule {key}.")))?;
        if n <= 1_000_000_000 {
            return Ok(n.to_string());
        }
    }
    Err(ApiError::new(format!(
        "Invalid value for gamerule {key} (use true, false or a number)."
    )))
}

// ------------------------------------------------------------------ world listings

fn dim_paths(sd: &Path, world_dir: &Path, world: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let nether = vec![world_dir.join("DIM-1"), sd.join(format!("{world}_nether"))];
    let end = vec![world_dir.join("DIM1"), sd.join(format!("{world}_the_end"))];
    (nether, end)
}

fn existing_dim_size(paths: &[PathBuf]) -> (bool, u64) {
    let mut found = false;
    let mut size = 0u64;
    for p in paths {
        if p.is_dir() && !is_symlink(p) {
            found = true;
            size = size.saturating_add(files::dir_size(p));
        }
    }
    (found, size)
}

/// Lists worlds with sizes per dimension and gameplay data read from `level.dat`.
pub fn worlds_details(sd: &Path) -> ApiResult<Value> {
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(sd) {
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && !ft.is_symlink() {
                dirs.push((e.file_name().to_string_lossy().to_string(), e.path()));
            }
        }
    }
    dirs.sort_by_key(|x| x.0.to_lowercase());
    let mut out = Vec::new();
    for (name, p) in dirs {
        let lvl = p.join("level.dat");
        if !lvl.is_file() || is_symlink(&lvl) {
            continue;
        }
        let size = files::dir_size(&p);
        let modified = fs::metadata(&lvl)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let (nether_paths, end_paths) = dim_paths(sd, &p, &name);
        let (has_nether, nether_size) = existing_dim_size(&nether_paths);
        let (has_end, end_size) = existing_dim_size(&end_paths);
        let mut difficulty = "normal".to_string();
        let mut hardcore = false;
        let mut gamerules = Map::new();
        let mut readable = false;
        if let Ok(level) = read_level(&lvl) {
            let (g, d, h, ok) = read_gameplay(&level.root);
            gamerules = g;
            difficulty = d;
            hardcore = h;
            readable = ok;
        }
        out.push(json!({
            "name": name,
            "size": size,
            "total_size": size.saturating_add(nether_size).saturating_add(end_size),
            "modified": modified,
            "difficulty": difficulty,
            "hardcore": hardcore,
            "gamerules": gamerules,
            "has_nether": has_nether,
            "has_end": has_end,
            "nether_size": nether_size,
            "end_size": end_size,
            "readable": readable,
        }));
    }
    Ok(json!({ "worlds": out }))
}

fn locked_world(
    core: &Core,
    name: &str,
    sd: &Path,
    world_value: Option<&Value>,
) -> ApiResult<(String, PathBuf)> {
    if core.status_of(name) != "stopped" {
        return Err(ApiError::new("Stop the server before changing worlds."));
    }
    let world = match world_value {
        Some(Value::String(s)) => entry_name(s)?,
        _ => return Err(ApiError::new("Invalid world name.")),
    };
    let dir = rel_path(sd, &world)?;
    if is_symlink(&dir) || !dir.is_dir() || !dir.join("level.dat").is_file() {
        return Err(ApiError::not_found("World not found."));
    }
    Ok((world, dir))
}

/// Edits gamerules, difficulty and hardcore flag in a world's `level.dat`.
pub fn set_world_gameplay(
    core: &Core,
    name: &str,
    sd: &Path,
    body: &Map<String, Value>,
) -> ApiResult<Value> {
    let lock = core.server_lock(name);
    let _g = lock.lock();
    let (_world, dir) = locked_world(core, name, sd, body.get("world"))?;
    let lvl = dir.join("level.dat");
    let mut level = read_level(&lvl)?;
    let gamerules: Map<String, Value> = match body.get("gamerules") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err(ApiError::new("Invalid gamerules.")),
    };
    let difficulty = match body.get("difficulty") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let s = s.trim().to_string();
            if difficulty_id(&s).is_none() {
                return Err(ApiError::new(
                    "Invalid difficulty (use peaceful, easy, normal or hard).",
                ));
            }
            Some(s)
        }
        Some(_) => return Err(ApiError::new("Invalid difficulty.")),
    };
    let hardcore = match body.get("hardcore") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(ApiError::new("Invalid value for hardcore.")),
    };
    if gamerules.is_empty() && difficulty.is_none() && hardcore.is_none() {
        return Err(ApiError::new("Nothing to change."));
    }
    core.safety_backup(name, sd, "before-world-change")?;
    apply_gameplay(&mut level.root, &gamerules, difficulty.as_deref(), hardcore)?;
    write_level(&lvl, &level)?;
    Ok(json!({ "ok": true }))
}

/// Deletes only the Nether or only the End of a world (both vanilla `DIM*` folders and the
/// Paper/Spigot `<world>_nether` / `<world>_the_end` siblings, when present).
pub fn delete_world_dimension(
    core: &Core,
    name: &str,
    sd: &Path,
    body: &Map<String, Value>,
) -> ApiResult<Value> {
    let lock = core.server_lock(name);
    let _g = lock.lock();
    let (world, dir) = locked_world(core, name, sd, body.get("world"))?;
    let dimension = match body.get("dimension") {
        Some(Value::String(s)) => s.as_str(),
        _ => return Err(ApiError::new("Invalid dimension.")),
    };
    let (nether, end) = dim_paths(sd, &dir, &world);
    let targets = match dimension {
        "nether" => nether,
        "end" => end,
        _ => return Err(ApiError::new("Invalid dimension (use nether or end).")),
    };
    let existing: Vec<PathBuf> = targets
        .into_iter()
        .filter(|p| p.is_dir() && !is_symlink(p))
        .collect();
    if existing.is_empty() {
        return Err(ApiError::not_found(
            "This dimension was not found in the world.",
        ));
    }
    core.safety_backup(name, sd, "before-world-change")?;
    for p in existing {
        fs::remove_dir_all(&p)?;
    }
    Ok(json!({ "ok": true, "removed": true }))
}

/// Finds the folder that contains `level.dat` inside an extracted world archive.
fn find_world_root(stage: &Path) -> Option<PathBuf> {
    if stage.join("level.dat").is_file() {
        return Some(stage.to_path_buf());
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(rd) = fs::read_dir(stage) {
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && !ft.is_symlink() && e.path().join("level.dat").is_file() {
                candidates.push(e.path());
            }
        }
    }
    candidates.sort();
    candidates.into_iter().next()
}

/// Imports a Minecraft world from a ZIP archive as a new world folder.
pub fn world_import_zip(
    core: &Core,
    name: &str,
    sd: &Path,
    filename: &str,
    data: &[u8],
) -> ApiResult<Value> {
    if data.len() as u64 > MAX_IMPORT_BYTES {
        return Err(ApiError::with_code("File too large.", 413));
    }
    let fname = safe_zip(filename)?;
    let lock = core.server_lock(name);
    let _g = lock.lock();
    if core.status_of(name) != "stopped" {
        return Err(ApiError::new("Stop the server before importing a world."));
    }
    let stem = fname
        .strip_suffix(".zip")
        .or_else(|| fname.strip_suffix(".ZIP"))
        .unwrap_or(&fname);
    let base_name = entry_name(stem).unwrap_or_else(|_| "world".to_string());
    let mut world_name = base_name.clone();
    let mut n = 2;
    while sd.join(&world_name).exists() {
        world_name = format!("{base_name}-{n}");
        n += 1;
    }
    let token = uuid::Uuid::new_v4().simple().to_string();
    let tmp_zip = sd.join(format!(".worldimport-{token}.zip"));
    let stage = sd.join(format!(".worldimport-{token}"));
    fs::create_dir_all(&stage)?;
    let res = (|| -> ApiResult<()> {
        atomic_write_bytes(&tmp_zip, data)?;
        files::extract_zip_to(&tmp_zip, &stage)?;
        let root = find_world_root(&stage).ok_or_else(|| {
            ApiError::new("The ZIP does not contain a Minecraft world (level.dat not found).")
        })?;
        core.safety_backup(name, sd, "before-world-change")?;
        let target = sd.join(&world_name);
        if root == stage {
            fs::rename(&stage, &target)?;
        } else {
            fs::rename(&root, &target)?;
            let _ = fs::remove_dir_all(&stage);
        }
        Ok(())
    })();
    let _ = fs::remove_file(&tmp_zip);
    if res.is_err() || !sd.join(&world_name).exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    res?;
    Ok(json!({ "ok": true, "name": world_name }))
}
