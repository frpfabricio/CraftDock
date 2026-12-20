use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use serde_json::Value;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use url::{Host, Url};

use crate::error::{ApiError, ApiResult};
use crate::util::{is_symlink, temp_sibling, MAX_DOWNLOAD_BYTES, MAX_HTTP_JSON_BYTES, UA};

/// Abstraction over the network so the core can be tested with fake responses.
pub trait Transport: Send + Sync {
    fn get_bytes(&self, url: &str, timeout_secs: u64) -> ApiResult<Vec<u8>>;
    fn get_text(&self, url: &str, timeout_secs: u64) -> ApiResult<String>;
    fn get_json(&self, url: &str, timeout_secs: u64) -> ApiResult<Value>;
    /// POSTs a JSON body and parses a JSON response. Optional so lightweight test transports
    /// only need to implement it when a feature uses it.
    fn post_json(&self, url: &str, body: &Value, timeout_secs: u64) -> ApiResult<Value> {
        let _ = (body, timeout_secs);
        Err(ApiError::upstream(
            format!("POST is not supported while accessing {url}"),
            0,
        ))
    }
    fn download(
        &self,
        url: &str,
        dest: &Path,
        algo: Option<&str>,
        expected: Option<&str>,
    ) -> ApiResult<()>;
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_documentation()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10 carrier-grade NAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] & 0xf0) == 240 // 240.0.0.0/4 reserved
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
        || (seg[0] & 0xffc0) == 0xfe80 // link local fe80::/10
        || (seg[0] == 0x2001 && seg[1] == 0x0db8) // documentation
        || ip.to_ipv4_mapped().map(is_blocked_v4).unwrap_or(false)
}

pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

/// Blocks non-HTTPS URLs, local hostnames, private/loopback IP literals and hostnames
/// that resolve to a private or loopback address (DNS rebinding protection).
pub fn validate_remote_url(url: &str) -> ApiResult<()> {
    if url.is_empty() || url.len() > 2048 {
        return Err(ApiError::new("Invalid remote URL."));
    }
    let parsed = Url::parse(url).map_err(|_| ApiError::new("Invalid remote URL."))?;
    if parsed.scheme() != "https" {
        return Err(ApiError::new("Only HTTPS URLs are allowed."));
    }
    let host = match parsed.host() {
        Some(h) => h,
        None => return Err(ApiError::new("Only HTTPS URLs are allowed.")),
    };
    match host {
        Host::Ipv4(v4) => {
            if is_blocked_v4(v4) {
                return Err(ApiError::new(
                    "Access to private or loopback IP addresses are blocked.",
                ));
            }
            Ok(())
        }
        Host::Ipv6(v6) => {
            if is_blocked_v6(v6) {
                return Err(ApiError::new(
                    "Access to private or loopback IP addresses are blocked.",
                ));
            }
            Ok(())
        }
        Host::Domain(raw) => {
            let host = raw.to_ascii_lowercase();
            let host = host.trim_end_matches('.');
            if host.is_empty()
                || host == "localhost"
                || host == "ip6-localhost"
                || host.ends_with(".local")
                || host.ends_with(".internal")
            {
                return Err(ApiError::new(
                    "Access to local network addresses is blocked.",
                ));
            }
            if let Ok(ip) = host.parse::<IpAddr>() {
                if is_blocked_ip(ip) {
                    return Err(ApiError::new(
                        "Access to private or loopback IP addresses are blocked.",
                    ));
                }
                return Ok(());
            }
            let port = parsed.port_or_known_default().unwrap_or(443);
            let infos = match (host, port).to_socket_addrs() {
                Ok(infos) => infos,
                Err(_) => return Ok(()), // let the HTTP request fail cleanly
            };
            for addr in infos {
                if is_blocked_ip(addr.ip()) {
                    return Err(ApiError::new(
                        "Access to private or loopback IP addresses are blocked.",
                    ));
                }
            }
            Ok(())
        }
    }
}

fn map_reqwest_error(err: reqwest::Error, url: &str) -> ApiError {
    if let Some(status) = err.status() {
        return ApiError::upstream(
            format!(
                "Network error ({}) while accessing {}",
                status.as_u16(),
                url
            ),
            status.as_u16(),
        );
    }
    ApiError::upstream(format!("No internet connection: {err}"), 0)
}

pub struct HttpTransport {
    client: Client,
}

impl HttpTransport {
    pub fn new() -> Self {
        let client = Client::builder()
            .user_agent(UA)
            .redirect(Policy::custom(|attempt| {
                if validate_remote_url(attempt.url().as_str()).is_err() {
                    return attempt.stop();
                }
                if attempt.previous().len() >= 10 {
                    return attempt.stop();
                }
                attempt.follow()
            }))
            .build()
            .expect("failed to build HTTP client");
        HttpTransport { client }
    }

    fn fetch(
        &self,
        url: &str,
        timeout_secs: u64,
        max_bytes: usize,
        accept: Option<&str>,
    ) -> ApiResult<Vec<u8>> {
        validate_remote_url(url)?;
        let mut req = self
            .client
            .get(url)
            .timeout(Duration::from_secs(timeout_secs));
        if let Some(a) = accept {
            req = req.header(reqwest::header::ACCEPT, a);
        }
        let resp = req.send().map_err(|e| map_reqwest_error(e, url))?;
        let status = resp.status();
        if status.is_redirection() {
            return Err(ApiError::new(
                "Redirect blocked: only public HTTPS addresses are allowed.",
            ));
        }
        // 204 No Content is reported as an upstream status (e.g. Mojang "player not found").
        if !status.is_success() || status == reqwest::StatusCode::NO_CONTENT {
            return Err(ApiError::upstream(
                format!(
                    "Network error ({}) while accessing {}",
                    status.as_u16(),
                    url
                ),
                status.as_u16(),
            ));
        }
        if let Some(len) = resp.content_length() {
            if len > max_bytes as u64 {
                return Err(ApiError::new("Remote response too large."));
            }
        }
        let mut buf = Vec::new();
        let mut handle = resp.take((max_bytes as u64).saturating_add(1));
        handle
            .read_to_end(&mut buf)
            .map_err(|e| ApiError::upstream(format!("No internet connection: {e}"), 0))?;
        if buf.len() > max_bytes {
            return Err(ApiError::new("Remote response too large."));
        }
        Ok(buf)
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

enum Hasher {
    Sha1(Sha1),
    Sha256(Sha256),
    Sha512(Sha512),
}

impl Hasher {
    fn new(algo: &str) -> Option<Self> {
        match algo {
            "sha1" => Some(Hasher::Sha1(Sha1::new())),
            "sha256" => Some(Hasher::Sha256(Sha256::new())),
            "sha512" => Some(Hasher::Sha512(Sha512::new())),
            _ => None,
        }
    }
    fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Sha1(h) => h.update(data),
            Hasher::Sha256(h) => h.update(data),
            Hasher::Sha512(h) => h.update(data),
        }
    }
    fn finish(self) -> String {
        match self {
            Hasher::Sha1(h) => hex(&h.finalize()),
            Hasher::Sha256(h) => hex(&h.finalize()),
            Hasher::Sha512(h) => hex(&h.finalize()),
        }
    }
}

/// Streams `reader` into `dest` (through a temporary sibling file), enforcing the size limit
/// and optional checksum. Used by the real downloader and by the tests.
pub fn write_stream<R: Read>(
    reader: &mut R,
    dest: &Path,
    algo: Option<&str>,
    expected: Option<&str>,
    max_bytes: u64,
) -> ApiResult<()> {
    if is_symlink(dest) {
        return Err(ApiError::new("Refusing to write through a symbolic link."));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(dest);
    let mut hasher = match (algo, expected) {
        (Some(a), Some(_)) => match Hasher::new(a) {
            Some(h) => Some(h),
            None => return Err(ApiError::new("Unsupported checksum algorithm.")),
        },
        _ => None,
    };
    let res = (|| -> ApiResult<()> {
        let mut f = fs::File::create(&tmp)?;
        let mut total: u64 = 0;
        let mut buf = [0u8; 65536];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| ApiError::upstream(format!("No internet connection: {e}"), 0))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > max_bytes {
                return Err(ApiError::new(
                    "Downloaded file exceeds maximum allowed size.",
                ));
            }
            f.write_all(&buf[..n])?;
            if let Some(h) = hasher.as_mut() {
                h.update(&buf[..n]);
            }
        }
        f.flush()?;
        f.sync_all()?;
        drop(f);
        if let (Some(h), Some(exp)) = (hasher, expected) {
            if h.finish().to_lowercase() != exp.to_lowercase() {
                return Err(ApiError::with_code(
                    "Downloaded file does not match the expected hash (corrupted download).",
                    500,
                ));
            }
        }
        fs::rename(&tmp, dest)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

impl Transport for HttpTransport {
    fn get_bytes(&self, url: &str, timeout_secs: u64) -> ApiResult<Vec<u8>> {
        self.fetch(
            url,
            timeout_secs,
            MAX_HTTP_JSON_BYTES,
            Some("application/json"),
        )
    }

    fn get_text(&self, url: &str, timeout_secs: u64) -> ApiResult<String> {
        let data = self.fetch(url, timeout_secs, MAX_HTTP_JSON_BYTES, None)?;
        Ok(String::from_utf8_lossy(&data).to_string())
    }

    fn get_json(&self, url: &str, timeout_secs: u64) -> ApiResult<Value> {
        let data = self.get_bytes(url, timeout_secs)?;
        serde_json::from_slice(&data)
            .map_err(|_| ApiError::internal("Invalid response from the remote server."))
    }

    fn post_json(&self, url: &str, body: &Value, timeout_secs: u64) -> ApiResult<Value> {
        validate_remote_url(url)?;
        let resp = self
            .client
            .post(url)
            .timeout(Duration::from_secs(timeout_secs))
            .header(reqwest::header::ACCEPT, "application/json")
            .json(body)
            .send()
            .map_err(|e| map_reqwest_error(e, url))?;
        let status = resp.status();
        if status.is_redirection() {
            return Err(ApiError::new(
                "Redirect blocked: only public HTTPS addresses are allowed.",
            ));
        }
        if !status.is_success() || status == reqwest::StatusCode::NO_CONTENT {
            return Err(ApiError::upstream(
                format!(
                    "Network error ({}) while accessing {}",
                    status.as_u16(),
                    url
                ),
                status.as_u16(),
            ));
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_HTTP_JSON_BYTES as u64 {
                return Err(ApiError::new("Remote response too large."));
            }
        }
        let mut buf = Vec::new();
        let mut handle = resp.take((MAX_HTTP_JSON_BYTES as u64).saturating_add(1));
        handle
            .read_to_end(&mut buf)
            .map_err(|e| ApiError::upstream(format!("No internet connection: {e}"), 0))?;
        if buf.len() > MAX_HTTP_JSON_BYTES {
            return Err(ApiError::new("Remote response too large."));
        }
        serde_json::from_slice(&buf)
            .map_err(|_| ApiError::internal("Invalid response from the remote server."))
    }

    fn download(
        &self,
        url: &str,
        dest: &Path,
        algo: Option<&str>,
        expected: Option<&str>,
    ) -> ApiResult<()> {
        validate_remote_url(url)?;
        if let (Some(a), Some(_)) = (algo, expected) {
            if a != "sha1" && a != "sha256" && a != "sha512" {
                return Err(ApiError::new("Unsupported checksum algorithm."));
            }
        }
        if is_symlink(dest) {
            return Err(ApiError::new("Refusing to write through a symbolic link."));
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let resp = self
            .client
            .get(url)
            .timeout(Duration::from_secs(60))
            .send()
            .map_err(|e| map_reqwest_error(e, url))?;
        let status = resp.status();
        if status.is_redirection() {
            return Err(ApiError::new(
                "Redirect blocked: only public HTTPS addresses are allowed.",
            ));
        }
        if !status.is_success() {
            return Err(ApiError::upstream(
                format!(
                    "Network error ({}) while accessing {}",
                    status.as_u16(),
                    url
                ),
                status.as_u16(),
            ));
        }
        let mut reader = resp;
        write_stream(&mut reader, dest, algo, expected, MAX_DOWNLOAD_BYTES)
    }
}
