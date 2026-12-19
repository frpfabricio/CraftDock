//! Server customization: server icon upload/removal (64x64 PNG).

use std::fs;
use std::path::Path;

use serde_json::{json, Value};

use crate::core::Core;
use crate::error::{ApiError, ApiResult};
use crate::util::{atomic_write_bytes, is_symlink};

pub const MAX_ICON_BYTES: usize = 100 * 1024;
pub const ICON_SIZE: u32 = 64;
const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// Validates that `data` is a 64x64 PNG image (Minecraft's server icon format).
pub fn validate_icon_png(data: &[u8]) -> ApiResult<()> {
    if data.len() > MAX_ICON_BYTES {
        return Err(ApiError::new(
            "The server icon is too large (maximum 100 KB).",
        ));
    }
    if data.len() < 33 || data[..8] != PNG_SIG {
        return Err(ApiError::new("The server icon must be a PNG image."));
    }
    // The first chunk must be IHDR: length (4), "IHDR" (4), width (4), height (4).
    if &data[12..16] != b"IHDR" {
        return Err(ApiError::new("The server icon must be a PNG image."));
    }
    let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    if width != ICON_SIZE || height != ICON_SIZE {
        return Err(ApiError::new(format!(
            "The server icon must be exactly {ICON_SIZE}x{ICON_SIZE} pixels (this one is {width}x{height})."
        )));
    }
    let depth = data[24];
    let color = data[25];
    if !matches!(depth, 1 | 2 | 4 | 8 | 16) || !matches!(color, 0 | 2 | 3 | 4 | 6) {
        return Err(ApiError::new("The server icon is not a valid PNG image."));
    }
    Ok(())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for c in s.bytes() {
        if c == b'=' || c == b'\n' || c == b'\r' || c == b' ' {
            continue;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

fn icon_path(core: &Core, name: &str) -> ApiResult<std::path::PathBuf> {
    let sd = core.sdir_of(name)?;
    Ok(sd.join("server-icon.png"))
}

/// Saves an uploaded PNG as `<server>/server-icon.png`.
pub fn set_server_icon_upload(core: &Core, name: &str, data: &[u8]) -> ApiResult<Value> {
    validate_icon_png(data)?;
    let path = icon_path(core, name)?;
    let lock = core.server_lock(name);
    let _g = lock.lock();
    if is_symlink(&path) {
        return Err(ApiError::new("Refusing to write through a symbolic link."));
    }
    atomic_write_bytes(&path, data)?;
    core.diag(&format!("Updated the server icon of \"{name}\""));
    Ok(json!({
        "ok": true,
        "exists": true,
        "data_url": format!("data:image/png;base64,{}", b64_encode(data)),
    }))
}

pub fn delete_server_icon(core: &Core, name: &str) -> ApiResult<Value> {
    let path = icon_path(core, name)?;
    let lock = core.server_lock(name);
    let _g = lock.lock();
    if is_symlink(&path) {
        return Err(ApiError::new("Refusing to remove a symbolic link."));
    }
    if path.exists() {
        fs::remove_file(&path)?;
        core.diag(&format!("Removed the server icon of \"{name}\""));
    }
    Ok(json!({ "ok": true, "exists": false }))
}

pub fn get_server_icon(core: &Core, name: &str) -> ApiResult<Value> {
    let path = icon_path(core, name)?;
    let ok = path.is_file() && !is_symlink(&path);
    if !ok {
        return Ok(json!({ "exists": false, "data_url": Value::Null }));
    }
    let data = fs::read(&path).unwrap_or_default();
    if data.is_empty() || data.len() > MAX_ICON_BYTES {
        return Ok(json!({ "exists": false, "data_url": Value::Null }));
    }
    Ok(json!({
        "exists": true,
        "data_url": format!("data:image/png;base64,{}", b64_encode(&data)),
    }))
}

pub fn has_server_icon(sd: &Path) -> bool {
    let p = sd.join("server-icon.png");
    p.is_file() && !is_symlink(&p)
}
