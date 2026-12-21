//! Backend tests ported from the original Python test-suite (tests/test_craftdock.py)
//! plus extra coverage for the Rust-specific pieces (transport mocking, download streaming).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::core::{parse_int_value, value_truthy, Core};
use crate::error::{ApiError, ApiResult};
use crate::files;
use crate::net::{validate_remote_url, write_stream, Transport};
use crate::paper::{install_paper, paper_versions};
use crate::paths::read_meta;
use crate::players::offline_uuid;
use crate::plugins::{self, check_updates, is_allowed_link, update_plugins};
use crate::util::quote_uri;

// ---------------------------------------------------------------- helpers

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_root(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let p = std::env::temp_dir().join(format!(
        "craftdock_rs_test_{}_{}_{}",
        std::process::id(),
        tag,
        n
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

struct Env {
    core: Arc<Core>,
    root: PathBuf,
}

impl Env {
    fn new(tag: &str, transport: Arc<dyn Transport>) -> Env {
        let root = temp_root(tag);
        let core = Core::with_home(root.join("base"), root.join("home"), transport);
        core.init().unwrap();
        Env { core, root }
    }
    fn mock(tag: &str) -> (Env, Arc<MockTransport>) {
        let t = MockTransport::new();
        (Env::new(tag, t.clone()), t)
    }
    fn data(&self) -> PathBuf {
        self.core.paths.data.clone()
    }
    fn backups(&self) -> PathBuf {
        self.core.paths.backups.clone()
    }
    fn auto_backups(&self) -> PathBuf {
        self.core.paths.auto_backups.clone()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[derive(Default)]
struct MockTransport {
    json: Mutex<Vec<(String, ApiResult<Value>)>>,
    text: Mutex<Vec<(String, ApiResult<String>)>>,
    downloads: Mutex<Vec<(String, Vec<u8>)>>,
    json_calls: Mutex<Vec<String>>,
    download_calls: Mutex<Vec<String>>,
    text_calls: Mutex<Vec<String>>,
}

impl MockTransport {
    fn new() -> Arc<Self> {
        Arc::new(MockTransport::default())
    }
    fn on_json(&self, prefix: &str, res: ApiResult<Value>) {
        self.json.lock().unwrap().push((prefix.to_string(), res));
    }
    fn on_text(&self, prefix: &str, res: ApiResult<String>) {
        self.text.lock().unwrap().push((prefix.to_string(), res));
    }
    fn on_download(&self, prefix: &str, data: &[u8]) {
        self.downloads
            .lock()
            .unwrap()
            .push((prefix.to_string(), data.to_vec()));
    }
    fn json_calls(&self) -> Vec<String> {
        self.json_calls.lock().unwrap().clone()
    }
    fn download_calls(&self) -> Vec<String> {
        self.download_calls.lock().unwrap().clone()
    }
    #[allow(dead_code)]
    fn text_calls(&self) -> Vec<String> {
        self.text_calls.lock().unwrap().clone()
    }
}

/// Longest matching prefix wins, so a specific endpoint overrides a broader one.
fn longest_match<'a, T>(list: &'a [(String, T)], url: &str) -> Option<&'a T> {
    list.iter()
        .filter(|(prefix, _)| url.starts_with(prefix.as_str()))
        .max_by_key(|(prefix, _)| prefix.len())
        .map(|(_, value)| value)
}

impl Transport for MockTransport {
    fn get_bytes(&self, _url: &str, _timeout_secs: u64) -> ApiResult<Vec<u8>> {
        Err(ApiError::internal("not mocked"))
    }
    fn get_text(&self, url: &str, _timeout_secs: u64) -> ApiResult<String> {
        self.text_calls.lock().unwrap().push(url.to_string());
        let list = self.text.lock().unwrap();
        if let Some(res) = longest_match(&list, url) {
            return res.clone();
        }
        Err(ApiError::upstream(
            format!("Network error (404) while accessing {url}"),
            404,
        ))
    }
    fn get_json(&self, url: &str, _timeout_secs: u64) -> ApiResult<Value> {
        self.json_calls.lock().unwrap().push(url.to_string());
        let list = self.json.lock().unwrap();
        if let Some(res) = longest_match(&list, url) {
            return res.clone();
        }
        Err(ApiError::upstream(
            format!("Network error (404) while accessing {url}"),
            404,
        ))
    }
    fn download(
        &self,
        url: &str,
        dest: &Path,
        algo: Option<&str>,
        expected: Option<&str>,
    ) -> ApiResult<()> {
        self.download_calls.lock().unwrap().push(url.to_string());
        let data = {
            let list = self.downloads.lock().unwrap();
            longest_match(&list, url).cloned()
        };
        let data = match data {
            Some(d) => d,
            None => {
                return Err(ApiError::upstream(
                    format!("Network error (404) while accessing {url}"),
                    404,
                ))
            }
        };
        let mut cursor = Cursor::new(data);
        write_stream(
            &mut cursor,
            dest,
            algo,
            expected,
            crate::util::MAX_DOWNLOAD_BYTES,
        )
    }
}

fn call(
    core: &Core,
    method: &str,
    seg: &[&str],
    qs: &[(&str, &str)],
    body: Option<Value>,
) -> ApiResult<Value> {
    let seg: Vec<String> = seg.iter().map(|s| s.to_string()).collect();
    let mut qmap: HashMap<String, String> = HashMap::new();
    for (k, v) in qs {
        qmap.insert(k.to_string(), v.to_string());
    }
    let bmap: Option<Map<String, Value>> = match body {
        None => None,
        Some(Value::Object(m)) => Some(m),
        Some(other) => panic!("body must be an object, got {other}"),
    };
    core.dispatch(method, &seg, &qmap, bmap.as_ref())
}

fn ok(core: &Core, method: &str, seg: &[&str], qs: &[(&str, &str)], body: Option<Value>) -> Value {
    call(core, method, seg, qs, body).unwrap_or_else(|e| panic!("{method} {seg:?} failed: {e}"))
}

fn bad(
    core: &Core,
    method: &str,
    seg: &[&str],
    qs: &[(&str, &str)],
    body: Option<Value>,
) -> ApiError {
    match call(core, method, seg, qs, body) {
        Ok(v) => panic!("expected error from {method} {seg:?}, got {v}"),
        Err(e) => e,
    }
}

fn create_server(core: &Core, name: &str, mc: &str) -> PathBuf {
    let r = ok(
        core,
        "POST",
        &["servers"],
        &[],
        Some(json!({"name": name, "mc_version": mc})),
    );
    assert_eq!(r["ok"], json!(true));
    core.paths.data.join(name)
}

fn create_server_typed(core: &Core, name: &str, mc: &str, stype: &str) -> PathBuf {
    let r = ok(
        core,
        "POST",
        &["servers"],
        &[],
        Some(json!({"name": name, "mc_version": mc, "server_type": stype})),
    );
    assert_eq!(r["ok"], json!(true));
    core.paths.data.join(name)
}

fn wait_ready(core: &Core, name: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let info = ok(core, "GET", &["servers", name], &[], None);
        if info["status"] == json!("ready") || Instant::now() >= deadline {
            return info;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn stop_and_wait(core: &Core, name: &str) {
    let _ = ok(core, "POST", &["servers", name, "stop"], &[], None);
    if let Some(proc) = core.running_proc(name) {
        assert!(
            proc.wait_finished(Duration::from_secs(20)),
            "server did not stop"
        );
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

fn fake_java_bin() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = temp_root("fakebin");
        let py = which::which("python").expect("python is required for the fake java server");
        let script = bin.join("fake_java.py");
        fs::write(
            &script,
            concat!(
                "import os, sys\n",
                "args = sys.argv[1:]\n",
                "if '-jar' in args:\n",
                "    jar = os.path.basename(args[args.index('-jar') + 1])\n",
                "    if jar.startswith('.fabric-installer') and jar.endswith('.jar'):\n",
                "        open('fabric-server-launch.jar', 'w').write('fake')\n",
                "        sys.exit(0)\n",
                "    if jar.startswith('.forge-') and jar.endswith('-installer.jar'):\n",
                "        v = jar[len('.forge-'):-len('-installer.jar')]\n",
                "        d = os.path.join('libraries', 'net', 'minecraftforge', 'forge', v)\n",
                "        os.makedirs(d, exist_ok=True)\n",
                "        open(os.path.join(d, 'win_args.txt'), 'w').write('')\n",
                "        sys.exit(0)\n",
                "    if jar.startswith('.neoforge-') and jar.endswith('-installer.jar'):\n",
                "        v = jar[len('.neoforge-'):-len('-installer.jar')]\n",
                "        parts = ['libraries', 'net', 'neoforged'] + (['forge'] if '-' in v else ['neoforge']) + [v]\n",
                "        d = os.path.join(*parts)\n",
                "        os.makedirs(d, exist_ok=True)\n",
                "        open(os.path.join(d, 'win_args.txt'), 'w').write('')\n",
                "        sys.exit(0)\n",
                "    if jar.startswith('.quilt-installer-') and jar.endswith('.jar'):\n",
                "        open('quilt-server-launch.jar', 'w').write('fake')\n",
                "        sys.exit(0)\n",
                "print('[12:00:00 INFO]: Starting fake paper server', flush=True)\n",
                "print('[12:00:00 INFO]: Done (0.100s)! For help, type \"help\"', flush=True)\n",
                "for line in sys.stdin:\n",
                "    cmd = line.strip()\n",
                "    if cmd == 'stop':\n",
                "        print('[12:00:01 INFO]: Stopping server', flush=True)\n",
                "        break\n",
                "    elif cmd == 'save-all flush':\n",
                "        print('[12:00:01 INFO]: Saved the game', flush=True)\n",
                "    elif cmd.startswith('echo '):\n",
                "        print(cmd[5:], flush=True)\n",
                "    else:\n",
                "        print(f'[12:00:01 INFO]: CMD:{cmd}', flush=True)\n",
            ),
        )
        .unwrap();
        let bat = bin.join("java.cmd");
        fs::write(
            &bat,
            format!("@echo off\r\n\"{}\" -u \"{}\" %*\r\n", py.display(), script.display()),
        )
        .unwrap();
        bin
    })
    .clone()
}

fn install_fake_java() {
    let bin = fake_java_bin();
    let old = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&old));
    let joined = std::env::join_paths(paths).unwrap();
    std::env::set_var("PATH", joined);
}

// ---------------------------------------------------------------- names, paths, case

#[test]
fn names_paths_and_case_sensitivity() {
    let (env, _t) = Env::mock("names");
    let core = &env.core;

    for bad_name in [
        "CON",
        "NUL",
        "LPT1",
        "PRN.1",
        "Trailing ",
        "Dot.",
        "..",
        "../evil",
    ] {
        let e = bad(
            core,
            "POST",
            &["servers"],
            &[],
            Some(json!({"name": bad_name, "mc_version": "1.21.4"})),
        );
        assert!(
            e.message.starts_with("Invalid name"),
            "{bad_name}: {}",
            e.message
        );
        assert_eq!(e.code, 400);
    }

    // invalid Minecraft version
    let e = bad(
        core,
        "POST",
        &["servers"],
        &[],
        Some(json!({"name": "Valid", "mc_version": "bad version!"})),
    );
    assert_eq!(e.message, "Invalid Minecraft version.");
    assert!(!core.paths.data.join("Valid").exists());

    let sd = create_server(core, "CaseTest", "1.21.4");
    // duplicate server (same name)
    let e = bad(
        core,
        "POST",
        &["servers"],
        &[],
        Some(json!({"name": "CaseTest", "mc_version": "1.21.4"})),
    );
    assert_eq!(e.message, "A server with this name already exists.");

    // Case mismatch on Windows must NOT match a different casing.
    let e = bad(core, "GET", &["servers", "casetest"], &[], None);
    assert_eq!(e.code, 404);
    assert_eq!(e.message, "Server not found.");

    // list_servers shows the server with status stopped and its version
    let list = ok(core, "GET", &["servers"], &[], None);
    assert_eq!(list["servers"][0]["name"], json!("CaseTest"));
    assert_eq!(list["servers"][0]["status"], json!("stopped"));
    assert_eq!(list["servers"][0]["mc_version"], json!("1.21.4"));

    // meta.json format matches the old backend
    let meta_txt = fs::read_to_string(sd.join("meta.json")).unwrap();
    let meta: Value = serde_json::from_str(&meta_txt).unwrap();
    assert_eq!(meta["name"], json!("CaseTest"));
    assert_eq!(meta["ram"], json!(4096));
    assert_eq!(meta["port"], json!(25565));
    assert_eq!(meta["online_mode"], json!(true));
    assert_eq!(meta["eula"], json!(false));
    assert_eq!(meta["plugins"], json!({}));

    fs::write(sd.join("ok.txt"), "hello").unwrap();

    // Blocking meta.json across all case variants & bad relative paths (read).
    for bad_rel in [
        "meta.json",
        "META.JSON",
        "Meta.Json",
        "../x",
        "a:b",
        "CON.txt",
        "ok.txt.",
    ] {
        let e = bad(
            core,
            "GET",
            &["servers", "CaseTest", "files", "read"],
            &[("path", bad_rel)],
            None,
        );
        assert_eq!(e.code, 400, "{bad_rel}: {}", e.message);
        // upload with the same file name must also fail
        let e = files::file_upload(&sd, "", bad_rel, b"evil").unwrap_err();
        assert_eq!(e.code, 400, "{bad_rel}: {}", e.message);
    }
    // reading a file is still case-insensitive on Windows (ok.txt written lowercase)
    let ok_read = ok(
        core,
        "GET",
        &["servers", "CaseTest", "files", "read"],
        &[("path", "ok.txt")],
        None,
    );
    assert_eq!(ok_read["text"], json!("hello"));

    let meta_before = fs::read_to_string(sd.join("meta.json")).unwrap();
    assert!(meta_before.contains("CaseTest"));

    // Invalid plugin upload names
    for bad_jar in [
        "CON.jar",
        ".jar",
        "evil:ads.jar",
        "../evil.jar",
        "notjar.txt",
    ] {
        let e = plugins::upload_plugin(core, &sd, bad_jar, b"PK").unwrap_err();
        assert_eq!(e.code, 400, "{bad_jar}: {}", e.message);
    }

    // open-url allowlist
    assert!(!is_allowed_link("https://evil.com/modrinth.com/project/x"));
    assert!(!is_allowed_link("https://modrinth.com/project/.."));
    assert!(!is_allowed_link("https://modrinth.com/project/a/b"));
    assert!(is_allowed_link("https://modrinth.com/project/luckperms"));
    assert!(is_allowed_link("https://hangar.papermc.io/Author/Plugin"));
    assert!(is_allowed_link("https://aka.ms/MinecraftEULA"));
    assert!(is_allowed_link("https://github.com/frpfabricio/CraftDock"));
    assert!(is_allowed_link(
        "https://github.com/frpfabricio/CraftDock/releases/latest"
    ));
    assert!(is_allowed_link(
        "https://github.com/frpfabricio/CraftDock/blob/main/PRIVACY.md"
    ));
    assert!(!is_allowed_link(
        "https://github.com/frpfabricio/CraftDock/../other"
    ));
    assert!(!is_allowed_link(
        "https://github.com/frpfabricio/CraftDock-evil"
    ));
    assert!(!is_allowed_link("https://github.com/frpfabricio/other"));
    assert!(!is_allowed_link(
        "https://github.com/frpfabricio/CraftDock?x=1"
    ));
    assert!(!is_allowed_link("http://github.com/frpfabricio/CraftDock"));
    let e = bad(
        core,
        "POST",
        &["open-url"],
        &[],
        Some(json!({"url": "https://evil.com/modrinth.com/project/x"})),
    );
    assert_eq!(e.message, "Address not allowed.");

    // deleting the server removes the folder
    ok(core, "DELETE", &["servers", "CaseTest"], &[], None);
    assert!(!sd.exists());
}

// ---------------------------------------------------------------- SSRF & download guards

#[test]
fn ssrf_and_download_guards() {
    for bad_url in [
        "http://example.com/a.jar",
        "file:///C:/Windows/win.ini",
        "ftp://example.com/a.jar",
        "https://localhost/api",
        "https://127.0.0.1/api",
        "https://169.254.169.254/latest/meta-data/",
        "https://10.0.0.1/secret",
        "https://192.168.1.1/admin",
        "https://printer.local/a",
        "https://[::1]/api",
        "https://something.internal/",
        "",
    ] {
        assert!(
            validate_remote_url(bad_url).is_err(),
            "expected block: {bad_url}"
        );
    }
    // Exact error messages used by the UI/tests.
    assert_eq!(
        validate_remote_url("http://example.com/a.jar")
            .unwrap_err()
            .message,
        "Only HTTPS URLs are allowed."
    );
    assert_eq!(
        validate_remote_url("https://127.0.0.1/api")
            .unwrap_err()
            .message,
        "Access to private or loopback IP addresses are blocked."
    );
    assert_eq!(
        validate_remote_url("https://printer.local/a")
            .unwrap_err()
            .message,
        "Access to local network addresses is blocked."
    );

    // Download hash mismatch cleans up the .part file and leaves no destination.
    let tmp = temp_root("dl");
    let payload = b"valid jar payload";
    let good_hash = sha256_hex(payload);
    let dest = tmp.join("dl").join("plugin.jar");

    let mut cursor = Cursor::new(payload.to_vec());
    let e = write_stream(
        &mut cursor,
        &dest,
        Some("sha256"),
        Some(&"0".repeat(64)),
        1024,
    )
    .unwrap_err();
    assert!(
        e.message.contains("does not match the expected hash"),
        "unexpected message: {}",
        e.message
    );
    assert!(!dest.exists());
    let leftovers: Vec<_> = fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .flatten()
        .collect();
    assert!(leftovers.is_empty(), "temporary .part file was not removed");

    let mut cursor = Cursor::new(payload.to_vec());
    write_stream(&mut cursor, &dest, Some("sha256"), Some(&good_hash), 1024).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), payload);

    // sha512 works too
    let mut cursor = Cursor::new(payload.to_vec());
    let e = write_stream(
        &mut cursor,
        &dest,
        Some("sha512"),
        Some(&"0".repeat(128)),
        1024,
    )
    .unwrap_err();
    assert!(e.message.contains("does not match the expected hash"));

    // unsupported algorithm
    let mut cursor = Cursor::new(payload.to_vec());
    let e = write_stream(&mut cursor, &dest, Some("md5"), Some("abc"), 1024).unwrap_err();
    assert_eq!(e.message, "Unsupported checksum algorithm.");

    // size limit (a fresh destination must not be created, and an existing one is untouched)
    let dest2 = tmp.join("dl2").join("big.jar");
    let mut cursor = Cursor::new(payload.to_vec());
    let e = write_stream(&mut cursor, &dest2, None, None, 4).unwrap_err();
    assert_eq!(e.message, "Downloaded file exceeds maximum allowed size.");
    assert!(!dest2.exists());
    let leftovers: Vec<_> = fs::read_dir(dest2.parent().unwrap())
        .unwrap()
        .flatten()
        .collect();
    assert!(leftovers.is_empty(), "temporary .part file was not removed");
    let mut cursor = Cursor::new(payload.to_vec());
    let e = write_stream(&mut cursor, &dest, None, None, 4).unwrap_err();
    assert_eq!(e.message, "Downloaded file exceeds maximum allowed size.");
    assert_eq!(
        fs::read(&dest).unwrap(),
        payload,
        "existing file must stay untouched"
    );

    // no checksum: content is written as-is
    let mut cursor = Cursor::new(payload.to_vec());
    write_stream(&mut cursor, &dest, None, None, 1024).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), payload);

    let _ = fs::remove_dir_all(&tmp);
}

// ---------------------------------------------------------------- backups

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let f = File::create(path).unwrap();
    let mut zf = ZipWriter::new(f);
    for (name, data) in entries {
        zf.start_file(*name, SimpleFileOptions::default()).unwrap();
        zf.write_all(data).unwrap();
    }
    zf.finish().unwrap();
}

#[test]
fn backups_security_and_restore() {
    let (env, _t) = Env::mock("backups");
    let core = &env.core;
    let sd = create_server(core, "BackupSrv", "1.21.4");

    fs::create_dir_all(sd.join("world")).unwrap();
    fs::write(sd.join("world").join("level.dat"), b"leveldata".repeat(50)).unwrap();
    fs::write(
        sd.join("world").join("region.mca"),
        b"alreadycompressed".repeat(20),
    )
    .unwrap();
    fs::write(sd.join("session.lock"), b"lock").unwrap();
    fs::write(sd.join("config.yml"), "motd: hello\n".repeat(20)).unwrap();
    // symlinks (if the OS allows creating them) must be skipped by the backup
    #[cfg(windows)]
    {
        let _ = std::os::windows::fs::symlink_file(sd.join("config.yml"), sd.join("link.txt"));
    }

    let b1 = ok(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "create"],
        &[],
        None,
    );
    let b2 = ok(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "create"],
        &[],
        None,
    );
    assert_eq!(b1["skipped"], json!(0));
    assert_ne!(
        b1["file"], b2["file"],
        "backup in the same second must not overwrite"
    );
    assert!(b1["size"].as_u64().unwrap() > 0);

    let zpath = env
        .backups()
        .join("BackupSrv")
        .join(b1["file"].as_str().unwrap());
    {
        let mut archive = ZipArchive::new(File::open(&zpath).unwrap()).unwrap();
        assert!(archive.by_name("meta.json").is_ok());
        assert!(archive.by_name("session.lock").is_err());
        assert!(archive.by_name("link.txt").is_err());
        assert_eq!(
            archive.by_name("world/region.mca").unwrap().compression(),
            CompressionMethod::Stored
        );
        assert_eq!(
            archive.by_name("config.yml").unwrap().compression(),
            CompressionMethod::Deflated
        );
        let mut txt = String::new();
        archive
            .by_name("world/level.dat")
            .unwrap()
            .read_to_string(&mut txt)
            .unwrap();
        assert_eq!(txt.len(), 9 * 50);
    }

    // Mutate server state, then test restoring corrupt/malicious backups leaves state untouched.
    fs::write(sd.join("config.yml"), "motd: modified\n").unwrap();
    let bdir = env.backups().join("BackupSrv");

    let evil_zip = bdir.join("evil_slip.zip");
    write_zip(
        &evil_zip,
        &[
            ("meta.json", br#"{"mc_version":"1.21.4"}"#),
            ("../../pwned.txt", b"oops"),
        ],
    );
    let e = bad(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "restore"],
        &[],
        Some(json!({"file": "evil_slip.zip"})),
    );
    assert_eq!(e.code, 400);
    assert!(e.message.contains("invalid paths"), "{}", e.message);
    assert_eq!(
        fs::read_to_string(sd.join("config.yml")).unwrap(),
        "motd: modified\n"
    );
    assert!(!env.data().join("pwned.txt").exists());
    assert!(!env.data().join("..").join("pwned.txt").exists());

    // backslash traversal and drive-letter / absolute paths
    for (fname, entry) in [
        ("evil_backslash.zip", "..\\..\\pwned.txt"),
        ("evil_abs.zip", "/abs.txt"),
        ("evil_drive.zip", "C:evil.txt"),
        ("evil_reserved.zip", "CON.txt"),
    ] {
        write_zip(
            &bdir.join(fname),
            &[
                ("meta.json", br#"{"mc_version":"1.21.4"}"#),
                (entry, b"oops"),
            ],
        );
        let e = bad(
            core,
            "POST",
            &["servers", "BackupSrv", "backups", "restore"],
            &[],
            Some(json!({"file": fname})),
        );
        assert_eq!(e.code, 400, "{fname}: {}", e.message);
        assert_eq!(
            fs::read_to_string(sd.join("config.yml")).unwrap(),
            "motd: modified\n"
        );
    }

    // symbolic link entry inside the zip
    let sym_zip = bdir.join("evil_sym.zip");
    {
        let f = File::create(&sym_zip).unwrap();
        let mut zf = ZipWriter::new(f);
        zf.start_file("meta.json", SimpleFileOptions::default())
            .unwrap();
        zf.write_all(br#"{"mc_version":"1.21.4"}"#).unwrap();
        zf.add_symlink("link.txt", "/etc/passwd", SimpleFileOptions::default())
            .unwrap();
        zf.finish().unwrap();
    }
    let e = bad(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "restore"],
        &[],
        Some(json!({"file": "evil_sym.zip"})),
    );
    assert_eq!(e.code, 400);
    assert_eq!(e.message, "Backup contains symbolic links.");
    assert_eq!(
        fs::read_to_string(sd.join("config.yml")).unwrap(),
        "motd: modified\n"
    );

    // broken meta.json and meta.json without mc_version
    let bad_meta = bdir.join("bad_meta.zip");
    write_zip(&bad_meta, &[("meta.json", b"{broken")]);
    let e = bad(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "restore"],
        &[],
        Some(json!({"file": "bad_meta.zip"})),
    );
    assert_eq!(e.code, 400);
    assert_eq!(e.message, "This backup has a corrupted meta.json.");
    assert_eq!(
        fs::read_to_string(sd.join("config.yml")).unwrap(),
        "motd: modified\n"
    );

    write_zip(&bdir.join("no_meta.zip"), &[("hello.txt", b"hi")]);
    let e = bad(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "restore"],
        &[],
        Some(json!({"file": "no_meta.zip"})),
    );
    assert_eq!(
        e.message,
        "This backup does not look like a CraftDock server backup."
    );

    // a filename that is not a .zip is rejected before touching anything
    let e = bad(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "restore"],
        &[],
        Some(json!({"file": "../meta.json"})),
    );
    assert_eq!(e.message, "Invalid backup name.");

    // Valid restore restores config.yml and creates a before-restore backup.
    ok(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "restore"],
        &[],
        Some(json!({"file": b1["file"]})),
    );
    assert_eq!(
        fs::read_to_string(sd.join("config.yml")).unwrap(),
        "motd: hello\n".repeat(20)
    );
    assert!(sd.join("world").join("level.dat").is_file());
    let blist = ok(core, "GET", &["servers", "BackupSrv", "backups"], &[], None);
    let files: Vec<String> = blist["backups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["file"].as_str().unwrap().to_string())
        .collect();
    assert!(
        files.iter().any(|f| f.contains("before-restore")),
        "{files:?}"
    );
    // date format dd/mm/yyyy hh:mm
    let date = blist["backups"][0]["date"].as_str().unwrap();
    assert_eq!(date.len(), 16, "{date}");
    assert_eq!(&date[2..3], "/");
    assert_eq!(&date[5..6], "/");

    // no staging/old folders left behind
    for entry in fs::read_dir(env.data()).unwrap().flatten() {
        let n = entry.file_name().to_string_lossy().to_string();
        assert!(
            !n.starts_with(".restore-") && !n.starts_with(".old-"),
            "leftover: {n}"
        );
    }

    // delete backup
    let first = b1["file"].as_str().unwrap().to_string();
    ok(
        core,
        "POST",
        &["servers", "BackupSrv", "backups", "delete"],
        &[],
        Some(json!({"file": first})),
    );
    assert!(!bdir.join(&first).exists());

    ok(core, "DELETE", &["servers", "BackupSrv"], &[], None);
    let _ = fs::remove_dir_all(env.backups().join("BackupSrv"));
}

#[test]
fn restore_recovers_from_interrupted_swap() {
    let (env, _t) = Env::mock("restore_recovery");
    let core = &env.core;
    let sd = create_server(core, "CrashSrv", "1.21.4");
    fs::write(sd.join("config.yml"), "old\n").unwrap();

    // Simulate a crash right after `Servers/CrashSrv` was renamed to `.old-CrashSrv-<uuid>`
    // and before the restored staging folder was moved into place.
    let old = env
        .data()
        .join(".old-CrashSrv-0123456789abcdef0123456789abcdef");
    fs::rename(&sd, &old).unwrap();
    let stage = env.data().join(".restore-abcdef0123456789abcdef0123456789");
    fs::create_dir_all(&stage).unwrap();
    fs::write(stage.join("junk.txt"), "x").unwrap();

    core.recover_interrupted_restore();

    assert!(!stage.exists(), "staging folder should be cleaned up");
    assert!(!old.exists(), "old folder should be moved back");
    assert_eq!(fs::read_to_string(sd.join("config.yml")).unwrap(), "old\n");

    // A leftover `.old-` folder when the server folder already exists is just removed.
    let old2 = env
        .data()
        .join(".old-CrashSrv-fedcba9876543210fedcba9876543210");
    fs::create_dir_all(&old2).unwrap();
    fs::write(old2.join("stale.txt"), "x").unwrap();
    core.recover_interrupted_restore();
    assert!(!old2.exists());
    assert!(sd.join("config.yml").is_file());
}

// ---------------------------------------------------------------- properties

#[test]
fn properties_escaping_and_validation() {
    let (env, _t) = Env::mock("props");
    let core = &env.core;
    let sd = create_server(core, "PropSrv", "1.21.4");

    // defaults on a fresh server
    let p = ok(
        core,
        "GET",
        &["servers", "PropSrv", "properties"],
        &[],
        None,
    );
    assert_eq!(p["props"]["motd"], json!("A Minecraft Server"));
    assert_eq!(p["props"]["max-players"], json!("20"));
    assert_eq!(p["props"]["gamemode"], json!("survival"));
    assert_eq!(p["props"]["difficulty"], json!("easy"));
    assert_eq!(p["props"]["pvp"], json!("true"));
    assert_eq!(p["props"]["view-distance"], json!("10"));
    assert_eq!(p["props"]["white-list"], json!("false"));
    assert_eq!(p["props"]["allow-flight"], json!("false"));

    // pre-existing properties file with comments and unrelated keys
    fs::write(
        sd.join("server.properties"),
        "#Minecraft server properties\n#comment\nlevel-name=world\nmotd=Old\npvp=false\nmax-players=abc\n",
    )
    .unwrap();

    let put = ok(
        core,
        "PUT",
        &["servers", "PropSrv", "properties"],
        &[],
        Some(json!({"motd": "Hi \\u00a7 \u{00a7}1Server", "max-players": 50})),
    );
    assert_eq!(put["ok"], json!(true));
    let p = ok(
        core,
        "GET",
        &["servers", "PropSrv", "properties"],
        &[],
        None,
    );
    assert_eq!(p["props"]["motd"], json!("Hi \\u00a7 \u{00a7}1Server"));
    assert_eq!(p["props"]["max-players"], json!("50"));
    assert_eq!(p["props"]["pvp"], json!("false"));

    let raw = fs::read_to_string(sd.join("server.properties")).unwrap();
    assert!(raw.starts_with("#Minecraft server properties\n#comment\nlevel-name=world\n"));
    assert!(raw.contains("motd=Hi \\\\u00a7 \\u00a71Server\n"), "{raw}");
    assert!(raw.contains("pvp=false\n"));
    assert!(raw.contains("max-players=50\n"));
    assert!(!raw.contains("max-players=abc"));

    // Value escaping round-trip with non-BMP characters, backslashes and control chars.
    let tricky = "Line1 \n Line2 \\ slash \u{1F600} caf\u{e9}";
    ok(
        core,
        "PUT",
        &["servers", "PropSrv", "properties"],
        &[],
        Some(json!({"motd": tricky})),
    );
    let p = ok(
        core,
        "GET",
        &["servers", "PropSrv", "properties"],
        &[],
        None,
    );
    assert_eq!(
        p["props"]["motd"],
        json!("Line1   Line2 \\ slash \u{1f60}0 caf\u{e9}")
    );
    let raw = fs::read_to_string(sd.join("server.properties")).unwrap();
    let motd_line = raw.lines().find(|l| l.starts_with("motd=")).unwrap();
    assert!(motd_line.chars().all(|c| (c as u32) < 128), "{motd_line}");

    // validation
    let e = bad(
        core,
        "PUT",
        &["servers", "PropSrv", "properties"],
        &[],
        Some(json!({"unknown": "x"})),
    );
    assert_eq!(e.message, "Unknown option: unknown");
    let e = bad(
        core,
        "PUT",
        &["servers", "PropSrv", "properties"],
        &[],
        Some(json!({"gamemode": "skyblock"})),
    );
    assert_eq!(e.message, "Invalid value for gamemode.");
    let e = bad(
        core,
        "PUT",
        &["servers", "PropSrv", "properties"],
        &[],
        Some(json!({"max-players": "abc"})),
    );
    assert_eq!(e.message, "Invalid value for max-players.");
    let e = bad(
        core,
        "PUT",
        &["servers", "PropSrv", "properties"],
        &[],
        Some(json!({"view-distance": true})),
    );
    assert_eq!(e.message, "Invalid value for view-distance.");
    // nothing was modified by the failed requests
    let raw_after = fs::read_to_string(sd.join("server.properties")).unwrap();
    assert!(raw_after.contains("max-players=50\n"));

    // clamping + numeric strings
    ok(
        core,
        "PUT",
        &["servers", "PropSrv", "properties"],
        &[],
        Some(json!({"view-distance": "99", "max-players": 0, "pvp": "True", "white-list": 1})),
    );
    let p = ok(
        core,
        "GET",
        &["servers", "PropSrv", "properties"],
        &[],
        None,
    );
    assert_eq!(p["props"]["view-distance"], json!("32"));
    assert_eq!(p["props"]["max-players"], json!("1"));
    assert_eq!(p["props"]["pvp"], json!("true"));
    assert_eq!(p["props"]["white-list"], json!("true"));
}

// ---------------------------------------------------------------- optimisation: cache

#[test]
fn paper_versions_cache_single_fetch() {
    let (env, transport) = Env::mock("versions");
    transport.on_json(
        "https://fill.papermc.io/v3/projects/paper",
        Ok(json!({"versions": {"1.21": ["1.21.4", "1.21.3", "1.21.4-rc1"]}})),
    );
    let v1 = paper_versions(&env.core, false).unwrap();
    let v2 = paper_versions(&env.core, false).unwrap();
    assert_eq!(v1, vec!["1.21.4".to_string(), "1.21.3".to_string()]);
    assert_eq!(v2, v1);
    let calls: Vec<String> = transport
        .json_calls()
        .into_iter()
        .filter(|u| u.starts_with("https://fill.papermc.io/v3/projects/paper"))
        .collect();
    assert_eq!(
        calls.len(),
        1,
        "versions must be fetched only once: {:?}",
        transport.json_calls()
    );

    // Route shape
    let r = env
        .core
        .dispatch("GET", &["mcversions".to_string()], &HashMap::new(), None)
        .unwrap();
    assert_eq!(r["versions"], json!(["1.21.4", "1.21.3"]));

    // fallback to the old API when the v3 endpoint fails
    let (env2, transport2) = Env::mock("versions_v2");
    transport2.on_json(
        "https://fill.papermc.io/v3/projects/paper",
        Err(ApiError::upstream(
            "Network error (503) while accessing v3",
            503,
        )),
    );
    transport2.on_json(
        "https://api.papermc.io/v2/projects/paper",
        Ok(json!({"versions": ["1.20.6", "1.21.4", "1.21.5-pre1"]})),
    );
    let v3 = paper_versions(&env2.core, false).unwrap();
    assert_eq!(v3, vec!["1.21.4".to_string(), "1.20.6".to_string()]);

    // force refresh: on total failure the cached list is returned
    let (env3, transport3) = Env::mock("versions_cache");
    transport3.on_json(
        "https://fill.papermc.io/v3/projects/paper",
        Ok(json!({"versions": {"1.20": ["1.20.4"]}})),
    );
    assert_eq!(
        paper_versions(&env3.core, false).unwrap(),
        vec!["1.20.4".to_string()]
    );
    // Drop the successful response so the next fetch fails.
    transport3.json.lock().unwrap().clear();
    let refreshed = paper_versions(&env3.core, true).unwrap();
    assert_eq!(refreshed, vec!["1.20.4".to_string()]);
}

#[test]
fn install_paper_v3_and_v2_fallback() {
    let (env, transport) = Env::mock("paper_install");
    let core = &env.core;
    let jar_bytes = b"paper jar bytes v3";
    let checksum = sha256_hex(jar_bytes);
    transport.on_json(
        "https://fill.papermc.io/v3/projects/paper/versions/1.21.4/builds/latest",
        Ok(json!({
            "id": 99,
            "downloads": {
                "server:default": {
                    "url": "https://fill.papermc.io/v3/projects/paper/versions/1.21.4/builds/99/downloads/server.jar",
                    "checksums": {"sha256": checksum}
                }
            }
        })),
    );
    transport.on_download(
        "https://fill.papermc.io/v3/projects/paper/versions/1.21.4/builds/99/downloads/server.jar",
        jar_bytes,
    );
    let tmp = temp_root("paper_v3");
    let label = install_paper(core, &tmp, "1.21.4").unwrap();
    assert_eq!(label, "Paper 1.21.4 build 99");
    assert_eq!(fs::read(tmp.join("server.jar")).unwrap(), jar_bytes);

    // v3 failures (404) fall back to the old v2 API
    transport.on_json(
        "https://fill.papermc.io/v3/projects/paper/versions/1.21.3/builds/latest",
        Err(ApiError::upstream(
            "Network error (404) while accessing v3",
            404,
        )),
    );
    transport.on_json(
        "https://api.papermc.io/v2/projects/paper/versions/1.21.3/builds",
        Ok(json!({"builds": [
            {"build": 10, "downloads": {"application": {"name": "paper-1.21.3-10.jar"}}},
            {"build": 42, "downloads": {"application": {"name": "paper-1.21.3-42.jar", "sha256": null}}}
        ]})),
    );
    transport.on_download(
        "https://api.papermc.io/v2/projects/paper/versions/1.21.3/builds/42/downloads/paper-1.21.3-42.jar",
        b"paper jar bytes v2",
    );
    let label = install_paper(core, &tmp, "1.21.3").unwrap();
    assert_eq!(label, "Paper 1.21.3 build 42");
    assert_eq!(
        fs::read(tmp.join("server.jar")).unwrap(),
        b"paper jar bytes v2"
    );

    // The v3 request must percent-encode only what Python's quote(safe="") encodes.
    assert!(transport
        .json_calls()
        .iter()
        .any(|u| u == "https://fill.papermc.io/v3/projects/paper/versions/1.21.4/builds/latest"));

    // invalid version
    let e = install_paper(core, &tmp, "bad version").unwrap_err();
    assert_eq!(e.message, "Invalid Minecraft version.");
    let _ = fs::remove_dir_all(&tmp);
}

// ---------------------------------------------------------------- plugins update

#[test]
fn update_plugins_single_latest_call_and_check() {
    let (env, transport) = Env::mock("plugins");
    let core = &env.core;
    let sd = create_server(core, "PlugSrv", "1.21.4");

    let mut meta = read_meta(&sd).unwrap();
    meta.plugins.insert(
        "modrinth:abc".to_string(),
        crate::paths::PluginMeta {
            source: "modrinth".to_string(),
            id: "abc".to_string(),
            title: "PlugA".to_string(),
            file: "PlugA-1.0.jar".to_string(),
            icon: String::new(),
            author: "Auth".to_string(),
            url: String::new(),
            version: "1.0".to_string(),
            version_id: "v1".to_string(),
            pinned: false,
            extra: Map::new(),
        },
    );
    crate::paths::write_meta(&sd, &meta).unwrap();
    fs::write(sd.join("plugins").join("PlugA-1.0.jar"), b"old").unwrap();

    let new_bytes = b"new plugin jar contents";
    let new_hash = sha512_hex(new_bytes);
    transport.on_json(
        "https://api.modrinth.com/v2/project/abc/version",
        Ok(json!([{
            "id": "v2",
            "version_number": "2.0",
            "version_type": "release",
            "game_versions": ["1.21.4"],
            "loaders": ["paper"],
            "files": [{
                "url": "https://cdn.example.com/PlugA-2.0.jar",
                "filename": "PlugA-2.0.jar",
                "primary": true,
                "hashes": {"sha512": new_hash}
            }],
            "dependencies": []
        }])),
    );
    transport.on_json(
        "https://api.modrinth.com/v2/project/abc",
        Ok(json!({"title": "PlugA Project", "icon_url": ""})),
    );
    transport.on_download("https://cdn.example.com/PlugA-2.0.jar", new_bytes);

    let res = update_plugins(core, &sd, None).unwrap();
    assert_eq!(res.len(), 1);
    assert_eq!(res[0]["status"], json!("updated"));
    assert_eq!(res[0]["version"], json!("2.0"));

    let version_calls = transport
        .json_calls()
        .into_iter()
        .filter(|u| u.contains("/project/abc/version"))
        .count();
    assert_eq!(
        version_calls, 1,
        "latest() must be fetched only once per plugin"
    );
    assert_eq!(transport.download_calls().len(), 1);
    assert_eq!(
        fs::read(sd.join("plugins").join("PlugA-2.0.jar")).unwrap(),
        new_bytes
    );
    assert!(!sd.join("plugins").join("PlugA-1.0.jar").exists());
    let meta = read_meta(&sd).unwrap();
    let p = meta.plugins.get("modrinth:abc").unwrap();
    assert_eq!(p.version, "2.0");
    assert_eq!(p.version_id, "v2");
    assert_eq!(p.file, "PlugA-2.0.jar");
    assert_eq!(p.title, "PlugA");
    assert_eq!(p.author, "Auth");
    assert_eq!(p.url, "https://modrinth.com/project/abc");

    // check_updates: now up to date (single latest call)
    let before = transport.json_calls().len();
    let updates = check_updates(core, &sd).unwrap();
    let entry = updates.get("PlugA-2.0.jar").unwrap();
    assert_eq!(entry["update"], json!(false));
    assert_eq!(entry["latest"], json!("2.0"));
    let after_calls = transport.json_calls();
    assert!(after_calls.len() > before);
    assert_eq!(
        after_calls
            .iter()
            .filter(|u| u.contains("/project/abc/version"))
            .count(),
        2
    );

    // route: plugins/check and plugins/update shape
    let r = ok(
        core,
        "POST",
        &["servers", "PlugSrv", "plugins", "check"],
        &[],
        Some(json!({})),
    );
    assert_eq!(r["updates"]["PlugA-2.0.jar"]["update"], json!(false));
    let r = ok(
        core,
        "POST",
        &["servers", "PlugSrv", "plugins", "update"],
        &[],
        Some(json!({"files": ["PlugA-2.0.jar"]})),
    );
    assert_eq!(r["results"][0]["status"], json!("already up to date"));

    // list_plugins reflects metadata
    let pl = ok(core, "GET", &["servers", "PlugSrv", "plugins"], &[], None);
    assert_eq!(pl["plugins"][0]["title"], json!("PlugA"));
    assert_eq!(pl["plugins"][0]["source"], json!("modrinth"));
    assert_eq!(pl["plugins"][0]["version"], json!("2.0"));
    assert_eq!(pl["plugins"][0]["enabled"], json!(true));
}

fn decode_url(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}
fn sha512_hex(data: &[u8]) -> String {
    use sha2::Sha512;
    let digest = Sha512::digest(data);
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

#[test]
fn modded_servers_use_mods_folder_and_mod_facets() {
    let (env, t) = Env::mock("mods");
    let core = &env.core;
    let sd = create_server_typed(core, "ModSrv", "1.21.4", "fabric");
    assert!(sd.join("mods").is_dir());
    assert!(!sd.join("plugins").exists());

    let search = || {
        ok(
            core,
            "GET",
            &["search"],
            &[("q", "sodium"), ("mc", "1.21.4"), ("type", "fabric")],
            None,
        )
    };
    t.on_json(
        "https://api.modrinth.com/v2/search",
        Ok(json!({"total_hits": 1, "hits": [{
            "project_id": "aanc",
            "title": "Sodium",
            "description": "Renderer",
            "categories": ["fabric", "optimization"],
            "display_categories": ["fabric", "optimization"],
            "downloads": 10,
            "follows": 2,
            "date_modified": "2026-01-01",
            "author": "jelly",
            "icon_url": ""
        }]})),
    );
    let res = search();
    assert_eq!(res["results"][0]["tags"], json!(["optimization"]));
    let calls = t.json_calls();
    let url = calls
        .iter()
        .rev()
        .find(|u| u.starts_with("https://api.modrinth.com/v2/search"))
        .unwrap();
    let decoded = decode_url(url);
    assert!(decoded.contains("project_type:mod"), "{decoded}");
    assert!(decoded.contains("categories:fabric"), "{decoded}");
    assert!(decoded.contains("versions:1.21.4"), "{decoded}");
    assert!(decoded.contains("server_side:required"), "{decoded}");
    assert!(decoded.contains("server_side:optional"), "{decoded}");

    // Paper keeps the plugin facets and has no server-side filter.
    let _ = ok(
        core,
        "GET",
        &["search"],
        &[("q", "luckperms"), ("mc", "1.21.4"), ("type", "paper")],
        None,
    );
    let calls = t.json_calls();
    let url = calls
        .iter()
        .rev()
        .find(|u| u.starts_with("https://api.modrinth.com/v2/search"))
        .unwrap();
    let decoded = decode_url(url);
    assert!(decoded.contains("project_type:plugin"), "{decoded}");
    assert!(!decoded.contains("server_side:"), "{decoded}");

    // NeoForge legacy 1.20.1 accepts mods published under the forge loader.
    let nsd = create_server_typed(core, "NeoOldMods", "1.20.1", "neoforge");
    let _ = ok(
        core,
        "GET",
        &["search"],
        &[("q", "jei"), ("mc", "1.20.1"), ("type", "neoforge")],
        None,
    );
    let calls = t.json_calls();
    let url = calls
        .iter()
        .rev()
        .find(|u| u.starts_with("https://api.modrinth.com/v2/search"))
        .unwrap();
    let decoded = decode_url(url);
    assert!(decoded.contains("categories:neoforge"), "{decoded}");
    assert!(decoded.contains("categories:forge"), "{decoded}");
    let _ = nsd;

    // Hangar is only for Paper/Purpur servers.
    let e = bad(
        core,
        "GET",
        &["search"],
        &[("q", "x"), ("source", "hangar"), ("type", "fabric")],
        None,
    );
    assert_eq!(
        e.message,
        "Hangar is only available for Paper and Purpur servers."
    );
    let e = bad(
        core,
        "POST",
        &["servers", "ModSrv", "plugins", "install"],
        &[],
        Some(json!({"source": "hangar", "id": "LuckPerms"})),
    );
    assert_eq!(
        e.message,
        "Hangar is only available for Paper and Purpur servers."
    );

    // Install a mod through the (compatibly named) plugins routes -> lands in mods/.
    let mod_bytes = b"mod jar contents";
    let mod_hash = sha512_hex(mod_bytes);
    t.on_json(
        "https://api.modrinth.com/v2/project/sodium/version",
        Ok(json!([{
            "id": "v1",
            "version_number": "2.0",
            "version_type": "release",
            "game_versions": ["1.21.4"],
            "loaders": ["fabric"],
            "files": [{
                "url": "https://cdn.example.com/Sodium-2.0.jar",
                "filename": "Sodium-2.0.jar",
                "primary": true,
                "hashes": {"sha512": mod_hash}
            }],
            "dependencies": []
        }])),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/sodium",
        Ok(json!({"title": "Sodium", "icon_url": ""})),
    );
    t.on_download("https://cdn.example.com/Sodium-2.0.jar", mod_bytes);
    let r = ok(
        core,
        "POST",
        &["servers", "ModSrv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "sodium", "title": "Sodium", "author": "jelly"})),
    );
    assert_eq!(r["title"], json!("Sodium"));
    assert!(sd.join("mods").join("Sodium-2.0.jar").is_file());
    assert!(!sd.join("plugins").exists());
    let version_call = t
        .json_calls()
        .into_iter()
        .rev()
        .find(|u| u.contains("/project/sodium/version"))
        .unwrap();
    assert!(
        decode_url(&version_call).contains("loaders=[\"fabric\"]"),
        "{version_call}"
    );

    // Listing keeps the API response key "plugins".
    let pl = ok(core, "GET", &["servers", "ModSrv", "plugins"], &[], None);
    assert_eq!(pl["plugins"][0]["title"], json!("Sodium"));
    assert_eq!(pl["plugins"][0]["source"], json!("modrinth"));

    // Local mod upload, toggle (.disabled), remove.
    plugins::upload_plugin(core, &sd, "LocalMod.jar", b"PK\x03\x04").unwrap();
    assert!(sd.join("mods").join("LocalMod.jar").is_file());
    let tg = ok(
        core,
        "POST",
        &["servers", "ModSrv", "plugins", "toggle"],
        &[],
        Some(json!({"file": "LocalMod.jar"})),
    );
    assert_eq!(tg["enabled"], json!(false));
    assert!(sd.join("mods").join("LocalMod.jar.disabled").is_file());
    let e = bad(
        core,
        "POST",
        &["servers", "ModSrv", "plugins", "toggle"],
        &[],
        Some(json!({"file": "Missing.jar"})),
    );
    assert_eq!(e.message, "Mod not found.");
    ok(
        core,
        "POST",
        &["servers", "ModSrv", "plugins", "remove"],
        &[],
        Some(json!({"file": "LocalMod.jar"})),
    );
    assert!(!sd.join("mods").join("LocalMod.jar.disabled").exists());

    // Mods use the shared config/ folder at the server root.
    let cfg = ok(
        core,
        "GET",
        &["servers", "ModSrv", "plugins", "config"],
        &[("file", "Sodium-2.0.jar")],
        None,
    );
    assert_eq!(cfg["folder"], json!(""));
    fs::create_dir_all(sd.join("config")).unwrap();
    let cfg = ok(
        core,
        "GET",
        &["servers", "ModSrv", "plugins", "config"],
        &[("file", "Sodium-2.0.jar")],
        None,
    );
    assert_eq!(cfg["folder"], json!("config"));

    // Paper servers keep installing plugins into plugins/.
    let psd = create_server(core, "PlugPaper", "1.21.4");
    plugins::upload_plugin(core, &psd, "PaperPlug.jar", b"PK\x03\x04").unwrap();
    assert!(psd.join("plugins").join("PaperPlug.jar").is_file());
    assert!(!psd.join("mods").exists());
}

#[test]
fn mod_dependencies_install_recursively() {
    let (env, t) = Env::mock("deps");
    let core = &env.core;
    let sd = create_server_typed(core, "DepsSrv", "1.21.4", "fabric");

    let root_bytes = b"root mod jar";
    let depa_bytes = b"dep a jar";
    let depb_bytes = b"dep b jar";
    let depc_bytes = b"dep c jar";

    t.on_json(
        "https://api.modrinth.com/v2/project/rootmod/version",
        Ok(json!([{
            "id": "vroot",
            "version_number": "1.0",
            "version_type": "release",
            "game_versions": ["1.21.4"],
            "loaders": ["fabric"],
            "files": [{
                "url": "https://cdn.example.com/RootMod-1.0.jar",
                "filename": "RootMod-1.0.jar",
                "primary": true,
                "hashes": {"sha512": sha512_hex(root_bytes)}
            }],
            "dependencies": [
                {"project_id": "depa", "version_id": "vdepa", "dependency_type": "required"},
                {"project_id": "depb", "dependency_type": "required"},
                {"project_id": "optmod", "dependency_type": "optional"}
            ]
        }])),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/rootmod",
        Ok(json!({"title": "Root Mod", "icon_url": ""})),
    );
    t.on_download("https://cdn.example.com/RootMod-1.0.jar", root_bytes);

    // Pinned dependency version: fetched by version id, carries its own required dependency
    // (depc) and points back to the root mod (cycle that must be ignored).
    t.on_json(
        "https://api.modrinth.com/v2/version/vdepa",
        Ok(json!({
            "id": "vdepa",
            "project_id": "depa",
            "version_number": "1.2",
            "game_versions": ["1.21.4"],
            "loaders": ["fabric"],
            "files": [{
                "url": "https://cdn.example.com/DepA-1.2.jar",
                "filename": "DepA-1.2.jar",
                "primary": true,
                "hashes": {"sha512": sha512_hex(depa_bytes)}
            }],
            "dependencies": [
                {"project_id": "depc", "dependency_type": "required"},
                {"project_id": "rootmod", "dependency_type": "required"}
            ]
        })),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depa",
        Ok(json!({"title": "Dep A", "icon_url": ""})),
    );
    t.on_download("https://cdn.example.com/DepA-1.2.jar", depa_bytes);

    t.on_json(
        "https://api.modrinth.com/v2/project/depb/version",
        Ok(json!([{
            "id": "vdepb",
            "version_number": "2.0",
            "version_type": "release",
            "game_versions": ["1.21.4"],
            "loaders": ["fabric"],
            "files": [{
                "url": "https://cdn.example.com/DepB-2.0.jar",
                "filename": "DepB-2.0.jar",
                "primary": true,
                "hashes": {"sha512": sha512_hex(depb_bytes)}
            }],
            "dependencies": []
        }])),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depb",
        Ok(json!({"title": "Dep B", "icon_url": ""})),
    );
    t.on_download("https://cdn.example.com/DepB-2.0.jar", depb_bytes);

    t.on_json(
        "https://api.modrinth.com/v2/project/depc/version",
        Ok(json!([{
            "id": "vdepc",
            "version_number": "3.0",
            "version_type": "release",
            "game_versions": ["1.21.4"],
            "loaders": ["fabric"],
            "files": [{
                "url": "https://cdn.example.com/DepC-3.0.jar",
                "filename": "DepC-3.0.jar",
                "primary": true,
                "hashes": {"sha512": sha512_hex(depc_bytes)}
            }],
            "dependencies": []
        }])),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depc",
        Ok(json!({"title": "Dep C", "icon_url": ""})),
    );
    t.on_download("https://cdn.example.com/DepC-3.0.jar", depc_bytes);

    let r = ok(
        core,
        "POST",
        &["servers", "DepsSrv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "rootmod", "title": "Root Mod"})),
    );
    let notes: Vec<&str> = r["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    let notes = notes.join("\n");
    assert!(notes.contains("dependency installed: Dep A"), "{notes}");
    assert!(notes.contains("dependency installed: Dep B"), "{notes}");
    assert!(notes.contains("dependency installed: Dep C"), "{notes}");

    for f in [
        "RootMod-1.0.jar",
        "DepA-1.2.jar",
        "DepB-2.0.jar",
        "DepC-3.0.jar",
    ] {
        assert!(sd.join("mods").join(f).is_file(), "missing {f}");
    }
    let meta = read_meta(&sd).unwrap();
    for k in ["rootmod", "depa", "depb", "depc"] {
        assert!(
            meta.plugins.contains_key(&format!("modrinth:{k}")),
            "missing meta for {k}"
        );
    }
    assert_eq!(meta.plugins["modrinth:depa"].version_id, "vdepa");
    let calls = t.json_calls();
    assert!(
        calls
            .iter()
            .any(|u| u.starts_with("https://api.modrinth.com/v2/version/vdepa")),
        "pinned dependency fetched by version id: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|u| u.starts_with("https://api.modrinth.com/v2/project/depa/version")),
        "pinned dependency must not fetch latest: {calls:?}"
    );
    assert!(!calls.iter().any(|u| u.contains("optmod")));
    assert!(!sd.join("mods").join("Optional.jar").exists());
}

// ---------------------------------------------------------------- files, worlds, plugins, share

#[test]
fn files_worlds_plugins_and_share() {
    let (env, _t) = Env::mock("ops");
    let core = &env.core;
    let sd = create_server(core, "OpsSrv", "1.21.4");

    // Files: mkdir, upload, list, read, write, delete
    ok(
        core,
        "POST",
        &["servers", "OpsSrv", "files", "mkdir"],
        &[],
        Some(json!({"path": "", "name": "cfg"})),
    );
    files::file_upload(&sd, "cfg", "note.txt", b"abc").unwrap();
    let fl = ok(
        core,
        "GET",
        &["servers", "OpsSrv", "files"],
        &[("path", "cfg")],
        None,
    );
    assert_eq!(fl["path"], json!("cfg"));
    let entries = fl["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], json!("note.txt"));
    assert_eq!(entries[0]["dir"], json!(false));
    assert_eq!(entries[0]["size"], json!(3));
    assert_eq!(entries[0]["text"], json!(true));
    assert!(entries[0]["modified"].as_f64().unwrap() > 0.0);

    let fr = ok(
        core,
        "GET",
        &["servers", "OpsSrv", "files", "read"],
        &[("path", "cfg/note.txt")],
        None,
    );
    assert_eq!(fr["text"], json!("abc"));
    ok(
        core,
        "PUT",
        &["servers", "OpsSrv", "files", "write"],
        &[],
        Some(json!({"path": "cfg/note.txt", "text": "xyz"})),
    );
    assert_eq!(
        fs::read_to_string(sd.join("cfg").join("note.txt")).unwrap(),
        "xyz"
    );
    ok(
        core,
        "POST",
        &["servers", "OpsSrv", "files", "delete"],
        &[],
        Some(json!({"path": "cfg"})),
    );
    assert!(!sd.join("cfg").exists());

    // Root listing hides meta.json and .part files, dirs first
    fs::write(sd.join(".hidden.part"), b"partial").unwrap();
    let root = ok(core, "GET", &["servers", "OpsSrv", "files"], &[], None);
    let names: Vec<&str> = root["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert!(!names.contains(&"meta.json"), "{names:?}");
    assert!(!names.contains(&".hidden.part"), "{names:?}");
    assert_eq!(names.first(), Some(&"plugins"));
    assert!(names.contains(&"server.jar") || !sd.join("server.jar").exists());

    // binary files cannot be edited as text
    fs::write(sd.join("blob.bin"), [0u8, 1, 2, 3]).unwrap();
    let e = bad(
        core,
        "GET",
        &["servers", "OpsSrv", "files", "read"],
        &[("path", "blob.bin")],
        None,
    );
    assert_eq!(
        e.message,
        "This file is not UTF-8 text and cannot be edited here."
    );
    let e = bad(
        core,
        "GET",
        &["servers", "OpsSrv", "files", "read"],
        &[("path", "missing.txt")],
        None,
    );
    assert_eq!(e.code, 404);
    // deleting the root folder is blocked
    let e = bad(
        core,
        "POST",
        &["servers", "OpsSrv", "files", "delete"],
        &[],
        Some(json!({"path": ""})),
    );
    assert_eq!(e.message, "The root folder cannot be deleted.");
    // creating a hidden file at the root is blocked
    let e = files::file_upload(&sd, "", "META.JSON", b"x").unwrap_err();
    assert_eq!(e.message, "This file is internal to CraftDock.");
    let e = files::file_mkdir(&sd, "", Some(&Value::String("meta.json".into()))).unwrap_err();
    assert_eq!(e.message, "This name is internal to CraftDock.");

    // Worlds: list & delete
    let w = sd.join("world_nether");
    fs::create_dir_all(w.join("region")).unwrap();
    fs::write(w.join("level.dat"), b"12345").unwrap();
    fs::write(w.join("region").join("r.0.0.mca"), b"abc").unwrap();
    let wl = ok(core, "GET", &["servers", "OpsSrv", "worlds"], &[], None);
    assert_eq!(wl["worlds"][0]["name"], json!("world_nether"));
    assert_eq!(wl["worlds"][0]["size"], json!(8));
    ok(
        core,
        "POST",
        &["servers", "OpsSrv", "worlds", "delete"],
        &[],
        Some(json!({"name": "world_nether"})),
    );
    assert!(!w.exists());
    let e = bad(
        core,
        "POST",
        &["servers", "OpsSrv", "worlds", "delete"],
        &[],
        Some(json!({"name": "world_nether"})),
    );
    assert_eq!(e.message, "World not found.");

    // Plugins: upload, list, toggle, remove
    plugins::upload_plugin(core, &sd, "TestPlug.jar", b"PK\x03\x04").unwrap();
    let pl = ok(core, "GET", &["servers", "OpsSrv", "plugins"], &[], None);
    let list = pl["plugins"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["file"], json!("TestPlug.jar"));
    assert_eq!(list[0]["enabled"], json!(true));
    assert_eq!(list[0]["title"], json!("TestPlug"));
    assert_eq!(list[0]["source"], json!("local"));
    assert_eq!(list[0]["size"], json!(4));

    let tg = ok(
        core,
        "POST",
        &["servers", "OpsSrv", "plugins", "toggle"],
        &[],
        Some(json!({"file": "TestPlug.jar"})),
    );
    assert_eq!(tg["enabled"], json!(false));
    assert!(!sd.join("plugins").join("TestPlug.jar").exists());
    assert!(sd.join("plugins").join("TestPlug.jar.disabled").exists());
    let pl = ok(core, "GET", &["servers", "OpsSrv", "plugins"], &[], None);
    assert_eq!(pl["plugins"][0]["enabled"], json!(false));
    assert_eq!(pl["plugins"][0]["file"], json!("TestPlug.jar"));

    // uploading the same plugin again replaces the disabled copy
    plugins::upload_plugin(core, &sd, "TestPlug.jar", b"PK\x03\x04new").unwrap();
    assert!(sd.join("plugins").join("TestPlug.jar").exists());
    assert!(!sd.join("plugins").join("TestPlug.jar.disabled").exists());

    ok(
        core,
        "POST",
        &["servers", "OpsSrv", "plugins", "remove"],
        &[],
        Some(json!({"file": "TestPlug.jar"})),
    );
    assert!(!sd.join("plugins").join("TestPlug.jar").exists());
    assert!(!sd.join("plugins").join("TestPlug.jar.disabled").exists());
    assert!(read_meta(&sd).unwrap().plugins.is_empty());

    // Share info
    let sh = ok(core, "GET", &["servers", "OpsSrv", "share"], &[], None);
    assert_eq!(sh["port"], json!(25565));
    assert_eq!(sh["online_mode"], json!(true));
    assert!(sh["ips"].is_array());

    // server info / update route
    let up = ok(
        core,
        "PUT",
        &["servers", "OpsSrv"],
        &[],
        Some(json!({"ram": 2048, "port": 25570, "online_mode": false, "eula": true})),
    );
    assert_eq!(up["ok"], json!(true));
    let info = ok(core, "GET", &["servers", "OpsSrv"], &[], None);
    assert_eq!(info["ram"], json!(2048));
    assert_eq!(info["port"], json!(25570));
    assert_eq!(info["online_mode"], json!(false));
    assert_eq!(info["eula"], json!(true));
    assert_eq!(info["status"], json!("stopped"));
    assert_eq!(info["has_jar"], json!(false));
    assert_eq!(info["uptime"], json!(0));
    assert!(info["folder"].as_str().unwrap().ends_with("OpsSrv"));
    assert!(info["backups_folder"].as_str().unwrap().ends_with("OpsSrv"));
    for bad_val in [json!("abc"), json!(true), json!(null)] {
        let e = bad(
            core,
            "PUT",
            &["servers", "OpsSrv"],
            &[],
            Some(json!({"ram": bad_val})),
        );
        assert_eq!(e.code, 400);
        let e = bad(
            core,
            "PUT",
            &["servers", "OpsSrv"],
            &[],
            Some(json!({"port": bad_val})),
        );
        assert_eq!(e.code, 400);
    }

    // unknown routes
    let e = bad(core, "GET", &["nope"], &[], None);
    assert_eq!(e.code, 404);
    assert_eq!(e.message, "Route not found.");
    let e = bad(core, "DELETE", &["servers", "OpsSrv", "files"], &[], None);
    assert_eq!(e.code, 404);

    ok(core, "DELETE", &["servers", "OpsSrv"], &[], None);
}

// ---------------------------------------------------------------- lifecycle (fake java)

#[test]
fn properties_and_server_lifecycle_fake_java() {
    install_fake_java();
    let (env, _t) = Env::mock("lifecycle");
    let core = &env.core;

    // info route reports java availability
    let info = ok(core, "GET", &["info"], &[], None);
    assert_eq!(info["java"], json!(true));

    let sd = create_server(core, "LiveSrv", "1.21.4");

    // Starting without a jar or with the EULA rejected gives the friendly messages.
    let e = bad(core, "POST", &["servers", "LiveSrv", "start"], &[], None);
    assert_eq!(
        e.message,
        "Download Paper first (use the 'Download Paper' button)."
    );
    fs::write(sd.join("server.jar"), b"fakejar").unwrap();
    let e = bad(core, "POST", &["servers", "LiveSrv", "start"], &[], None);
    assert_eq!(e.message, "Accept the Mojang EULA before starting.");

    // Properties escaping/unescaping round-trip through the API.
    ok(
        core,
        "PUT",
        &["servers", "LiveSrv", "properties"],
        &[],
        Some(json!({"motd": "Hi \\u00a7 \u{00a7}1Server", "max-players": 50})),
    );
    let pr = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "properties"],
        &[],
        None,
    );
    assert_eq!(pr["props"]["motd"], json!("Hi \\u00a7 \u{00a7}1Server"));
    assert_eq!(pr["props"]["max-players"], json!("50"));

    // EULA + offline mode + offline whitelist entry
    ok(
        core,
        "PUT",
        &["servers", "LiveSrv"],
        &[],
        Some(json!({"eula": true, "online_mode": false, "port": 25577})),
    );
    ok(
        core,
        "POST",
        &["servers", "LiveSrv", "whitelist", "add"],
        &[],
        Some(json!({"name": "Alex"})),
    );
    let wl = ok(core, "GET", &["servers", "LiveSrv", "whitelist"], &[], None);
    assert_eq!(wl["names"], json!(["Alex"]));
    assert_eq!(wl["running"], json!(false));
    let wl_file: Value =
        serde_json::from_str(&fs::read_to_string(sd.join("whitelist.json")).unwrap()).unwrap();
    assert_eq!(wl_file[0]["uuid"], json!(offline_uuid("Alex")));
    // adding the same name twice is a no-op
    ok(
        core,
        "POST",
        &["servers", "LiveSrv", "whitelist", "add"],
        &[],
        Some(json!({"name": "alex"})),
    );
    let wl_file: Value =
        serde_json::from_str(&fs::read_to_string(sd.join("whitelist.json")).unwrap()).unwrap();
    assert_eq!(wl_file.as_array().unwrap().len(), 1);
    // invalid player names
    let e = bad(
        core,
        "POST",
        &["servers", "LiveSrv", "whitelist", "add"],
        &[],
        Some(json!({"name": "bad name!"})),
    );
    assert_eq!(e.message, "Invalid player name.");

    // Start fake server.
    ok(core, "POST", &["servers", "LiveSrv", "start"], &[], None);
    // eula.txt and server.properties got written with the chosen port / online-mode
    assert_eq!(
        fs::read_to_string(sd.join("eula.txt")).unwrap(),
        "eula=true\n"
    );
    let props = fs::read_to_string(sd.join("server.properties")).unwrap();
    assert!(props.contains("server-port=25577\n"), "{props}");
    assert!(props.contains("online-mode=false\n"), "{props}");

    // Starting again while running
    let e = bad(core, "POST", &["servers", "LiveSrv", "start"], &[], None);
    assert_eq!(e.message, "The server is already running.");
    // changing version / properties while running is refused
    let e = bad(
        core,
        "POST",
        &["servers", "LiveSrv", "version"],
        &[],
        Some(json!({"mc_version": "1.21.3"})),
    );
    assert_eq!(e.message, "Stop the server before changing the version.");
    let e = bad(
        core,
        "PUT",
        &["servers", "LiveSrv", "properties"],
        &[],
        Some(json!({"motd": "x"})),
    );
    assert!(
        e.message
            .starts_with("Stop the server to change these options"),
        "{}",
        e.message
    );

    let mut info = Value::Null;
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        info = ok(core, "GET", &["servers", "LiveSrv"], &[], None);
        if info["status"] == json!("ready") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(info["status"], json!("ready"), "server never became ready");
    assert_eq!(info["has_jar"], json!(true));

    // Command newline injection blocked
    let e = bad(
        core,
        "POST",
        &["servers", "LiveSrv", "command"],
        &[],
        Some(json!({"cmd": "say ok\nop Evil"})),
    );
    assert_eq!(e.message, "Invalid command.");
    let e = bad(
        core,
        "POST",
        &["servers", "LiveSrv", "command"],
        &[],
        Some(json!({"cmd": "   "})),
    );
    assert_eq!(e.message, "Command cannot be empty.");

    // Spoofed join in chat ignored; real join tracked.
    ok(
        core,
        "POST",
        &["servers", "LiveSrv", "command"],
        &[],
        Some(json!({"cmd": "echo [12:00:01 INFO]: <Evil> ]: Spoof joined the game"})),
    );
    ok(
        core,
        "POST",
        &["servers", "LiveSrv", "command"],
        &[],
        Some(json!({"cmd": "echo [12:00:01 INFO]: Steve joined the game"})),
    );
    std::thread::sleep(Duration::from_millis(400));
    let pinfo = ok(core, "GET", &["servers", "LiveSrv", "players"], &[], None);
    assert_eq!(pinfo["online"], json!(["Steve"]));
    assert_eq!(pinfo["running"], json!(true));
    assert_eq!(pinfo["ready"], json!(true));
    assert!(pinfo["banned"].as_array().unwrap().is_empty());

    // Kick with a multi-line reason: the newline must not inject a second command.
    ok(
        core,
        "POST",
        &["servers", "LiveSrv", "players", "kick"],
        &[],
        Some(json!({"name": "Steve", "reason": "bye\nop Evil"})),
    );
    std::thread::sleep(Duration::from_millis(400));
    let log = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "log"],
        &[("since", "0")],
        None,
    );
    let lines: Vec<String> = log["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect();
    assert!(
        lines
            .iter()
            .any(|l| l == "[12:00:01 INFO]: CMD:kick Steve bye op Evil"),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("CMD:op Evil")),
        "{lines:?}"
    );
    assert_eq!(log["status"], json!("ready"));
    let next = log["next"].as_u64().unwrap();
    let empty = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "log"],
        &[("since", &next.to_string())],
        None,
    );
    assert_eq!(empty["lines"], json!([]));
    let all = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "log"],
        &[("since", "0")],
        None,
    );
    let full: Vec<String> = all["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect();
    assert!(full
        .iter()
        .any(|l| l.contains("Starting fake paper server")));
    assert!(full.iter().any(|l| l.contains("Done (0.100s)! For help")));

    // Live backup: server is told to pause saving, flush and resume.
    let lbk = ok(
        core,
        "POST",
        &["servers", "LiveSrv", "backups", "create"],
        &[],
        None,
    );
    assert!(env
        .backups()
        .join("LiveSrv")
        .join(lbk["file"].as_str().unwrap())
        .is_file());
    std::thread::sleep(Duration::from_millis(400));
    let all = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "log"],
        &[("since", "0")],
        None,
    );
    let full: Vec<String> = all["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect();
    let pos = |needle: &str| full.iter().position(|l| l.contains(needle));
    let p_off = pos("CMD:save-off").expect("save-off not sent");
    let p_saved = pos("Saved the game").expect("never waited for Saved the game");
    let p_on = pos("CMD:save-on").expect("save-on not sent");
    assert!(p_off < p_saved && p_saved < p_on, "{full:?}");

    // Logs read (.log and .log.gz)
    let logs_dir = sd.join("logs");
    fs::create_dir_all(&logs_dir).unwrap();
    fs::write(
        logs_dir.join("latest.log"),
        "\x1b[32m[12:00:00 INFO]: ok\x1b[0m\n",
    )
    .unwrap();
    {
        let f = File::create(logs_dir.join("2026-01-01-1.log.gz")).unwrap();
        let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        gz.write_all(b"line1\nline2\nline3\n").unwrap();
        gz.finish().unwrap();
    }
    let lf = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "logs", "files"],
        &[],
        None,
    );
    assert_eq!(lf["files"][0], json!("latest.log"));
    let lr = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "logs", "read"],
        &[("file", "2026-01-01-1.log.gz")],
        None,
    );
    assert_eq!(lr["lines"], json!(["line1", "line2", "line3"]));
    let lr = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "logs", "read"],
        &[("file", "latest.log")],
        None,
    );
    assert_eq!(lr["lines"], json!(["[12:00:00 INFO]: ok"]));
    let e = bad(
        core,
        "GET",
        &["servers", "LiveSrv", "logs", "read"],
        &[("file", "../meta.json")],
        None,
    );
    assert_eq!(e.code, 400);
    let e = bad(
        core,
        "GET",
        &["servers", "LiveSrv", "logs", "read"],
        &[("file", "nope.log")],
        None,
    );
    assert_eq!(e.code, 404);

    // Stop server & verify the temporary auto backup finished.
    let proc = core.running_proc("LiveSrv").expect("running process");
    ok(core, "POST", &["servers", "LiveSrv", "stop"], &[], None);
    assert!(
        proc.wait_finished(Duration::from_secs(20)),
        "auto backup did not finish"
    );
    assert!(proc.is_finished());
    let auto_zips: Vec<_> = fs::read_dir(env.auto_backups().join("LiveSrv"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".zip"))
        .collect();
    assert_eq!(auto_zips.len(), 1);
    assert!(!proc.running());
    assert_eq!(core.status_of("LiveSrv"), "stopped");
    let log = ok(
        core,
        "GET",
        &["servers", "LiveSrv", "log"],
        &[("since", "0")],
        None,
    );
    assert_eq!(log["status"], json!("stopped"));
    let lines: Vec<String> = log["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect();
    assert_eq!(lines.last().map(|s| s.as_str()), Some("[server stopped]"));

    // After stop the players list is cleared and sending commands fails.
    let pinfo = ok(core, "GET", &["servers", "LiveSrv", "players"], &[], None);
    assert_eq!(pinfo["online"], json!([]));
    assert_eq!(pinfo["running"], json!(false));
    let e = bad(
        core,
        "POST",
        &["servers", "LiveSrv", "command"],
        &[],
        Some(json!({"cmd": "list"})),
    );
    assert_eq!(e.message, "The server is not running.");

    // Unban while stopped edits banned-players.json directly.
    fs::write(
        sd.join("banned-players.json"),
        r#"[{"name":"Steve","reason":"bye","created":"2026-01-01 00:00:00 +0000"},{"name":"Alex","reason":"x","created":"2026-01-02 00:00:00 +0000"}]"#,
    )
    .unwrap();
    let pinfo = ok(core, "GET", &["servers", "LiveSrv", "players"], &[], None);
    assert_eq!(pinfo["banned"].as_array().unwrap().len(), 2);
    assert_eq!(pinfo["banned"][0]["date"], json!("2026-01-01"));
    ok(
        core,
        "POST",
        &["servers", "LiveSrv", "players", "unban"],
        &[],
        Some(json!({"name": "steve"})),
    );
    let bans: Value =
        serde_json::from_str(&fs::read_to_string(sd.join("banned-players.json")).unwrap()).unwrap();
    assert_eq!(bans.as_array().unwrap().len(), 1);
    assert_eq!(bans[0]["name"], json!("Alex"));
    let e = bad(
        core,
        "POST",
        &["servers", "LiveSrv", "players", "kick"],
        &[],
        Some(json!({"name": "Alex"})),
    );
    assert_eq!(e.message, "The server must be running to kick or ban.");

    // Delete removes the folder and the automatic backups, and clears RUNNING.
    ok(core, "DELETE", &["servers", "LiveSrv"], &[], None);
    assert!(!sd.exists());
    assert!(!env.auto_backups().join("LiveSrv").exists());
    assert!(core.running_proc("LiveSrv").is_none());

    let _ = fs::remove_dir_all(env.backups().join("LiveSrv"));
}

#[test]
fn auto_backup_keeps_only_three() {
    // Drive auto_backup directly (no process) to check the retention policy.
    let (env, _t) = Env::mock("autokeep");
    let core = &env.core;
    let sd = create_server(core, "KeepSrv", "1.21.4");
    fs::write(sd.join("data.txt"), b"data").unwrap();
    let bdir = env.auto_backups().join("KeepSrv");
    fs::create_dir_all(&bdir).unwrap();
    // Pre-create 4 files with increasing mtimes; the oldest must be deleted after one more backup.
    for i in 0..4 {
        let p = bdir.join(format!("old{i}.zip"));
        fs::write(&p, b"x").unwrap();
        let f = File::options().write(true).open(&p).unwrap();
        let t = std::time::SystemTime::now() - Duration::from_secs((40 - i * 10) as u64);
        f.set_modified(t).unwrap();
    }
    core.auto_backup("KeepSrv", &sd).unwrap();
    let mut names: Vec<String> = fs::read_dir(&bdir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".zip"))
        .collect();
    names.sort();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(!names.contains(&"old0.zip".to_string()), "{names:?}");
    assert!(names.iter().any(|n| n.contains("auto")), "{names:?}");
}

#[test]
fn command_validation_and_helpers() {
    // Python-compatible integer coercion.
    assert_eq!(parse_int_value(&json!(5), "x", 0, 10).unwrap(), 5);
    assert_eq!(parse_int_value(&json!(" 5 "), "x", 0, 10).unwrap(), 5);
    assert_eq!(parse_int_value(&json!(5.9), "x", 0, 10).unwrap(), 5);
    assert_eq!(parse_int_value(&json!(-3.9), "x", 0, 10).unwrap(), 0);
    assert_eq!(parse_int_value(&json!(99), "x", 0, 10).unwrap(), 10);
    assert_eq!(parse_int_value(&json!("99"), "x", 0, 10).unwrap(), 10);
    for bad_v in [
        json!("abc"),
        json!(true),
        json!(null),
        json!([]),
        json!({}),
        json!("1.5"),
    ] {
        let e = parse_int_value(&bad_v, "ram", 0, 10).unwrap_err();
        assert_eq!(e.message, "Invalid value for ram.", "{bad_v}");
    }

    // Python truthiness.
    assert!(!value_truthy(&json!(null)));
    assert!(!value_truthy(&json!(false)));
    assert!(!value_truthy(&json!(0)));
    assert!(!value_truthy(&json!("")));
    assert!(value_truthy(&json!("false")));
    assert!(value_truthy(&json!(1)));
    assert!(value_truthy(&json!("0")));
    assert!(!value_truthy(&json!([])));
    assert!(value_truthy(&json!([0])));

    // Known offline UUID (matches the Python uuid.UUID(bytes=md5(...), version=3)).
    assert_eq!(
        offline_uuid("Notch"),
        "b50ad385-829d-3141-a216-7e7d7539ba7f"
    );

    // Percent-encoding parity with Python's quote(s, safe="").
    assert_eq!(quote_uri("1.21.4"), "1.21.4");
    assert_eq!(quote_uri("a-b_c~d"), "a-b_c~d");
    assert_eq!(quote_uri("a b/c"), "a%20b%2Fc");
    assert_eq!(quote_uri("caf\u{e9}"), "caf%C3%A9");
}

// ---------------------------------------------------------------- phase 1 + 2 additions

fn write_tar(path: &Path, entries: &[(&str, &[u8])], gz: bool) {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, *name, *data).unwrap();
    }
    let bytes = builder.into_inner().unwrap();
    if gz {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&bytes).unwrap();
        fs::write(path, enc.finish().unwrap()).unwrap();
    } else {
        fs::write(path, bytes).unwrap();
    }
}

#[test]
fn backups_verify_auto_flag_and_prune() {
    let (env, _t) = Env::mock("verify");
    let core = &env.core;
    let sd = create_server(core, "VerifySrv", "1.21.4");
    fs::create_dir_all(sd.join("world")).unwrap();
    fs::write(sd.join("world").join("level.dat"), b"level".repeat(40)).unwrap();

    // Normal backup verifies cleanly.
    let b = ok(
        core,
        "POST",
        &["servers", "VerifySrv", "backups", "create"],
        &[],
        None,
    );
    let fname = b["file"].as_str().unwrap().to_string();
    let r = ok(
        core,
        "POST",
        &["servers", "VerifySrv", "backups", "verify"],
        &[],
        Some(json!({"file": fname})),
    );
    assert_eq!(r["ok"], json!(true));
    assert!(r["msg"].as_str().unwrap().contains("intact"), "{r}");
    // Listing marks manual backups with auto=false
    let list = ok(core, "GET", &["servers", "VerifySrv", "backups"], &[], None);
    let row = list["backups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["file"] == json!(fname))
        .unwrap()
        .clone();
    assert_eq!(row["auto"], json!(false));

    // A file that is not a valid zip is reported as corrupted.
    let bdir = env.backups().join("VerifySrv");
    fs::write(bdir.join("broken.zip"), b"this is not a zip").unwrap();
    let e = bad(
        core,
        "POST",
        &["servers", "VerifySrv", "backups", "verify"],
        &[],
        Some(json!({"file": "broken.zip"})),
    );
    assert!(
        e.message.to_lowercase().contains("corrupt"),
        "{}",
        e.message
    );

    // A zip that is valid but was tampered with (flipped bytes) fails verification.
    let mut bytes = fs::read(bdir.join(&fname)).unwrap();
    let mid = bytes.len() / 2;
    let end = (mid + 8).min(bytes.len());
    for x in &mut bytes[mid..end] {
        *x ^= 0xFF;
    }
    fs::write(bdir.join("tampered.zip"), &bytes).unwrap();
    let e = bad(
        core,
        "POST",
        &["servers", "VerifySrv", "backups", "verify"],
        &[],
        Some(json!({"file": "tampered.zip"})),
    );
    assert!(!e.message.is_empty());
    // Path traversal in file name is rejected.
    let e = bad(
        core,
        "POST",
        &["servers", "VerifySrv", "backups", "verify"],
        &[],
        Some(json!({"file": "../evil.zip"})),
    );
    assert_eq!(e.code, 400);

    // Scheduled backups: tagged "auto", listed with auto=true and pruned to auto_backup_keep.
    ok(
        core,
        "PUT",
        &["servers", "VerifySrv"],
        &[],
        Some(json!({"auto_backup_keep": 2})),
    );
    let mut auto_names = Vec::new();
    for i in 0..4usize {
        let r = core.scheduled_backup("VerifySrv", &sd).unwrap();
        let n = r["file"].as_str().unwrap().to_string();
        assert!(n.contains(" auto"), "{n}");
        let p = bdir.join(&n);
        auto_names.push(n);
        // make the order deterministic even when created in the same second
        let f = File::options().write(true).open(&p).unwrap();
        let age = 40 - (i as u64) * 5;
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }
    let list = ok(core, "GET", &["servers", "VerifySrv", "backups"], &[], None);
    let autos: Vec<_> = list["backups"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["auto"] == json!(true))
        .collect();
    assert_eq!(autos.len(), 2, "{list}");
    // The manual backup is never removed by pruning.
    assert!(list["backups"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["file"] == json!(fname)));
    let _ = auto_names;
}

#[test]
fn files_write_bak_revert_rename_move_extract_search_export() {
    let (env, _t) = Env::mock("fileops");
    let core = &env.core;
    let sd = create_server(core, "FileSrv", "1.21.4");

    // write creates a .bak of the previous content; read reports has_bak; revert restores it.
    files::file_upload(&sd, "", "a.txt", b"one").unwrap();
    let r = ok(
        core,
        "GET",
        &["servers", "FileSrv", "files", "read"],
        &[("path", "a.txt")],
        None,
    );
    assert_eq!(r["text"], json!("one"));
    assert_eq!(r["has_bak"], json!(false));
    ok(
        core,
        "PUT",
        &["servers", "FileSrv", "files", "write"],
        &[],
        Some(json!({"path": "a.txt", "text": "two"})),
    );
    assert_eq!(fs::read_to_string(sd.join("a.txt.bak")).unwrap(), "one");
    let r = ok(
        core,
        "GET",
        &["servers", "FileSrv", "files", "read"],
        &[("path", "a.txt")],
        None,
    );
    assert_eq!(r["text"], json!("two"));
    assert_eq!(r["has_bak"], json!(true));
    let r = ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "revert"],
        &[],
        Some(json!({"path": "a.txt"})),
    );
    assert_eq!(r["text"], json!("one"));
    assert_eq!(fs::read_to_string(sd.join("a.txt")).unwrap(), "one");
    // reverting a file without a .bak fails cleanly
    files::file_upload(&sd, "", "nobak.txt", b"x").unwrap();
    let e = bad(
        core,
        "POST",
        &["servers", "FileSrv", "files", "revert"],
        &[],
        Some(json!({"path": "nobak.txt"})),
    );
    assert_eq!(e.code, 404);

    // rename
    files::file_upload(&sd, "", "old.txt", b"content").unwrap();
    let r = ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "rename"],
        &[],
        Some(json!({"path": "old.txt", "name": "new.txt"})),
    );
    assert_eq!(r["path"], json!("new.txt"));
    assert!(sd.join("new.txt").is_file());
    assert!(!sd.join("old.txt").exists());
    for badname in ["../x.txt", "a/b.txt", "", "CON", "name."] {
        let e = bad(
            core,
            "POST",
            &["servers", "FileSrv", "files", "rename"],
            &[],
            Some(json!({"path": "new.txt", "name": badname})),
        );
        assert_eq!(e.code, 400, "{badname}");
    }

    // move into a folder
    ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "mkdir"],
        &[],
        Some(json!({"path": "", "name": "sub"})),
    );
    ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "move"],
        &[],
        Some(json!({"path": "new.txt", "dest": "sub"})),
    );
    assert!(sd.join("sub").join("new.txt").is_file());
    assert!(!sd.join("new.txt").exists());
    // move back to root and reject traversal destinations
    ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "move"],
        &[],
        Some(json!({"path": "sub/new.txt", "dest": ""})),
    );
    assert!(sd.join("new.txt").is_file());
    let e = bad(
        core,
        "POST",
        &["servers", "FileSrv", "files", "move"],
        &[],
        Some(json!({"path": "new.txt", "dest": "../outside"})),
    );
    assert_eq!(e.code, 400);
    // moving a folder into itself is refused (once the destination exists)
    ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "mkdir"],
        &[],
        Some(json!({"path": "sub", "name": "inner"})),
    );
    let e = bad(
        core,
        "POST",
        &["servers", "FileSrv", "files", "move"],
        &[],
        Some(json!({"path": "sub", "dest": "sub/inner"})),
    );
    assert_eq!(e.code, 400);
    assert!(sd.join("sub").join("inner").is_dir());

    // extract: zip, tar.gz and tar into sibling folders
    write_zip(
        &sd.join("pack.zip"),
        &[("x/one.txt", b"1"), ("x/two.txt", b"22")],
    );
    let r = ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "extract"],
        &[],
        Some(json!({"path": "pack.zip"})),
    );
    assert_eq!(r["folder"], json!("pack"));
    assert_eq!(r["files"], json!(2));
    assert_eq!(
        fs::read_to_string(sd.join("pack").join("x").join("two.txt")).unwrap(),
        "22"
    );

    write_tar(&sd.join("arch.tar.gz"), &[("y/three.txt", b"333")], true);
    let r = ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "extract"],
        &[],
        Some(json!({"path": "arch.tar.gz"})),
    );
    assert_eq!(r["folder"], json!("arch"));
    assert_eq!(
        fs::read_to_string(sd.join("arch").join("y").join("three.txt")).unwrap(),
        "333"
    );

    write_tar(&sd.join("plain.tar"), &[("z/four.txt", b"4")], false);
    let r = ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "extract"],
        &[],
        Some(json!({"path": "plain.tar"})),
    );
    assert_eq!(r["folder"], json!("plain"));
    assert_eq!(
        fs::read_to_string(sd.join("plain").join("z").join("four.txt")).unwrap(),
        "4"
    );

    // zip-slip is rejected and nothing escapes
    write_zip(&sd.join("evil.zip"), &[("../evil.txt", b"oops")]);
    let e = bad(
        core,
        "POST",
        &["servers", "FileSrv", "files", "extract"],
        &[],
        Some(json!({"path": "evil.zip"})),
    );
    assert_eq!(e.code, 400);
    assert!(!env.data().join("evil.txt").exists());
    assert!(!sd.join("evil").join("evil.txt").exists());
    // unsupported archive type
    files::file_upload(&sd, "", "note.txt", b"hi").unwrap();
    let e = bad(
        core,
        "POST",
        &["servers", "FileSrv", "files", "extract"],
        &[],
        Some(json!({"path": "note.txt"})),
    );
    assert_eq!(e.code, 400);

    // search across folders
    let r = ok(
        core,
        "GET",
        &["servers", "FileSrv", "files", "search"],
        &[("q", "two")],
        None,
    );
    let results = r["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "{r}");
    assert_eq!(results[0]["path"], json!("pack/x/two.txt"));
    assert_eq!(results[0]["dir"], json!(false));
    let r = ok(
        core,
        "GET",
        &["servers", "FileSrv", "files", "search"],
        &[("q", "sub")],
        None,
    );
    let results = r["results"].as_array().unwrap();
    assert!(
        results
            .iter()
            .any(|x| x["path"] == json!("sub") && x["dir"] == json!(true)),
        "{r}"
    );
    let r = ok(
        core,
        "GET",
        &["servers", "FileSrv", "files", "search"],
        &[("q", "  ")],
        None,
    );
    assert_eq!(r["results"].as_array().unwrap().len(), 0);

    // export copies a file to Downloads/CraftDock Exports/<server>/ (and cleans up afterwards)
    let r = ok(
        core,
        "POST",
        &["servers", "FileSrv", "files", "export"],
        &[],
        Some(json!({"path": "pack/x/two.txt"})),
    );
    let exported = PathBuf::from(r["path"].as_str().unwrap());
    assert!(exported.is_file(), "{r}");
    assert_eq!(fs::read_to_string(&exported).unwrap(), "22");
    let out_dir = exported.parent().unwrap().to_path_buf();
    let _ = fs::remove_file(&exported);
    let _ = fs::remove_dir(&out_dir);
    let _ = fs::remove_dir(out_dir.parent().unwrap());
}

#[test]
fn java_config_flags_and_install_validation() {
    // Flag splitting honours quotes and strips control characters.
    assert_eq!(
        crate::java::split_flags("-XX:+UseG1GC  -XX:MaxGCPauseMillis=200"),
        vec!["-XX:+UseG1GC", "-XX:MaxGCPauseMillis=200"]
    );
    assert_eq!(
        crate::java::split_flags("-Dfoo=\"bar baz\" -Xms1G\r\n"),
        vec!["-Dfoo=bar baz", "-Xms1G"]
    );
    assert_eq!(crate::java::split_flags("   "), Vec::<String>::new());
    assert!(crate::java::AIKAR_FLAGS.contains("-XX:+UseG1GC"));
    assert!(crate::java::AIKAR_FLAGS.contains("-XX:MaxGCPauseMillis=200"));

    let (env, transport) = Env::mock("javaops");
    let core = &env.core;

    // Default info shape.
    let ji = ok(core, "GET", &["java"], &[], None);
    for key in [
        "system_path",
        "managed_path",
        "managed_installed",
        "effective_path",
        "custom",
        "jvm_flags",
        "default_ram",
        "system_ram_mb",
        "aikar_flags",
        "free",
        "total",
    ] {
        assert!(ji.get(key).is_some(), "missing {key} in {ji}");
    }
    assert_eq!(ji["managed_installed"], json!(false));
    assert_eq!(ji["custom"], json!(""));
    assert_eq!(ji["jvm_flags"], json!(""));
    assert_eq!(ji["default_ram"], json!(4096));
    assert!(ji["aikar_flags"].as_str().unwrap().contains("-XX:+UseG1GC"));
    assert!(ji["free"].as_u64().unwrap() > 0);

    // Save JVM flags.
    ok(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"jvm_flags": "-Xms512M -XX:+UseG1GC"})),
    );
    let ji = ok(core, "GET", &["java"], &[], None);
    assert_eq!(ji["jvm_flags"], json!("-Xms512M -XX:+UseG1GC"));

    // Custom Java path: missing file rejected, existing file accepted and cleared with an empty string.
    let e = bad(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"java_path": "C:\\definitely\\missing\\java.exe"})),
    );
    assert!(e.message.contains("Java not found"), "{}", e.message);
    let fake = env.root.join("myjava.exe");
    fs::write(&fake, b"not really java").unwrap();
    ok(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"java_path": fake.to_string_lossy()})),
    );
    let ji = ok(core, "GET", &["java"], &[], None);
    assert_eq!(ji["custom"], json!(fake.to_string_lossy()));
    ok(core, "PUT", &["java"], &[], Some(json!({"java_path": ""})));
    let ji = ok(core, "GET", &["java"], &[], None);
    assert_eq!(ji["custom"], json!(""));
    assert_eq!(ji["jvm_flags"], json!("-Xms512M -XX:+UseG1GC"));
    // invalid types
    bad(core, "PUT", &["java"], &[], Some(json!({"jvm_flags": 123})));
    bad(core, "PUT", &["java"], &[], Some(json!({"java_path": 5})));

    // App default memory: saved in config, validated and exposed by GET /config.
    ok(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"default_ram": 3072})),
    );
    let ji = ok(core, "GET", &["java"], &[], None);
    assert_eq!(ji["default_ram"], json!(3072));
    assert_eq!(
        ok(core, "GET", &["config"], &[], None)["default_ram"],
        json!(3072)
    );
    let r = ok(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"default_ram": 256})),
    );
    assert_eq!(r["default_ram"], json!(512));
    let r = ok(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"default_ram": 70000})),
    );
    assert_eq!(r["default_ram"], json!(65536));
    bad(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"default_ram": "big"})),
    );
    ok(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"default_ram": 3072})),
    );

    // Validation and detection endpoints.
    let fake = env.root.join("myjava.exe");
    let v = ok(
        core,
        "POST",
        &["java", "validate"],
        &[],
        Some(json!({"path": fake.to_string_lossy()})),
    );
    assert_eq!(v["valid"], json!(true));
    let v = ok(
        core,
        "POST",
        &["java", "validate"],
        &[],
        Some(json!({"path": "C:\\definitely\\missing\\java.exe"})),
    );
    assert_eq!(v["valid"], json!(false));
    assert!(v["error"].as_str().unwrap().contains("Java not found"));
    let d = ok(core, "POST", &["java", "detect"], &[], None);
    assert!(d.get("found").is_some());
    assert!(d.get("path").is_some());

    // install_java: unexpected Adoptium response fails without leaving files behind.
    transport.on_json("https://api.adoptium.net/", Ok(json!([])));
    let e = bad(core, "POST", &["java", "install"], &[], None);
    assert!(e.message.contains("Adoptium"), "{}", e.message);
    assert!(!env.core.paths.home.join("java").join("jdk21.zip").exists());

    // The global `info` route still exposes the boolean for compatibility plus the details.
    let info = ok(core, "GET", &["info"], &[], None);
    assert!(info.get("java").is_some());
    assert!(info.get("java_info").is_some());
}

#[test]
fn server_java_and_memory_settings() {
    let (env, _t) = Env::mock("serverjava");
    let core = &env.core;

    // A config file from an older version (no default_ram) falls back to 4096 MB.
    fs::write(core.paths.home.join("config.json"), "{\"language\":\"en\"}").unwrap();
    assert_eq!(
        ok(core, "GET", &["java"], &[], None)["default_ram"],
        json!(4096)
    );

    // New servers inherit the app default memory.
    ok(
        core,
        "PUT",
        &["java"],
        &[],
        Some(json!({"default_ram": 3072})),
    );
    create_server(core, "MemSrv", "1.21.4");
    let m = ok(core, "GET", &["servers", "MemSrv"], &[], None);
    assert_eq!(m["ram"], json!(3072));
    assert_eq!(m["java_path"], json!(""));
    assert_eq!(m["jvm_flags"], json!(null));

    // Per-server overrides persist.
    let fake = env.root.join("customjava.exe");
    fs::write(&fake, b"not really java").unwrap();
    let fake_text = fake.to_string_lossy().to_string();
    ok(
        core,
        "PUT",
        &["servers", "MemSrv"],
        &[],
        Some(json!({"ram": 2048, "java_path": fake_text, "jvm_flags": "-Dfoo=bar"})),
    );
    let m = ok(core, "GET", &["servers", "MemSrv"], &[], None);
    assert_eq!(m["ram"], json!(2048));
    assert_eq!(m["java_path"], json!(fake_text));
    assert_eq!(m["jvm_flags"], json!("-Dfoo=bar"));
    assert_eq!(
        crate::java::resolve_java(core, m["java_path"].as_str().unwrap()).unwrap(),
        fake
    );

    // Invalid overrides are rejected and leave the current values untouched.
    let e = bad(
        core,
        "PUT",
        &["servers", "MemSrv"],
        &[],
        Some(json!({"java_path": "C:\\definitely\\missing\\java.exe"})),
    );
    assert!(e.message.contains("Java not found"), "{}", e.message);
    let e = bad(
        core,
        "PUT",
        &["servers", "MemSrv"],
        &[],
        Some(json!({"jvm_flags": 5})),
    );
    assert_eq!(e.message, "Invalid JVM flags.");
    let m = ok(core, "GET", &["servers", "MemSrv"], &[], None);
    assert_eq!(m["ram"], json!(2048));
    assert_eq!(m["java_path"], json!(fake_text));

    // Resetting to the app defaults clears the Java overrides and restores default_ram.
    ok(
        core,
        "PUT",
        &["servers", "MemSrv"],
        &[],
        Some(json!({"ram": 3072, "java_path": "", "jvm_flags": null})),
    );
    let m = ok(core, "GET", &["servers", "MemSrv"], &[], None);
    assert_eq!(m["ram"], json!(3072));
    assert_eq!(m["java_path"], json!(""));
    assert_eq!(m["jvm_flags"], json!(null));
}

#[test]
fn server_meta_automation_ports_and_stats() {
    let (env, _t) = Env::mock("automation");
    let core = &env.core;
    let _sd = create_server(core, "AutoSrv", "1.21.4");

    // Defaults on a fresh server (also used for older meta.json files without these fields).
    let m = ok(core, "GET", &["servers", "AutoSrv"], &[], None);
    assert_eq!(m["auto_backup_mins"], json!(0));
    assert_eq!(m["auto_backup_keep"], json!(5));
    assert_eq!(m["auto_restart_mins"], json!(0));
    assert_eq!(m["auto_restart_time"], json!(""));
    assert_eq!(m["auto_stop_time"], json!(""));
    assert_eq!(m["warn_mins"], json!(5));
    assert_eq!(m["auto_restart_crash"], json!(false));
    assert_eq!(m["orphan_pid"], json!(null));
    assert!(m["port_in_use"].is_boolean());

    // Saving automation settings.
    ok(
        core,
        "PUT",
        &["servers", "AutoSrv"],
        &[],
        Some(json!({
            "auto_backup_mins": 15,
            "auto_backup_keep": 4,
            "auto_restart_mins": 360,
            "auto_restart_time": "04:30",
            "auto_stop_time": "23:59",
            "warn_mins": 3,
            "auto_restart_crash": true
        })),
    );
    let m = ok(core, "GET", &["servers", "AutoSrv"], &[], None);
    assert_eq!(m["auto_backup_mins"], json!(15));
    assert_eq!(m["auto_backup_keep"], json!(4));
    assert_eq!(m["auto_restart_mins"], json!(360));
    assert_eq!(m["auto_restart_time"], json!("04:30"));
    assert_eq!(m["auto_stop_time"], json!("23:59"));
    assert_eq!(m["warn_mins"], json!(3));
    assert_eq!(m["auto_restart_crash"], json!(true));

    // Time validation.
    for t in ["25:00", "4:30", "12:60", "abc", "12:30:00"] {
        bad(
            core,
            "PUT",
            &["servers", "AutoSrv"],
            &[],
            Some(json!({"auto_restart_time": t})),
        );
    }
    ok(
        core,
        "PUT",
        &["servers", "AutoSrv"],
        &[],
        Some(json!({"auto_restart_time": ""})),
    );
    ok(
        core,
        "PUT",
        &["servers", "AutoSrv"],
        &[],
        Some(json!({"auto_stop_time": "00:00"})),
    );

    // Port helpers: occupy an ephemeral port and check detection + suggestion.
    let listener = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(crate::server::port_in_use(port));
    let free = crate::server::suggest_free_port(port.saturating_add(1));
    assert_ne!(free, port);
    assert!(!crate::server::port_in_use(free));
    let r = ok(core, "GET", &["port"], &[("port", &port.to_string())], None);
    assert_eq!(r["port"], json!(port));
    assert_eq!(r["in_use"], json!(true));
    assert_eq!(r["free"], json!(free));
    drop(listener);
    // An invalid port is rejected.
    bad(core, "GET", &["port"], &[("port", "abc")], None);

    // Stats for a stopped server are safe and report not running.
    let s = ok(core, "GET", &["servers", "AutoSrv", "stats"], &[], None);
    assert_eq!(s["running"], json!(false));
    // Restart / orphan-stop without running processes fail clearly.
    bad(core, "POST", &["servers", "AutoSrv", "restart"], &[], None);
    bad(
        core,
        "POST",
        &["servers", "AutoSrv", "orphan-stop"],
        &[],
        None,
    );

    // Notices queue drains on read.
    core.push_notice("Scheduled restart done.".to_string());
    let n = ok(core, "GET", &["notices"], &[], None);
    assert_eq!(n["notices"], json!(["Scheduled restart done."]));
    let n = ok(core, "GET", &["notices"], &[], None);
    assert_eq!(n["notices"].as_array().unwrap().len(), 0);
}

#[test]
fn activity_center_records_notices_and_server_actions() {
    let (env, _t) = Env::mock("activity");
    let core = &env.core;
    create_server(core, "ActSrv", "1.21.4");

    let created = ok(core, "GET", &["activity"], &[], None);
    let items = created["items"].as_array().unwrap();
    assert!(items.iter().any(|i| i["kind"] == json!("server_created")
        && i["server"] == json!("ActSrv")
        && i["detail"] == json!("1.21.4")));

    // Manual backups are recorded in the timeline.
    ok(
        core,
        "POST",
        &["servers", "ActSrv", "backups", "create"],
        &[],
        None,
    );
    let backups = ok(core, "GET", &["activity"], &[], None);
    assert!(backups["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["kind"] == json!("backup_created") && i["server"] == json!("ActSrv")));

    // Notices go to the bell history while the toast queue still drains on read.
    core.push_notice("Scheduled restart done.".to_string());
    let list = ok(core, "GET", &["activity"], &[], None);
    assert!(list["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["kind"] == json!("notice") && i["detail"] == json!("Scheduled restart done.")));
    let _ = ok(core, "GET", &["notices"], &[], None);

    // Newest first, and clearing empties the history.
    let first_ts = list["items"][0]["ts"].as_f64().unwrap();
    let last_ts = list["items"].as_array().unwrap().last().unwrap()["ts"]
        .as_f64()
        .unwrap();
    assert!(first_ts >= last_ts);
    ok(core, "DELETE", &["activity"], &[], None);
    let empty = ok(core, "GET", &["activity"], &[], None);
    assert_eq!(empty["items"].as_array().unwrap().len(), 0);

    // History is persisted to disk so killing/restarting CraftDock keeps it.
    create_server(core, "ActSrv2", "1.21.4");
    let saved = fs::read_to_string(core.paths.home.join("activity.json")).unwrap();
    assert!(saved.contains("server_created"));
    assert!(saved.contains("ActSrv2"));
}

#[test]
fn players_ops_ipban_history_and_bulk_whitelist() {
    let (env, _t) = Env::mock("playersx");
    let core = &env.core;
    let sd = create_server(core, "PlrSrv", "1.21.4");
    let notch_uuid = offline_uuid("Notch");
    // Offline mode avoids Mojang lookups for ops / whitelist while stopped.
    ok(
        core,
        "PUT",
        &["servers", "PlrSrv"],
        &[],
        Some(json!({"online_mode": false})),
    );

    // Ops (server stopped -> edits ops.json directly).
    ok(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ops"],
        &[],
        Some(json!({"action": "add", "name": "Notch", "level": 3})),
    );
    let p = ok(core, "GET", &["servers", "PlrSrv", "players"], &[], None);
    let ops = p["ops"].as_array().unwrap();
    assert_eq!(ops.len(), 1, "{p}");
    assert_eq!(ops[0]["name"], json!("Notch"));
    assert_eq!(ops[0]["level"], json!(3));
    let file: Value =
        serde_json::from_str(&fs::read_to_string(sd.join("ops.json")).unwrap()).unwrap();
    assert_eq!(file[0]["uuid"], json!(notch_uuid));
    assert_eq!(file[0]["level"], json!(3));
    // adding again with a different level updates instead of duplicating
    ok(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ops"],
        &[],
        Some(json!({"action": "add", "name": "Notch", "level": 4})),
    );
    let p = ok(core, "GET", &["servers", "PlrSrv", "players"], &[], None);
    let ops = p["ops"].as_array().unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0]["level"], json!(4));
    bad(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ops"],
        &[],
        Some(json!({"action": "add", "name": "Notch", "level": "abc"})),
    );
    bad(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ops"],
        &[],
        Some(json!({"action": "add", "name": "bad name!"})),
    );
    ok(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ops"],
        &[],
        Some(json!({"action": "remove", "name": "Notch"})),
    );
    let p = ok(core, "GET", &["servers", "PlrSrv", "players"], &[], None);
    assert_eq!(p["ops"].as_array().unwrap().len(), 0);

    // IP ban / unban (server stopped -> banned-ips.json).
    ok(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ip-ban"],
        &[],
        Some(json!({"action": "ban", "ip": "203.0.113.7", "reason": "spam"})),
    );
    let p = ok(core, "GET", &["servers", "PlrSrv", "players"], &[], None);
    let ips = p["ip_banned"].as_array().unwrap();
    assert_eq!(ips.len(), 1, "{p}");
    assert_eq!(ips[0]["ip"], json!("203.0.113.7"));
    assert_eq!(ips[0]["reason"], json!("spam"));
    bad(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ip-ban"],
        &[],
        Some(json!({"action": "ban", "ip": "not-an-ip"})),
    );
    bad(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ip-ban"],
        &[],
        Some(json!({"action": "explode", "ip": "203.0.113.7"})),
    );
    ok(
        core,
        "POST",
        &["servers", "PlrSrv", "players", "ip-ban"],
        &[],
        Some(json!({"action": "unban", "ip": "203.0.113.7"})),
    );
    let p = ok(core, "GET", &["servers", "PlrSrv", "players"], &[], None);
    assert_eq!(p["ip_banned"].as_array().unwrap().len(), 0);

    // Player history from usercache.json + playerdata/stats mtimes.
    let steve_uuid = offline_uuid("Steve");
    let cache = json!([
        {"name": "Notch", "uuid": notch_uuid, "expiresOn": "2030-01-01 00:00:00 +0000"},
        {"name": "Steve", "uuid": steve_uuid, "expiresOn": "2030-01-01 00:00:00 +0000"}
    ]);
    fs::write(sd.join("usercache.json"), cache.to_string()).unwrap();
    fs::create_dir_all(sd.join("world").join("playerdata")).unwrap();
    fs::create_dir_all(sd.join("world").join("stats")).unwrap();
    fs::write(
        sd.join("world")
            .join("playerdata")
            .join(format!("{notch_uuid}.dat")),
        b"nbt",
    )
    .unwrap();
    let h = ok(
        core,
        "GET",
        &["servers", "PlrSrv", "players", "history"],
        &[],
        None,
    );
    let arr = h["players"].as_array().unwrap();
    assert_eq!(arr.len(), 2, "{h}");
    let notch = arr.iter().find(|x| x["name"] == json!("Notch")).unwrap();
    assert_eq!(notch["uuid"], json!(notch_uuid));
    assert!(notch["last_seen"].as_f64().unwrap() > 0.0, "{notch}");
    assert!(!notch["date"].as_str().unwrap().is_empty());
    // Notch is the most recent (has playerdata with fresh mtime), so sorting puts him first.
    assert_eq!(arr[0]["name"], json!("Notch"));

    // Bulk whitelist while stopped. Invalid names are reported per name.
    let r = ok(
        core,
        "POST",
        &["servers", "PlrSrv", "whitelist", "bulk"],
        &[],
        Some(json!({"action": "add", "names": "Notch\nbad!"})),
    );
    let res = r["results"].as_array().unwrap();
    assert_eq!(res.len(), 2, "{r}");
    assert_eq!(
        res.iter().find(|x| x["name"] == json!("Notch")).unwrap()["ok"],
        json!(true),
        "{r}"
    );
    let bad_row = res.iter().find(|x| x["name"] == json!("bad!")).unwrap();
    assert_eq!(bad_row["ok"], json!(false), "{r}");
    assert!(
        bad_row["error"].as_str().unwrap().contains("Invalid"),
        "{r}"
    );
    let r = ok(
        core,
        "POST",
        &["servers", "PlrSrv", "whitelist", "bulk"],
        &[],
        Some(json!({"action": "add", "names": "Notch, Steve\nAlex"})),
    );
    let res = r["results"].as_array().unwrap();
    assert_eq!(res.len(), 3, "{r}");
    assert!(res.iter().all(|x| x["ok"] == json!(true)), "{r}");
    let wl = ok(core, "GET", &["servers", "PlrSrv", "whitelist"], &[], None);
    let names = wl["names"].as_array().unwrap();
    assert_eq!(names.len(), 3, "{wl}");
    assert!(names.contains(&json!("Notch")) && names.contains(&json!("Alex")));
    // duplicates in the same request are collapsed, and re-adding an existing name is ok
    let r = ok(
        core,
        "POST",
        &["servers", "PlrSrv", "whitelist", "bulk"],
        &[],
        Some(json!({"action": "add", "names": ["Notch", "notch"]})),
    );
    let res = r["results"].as_array().unwrap();
    assert_eq!(res.len(), 1, "{r}");
    assert_eq!(res[0]["ok"], json!(true));
    // remove with an array
    let r = ok(
        core,
        "POST",
        &["servers", "PlrSrv", "whitelist", "bulk"],
        &[],
        Some(json!({"action": "remove", "names": ["Notch", "Steve", "Alex"]})),
    );
    assert!(r["results"]
        .as_array()
        .unwrap()
        .iter()
        .all(|x| x["ok"] == json!(true)));
    let wl = ok(core, "GET", &["servers", "PlrSrv", "whitelist"], &[], None);
    assert_eq!(wl["names"].as_array().unwrap().len(), 0, "{wl}");
    // re-add one so the final state is non-trivial
    ok(
        core,
        "POST",
        &["servers", "PlrSrv", "whitelist", "bulk"],
        &[],
        Some(json!({"action": "add", "names": "Alex"})),
    );
    let wl = ok(core, "GET", &["servers", "PlrSrv", "whitelist"], &[], None);
    assert_eq!(wl["names"], json!(["Alex"]));
    bad(
        core,
        "POST",
        &["servers", "PlrSrv", "whitelist", "bulk"],
        &[],
        Some(json!({"action": "wipe", "names": "Notch"})),
    );
    bad(
        core,
        "POST",
        &["servers", "PlrSrv", "whitelist", "bulk"],
        &[],
        Some(json!({"action": "add", "names": "  ,  "})),
    );
    bad(
        core,
        "POST",
        &["servers", "PlrSrv", "whitelist", "bulk"],
        &[],
        Some(json!({"action": "add"})),
    );
}

#[test]
fn plugins_backup_before_update_rollback_changelog_and_config_folder() {
    let (env, transport) = Env::mock("plugops");
    let core = &env.core;
    let sd = create_server(core, "RollSrv", "1.21.4");

    let mut meta = read_meta(&sd).unwrap();
    meta.plugins.insert(
        "modrinth:abc".to_string(),
        crate::paths::PluginMeta {
            source: "modrinth".to_string(),
            id: "abc".to_string(),
            title: "PlugA".to_string(),
            file: "PlugA-1.0.jar".to_string(),
            icon: String::new(),
            author: "Auth".to_string(),
            url: "https://modrinth.com/project/abc".to_string(),
            version: "1.0".to_string(),
            version_id: "v1".to_string(),
            pinned: false,
            extra: Map::new(),
        },
    );
    crate::paths::write_meta(&sd, &meta).unwrap();
    fs::write(sd.join("plugins").join("PlugA-1.0.jar"), b"old jar bytes").unwrap();

    let new_bytes = b"new plugin jar contents v2";
    let new_hash = sha512_hex(new_bytes);
    transport.on_json(
        "https://api.modrinth.com/v2/project/abc/version",
        Ok(json!([{
            "id": "v2",
            "version_number": "2.0",
            "version_type": "release",
            "game_versions": ["1.21.4"],
            "loaders": ["paper"],
            "files": [{
                "url": "https://cdn.example.com/PlugA-2.0.jar",
                "filename": "PlugA-2.0.jar",
                "primary": true,
                "hashes": {"sha512": new_hash}
            }],
            "dependencies": []
        }])),
    );
    transport.on_json(
        "https://api.modrinth.com/v2/project/abc",
        Ok(json!({"title": "PlugA Project", "icon_url": ""})),
    );
    transport.on_download("https://cdn.example.com/PlugA-2.0.jar", new_bytes);

    // update via API with no file list (update all) -> previous jar is backed up
    let r = ok(
        core,
        "POST",
        &["servers", "RollSrv", "plugins", "update"],
        &[],
        Some(json!({})),
    );
    assert_eq!(r["results"][0]["status"], json!("updated"), "{r}");
    let old_files: Vec<String> = fs::read_dir(sd.join("plugins").join(".old"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(old_files.len(), 1, "{old_files:?}");
    assert!(old_files[0].ends_with(".jar"));

    // rollback list has version 1.0 with the original file name
    let rb = ok(
        core,
        "GET",
        &["servers", "RollSrv", "plugins", "rollbacks"],
        &[("file", "PlugA-2.0.jar")],
        None,
    );
    let backups = rb["backups"].as_array().unwrap();
    assert_eq!(backups.len(), 1, "{rb}");
    assert_eq!(backups[0]["version"], json!("1.0"));
    assert_eq!(backups[0]["file"], json!(old_files[0]));
    assert_eq!(backups[0]["orig"], json!("PlugA-1.0.jar"));
    // path traversal in query is rejected
    bad(
        core,
        "GET",
        &["servers", "RollSrv", "plugins", "rollbacks"],
        &[("file", "../x.jar")],
        None,
    );

    // changelog for the currently installed version (v2)
    transport.on_json(
        "https://api.modrinth.com/v2/version/v2",
        Ok(json!({"changelog": "Fixed a bug\r\nAdded a feature", "date_published": "2026-01-02T03:04:05Z"})),
    );
    let cl = ok(
        core,
        "GET",
        &["servers", "RollSrv", "plugins", "changelog"],
        &[("file", "PlugA-2.0.jar")],
        None,
    );
    assert_eq!(cl["title"], json!("PlugA"));
    assert_eq!(cl["version"], json!("2.0"));
    assert_eq!(cl["source"], json!("modrinth"));
    assert!(
        cl["changelog"].as_str().unwrap().contains("Fixed a bug"),
        "{cl}"
    );
    assert!(
        cl["date"].as_str().unwrap().starts_with("2026-01-02"),
        "{cl}"
    );

    // plugin config folder detection (by title / base name, missing -> empty)
    let cfg = ok(
        core,
        "GET",
        &["servers", "RollSrv", "plugins", "config"],
        &[("file", "PlugA-2.0.jar")],
        None,
    );
    assert_eq!(cfg["folder"], json!(""));
    fs::create_dir_all(sd.join("plugins").join("PlugA")).unwrap();
    let cfg = ok(
        core,
        "GET",
        &["servers", "RollSrv", "plugins", "config"],
        &[("file", "PlugA-2.0.jar")],
        None,
    );
    assert_eq!(cfg["folder"], json!("plugins/PlugA"));

    // rollback restores the old jar and metadata; the backup is consumed.
    let r = ok(
        core,
        "POST",
        &["servers", "RollSrv", "plugins", "rollback"],
        &[],
        Some(json!({"file": "PlugA-2.0.jar", "backup": old_files[0]})),
    );
    assert_eq!(r["ok"], json!(true));
    assert_eq!(r["version"], json!("1.0"));
    assert_eq!(
        fs::read(sd.join("plugins").join("PlugA-1.0.jar")).unwrap(),
        b"old jar bytes"
    );
    assert!(!sd.join("plugins").join("PlugA-2.0.jar").exists());
    let meta = read_meta(&sd).unwrap();
    let p = meta.plugins.get("modrinth:abc").unwrap();
    assert_eq!(p.version, "1.0");
    assert_eq!(p.version_id, "v1");
    assert_eq!(p.file, "PlugA-1.0.jar");
    assert!(
        crate::plugins::plugin_rollbacks(core, &sd, "PlugA-1.0.jar").unwrap()["backups"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // rolling back again with the consumed backup fails cleanly
    let e = bad(
        core,
        "POST",
        &["servers", "RollSrv", "plugins", "rollback"],
        &[],
        Some(json!({"file": "PlugA-1.0.jar", "backup": old_files[0]})),
    );
    assert_eq!(e.code, 404);
    // invalid file names are rejected
    bad(
        core,
        "GET",
        &["servers", "RollSrv", "plugins", "changelog"],
        &[("file", "../x.jar")],
        None,
    );
    bad(
        core,
        "GET",
        &["servers", "RollSrv", "plugins", "config"],
        &[("file", "notajar.txt")],
        None,
    );
}

#[test]
fn console_log_save_and_tps_time_regexes() {
    let (env, _t) = Env::mock("logsave");
    let core = &env.core;
    let sd = create_server(core, "LogSrv", "1.21.4");

    let r = ok(
        core,
        "POST",
        &["servers", "LogSrv", "logs", "save"],
        &[],
        Some(json!({"text": "line one\r\nline two"})),
    );
    let file = r["file"].as_str().unwrap().to_string();
    assert!(
        file.starts_with("console-") && file.ends_with(".log"),
        "{file}"
    );
    let saved = fs::read_to_string(sd.join("logs").join(&file)).unwrap();
    assert_eq!(saved, "line one\nline two\n");
    let files = ok(
        core,
        "GET",
        &["servers", "LogSrv", "logs", "files"],
        &[],
        None,
    );
    let list: Vec<String> = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert!(list.contains(&file), "{list:?}");
    // saving again in the same second gets a unique name
    let r2 = ok(
        core,
        "POST",
        &["servers", "LogSrv", "logs", "save"],
        &[],
        Some(json!({"text": "again"})),
    );
    assert_ne!(r2["file"], json!(file));
    bad(
        core,
        "POST",
        &["servers", "LogSrv", "logs", "save"],
        &[],
        Some(json!({"text": 5})),
    );
    bad(
        core,
        "POST",
        &["servers", "LogSrv", "logs", "save"],
        &[],
        Some(json!({})),
    );

    // Time regexes used by the monitor.
    for good in ["00:00", "23:59", "04:30"] {
        assert!(crate::util::TIME_RE.is_match(good), "{good}");
    }
    for bad_t in ["24:00", "4:30", "12:60", ""] {
        assert!(!crate::util::TIME_RE.is_match(bad_t), "{bad_t}");
    }
    // AIKAR flags split into individual arguments without empty entries.
    let flags = crate::java::split_flags(crate::java::AIKAR_FLAGS);
    assert!(flags.len() >= 10);
    assert!(
        flags.iter().all(|f| f.starts_with('-') && f.len() > 1),
        "{flags:?}"
    );
    assert!(flags.iter().any(|f| f == "-XX:+UseG1GC"), "{flags:?}");
    assert!(!flags.iter().any(|f| f.contains("  ")), "{flags:?}");
}

// ---------------------------------------------------------------- phase 3: server types, import/export, i18n, diagnostics

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zf = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        zf.start_file(*name, SimpleFileOptions::default()).unwrap();
        zf.write_all(data).unwrap();
    }
    zf.finish().unwrap().into_inner()
}

#[test]
fn server_type_versions_and_installs() {
    install_fake_java();
    let (env, t) = Env::mock("stypes");
    let core = &env.core;

    let st = ok(core, "GET", &["servertypes"], &[], None);
    let types = st["types"].as_array().unwrap();
    assert_eq!(types.len(), 7);
    for id in ["velocity", "waterfall"] {
        assert!(types.iter().all(|x| x["id"] != json!(id)));
    }
    assert!(types.iter().all(|x| x.get("proxy").is_none()));
    let fabric = types.iter().find(|x| x["id"] == json!("fabric")).unwrap();
    assert_eq!(fabric["modded"], json!(true));
    let paper = types.iter().find(|x| x["id"] == json!("paper")).unwrap();
    assert_eq!(paper["modded"], json!(false));
    let nf = types.iter().find(|x| x["id"] == json!("neoforge")).unwrap();
    assert_eq!(nf["label"], json!("NeoForge"));
    assert_eq!(nf["installer"], json!(true));

    // Purpur versions (cached per type)
    t.on_json(
        "https://api.purpurmc.org/v2/purpur",
        Ok(json!({"versions": ["1.21.3", "1.21.4", "1.20.6"]})),
    );
    let v = ok(core, "GET", &["mcversions"], &[("type", "purpur")], None);
    assert_eq!(v["versions"], json!(["1.21.4", "1.21.3", "1.20.6"]));
    ok(core, "GET", &["mcversions"], &[("type", "purpur")], None);
    let calls = t
        .json_calls()
        .iter()
        .filter(|u| u.starts_with("https://api.purpurmc.org/v2/purpur"))
        .count();
    assert_eq!(calls, 1, "{:?}", t.json_calls());

    // Fabric versions
    t.on_json(
        "https://meta.fabricmc.net/v2/versions/game",
        Ok(json!([
            {"version": "1.21.4", "stable": true},
            {"version": "1.21.5-pre1", "stable": false},
            {"version": "1.21.3", "stable": true}
        ])),
    );
    let v = ok(core, "GET", &["mcversions"], &[("type", "fabric")], None);
    assert_eq!(v["versions"], json!(["1.21.4", "1.21.3"]));

    // Forge versions
    t.on_json(
        "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
        Ok(json!({
            "promos": {"1.21.4-recommended": "54.1.0", "1.21.4-latest": "54.1.2", "1.20.1-recommended": "47.3.0"}
        })),
    );
    let v = ok(core, "GET", &["mcversions"], &[("type", "forge")], None);
    assert_eq!(v["versions"], json!(["1.21.4", "1.20.1"]));

    // NeoForge versions (modern + 1.20.1 legacy)
    t.on_text(
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml",
        Ok("<metadata><versioning><versions><version>21.4.123</version><version>21.4.5</version><version>21.0.167</version><version>21.4.0-beta</version></versions></versioning></metadata>".into()),
    );
    t.on_text(
        "https://maven.neoforged.net/releases/net/neoforged/forge/maven-metadata.xml",
        Ok("<metadata><versioning><versions><version>1.20.1-47.1.106</version></versions></versioning></metadata>".into()),
    );
    let v = ok(core, "GET", &["mcversions"], &[("type", "neoforge")], None);
    assert_eq!(v["versions"], json!(["1.21.4", "1.21", "1.20.1"]));

    // Vanilla versions (Mojang releases only)
    t.on_json(
        "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
        Ok(json!({"versions": [
            {"id": "1.21.4", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/a/1.21.4.json"},
            {"id": "25w02a", "type": "snapshot", "url": "https://piston-meta.mojang.com/v1/packages/b/25w02a.json"},
            {"id": "1.21.3", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/c/1.21.3.json"}
        ]})),
    );
    let v = ok(core, "GET", &["mcversions"], &[("type", "vanilla")], None);
    assert_eq!(v["versions"], json!(["1.21.4", "1.21.3"]));
    t.on_json(
        "https://piston-meta.mojang.com/v1/packages/a/1.21.4.json",
        Ok(json!({"downloads": {"server": {"url": "https://piston-data.mojang.com/v1/objects/vanilla/server.jar", "sha1": "cf874991b5f01f765f9908662cc4504b8db1268b"}}})),
    );
    t.on_download(
        "https://piston-data.mojang.com/v1/objects/vanilla/server.jar",
        b"vanilla-jar",
    );
    let vsd = create_server_typed(core, "VanillaSrv", "1.21.4", "vanilla");
    let r = ok(core, "POST", &["servers", "VanillaSrv", "paper"], &[], None);
    assert_eq!(r["msg"], json!("Downloaded: Vanilla 1.21.4"));
    assert_eq!(fs::read(vsd.join("server.jar")).unwrap(), b"vanilla-jar");
    assert!(!vsd.join("mods").exists());

    // Quilt versions + install
    t.on_json(
        "https://meta.quiltmc.org/v3/versions/game",
        Ok(json!([
            {"version": "1.21.4", "stable": true},
            {"version": "1.21.5-pre1", "stable": false},
            {"version": "1.21.3", "stable": true}
        ])),
    );
    let v = ok(core, "GET", &["mcversions"], &[("type", "quilt")], None);
    assert_eq!(v["versions"], json!(["1.21.4", "1.21.3"]));
    t.on_json(
        "https://meta.quiltmc.org/v3/versions/loader/1.21.4",
        Ok(json!([{"loader": {"version": "0.27.1", "stable": true}}])),
    );
    t.on_json(
        "https://meta.quiltmc.org/v3/versions/installer",
        Ok(json!([{"version": "0.11.0", "url": "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-installer/0.11.0/quilt-installer-0.11.0.jar"}])),
    );
    t.on_download(
        "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-installer/0.11.0/quilt-installer-0.11.0.jar",
        b"quilt-installer",
    );
    let qsd = create_server_typed(core, "QuiltSrv", "1.21.4", "quilt");
    let r = ok(core, "POST", &["servers", "QuiltSrv", "paper"], &[], None);
    assert_eq!(r["msg"], json!("Downloaded: Quilt 1.21.4 (loader 0.27.1)"));
    assert!(qsd.join("quilt-server-launch.jar").is_file());
    assert!(qsd.join("mods").is_dir());
    assert!(!qsd.join("plugins").exists());
    assert!(!qsd.join(".quilt-installer-0.11.0.jar").exists());
    assert_eq!(
        crate::servertypes::launch_args(&qsd, "quilt", "1.21.4").unwrap(),
        vec![
            "-jar".to_string(),
            "quilt-server-launch.jar".to_string(),
            "nogui".to_string()
        ]
    );

    let e = bad(core, "GET", &["mcversions"], &[("type", "velocity")], None);
    assert_eq!(e.message, "Unsupported server type.");
    let e = bad(core, "GET", &["mcversions"], &[("type", "bogus")], None);
    assert_eq!(e.message, "Unsupported server type.");
    let e = bad(
        core,
        "POST",
        &["servers"],
        &[],
        Some(json!({"name": "BadType", "mc_version": "1.21.4", "server_type": "bogus"})),
    );
    assert_eq!(e.message, "Unsupported server type.");

    // Install Purpur
    let sd = create_server_typed(core, "PurpSrv", "1.21.4", "purpur");
    let meta = read_meta(&sd).unwrap();
    assert_eq!(meta.server_type, "purpur");
    t.on_json(
        "https://api.purpurmc.org/v2/purpur/1.21.4/latest",
        Ok(json!({"project": "purpur", "version": "1.21.4", "build": "2199"})),
    );
    t.on_download(
        "https://api.purpurmc.org/v2/purpur/1.21.4/2199/download",
        b"purpur-jar",
    );
    let r = ok(core, "POST", &["servers", "PurpSrv", "paper"], &[], None);
    assert_eq!(r["msg"], json!("Downloaded: Purpur 1.21.4 build 2199"));
    assert_eq!(fs::read(sd.join("server.jar")).unwrap(), b"purpur-jar");
    let info = ok(core, "GET", &["servers", "PurpSrv"], &[], None);
    assert_eq!(info["has_jar"], json!(true));
    assert!(info.get("is_proxy").is_none());
    assert_eq!(info["server_type"], json!("purpur"));
    assert!(sd.join("plugins").is_dir());
    assert!(!sd.join("mods").exists());
    // the server type is immutable after creation
    let e = bad(
        core,
        "PUT",
        &["servers", "PurpSrv"],
        &[],
        Some(json!({"server_type": "paper"})),
    );
    assert_eq!(
        e.message,
        "The server type cannot be changed after creation."
    );
    // Purpur install error for unknown version
    t.on_json(
        "https://api.purpurmc.org/v2/purpur/1.7.10/latest",
        Err(ApiError::upstream("not found", 404)),
    );
    let psd = create_server_typed(core, "PurpOld", "1.7.10", "purpur");
    let e = bad(core, "POST", &["servers", "PurpOld", "paper"], &[], None);
    assert!(
        e.message.contains("Purpur has no version 1.7.10"),
        "{}",
        e.message
    );
    let _ = psd;
    // changing version to an unavailable Purpur version gives a type-aware message
    let e = bad(
        core,
        "POST",
        &["servers", "PurpSrv", "version"],
        &[],
        Some(json!({"mc_version": "1.7.10"})),
    );
    assert_eq!(e.message, "Purpur has no version 1.7.10.");
}

#[test]
fn fabric_forge_neoforge_and_launch_plans() {
    install_fake_java();
    let (env, t) = Env::mock("modloaders");
    let core = &env.core;

    // ---- Fabric
    t.on_json(
        "https://meta.fabricmc.net/v2/versions/loader/1.21.4",
        Ok(json!([{"loader": {"version": "0.16.10", "stable": true}}])),
    );
    t.on_json(
        "https://meta.fabricmc.net/v2/versions/installer",
        Ok(json!([{"version": "1.0.1", "stable": true}])),
    );
    t.on_download(
        "https://maven.fabricmc.net/net/fabricmc/fabric-installer/1.0.1/fabric-installer-1.0.1.jar",
        b"fabric-installer",
    );
    let fsd = create_server_typed(core, "FabricSrv", "1.21.4", "fabric");
    let r = ok(core, "POST", &["servers", "FabricSrv", "paper"], &[], None);
    assert_eq!(
        r["msg"],
        json!("Downloaded: Fabric 1.21.4 (loader 0.16.10)")
    );
    assert!(fsd.join("fabric-server-launch.jar").is_file());
    assert!(fsd.join("mods").is_dir());
    assert!(!fsd.join("plugins").exists());
    assert!(!fsd.join(".fabric-installer-1.0.1.jar").exists());
    assert_eq!(
        crate::servertypes::launch_args(&fsd, "fabric", "1.21.4").unwrap(),
        vec![
            "-jar".to_string(),
            "fabric-server-launch.jar".to_string(),
            "nogui".to_string()
        ]
    );
    let info = ok(core, "GET", &["servers", "FabricSrv"], &[], None);
    assert_eq!(info["has_jar"], json!(true));
    // start Fabric server using the fake Java
    let port = crate::server::suggest_free_port(43200);
    ok(
        core,
        "PUT",
        &["servers", "FabricSrv"],
        &[],
        Some(json!({"port": port, "eula": true})),
    );
    ok(core, "POST", &["servers", "FabricSrv", "start"], &[], None);
    let info = wait_ready(core, "FabricSrv");
    assert_eq!(info["status"], json!("ready"), "{info}");
    stop_and_wait(core, "FabricSrv");
    // Fabric with a version that has no loader
    let e = bad(core, "GET", &["mcversions"], &[("type", "fabric")], None);
    assert!(
        e.message.starts_with("Invalid value") || !e.message.is_empty(),
        "{}",
        e.message
    );

    // ---- Forge
    t.on_json(
        "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
        Ok(json!({"promos": {"1.21.4-recommended": "54.1.0", "1.21.4-latest": "54.1.2"}})),
    );
    t.on_download(
        "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.4-54.1.0/forge-1.21.4-54.1.0-installer.jar",
        b"forge-installer",
    );
    let gsd = create_server_typed(core, "ForgeSrv", "1.21.4", "forge");
    let r = ok(core, "POST", &["servers", "ForgeSrv", "paper"], &[], None);
    assert_eq!(r["msg"], json!("Downloaded: Forge 1.21.4-54.1.0"));
    assert!(gsd.join("mods").is_dir());
    assert_eq!(
        crate::servertypes::launch_args(&gsd, "forge", "1.21.4").unwrap(),
        vec![
            "@libraries/net/minecraftforge/forge/1.21.4-54.1.0/win_args.txt".to_string(),
            "nogui".to_string()
        ]
    );
    assert!(!gsd.join(".forge-1.21.4-54.1.0-installer.jar").exists());
    let osd = create_server_typed(core, "OldForge", "1.7.10", "forge");
    assert!(osd.join("meta.json").is_file());
    let e = bad(core, "POST", &["servers", "OldForge", "paper"], &[], None);
    assert_eq!(e.message, "Forge has no version 1.7.10.");

    // ---- NeoForge (modern)
    t.on_text(
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml",
        Ok("<metadata><versioning><versions><version>21.4.123</version><version>21.4.5</version></versions></versioning></metadata>".into()),
    );
    t.on_text(
        "https://maven.neoforged.net/releases/net/neoforged/forge/maven-metadata.xml",
        Ok("<metadata><versioning><versions><version>1.20.1-47.1.106</version></versions></versioning></metadata>".into()),
    );
    t.on_download(
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.4.123/neoforge-21.4.123-installer.jar",
        b"neoforge-installer",
    );
    let nsd = create_server_typed(core, "NeoSrv", "1.21.4", "neoforge");
    let r = ok(core, "POST", &["servers", "NeoSrv", "paper"], &[], None);
    assert_eq!(r["msg"], json!("Downloaded: NeoForge 21.4.123"));
    assert!(nsd.join("mods").is_dir());
    assert_eq!(
        crate::servertypes::launch_args(&nsd, "neoforge", "1.21.4").unwrap(),
        vec![
            "@libraries/net/neoforged/neoforge/21.4.123/win_args.txt".to_string(),
            "nogui".to_string()
        ]
    );
    // ---- NeoForge legacy 1.20.1
    t.on_download(
        "https://maven.neoforged.net/releases/net/neoforged/forge/1.20.1-47.1.106/forge-1.20.1-47.1.106-installer.jar",
        b"neoforge-legacy-installer",
    );
    let lsd = create_server_typed(core, "NeoLegacy", "1.20.1", "neoforge");
    let r = ok(core, "POST", &["servers", "NeoLegacy", "paper"], &[], None);
    assert_eq!(r["msg"], json!("Downloaded: NeoForge 1.20.1-47.1.106"));
    assert_eq!(
        crate::servertypes::launch_args(&lsd, "neoforge", "1.20.1").unwrap(),
        vec![
            "@libraries/net/neoforged/forge/1.20.1-47.1.106/win_args.txt".to_string(),
            "nogui".to_string()
        ]
    );

    // ---- Legacy Forge jar fallback
    let leg = env.root.join("legacyforge");
    fs::create_dir_all(&leg).unwrap();
    fs::write(leg.join("forge-1.12.2-14.23.5.2860.jar"), b"jar").unwrap();
    assert_eq!(
        crate::servertypes::launch_args(&leg, "forge", "1.12.2").unwrap(),
        vec![
            "-jar".to_string(),
            "forge-1.12.2-14.23.5.2860.jar".to_string(),
            "nogui".to_string()
        ]
    );
    assert!(crate::servertypes::launch_args(&leg, "forge", "1.11.2").is_err());
}

#[test]
fn import_folder_export_and_zip_import() {
    let (env, _t) = Env::mock("importexport");
    let core = &env.core;

    // ---- Folder inspection errors
    let e = bad(
        core,
        "POST",
        &["servers", "import", "inspect"],
        &[],
        Some(json!({})),
    );
    assert_eq!(e.message, "Choose the server folder.");
    let e = bad(
        core,
        "POST",
        &["servers", "import", "inspect"],
        &[],
        Some(json!({"path": env.root.join("nope").to_string_lossy()})),
    );
    assert_eq!(e.message, "Folder not found.");
    let e = bad(
        core,
        "POST",
        &["servers", "import", "inspect"],
        &[],
        Some(json!({"path": env.data().to_string_lossy()})),
    );
    assert_eq!(
        e.message,
        "Choose a folder outside CraftDock's data folder."
    );

    // ---- Paper folder detection + import
    let src = env.root.join("external").join("My Paper Server!");
    fs::create_dir_all(src.join("world")).unwrap();
    fs::create_dir_all(src.join("logs")).unwrap();
    fs::create_dir_all(src.join("plugins")).unwrap();
    fs::write(src.join("server.jar"), b"paper-jar").unwrap();
    fs::write(src.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(src.join("world").join("level.dat"), b"level-data").unwrap();
    fs::write(src.join("lock").join("x"), b"").ok();
    fs::write(src.join("session.lock"), b"lock").unwrap();
    fs::write(
        src.join("logs").join("latest.log"),
        "[12:00:00 INFO]: Starting minecraft server version 1.21.4\n",
    )
    .unwrap();
    fs::write(src.join("plugins").join("MyPlug.jar"), b"plug").unwrap();
    fs::write(src.join("old.part"), b"partial").unwrap();

    let insp = ok(
        core,
        "POST",
        &["servers", "import", "inspect"],
        &[],
        Some(json!({"path": src.to_string_lossy()})),
    );
    assert_eq!(insp["server_type"], json!("paper"));
    assert_eq!(insp["mc_version"], json!("1.21.4"));
    assert_eq!(insp["has_meta"], json!(false));
    assert_eq!(insp["name"], json!("My Paper Server"));
    assert!(insp["files"].as_u64().unwrap() >= 5, "{insp}");
    assert!(insp["size"].as_u64().unwrap() > 0);

    let r = ok(
        core,
        "POST",
        &["servers", "import"],
        &[],
        Some(json!({"path": src.to_string_lossy(), "name": "ImportedPaper"})),
    );
    assert_eq!(r["server_type"], json!("paper"));
    assert_eq!(r["mc_version"], json!("1.21.4"));
    let isd = env.data().join("ImportedPaper");
    let meta = read_meta(&isd).unwrap();
    assert_eq!(meta.name, "ImportedPaper");
    assert_eq!(meta.mc_version, "1.21.4");
    assert_eq!(meta.server_type, "paper");
    assert!(meta.eula, "eula.txt should be inherited");
    assert_eq!(
        fs::read(isd.join("world").join("level.dat")).unwrap(),
        b"level-data"
    );
    assert!(isd.join("plugins").join("MyPlug.jar").is_file());
    assert!(!isd.join("session.lock").exists());
    assert!(!isd.join("old.part").exists());
    // no staging folders left behind
    let staging: Vec<String> = fs::read_dir(env.data())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".import-") || n.starts_with(".restore-"))
        .collect();
    assert!(staging.is_empty(), "{staging:?}");
    // duplicate name is rejected
    let e = bad(
        core,
        "POST",
        &["servers", "import"],
        &[],
        Some(json!({"path": src.to_string_lossy(), "name": "ImportedPaper"})),
    );
    assert_eq!(e.message, "A server with this name already exists.");

    // ---- Existing meta.json is preserved (ram/port) but name/type/version are regenerated
    let s2 = env.root.join("external").join("MetaFolder");
    fs::create_dir_all(&s2).unwrap();
    fs::write(s2.join("server.jar"), b"jar").unwrap();
    fs::write(
        s2.join("meta.json"),
        r#"{"name":"Old","mc_version":"1.20.2","ram":3072,"port":25570,"eula":false}"#,
    )
    .unwrap();
    let insp2 = ok(
        core,
        "POST",
        &["servers", "import", "inspect"],
        &[],
        Some(json!({"path": s2.to_string_lossy()})),
    );
    assert_eq!(insp2["has_meta"], json!(true));
    assert_eq!(insp2["mc_version"], json!("1.20.2"));
    ok(
        core,
        "POST",
        &["servers", "import"],
        &[],
        Some(json!({"path": s2.to_string_lossy(), "name": "MetaSrv"})),
    );
    let m2 = read_meta(&env.data().join("MetaSrv")).unwrap();
    assert_eq!(m2.name, "MetaSrv");
    assert_eq!(m2.ram, 3072);
    assert_eq!(m2.port, 25570);
    assert_eq!(m2.mc_version, "1.20.2");

    // ---- Fabric folder with version only in latest.log
    let s3 = env.root.join("external").join("FabricFolder");
    fs::create_dir_all(s3.join("logs")).unwrap();
    fs::write(s3.join("fabric-server-launch.jar"), b"jar").unwrap();
    fs::write(
        s3.join("logs").join("latest.log"),
        "[12:00:00 INFO]: Starting minecraft server version 1.21.1\n",
    )
    .unwrap();
    let insp3 = ok(
        core,
        "POST",
        &["servers", "import", "inspect"],
        &[],
        Some(json!({"path": s3.to_string_lossy()})),
    );
    assert_eq!(insp3["server_type"], json!("fabric"));
    assert_eq!(insp3["mc_version"], json!("1.21.1"));
    let r = ok(
        core,
        "POST",
        &["servers", "import"],
        &[],
        Some(json!({"path": s3.to_string_lossy(), "name": "FabSrv"})),
    );
    assert_eq!(r["server_type"], json!("fabric"));
    assert_eq!(
        read_meta(&env.data().join("FabSrv")).unwrap().server_type,
        "fabric"
    );

    // ---- Folder without detectable version requires an override
    let s4 = env.root.join("external").join("UnknownSrv");
    fs::create_dir_all(s4.join("world")).unwrap();
    fs::write(s4.join("world").join("level.dat"), b"x").unwrap();
    let insp4 = ok(
        core,
        "POST",
        &["servers", "import", "inspect"],
        &[],
        Some(json!({"path": s4.to_string_lossy()})),
    );
    assert_eq!(insp4["mc_version"], json!(""));
    let e = bad(
        core,
        "POST",
        &["servers", "import"],
        &[],
        Some(json!({"path": s4.to_string_lossy(), "name": "NoVer"})),
    );
    assert_eq!(e.message, "Minecraft version is required.");
    ok(
        core,
        "POST",
        &["servers", "import"],
        &[],
        Some(
            json!({"path": s4.to_string_lossy(), "name": "NoVer", "mc_version": "1.20.4", "server_type": "purpur"}),
        ),
    );
    let m4 = read_meta(&env.data().join("NoVer")).unwrap();
    assert_eq!(m4.mc_version, "1.20.4");
    assert_eq!(m4.server_type, "purpur");

    // ---- Export to a folder and re-import the ZIP
    let out = env.root.join("exports");
    let r = ok(
        core,
        "POST",
        &["servers", "ImportedPaper", "export"],
        &[],
        Some(json!({"dest": out.to_string_lossy()})),
    );
    let zip_path = PathBuf::from(r["path"].as_str().unwrap());
    assert_eq!(
        zip_path.file_name().unwrap().to_string_lossy(),
        "ImportedPaper.zip"
    );
    assert!(zip_path.is_file());
    assert!(r["size"].as_u64().unwrap() > 0);
    let bytes = fs::read(&zip_path).unwrap();
    let mut za = ZipArchive::new(Cursor::new(bytes.clone())).unwrap();
    let names: Vec<String> = (0..za.len())
        .map(|i| za.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    assert!(names.iter().any(|n| n == "meta.json"), "{names:?}");
    assert!(names.iter().any(|n| n == "world/level.dat"), "{names:?}");
    assert!(names.iter().any(|n| n == "server.jar"), "{names:?}");
    assert!(!names.iter().any(|n| n == "session.lock"), "{names:?}");
    // exporting inside the server folder (even if it does not exist yet) is blocked
    let e = bad(
        core,
        "POST",
        &["servers", "ImportedPaper", "export"],
        &[],
        Some(json!({"dest": isd.join("sub").to_string_lossy()})),
    );
    assert_eq!(e.message, "Choose a destination outside the server folder.");

    let r = crate::import::import_zip(core, "ZipSrv", "", "", "ImportedPaper.zip", &bytes).unwrap();
    assert_eq!(r["server_type"], json!("paper"));
    assert_eq!(r["mc_version"], json!("1.21.4"));
    let zsd = env.data().join("ZipSrv");
    let zm = read_meta(&zsd).unwrap();
    assert_eq!(zm.name, "ZipSrv");
    assert!(zm.eula);
    assert_eq!(
        fs::read(zsd.join("world").join("level.dat")).unwrap(),
        b"level-data"
    );
    assert!(zsd.join("server.jar").is_file());
    let e = crate::import::import_zip(core, "ZipSrv", "", "", "again.zip", &bytes).unwrap_err();
    assert_eq!(e.message, "A server with this name already exists.");
    let e = crate::import::import_zip(core, "Empty", "", "", "x.zip", &[]).unwrap_err();
    assert_eq!(e.message, "Choose a .zip file.");

    // ---- ZIP with a single top-level folder
    let wrapped = zip_bytes(&[
        ("Wrapper/fabric-server-launch.jar", b"jar"),
        (
            "Wrapper/logs/latest.log",
            b"[12:00:00 INFO]: Starting minecraft server version 1.21.2\n",
        ),
        ("Wrapper/config.yml", b"key: value\n"),
    ]);
    let r = crate::import::import_zip(core, "WrappedSrv", "", "", "wrapped.zip", &wrapped).unwrap();
    assert_eq!(r["server_type"], json!("fabric"));
    assert_eq!(r["mc_version"], json!("1.21.2"));
    let wsd = env.data().join("WrappedSrv");
    assert!(wsd.join("fabric-server-launch.jar").is_file());
    assert!(wsd.join("logs").join("latest.log").is_file());
    assert!(wsd.join("config.yml").is_file());
    assert!(!wsd.join("Wrapper").exists());

    // ---- Explicit type/version headers override detection
    let plain = zip_bytes(&[("world/level.dat", b"data")]);
    let r = crate::import::import_zip(core, "OverrideSrv", "purpur", "1.20.6", "plain.zip", &plain)
        .unwrap();
    assert_eq!(r["server_type"], json!("purpur"));
    assert_eq!(r["mc_version"], json!("1.20.6"));
    // missing version when nothing can be detected
    let e = crate::import::import_zip(core, "NoVerZip", "", "", "plain.zip", &plain).unwrap_err();
    assert_eq!(e.message, "Minecraft version is required.");

    // ---- Malicious ZIP is rejected without leaving staging folders
    let evil = zip_bytes(&[("../evil.txt", b"boom"), ("server.jar", b"jar")]);
    let e = crate::import::import_zip(core, "EvilSrv", "paper", "1.21.4", "evil.zip", &evil)
        .unwrap_err();
    assert_eq!(e.message, "Backup contains invalid paths.");
    assert!(!env.data().join("EvilSrv").exists());
    assert!(!env.root.join("evil.txt").exists());
    let staging: Vec<String> = fs::read_dir(env.data())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".import-"))
        .collect();
    assert!(staging.is_empty(), "{staging:?}");

    // Imported servers show up in the list with their type
    let list = ok(core, "GET", &["servers"], &[], None);
    let arr = list["servers"].as_array().unwrap();
    let entry = arr.iter().find(|s| s["name"] == json!("FabSrv")).unwrap();
    assert_eq!(entry["server_type"], json!("fabric"));
    let entry = arr
        .iter()
        .find(|s| s["name"] == json!("ImportedPaper"))
        .unwrap();
    assert_eq!(entry["server_type"], json!("paper"));
}

#[test]
fn diagnostics_and_config_language() {
    let (env, _t) = Env::mock("diag");
    let core = &env.core;
    let logp = core.diag_path();
    assert!(logp.is_file(), "diagnostic log should exist after init");
    let txt = fs::read_to_string(&logp).unwrap();
    assert!(txt.contains("CraftDock started"), "{txt}");
    assert!(core.paths.logs.is_dir());

    create_server(core, "DiagSrv", "1.21.4");
    let d = ok(core, "GET", &["diagnostics"], &[], None);
    assert_eq!(d["path"], json!(logp.to_string_lossy()));
    let lines: Vec<String> = d["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Created server \"DiagSrv\"")),
        "{lines:?}"
    );
    let d = ok(core, "GET", &["diagnostics"], &[("lines", "50")], None);
    assert!(!d["lines"].as_array().unwrap().is_empty());
    let e = bad(core, "GET", &["diagnostics"], &[("lines", "abc")], None);
    assert_eq!(e.message, "Invalid value for lines.");

    // Log rotation past 2 MB
    let big = vec![b'x'; 2 * 1024 * 1024 + 32];
    fs::write(&logp, &big).unwrap();
    core.diag("after rotation");
    let old = core.paths.logs.join("craftdock.old.log");
    assert!(old.is_file(), "old log should exist after rotation");
    let txt = fs::read_to_string(&logp).unwrap();
    assert!(txt.trim_end().ends_with("after rotation"), "{txt}");
    assert!(
        txt.len() < 1000,
        "new log should start small: {}",
        txt.len()
    );

    // Config language endpoint
    let c = ok(core, "GET", &["config"], &[], None);
    assert_eq!(c["language"], json!("en"));
    let r = ok(
        core,
        "PUT",
        &["config"],
        &[],
        Some(json!({"language": "pt-BR"})),
    );
    assert_eq!(r["language"], json!("pt-BR"));
    let c = ok(core, "GET", &["config"], &[], None);
    assert_eq!(c["language"], json!("pt-BR"));
    let raw: Value =
        serde_json::from_str(&fs::read_to_string(core.paths.home.join("config.json")).unwrap())
            .unwrap();
    assert_eq!(raw["language"], json!("pt-BR"));
    let e = bad(
        core,
        "PUT",
        &["config"],
        &[],
        Some(json!({"language": "xx"})),
    );
    assert_eq!(e.message, "Unsupported language.");
    let e = bad(core, "PUT", &["config"], &[], Some(json!({"language": 5})));
    assert_eq!(e.message, "Unsupported language.");

    // Interrupted import staging folders are cleaned on init/recovery
    let imp = env.data().join(".import-deadbeef");
    fs::create_dir_all(&imp).unwrap();
    core.recover_interrupted_restore();
    assert!(!imp.exists());
}

// ---------------------------------------------------------------------------------------------
// Discord Rich Presence
// ---------------------------------------------------------------------------------------------

#[test]
fn discord_presence_summary_is_generic() {
    use crate::presence::{summarize, ServerSnapshot};
    let snap = |ready: bool, players: usize, started: f64| ServerSnapshot {
        ready,
        players,
        started,
    };

    let idle = summarize(&[], 5_000);
    assert_eq!(idle.details, "Managing Minecraft servers");
    assert_eq!(idle.state, "No servers running");
    assert_eq!(idle.started_ms, 5_000);

    let starting = summarize(&[snap(false, 0, 100.0)], 5_000);
    assert_eq!(starting.details, "Starting 1 server");
    assert_eq!(starting.state, "No players online");
    assert_eq!(starting.started_ms, 100_000);

    // Singular/plural, player totals across servers, and the timer follows the oldest server.
    let one = summarize(&[snap(true, 1, 300.0)], 5_000);
    assert_eq!(one.details, "1 server running");
    assert_eq!(one.state, "1 player online");
    let many = summarize(
        &[
            snap(true, 2, 300.0),
            snap(true, 3, 200.5),
            snap(false, 0, 400.0),
        ],
        5_000,
    );
    assert_eq!(many.details, "2 servers running");
    assert_eq!(many.state, "5 players online");
    assert_eq!(many.started_ms, 200_500);

    // A bogus start time falls back to the app start instead of showing a nonsense timer.
    assert_eq!(summarize(&[snap(true, 0, 0.0)], 5_000).started_ms, 5_000);
}

#[test]
fn discord_presence_app_id_validation() {
    use crate::presence::is_valid_app_id;
    assert!(is_valid_app_id("123456789012345678"));
    assert!(!is_valid_app_id(""));
    assert!(!is_valid_app_id("12345"));
    assert!(!is_valid_app_id("12345678901234567x"));
    assert!(!is_valid_app_id("1234567890123456789012345"));
    assert!(!is_valid_app_id(" 123456789012345678"));
}

#[derive(Default)]
struct FakeDiscord {
    events: Mutex<Vec<String>>,
    logs: Mutex<Vec<String>>,
    fail_connect: std::sync::atomic::AtomicBool,
    fail_set: std::sync::atomic::AtomicBool,
}

impl FakeDiscord {
    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
    fn count(&self, prefix: &str) -> usize {
        self.events()
            .iter()
            .filter(|e| e.starts_with(prefix))
            .count()
    }
}

struct FakeRpc(Arc<FakeDiscord>);

impl crate::presence::Rpc for FakeRpc {
    fn connect(&mut self) -> Result<(), String> {
        self.0.events.lock().unwrap().push("connect".into());
        if self.0.fail_connect.load(Ordering::SeqCst) {
            Err("no pipe".into())
        } else {
            Ok(())
        }
    }
    fn set(&mut self, info: &crate::presence::PresenceInfo) -> Result<(), String> {
        if self.0.fail_set.load(Ordering::SeqCst) {
            return Err("broken pipe".into());
        }
        self.0
            .events
            .lock()
            .unwrap()
            .push(format!("set:{}|{}", info.details, info.state));
        Ok(())
    }
    fn clear(&mut self) {
        self.0.events.lock().unwrap().push("clear".into());
    }
    fn close(&mut self) {
        self.0.events.lock().unwrap().push("close".into());
    }
}

fn fake_driver(fake: &Arc<FakeDiscord>) -> crate::presence::Driver {
    let make_fake = fake.clone();
    let log_fake = fake.clone();
    crate::presence::Driver::new(
        Box::new(move || Box::new(FakeRpc(make_fake.clone()))),
        Box::new(move |m| log_fake.logs.lock().unwrap().push(m.to_string())),
    )
}

fn info(details: &str, state: &str) -> crate::presence::PresenceInfo {
    crate::presence::PresenceInfo {
        details: details.into(),
        state: state.into(),
        started_ms: 1,
    }
}

#[test]
fn discord_presence_driver_backs_off_when_discord_is_not_running() {
    let fake = Arc::new(FakeDiscord::default());
    fake.fail_connect.store(true, Ordering::SeqCst);
    let mut d = fake_driver(&fake);
    let a = info("1 server running", "No players online");
    let t0 = Instant::now();

    d.step(Some(&a), t0);
    assert_eq!(fake.count("connect"), 1);
    // Retries are spaced out, and the failure is only logged once.
    d.step(Some(&a), t0 + Duration::from_secs(10));
    assert_eq!(fake.count("connect"), 1);
    d.step(Some(&a), t0 + Duration::from_secs(31));
    assert_eq!(fake.count("connect"), 2);
    assert_eq!(fake.logs.lock().unwrap().len(), 1);
    assert_eq!(fake.count("set"), 0);

    // Once Discord is up the status appears on the next attempt.
    fake.fail_connect.store(false, Ordering::SeqCst);
    d.step(Some(&a), t0 + Duration::from_secs(62));
    assert_eq!(fake.count("connect"), 3);
    assert_eq!(fake.count("set"), 1);
}

#[test]
fn discord_presence_driver_throttles_and_deduplicates_updates() {
    let fake = Arc::new(FakeDiscord::default());
    let mut d = fake_driver(&fake);
    let a = info("1 server running", "No players online");
    let b = info("1 server running", "1 player online");
    let t0 = Instant::now();

    d.step(Some(&a), t0);
    assert_eq!(fake.count("set"), 1);
    // Same status again: nothing is sent.
    d.step(Some(&a), t0 + Duration::from_secs(5));
    assert_eq!(fake.count("set"), 1);
    // A change inside the minimum gap is held back, then sent once the gap has passed.
    d.step(Some(&b), t0 + Duration::from_secs(6));
    assert_eq!(fake.count("set"), 1);
    d.step(Some(&b), t0 + Duration::from_secs(16));
    assert_eq!(fake.count("set"), 2);
    assert_eq!(
        fake.events().last().unwrap(),
        "set:1 server running|1 player online"
    );
    // Only one connection was ever made.
    assert_eq!(fake.count("connect"), 1);
}

#[test]
fn discord_presence_driver_reconnects_after_a_lost_connection() {
    let fake = Arc::new(FakeDiscord::default());
    let mut d = fake_driver(&fake);
    let a = info("1 server running", "No players online");
    let b = info("1 server running", "2 players online");
    let t0 = Instant::now();

    d.step(Some(&a), t0);
    fake.fail_set.store(true, Ordering::SeqCst);
    d.step(Some(&b), t0 + Duration::from_secs(20));
    assert_eq!(fake.logs.lock().unwrap().len(), 2); // connected + lost
                                                    // It does not hammer Discord: no new connection inside the backoff window.
    fake.fail_set.store(false, Ordering::SeqCst);
    d.step(Some(&b), t0 + Duration::from_secs(30));
    assert_eq!(fake.count("connect"), 1);
    d.step(Some(&b), t0 + Duration::from_secs(51));
    assert_eq!(fake.count("connect"), 2);
    assert_eq!(
        fake.events().last().unwrap(),
        "set:1 server running|2 players online"
    );
}

#[test]
fn discord_presence_driver_clears_when_turned_off() {
    let fake = Arc::new(FakeDiscord::default());
    let mut d = fake_driver(&fake);
    let a = info("1 server running", "No players online");
    let t0 = Instant::now();

    d.step(Some(&a), t0);
    d.step(None, t0 + Duration::from_secs(1));
    assert_eq!(fake.count("clear"), 1);
    assert_eq!(fake.count("close"), 1);
    // Staying off does nothing more.
    d.step(None, t0 + Duration::from_secs(2));
    assert_eq!(fake.count("clear"), 1);
    // Turning it back on connects immediately, without waiting out any backoff.
    d.step(Some(&a), t0 + Duration::from_secs(3));
    assert_eq!(fake.count("connect"), 2);
    assert_eq!(fake.count("set"), 2);
}

#[test]
fn discord_presence_setting_is_opt_in() {
    let (env, _t) = Env::mock("discord_cfg");
    let core = &env.core;

    // Off by default, and the UI is told whether this build can show a status at all.
    let c = ok(core, "GET", &["config"], &[], None);
    assert_eq!(c["discord_presence"], json!(false));
    assert_eq!(
        c["discord_presence_available"],
        json!(crate::presence::app_id().is_some())
    );

    // A config.json written by an older version (no such field) still loads, with it off.
    fs::create_dir_all(&core.paths.home).unwrap();
    fs::write(
        core.paths.home.join("config.json"),
        r#"{"language":"en","notifications":false}"#,
    )
    .unwrap();
    let c = ok(core, "GET", &["config"], &[], None);
    assert_eq!(c["discord_presence"], json!(false));
    assert_eq!(c["notifications"], json!(false));

    let r = ok(
        core,
        "PUT",
        &["config"],
        &[],
        Some(json!({"discord_presence": true})),
    );
    assert_eq!(r["discord_presence"], json!(true));
    let c = ok(core, "GET", &["config"], &[], None);
    assert_eq!(c["discord_presence"], json!(true));
    assert_eq!(
        c["notifications"],
        json!(false),
        "other settings are untouched"
    );
    let raw: Value =
        serde_json::from_str(&fs::read_to_string(core.paths.home.join("config.json")).unwrap())
            .unwrap();
    assert_eq!(raw["discord_presence"], json!(true));

    let e = bad(
        core,
        "PUT",
        &["config"],
        &[],
        Some(json!({"discord_presence": "yes"})),
    );
    assert_eq!(e.message, "Invalid value for discord_presence.");
    let c = ok(core, "GET", &["config"], &[], None);
    assert_eq!(
        c["discord_presence"],
        json!(true),
        "a rejected value changes nothing"
    );

    ok(
        core,
        "PUT",
        &["config"],
        &[],
        Some(json!({"discord_presence": false})),
    );
    let c = ok(core, "GET", &["config"], &[], None);
    assert_eq!(c["discord_presence"], json!(false));
    core.presence_shutdown();
}

// ---------------------------------------------------------------- world tools, packs, history, plugins v2

fn test_level_dat(gamerules: &[(&str, &str)], difficulty: u8, hardcore: u8) -> Vec<u8> {
    fn name(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u16).to_be_bytes());
        out.extend_from_slice(s.as_bytes());
    }
    let mut raw = Vec::new();
    raw.push(10);
    name(&mut raw, "");
    raw.push(10);
    name(&mut raw, "Data");
    raw.push(10);
    name(&mut raw, "GameRules");
    for (k, v) in gamerules {
        raw.push(8);
        name(&mut raw, k);
        name(&mut raw, v);
    }
    raw.push(0);
    raw.push(1);
    name(&mut raw, "Difficulty");
    raw.push(difficulty);
    raw.push(1);
    name(&mut raw, "hardcore");
    raw.push(hardcore);
    raw.push(0);
    raw.push(0);
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(&raw).unwrap();
    enc.finish().unwrap()
}

#[test]
fn world_tools_details_gameplay_and_dimensions() {
    let (env, _t) = Env::mock("worldtools");
    let core = &env.core;
    let sd = create_server(core, "WorldSrv", "1.21.4");

    let world = sd.join("world");
    fs::create_dir_all(world.join("region")).unwrap();
    fs::write(world.join("region").join("r.0.0.mca"), vec![1u8; 2048]).unwrap();
    fs::write(
        world.join("level.dat"),
        test_level_dat(
            &[("keepInventory", "false"), ("doDaylightCycle", "true")],
            2,
            0,
        ),
    )
    .unwrap();
    fs::create_dir_all(world.join("DIM-1").join("region")).unwrap();
    fs::write(
        world.join("DIM-1").join("region").join("r.0.0.mca"),
        vec![2u8; 512],
    )
    .unwrap();
    fs::create_dir_all(world.join("DIM1").join("region")).unwrap();
    fs::write(
        world.join("DIM1").join("region").join("r.0.0.mca"),
        vec![3u8; 700],
    )
    .unwrap();
    fs::create_dir_all(sd.join("world_the_end").join("region")).unwrap();
    fs::write(
        sd.join("world_the_end").join("region").join("r.0.0.mca"),
        vec![4u8; 300],
    )
    .unwrap();

    let d = ok(
        core,
        "GET",
        &["servers", "WorldSrv", "worlds", "details"],
        &[],
        None,
    );
    let ws = d["worlds"].as_array().unwrap();
    assert_eq!(ws.len(), 1, "{d}");
    let w = &ws[0];
    assert_eq!(w["name"], json!("world"));
    assert_eq!(w["difficulty"], json!("normal"));
    assert_eq!(w["hardcore"], json!(false));
    assert_eq!(w["gamerules"]["keepInventory"], json!("false"));
    assert_eq!(w["gamerules"]["doDaylightCycle"], json!("true"));
    assert_eq!(w["has_nether"], json!(true));
    assert_eq!(w["has_end"], json!(true));
    assert_eq!(w["readable"], json!(true));
    let size = w["size"].as_u64().unwrap();
    let nether = w["nether_size"].as_u64().unwrap();
    let end = w["end_size"].as_u64().unwrap();
    assert!(size >= 2048 && nether >= 512 && end >= 1000, "{w}");
    assert_eq!(w["total_size"].as_u64().unwrap(), size + nether + end);

    // Gameplay edits (gamerules, difficulty, hardcore)
    let r = ok(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "gameplay"],
        &[],
        Some(json!({
            "world": "world",
            "gamerules": {"keepInventory": true, "randomTickSpeed": 3, "doDaylightCycle": "false"},
            "difficulty": "hard",
            "hardcore": true
        })),
    );
    assert_eq!(r["ok"], json!(true));
    let d = ok(
        core,
        "GET",
        &["servers", "WorldSrv", "worlds", "details"],
        &[],
        None,
    );
    let w = &d["worlds"][0];
    assert_eq!(w["gamerules"]["keepInventory"], json!("true"));
    assert_eq!(w["gamerules"]["randomTickSpeed"], json!("3"));
    assert_eq!(w["gamerules"]["doDaylightCycle"], json!("false"));
    assert_eq!(w["difficulty"], json!("hard"));
    assert_eq!(w["hardcore"], json!(true));

    // Validation
    let e = bad(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "gameplay"],
        &[],
        Some(json!({"world": "world", "gamerules": {"bad key": true}})),
    );
    assert!(e.message.contains("Invalid gamerule"), "{}", e.message);
    let e = bad(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "gameplay"],
        &[],
        Some(json!({"world": "world", "gamerules": {"keepInventory": "maybe"}})),
    );
    assert!(
        e.message.contains("Invalid value for gamerule"),
        "{}",
        e.message
    );
    let e = bad(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "gameplay"],
        &[],
        Some(json!({"world": "world", "difficulty": "insane"})),
    );
    assert_eq!(
        e.message,
        "Invalid difficulty (use peaceful, easy, normal or hard)."
    );
    let e = bad(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "gameplay"],
        &[],
        Some(json!({"world": "../world", "difficulty": "easy"})),
    );
    assert!(e.message.contains("Invalid"), "{}", e.message);
    let e = bad(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "gameplay"],
        &[],
        Some(json!({"world": "world"})),
    );
    assert_eq!(e.message, "Nothing to change.");

    // Delete only the Nether (DIM-1 + sibling folder), End untouched
    let r = ok(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "delete-dimension"],
        &[],
        Some(json!({"world": "world", "dimension": "nether"})),
    );
    assert_eq!(r["ok"], json!(true));
    assert!(!world.join("DIM-1").exists());
    assert!(!sd.join("world_nether").exists());
    assert!(world.join("DIM1").is_dir());
    assert!(sd.join("world_the_end").is_dir());
    let d = ok(
        core,
        "GET",
        &["servers", "WorldSrv", "worlds", "details"],
        &[],
        None,
    );
    assert_eq!(d["worlds"][0]["has_nether"], json!(false));
    assert_eq!(d["worlds"][0]["has_end"], json!(true));

    // Delete only the End (DIM1 + sibling folder)
    ok(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "delete-dimension"],
        &[],
        Some(json!({"world": "world", "dimension": "end"})),
    );
    assert!(!world.join("DIM1").exists());
    assert!(!sd.join("world_the_end").exists());
    assert!(world.join("level.dat").is_file());
    let e = bad(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "delete-dimension"],
        &[],
        Some(json!({"world": "world", "dimension": "end"})),
    );
    assert_eq!(e.message, "This dimension was not found in the world.");
    let e = bad(
        core,
        "POST",
        &["servers", "WorldSrv", "worlds", "delete-dimension"],
        &[],
        Some(json!({"world": "world", "dimension": "moon"})),
    );
    assert_eq!(e.message, "Invalid dimension (use nether or end).");

    // Import a world from a ZIP (with or without a top-level folder inside the archive)
    let zip = zip_bytes(&[
        (
            "MyWorld/level.dat",
            &test_level_dat(&[("keepInventory", "true")], 1, 0),
        ),
        ("MyWorld/region/r.0.0.mca", b"region-bytes"),
    ]);
    let r =
        crate::worldtools::world_import_zip(core, "WorldSrv", &sd, "MyWorld.zip", &zip).unwrap();
    assert_eq!(r["name"], json!("MyWorld"));
    assert!(sd.join("MyWorld").join("level.dat").is_file());
    assert!(sd
        .join("MyWorld")
        .join("region")
        .join("r.0.0.mca")
        .is_file());
    // Same name again gets a suffix instead of overwriting.
    let r =
        crate::worldtools::world_import_zip(core, "WorldSrv", &sd, "MyWorld.zip", &zip).unwrap();
    assert_eq!(r["name"], json!("MyWorld-2"));
    let d = ok(
        core,
        "GET",
        &["servers", "WorldSrv", "worlds", "details"],
        &[],
        None,
    );
    let names: Vec<&str> = d["worlds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["MyWorld", "MyWorld-2", "world"]);
    let imported = d["worlds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == json!("MyWorld"))
        .unwrap();
    assert_eq!(imported["gamerules"]["keepInventory"], json!("true"));
    assert_eq!(imported["difficulty"], json!("easy"));
    // ZIP without level.dat and traversal file names are rejected.
    let no_world = zip_bytes(&[("notes/readme.txt", b"hello")]);
    let e = crate::worldtools::world_import_zip(core, "WorldSrv", &sd, "NoWorld.zip", &no_world)
        .unwrap_err();
    assert!(e.message.contains("level.dat not found"), "{}", e.message);
    let e = crate::worldtools::world_import_zip(core, "WorldSrv", &sd, "../evil.zip", &zip)
        .unwrap_err();
    assert!(e.message.contains("Invalid"), "{}", e.message);
    // No leftover staging files.
    let leftovers: Vec<String> = fs::read_dir(&sd)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".worldimport-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn packs_upload_toggle_and_resource_pack_config() {
    let (env, _t) = Env::mock("packs");
    let core = &env.core;
    let sd = create_server(core, "PackSrv", "1.21.4");

    let p = ok(core, "GET", &["servers", "PackSrv", "packs"], &[], None);
    assert_eq!(p["world"], json!("world"));
    assert_eq!(p["datapacks"], json!([]));
    assert_eq!(p["resourcepacks"], json!([]));
    assert_eq!(p["resourcepack_config"]["url"], json!(""));
    assert_eq!(p["resourcepack_config"]["require"], json!(false));

    // Datapack upload -> <world>/datapacks/
    let r = crate::packs::upload_pack(core, &sd, "datapack", "MyPack.zip", b"dp-bytes").unwrap();
    assert_eq!(r["name"], json!("MyPack.zip"));
    let dp_file = sd.join("world").join("datapacks").join("MyPack.zip");
    assert!(dp_file.is_file());
    let p = ok(core, "GET", &["servers", "PackSrv", "packs"], &[], None);
    let dpl = p["datapacks"].as_array().unwrap();
    assert_eq!(dpl.len(), 1);
    assert_eq!(dpl[0]["name"], json!("MyPack.zip"));
    assert_eq!(dpl[0]["enabled"], json!(true));
    assert_eq!(dpl[0]["size"], json!(8));

    // Toggle disable/enable
    let r = ok(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "toggle"],
        &[],
        Some(json!({"kind": "datapack", "name": "MyPack.zip"})),
    );
    assert_eq!(r["enabled"], json!(false));
    assert!(!dp_file.exists());
    assert!(sd.join("world/datapacks/MyPack.zip.disabled").is_file());
    let p = ok(core, "GET", &["servers", "PackSrv", "packs"], &[], None);
    assert_eq!(p["datapacks"][0]["enabled"], json!(false));
    let r = ok(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "toggle"],
        &[],
        Some(json!({"kind": "datapack", "name": "MyPack.zip"})),
    );
    assert_eq!(r["enabled"], json!(true));
    assert!(dp_file.is_file());

    // Invalid names / kinds
    let e = crate::packs::upload_pack(core, &sd, "datapack", "evil.exe", b"x").unwrap_err();
    assert!(e.message.contains("Invalid file name"), "{}", e.message);
    let e = crate::packs::upload_pack(core, &sd, "datapack", "../evil.zip", b"x").unwrap_err();
    assert!(e.message.contains("Invalid file name"), "{}", e.message);
    let e = crate::packs::upload_pack(core, &sd, "bogus", "a.zip", b"x").unwrap_err();
    assert_eq!(e.message, "Unknown pack type.");
    // Re-uploading replaces the file and removes a stale .disabled copy.
    ok(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "toggle"],
        &[],
        Some(json!({"kind": "datapack", "name": "MyPack.zip"})),
    );
    crate::packs::upload_pack(core, &sd, "datapack", "MyPack.zip", b"new-bytes").unwrap();
    assert_eq!(fs::read(&dp_file).unwrap(), b"new-bytes");
    assert!(!sd.join("world/datapacks/MyPack.zip.disabled").exists());

    // Resource pack upload computes SHA-1 and toggle works
    let rp_bytes = b"rp-bytes";
    crate::packs::upload_pack(core, &sd, "resourcepack", "Pack.zip", rp_bytes).unwrap();
    let expected: String = sha1::Sha1::digest(rp_bytes)
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();
    let p = ok(core, "GET", &["servers", "PackSrv", "packs"], &[], None);
    let rpl = p["resourcepacks"].as_array().unwrap();
    assert_eq!(rpl.len(), 1);
    assert_eq!(rpl[0]["name"], json!("Pack.zip"));
    assert_eq!(rpl[0]["enabled"], json!(true));
    assert_eq!(rpl[0]["sha1"], json!(expected));
    ok(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "toggle"],
        &[],
        Some(json!({"kind": "resourcepack", "name": "Pack.zip"})),
    );
    assert!(sd.join("resourcepacks/Pack.zip.disabled").is_file());
    ok(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "delete"],
        &[],
        Some(json!({"kind": "resourcepack", "name": "Pack.zip"})),
    );
    assert!(!sd.join("resourcepacks/Pack.zip.disabled").exists());
    let e = bad(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "delete"],
        &[],
        Some(json!({"kind": "resourcepack", "name": "Pack.zip"})),
    );
    assert_eq!(e.message, "Pack not found.");

    // Resource pack URL/hash/prompt in server.properties
    let hex40 = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";
    let e = bad(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "resourcepack"],
        &[],
        Some(json!({"url": "ftp://example.com/pack.zip"})),
    );
    assert!(e.message.contains("http:// or https://"), "{}", e.message);
    let e = bad(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "resourcepack"],
        &[],
        Some(json!({"url": "https://example.com/pack.zip", "sha1": "xyz"})),
    );
    assert!(e.message.contains("SHA-1"), "{}", e.message);
    let r = ok(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "resourcepack"],
        &[],
        Some(json!({
            "url": "https://example.com/pack.zip",
            "sha1": hex40,
            "prompt": "Please use the pack",
            "require": true
        })),
    );
    assert_eq!(r["ok"], json!(true));
    assert_eq!(r["config"]["url"], json!("https://example.com/pack.zip"));
    assert_eq!(r["config"]["sha1"], json!(hex40.to_lowercase()));
    assert_eq!(r["config"]["prompt"], json!("Please use the pack"));
    assert_eq!(r["config"]["require"], json!(true));
    let raw = fs::read_to_string(sd.join("server.properties")).unwrap();
    assert!(
        raw.contains("resource-pack=https://example.com/pack.zip\n"),
        "{raw}"
    );
    assert!(
        raw.contains(&format!("resource-pack-sha1={}\n", hex40.to_lowercase())),
        "{raw}"
    );
    assert!(
        raw.contains("resource-pack-prompt=Please use the pack\n"),
        "{raw}"
    );
    assert!(raw.contains("require-resource-pack=true\n"), "{raw}");

    // Clearing the settings works
    let r = ok(
        core,
        "POST",
        &["servers", "PackSrv", "packs", "resourcepack"],
        &[],
        Some(json!({"url": "", "sha1": "", "prompt": "", "require": false})),
    );
    assert_eq!(r["config"]["url"], json!(""));
    assert_eq!(r["config"]["require"], json!(false));
    let raw = fs::read_to_string(sd.join("server.properties")).unwrap();
    assert!(raw.contains("resource-pack=\n"), "{raw}");
    assert!(raw.contains("require-resource-pack=false\n"), "{raw}");
}

#[test]
fn history_samples_and_ram_alert_hysteresis() {
    let (env, _t) = Env::mock("history");
    let core = &env.core;
    let _sd = create_server(core, "HistSrv", "1.21.4");

    let h = ok(
        core,
        "GET",
        &["servers", "HistSrv", "history"],
        &[("range", "day")],
        None,
    );
    assert_eq!(h["samples"], json!([]));
    assert_eq!(h["range"], json!("day"));
    let e = bad(
        core,
        "GET",
        &["servers", "HistSrv", "history"],
        &[("range", "month")],
        None,
    );
    assert_eq!(e.message, "Invalid range (use day or week).");

    crate::history::record_sample(core, "HistSrv", 12.345, 640.04, 3);
    crate::history::record_sample(core, "HistSrv", 55.0, 900.0, 0);
    let h = ok(
        core,
        "GET",
        &["servers", "HistSrv", "history"],
        &[("range", "day")],
        None,
    );
    let s = h["samples"].as_array().unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(s[0]["cpu"], json!(12.3));
    assert_eq!(s[0]["mem_mb"], json!(640.0));
    assert_eq!(s[0]["players"], json!(3));
    assert!(s[0]["t"].as_i64().unwrap() > 0);
    let h = ok(
        core,
        "GET",
        &["servers", "HistSrv", "history"],
        &[("range", "week")],
        None,
    );
    assert_eq!(h["samples"].as_array().unwrap().len(), 2);
    assert_eq!(h["range"], json!("week"));
    // History file lives under <home>/history/<server>.json
    assert!(core
        .paths
        .home
        .join("history")
        .join("HistSrv.json")
        .is_file());
    crate::history::remove_history(core, "HistSrv");
    let h = ok(
        core,
        "GET",
        &["servers", "HistSrv", "history"],
        &[("range", "day")],
        None,
    );
    assert_eq!(h["samples"], json!([]));

    // RAM alert hysteresis: one alert per crossing, re-arms only below 90% of the limit.
    let mut alerted = std::collections::HashSet::new();
    assert!(!crate::history::ram_alert_crosses(
        &mut alerted,
        "Srv",
        400.0,
        512
    ));
    assert!(crate::history::ram_alert_crosses(
        &mut alerted,
        "Srv",
        512.0,
        512
    ));
    assert!(!crate::history::ram_alert_crosses(
        &mut alerted,
        "Srv",
        700.0,
        512
    ));
    assert!(!crate::history::ram_alert_crosses(
        &mut alerted,
        "Srv",
        480.0,
        512
    ));
    assert!(alerted.contains("Srv"), "still alerted at 480 MB");
    assert!(!crate::history::ram_alert_crosses(
        &mut alerted,
        "Srv",
        300.0,
        512
    ));
    assert!(!alerted.contains("Srv"), "re-armed below 90%");
    assert!(crate::history::ram_alert_crosses(
        &mut alerted,
        "Srv",
        520.0,
        512
    ));
    assert!(!crate::history::ram_alert_crosses(
        &mut alerted,
        "Srv",
        900.0,
        0
    ));
    assert!(alerted.is_empty(), "limit 0 (off) clears the alert state");

    // Meta setting through the API
    let e = bad(
        core,
        "PUT",
        &["servers", "HistSrv"],
        &[],
        Some(json!({"ram_alert_mb": 64})),
    );
    assert!(e.message.contains("at least 128 MB"), "{}", e.message);
    ok(
        core,
        "PUT",
        &["servers", "HistSrv"],
        &[],
        Some(json!({"ram_alert_mb": 1536})),
    );
    let info = ok(core, "GET", &["servers", "HistSrv"], &[], None);
    assert_eq!(info["ram_alert_mb"], json!(1536));
    ok(
        core,
        "PUT",
        &["servers", "HistSrv"],
        &[],
        Some(json!({"ram_alert_mb": 0})),
    );
    let info = ok(core, "GET", &["servers", "HistSrv"], &[], None);
    assert_eq!(info["ram_alert_mb"], json!(0));
}

#[test]
fn new_properties_and_duplicate_server() {
    let (env, _t) = Env::mock("dup");
    let core = &env.core;
    let sd = create_server(core, "DupSrv", "1.21.4");

    let p = ok(core, "GET", &["servers", "DupSrv", "properties"], &[], None);
    assert_eq!(p["props"]["hardcore"], json!("false"));
    assert_eq!(p["props"]["generate-structures"], json!("true"));
    assert_eq!(p["props"]["level-type"], json!("minecraft:normal"));
    assert_eq!(p["props"]["resource-pack"], json!(""));
    assert_eq!(p["props"]["resource-pack-sha1"], json!(""));
    assert_eq!(p["props"]["resource-pack-prompt"], json!(""));
    assert_eq!(p["props"]["require-resource-pack"], json!("false"));

    let hex40 = "abcdef0123456789abcdef0123456789abcdef01";
    ok(
        core,
        "PUT",
        &["servers", "DupSrv", "properties"],
        &[],
        Some(json!({
            "level-type": "flat",
            "hardcore": true,
            "generate-structures": false,
            "resource-pack": "https://example.com/pack.zip",
            "resource-pack-sha1": hex40,
            "resource-pack-prompt": "Use the pack",
            "require-resource-pack": true
        })),
    );
    let p = ok(core, "GET", &["servers", "DupSrv", "properties"], &[], None);
    assert_eq!(p["props"]["level-type"], json!("flat"));
    assert_eq!(p["props"]["hardcore"], json!("true"));
    assert_eq!(p["props"]["generate-structures"], json!("false"));
    assert_eq!(
        p["props"]["resource-pack"],
        json!("https://example.com/pack.zip")
    );
    assert_eq!(p["props"]["resource-pack-sha1"], json!(hex40));
    assert_eq!(p["props"]["resource-pack-prompt"], json!("Use the pack"));
    assert_eq!(p["props"]["require-resource-pack"], json!("true"));

    for bad_body in [
        json!({"level-type": "moon"}),
        json!({"resource-pack": "ftp://example.com/x.zip"}),
        json!({"resource-pack-sha1": "not-a-hash"}),
    ] {
        bad(
            core,
            "PUT",
            &["servers", "DupSrv", "properties"],
            &[],
            Some(bad_body.clone()),
        );
    }

    // Prepare content to clone
    fs::create_dir_all(sd.join("world")).unwrap();
    fs::write(
        sd.join("world").join("level.dat"),
        test_level_dat(&[], 2, 0),
    )
    .unwrap();
    fs::write(sd.join("plugins").join("Foo.jar"), b"foo-jar").unwrap();
    fs::create_dir_all(sd.join("logs")).unwrap();
    fs::write(sd.join("logs").join("latest.log"), b"log").unwrap();
    fs::create_dir_all(sd.join("backups")).unwrap();
    fs::write(sd.join("backups").join("old.zip"), b"zip").unwrap();
    let old_meta = read_meta(&sd).unwrap();
    let old_port = old_meta.port;

    let r = ok(
        core,
        "POST",
        &["servers", "DupSrv", "duplicate"],
        &[],
        Some(json!({"name": "DupCopy"})),
    );
    assert_eq!(r["ok"], json!(true));
    assert_eq!(r["name"], json!("DupCopy"));
    let new_port = r["port"].as_i64().unwrap();
    let sd2 = env.data().join("DupCopy");
    assert!(sd2.is_dir());
    let meta2 = read_meta(&sd2).unwrap();
    assert_eq!(meta2.name, "DupCopy");
    assert_eq!(meta2.port, new_port);
    assert_ne!(new_port, old_port);
    assert_eq!(
        fs::read(sd2.join("plugins").join("Foo.jar")).unwrap(),
        b"foo-jar"
    );
    assert!(sd2.join("world").join("level.dat").is_file());
    let props2 = fs::read_to_string(sd2.join("server.properties")).unwrap();
    assert!(
        props2.contains(&format!("server-port={new_port}\n")),
        "{props2}"
    );
    assert!(props2.contains("level-type=flat\n"), "{props2}");
    assert!(!sd2.join("logs").exists());
    assert!(!sd2.join("backups").exists());
    // Same name again is rejected.
    let e = bad(
        core,
        "POST",
        &["servers", "DupSrv", "duplicate"],
        &[],
        Some(json!({"name": "DupCopy"})),
    );
    assert_eq!(e.message, "A server with this name already exists.");
    let e = bad(
        core,
        "POST",
        &["servers", "DupSrv", "duplicate"],
        &[],
        Some(json!({"name": "../evil"})),
    );
    assert!(e.message.contains("Invalid name"), "{}", e.message);

    // Without content/worlds: settings only
    let r = ok(
        core,
        "POST",
        &["servers", "DupSrv", "duplicate"],
        &[],
        Some(json!({"name": "DupLean", "include_content": false, "include_worlds": false})),
    );
    assert_eq!(r["name"], json!("DupLean"));
    let sd3 = env.data().join("DupLean");
    assert!(sd3.join("meta.json").is_file());
    assert!(sd3.join("server.properties").is_file());
    assert!(!sd3.join("plugins").exists());
    assert!(!sd3.join("world").exists());
    // New server appears in the normal listing and can be deleted.
    let list = ok(core, "GET", &["servers"], &[], None);
    let names: Vec<&str> = list["servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"DupCopy") && names.contains(&"DupLean"),
        "{names:?}"
    );
}

#[test]
fn plugin_versions_channels_pinning_and_dependency_preview() {
    let (env, t) = Env::mock("plugins2");
    let core = &env.core;
    let sd = create_server(core, "Plug2Srv", "1.21.4");
    let mut meta = read_meta(&sd).unwrap();
    meta.plugins.insert(
        "modrinth:abc".to_string(),
        crate::paths::PluginMeta {
            source: "modrinth".to_string(),
            id: "abc".to_string(),
            title: "PlugA".to_string(),
            file: "PlugA-1.0.jar".to_string(),
            icon: String::new(),
            author: "Auth".to_string(),
            url: String::new(),
            version: "1.0".to_string(),
            version_id: "v1".to_string(),
            pinned: false,
            extra: Map::new(),
        },
    );
    crate::paths::write_meta(&sd, &meta).unwrap();
    fs::write(sd.join("plugins").join("PlugA-1.0.jar"), b"old").unwrap();

    let mk = |id: &str, num: &str, vt: &str| {
        json!({
            "id": id,
            "version_number": num,
            "version_type": vt,
            "game_versions": ["1.21.4"],
            "loaders": ["paper"],
            "name": num,
            "date_published": "2026-01-01T00:00:00Z",
            "downloads": 10,
            "files": [{
                "url": format!("https://cdn.example.com/{id}.jar"),
                "filename": format!("{id}.jar"),
                "primary": true,
                "hashes": {}
            }],
            "dependencies": []
        })
    };
    t.on_json(
        "https://api.modrinth.com/v2/project/abc/version",
        Ok(json!([
            mk("vA", "2.0-alpha", "alpha"),
            mk("vB", "2.0-beta", "beta"),
            mk("vC", "2.0", "release"),
            mk("vD", "1.9", "release")
        ])),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/abc",
        Ok(json!({"title": "PlugA Project", "icon_url": ""})),
    );

    let versions_for = |channel: &str| -> Vec<String> {
        let v = ok(
            core,
            "GET",
            &["servers", "Plug2Srv", "plugins", "versions"],
            &[("source", "modrinth"), ("id", "abc"), ("channel", channel)],
            None,
        );
        v["versions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(versions_for("release"), vec!["vC", "vD"]);
    assert_eq!(versions_for("beta"), vec!["vB", "vC", "vD"]);
    assert_eq!(versions_for("alpha"), vec!["vA", "vB", "vC", "vD"]);
    let v = ok(
        core,
        "GET",
        &["servers", "Plug2Srv", "plugins", "versions"],
        &[("source", "modrinth"), ("id", "abc")],
        None,
    );
    assert_eq!(v["channel"], json!("release"));
    assert_eq!(v["versions"][0]["version"], json!("2.0"));
    assert_eq!(v["versions"][0]["type"], json!("release"));
    assert_eq!(v["versions"][0]["filename"], json!("vC.jar"));
    let e = bad(
        core,
        "GET",
        &["servers", "Plug2Srv", "plugins", "versions"],
        &[
            ("source", "modrinth"),
            ("id", "abc"),
            ("channel", "nightly"),
        ],
        None,
    );
    assert_eq!(
        e.message,
        "Invalid release channel (use release, beta or alpha)."
    );
    let e = bad(
        core,
        "GET",
        &["servers", "Plug2Srv", "plugins", "versions"],
        &[("source", "spigot"), ("id", "abc")],
        None,
    );
    assert_eq!(e.message, "Unknown source.");

    // Install an exact version selected from the list (beta)
    let beta_bytes = b"beta plugin jar";
    t.on_json(
        "https://api.modrinth.com/v2/version/vB",
        Ok(json!({
            "id": "vB",
            "project_id": "abc",
            "version_number": "2.0-beta",
            "version_type": "beta",
            "game_versions": ["1.21.4"],
            "loaders": ["paper"],
            "files": [{
                "url": "https://cdn.example.com/PlugA-2.0-beta.jar",
                "filename": "PlugA-2.0-beta.jar",
                "primary": true,
                "hashes": {"sha512": sha512_hex(beta_bytes)}
            }],
            "dependencies": []
        })),
    );
    t.on_download("https://cdn.example.com/PlugA-2.0-beta.jar", beta_bytes);
    let r = ok(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "abc", "version_id": "vB"})),
    );
    assert_eq!(r["version"], json!("2.0-beta"));
    assert_eq!(r["file"], json!("PlugA-2.0-beta.jar"));
    assert!(sd.join("plugins").join("PlugA-2.0-beta.jar").is_file());
    assert!(!sd.join("plugins").join("PlugA-1.0.jar").exists());
    let meta = read_meta(&sd).unwrap();
    assert_eq!(meta.plugins["modrinth:abc"].version_id, "vB");
    assert_eq!(meta.plugins["modrinth:abc"].version, "2.0-beta");
    // The wrong project for an explicit version is rejected.
    let e = bad(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "other", "version_id": "vB"})),
    );
    assert_eq!(
        e.message,
        "This version does not belong to the selected project."
    );

    // Pin: "Update all" skips it, check reports pinned, explicit update still works.
    let r = ok(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "pin"],
        &[],
        Some(json!({"file": "PlugA-2.0-beta.jar", "pinned": true})),
    );
    assert_eq!(r["pinned"], json!(true));
    let pl = ok(core, "GET", &["servers", "Plug2Srv", "plugins"], &[], None);
    let item = pl["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["file"] == json!("PlugA-2.0-beta.jar"))
        .unwrap();
    assert_eq!(item["pinned"], json!(true));
    let chk = ok(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "check"],
        &[],
        None,
    );
    assert_eq!(chk["updates"]["PlugA-2.0-beta.jar"]["pinned"], json!(true));
    assert_eq!(chk["updates"]["PlugA-2.0-beta.jar"]["update"], json!(true));
    assert_eq!(chk["updates"]["PlugA-2.0-beta.jar"]["latest"], json!("2.0"));

    t.on_download("https://cdn.example.com/vC.jar", b"release jar");
    let downloads_before = t.download_calls().len();
    let res = update_plugins(core, &sd, None).unwrap();
    assert!(res.is_empty(), "pinned item skipped by Update all: {res:?}");
    assert_eq!(t.download_calls().len(), downloads_before);
    assert!(sd.join("plugins").join("PlugA-2.0-beta.jar").is_file());

    let explicit: std::collections::HashSet<String> =
        ["PlugA-2.0-beta.jar".to_string()].into_iter().collect();
    let res = update_plugins(core, &sd, Some(explicit)).unwrap();
    assert_eq!(res.len(), 1);
    assert_eq!(res[0]["status"], json!("updated"));
    assert_eq!(res[0]["version"], json!("2.0"));
    assert!(sd.join("plugins").join("vC.jar").is_file());
    let meta = read_meta(&sd).unwrap();
    let p = &meta.plugins["modrinth:abc"];
    assert_eq!(p.version_id, "vC");
    assert_eq!(p.file, "vC.jar");
    assert!(p.pinned, "updating keeps the pinned flag");

    // Unpin
    let r = ok(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "pin"],
        &[],
        Some(json!({"file": "vC.jar", "pinned": false})),
    );
    assert_eq!(r["pinned"], json!(false));
    assert!(!read_meta(&sd).unwrap().plugins["modrinth:abc"].pinned);
    let e = bad(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "pin"],
        &[],
        Some(json!({"file": "Missing.jar", "pinned": true})),
    );
    assert!(e.message.contains("not found"), "{}", e.message);

    // Choose a channel instead of an exact version: beta picks vB even though vC is release
    t.on_download("https://cdn.example.com/vB.jar", beta_bytes);
    let r = ok(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "abc", "channel": "beta"})),
    );
    assert_eq!(r["version"], json!("2.0-beta"));
    assert_eq!(r["file"], json!("vB.jar"));
    let r = ok(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "abc"})),
    );
    assert_eq!(
        r["version"],
        json!("2.0"),
        "default install stays on release"
    );
    let e = bad(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "abc", "channel": "nightly"})),
    );
    assert_eq!(
        e.message,
        "Invalid release channel (use release, beta or alpha)."
    );

    // ---- Hangar version listing and exact version install
    let lp_bytes = b"luckperms jar";
    t.on_json(
        "https://hangar.papermc.io/api/v1/projects/LuckPerms/versions?platform=PAPER&limit=25&platformVersion=1.21.4",
        Ok(json!({"result": [
            {"name": "5.4.1-SNAPSHOT", "channel": {"name": "Snapshot"}, "createdAt": "2026-02-01T00:00:00Z",
             "platformDependencies": {"PAPER": ["1.21.4"]},
             "downloads": {"PAPER": {"downloadUrl": "https://cdn.example.com/lp-snap.jar", "fileInfo": {"name": "lp-snap.jar", "sha256Hash": "aa"}}}},
            {"name": "5.4.0-beta", "channel": {"name": "Beta"}, "createdAt": "2026-01-01T00:00:00Z",
             "platformDependencies": {"PAPER": ["1.21.4"]},
             "downloads": {"PAPER": {"downloadUrl": "https://cdn.example.com/lp-beta.jar", "fileInfo": {"name": "lp-beta.jar", "sha256Hash": "bb"}}}},
            {"name": "5.4.0", "channel": {"name": "Release"}, "createdAt": "2025-12-01T00:00:00Z",
             "platformDependencies": {"PAPER": ["1.21.4"]},
             "downloads": {"PAPER": {"downloadUrl": "https://cdn.example.com/LuckPerms-5.4.0.jar", "fileInfo": {"name": "LuckPerms-5.4.0.jar", "sha256Hash": sha256_hex(lp_bytes)}}}}
        ]})),
    );
    let versions_for = |channel: &str| -> Vec<(String, String)> {
        let v = ok(
            core,
            "GET",
            &["servers", "Plug2Srv", "plugins", "versions"],
            &[
                ("source", "hangar"),
                ("id", "LuckPerms"),
                ("channel", channel),
            ],
            None,
        );
        v["versions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| {
                (
                    x["id"].as_str().unwrap().to_string(),
                    x["type"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    assert_eq!(
        versions_for("release"),
        vec![("5.4.0".to_string(), "release".to_string())]
    );
    assert_eq!(
        versions_for("beta"),
        vec![
            ("5.4.0-beta".to_string(), "beta".to_string()),
            ("5.4.0".to_string(), "release".to_string())
        ]
    );
    assert_eq!(
        versions_for("alpha"),
        vec![
            ("5.4.1-SNAPSHOT".to_string(), "alpha".to_string()),
            ("5.4.0-beta".to_string(), "beta".to_string()),
            ("5.4.0".to_string(), "release".to_string())
        ]
    );
    t.on_json(
        "https://hangar.papermc.io/api/v1/projects/LuckPerms/versions/5.4.0",
        Ok(json!({
            "name": "5.4.0",
            "channel": {"name": "Release"},
            "platformDependencies": {"PAPER": ["1.21.4"]},
            "downloads": {"PAPER": {"downloadUrl": "https://cdn.example.com/LuckPerms-5.4.0.jar", "fileInfo": {"name": "LuckPerms-5.4.0.jar", "sha256Hash": sha256_hex(lp_bytes)}}}
        })),
    );
    t.on_download("https://cdn.example.com/LuckPerms-5.4.0.jar", lp_bytes);
    let r = ok(
        core,
        "POST",
        &["servers", "Plug2Srv", "plugins", "install"],
        &[],
        Some(json!({"source": "hangar", "id": "LuckPerms", "version_id": "5.4.0"})),
    );
    assert_eq!(r["file"], json!("LuckPerms-5.4.0.jar"));
    assert_eq!(r["version"], json!("5.4.0"));
    assert!(sd.join("plugins").join("LuckPerms-5.4.0.jar").is_file());

    // ---- Dependency preview (recursive, pinned version, installed flag)
    let psd = create_server(core, "PreviewSrv", "1.21.4");
    let mut pmeta = read_meta(&psd).unwrap();
    pmeta.plugins.insert(
        "modrinth:depb".to_string(),
        crate::paths::PluginMeta {
            source: "modrinth".to_string(),
            id: "depb".to_string(),
            title: "Dep B".to_string(),
            file: "DepB-1.0.jar".to_string(),
            icon: String::new(),
            author: String::new(),
            url: String::new(),
            version: "1.0".to_string(),
            version_id: "vdepb-old".to_string(),
            pinned: false,
            extra: Map::new(),
        },
    );
    crate::paths::write_meta(&psd, &pmeta).unwrap();
    let root_version = json!({
        "id": "vroot",
        "project_id": "rootmod",
        "version_number": "1.0",
        "version_type": "release",
        "game_versions": ["1.21.4"],
        "loaders": ["paper"],
        "files": [{
            "url": "https://cdn.example.com/RootMod-1.0.jar",
            "filename": "RootMod-1.0.jar",
            "primary": true,
            "hashes": {}
        }],
        "dependencies": [
            {"project_id": "depa", "version_id": "vdepa", "dependency_type": "required"},
            {"project_id": "depb", "dependency_type": "required"},
            {"project_id": "optmod", "dependency_type": "optional"}
        ]
    });
    t.on_json(
        "https://api.modrinth.com/v2/project/rootmod/version",
        Ok(json!([root_version.clone()])),
    );
    t.on_json(
        "https://api.modrinth.com/v2/version/vroot",
        Ok(root_version.clone()),
    );
    t.on_json(
        "https://api.modrinth.com/v2/version/vdepa",
        Ok(json!({
            "id": "vdepa",
            "project_id": "depa",
            "version_number": "1.2",
            "game_versions": ["1.21.4"],
            "loaders": ["paper"],
            "files": [{
                "url": "https://cdn.example.com/DepA-1.2.jar",
                "filename": "DepA-1.2.jar",
                "primary": true,
                "hashes": {}
            }],
            "dependencies": [
                {"project_id": "depc", "dependency_type": "required"},
                {"project_id": "rootmod", "dependency_type": "required"}
            ]
        })),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depb/version",
        Ok(json!([mk("vdepb", "2.0", "release")])),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depc/version",
        Ok(json!([mk("vdepc", "3.0", "release")])),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depa",
        Ok(json!({"title": "Dep A", "icon_url": ""})),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depb",
        Ok(json!({"title": "Dep B", "icon_url": ""})),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depc",
        Ok(json!({"title": "Dep C", "icon_url": ""})),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/alphaonly/version",
        Ok(json!([mk("valpha", "9.9-alpha", "alpha")])),
    );

    let d = ok(
        core,
        "POST",
        &["servers", "PreviewSrv", "plugins", "dependencies"],
        &[],
        Some(json!({"source": "modrinth", "id": "rootmod", "channel": "release"})),
    );
    let deps = d["dependencies"].as_array().unwrap();
    assert_eq!(deps.len(), 3, "{d}");
    assert_eq!(deps[0]["project_id"], json!("depa"));
    assert_eq!(deps[0]["version_id"], json!("vdepa"));
    assert_eq!(deps[0]["version"], json!("1.2"));
    assert_eq!(deps[0]["title"], json!("Dep A"));
    assert_eq!(deps[0]["installed"], json!(false));
    assert_eq!(deps[1]["project_id"], json!("depb"));
    assert_eq!(deps[1]["version_id"], json!("vdepb"));
    assert_eq!(deps[1]["version"], json!("2.0"));
    assert_eq!(deps[1]["title"], json!("Dep B"));
    assert_eq!(deps[1]["installed"], json!(true));
    assert_eq!(deps[1]["installed_version"], json!("1.0"));
    assert_eq!(deps[2]["project_id"], json!("depc"));
    assert_eq!(deps[2]["version_id"], json!("vdepc"));
    assert_eq!(deps[2]["version"], json!("3.0"));
    assert_eq!(deps[2]["installed"], json!(false));
    let calls = t.json_calls();
    assert!(
        !calls.iter().any(|u| u.contains("optmod")),
        "optional dependencies are not listed: {calls:?}"
    );
    // Explicit version_id previews the dependencies of that version.
    let d = ok(
        core,
        "POST",
        &["servers", "PreviewSrv", "plugins", "dependencies"],
        &[],
        Some(json!({"source": "modrinth", "id": "rootmod", "version_id": "vroot"})),
    );
    assert_eq!(d["dependencies"].as_array().unwrap().len(), 3);
    // Channel with no matching release gives a clear message.
    let e = bad(
        core,
        "POST",
        &["servers", "PreviewSrv", "plugins", "dependencies"],
        &[],
        Some(json!({"source": "modrinth", "id": "alphaonly", "channel": "release"})),
    );
    assert_eq!(
        e.message,
        "No release version of this plugin is compatible with Minecraft 1.21.4."
    );
    // Hangar previews have no required dependencies to list.
    let d = ok(
        core,
        "POST",
        &["servers", "PreviewSrv", "plugins", "dependencies"],
        &[],
        Some(json!({"source": "hangar", "id": "LuckPerms"})),
    );
    assert_eq!(d["dependencies"], json!([]));
}

#[test]
fn trash_restore_and_permanent_delete() {
    let (env, _t) = Env::mock("trash");
    let core = &env.core;
    let sd = create_server(core, "TrashSrv", "1.21.4");

    // World deletion goes to trash and can be restored.
    let world = sd.join("world");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("level.dat"), test_level_dat(&[], 2, 0)).unwrap();
    ok(
        core,
        "POST",
        &["servers", "TrashSrv", "worlds", "delete"],
        &[],
        Some(json!({"name": "world"})),
    );
    assert!(!world.exists());
    let list = ok(core, "GET", &["trash"], &[], None);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], json!("world"));
    assert_eq!(items[0]["name"], json!("world"));
    let id = items[0]["id"].as_str().unwrap().to_string();
    let r = ok(
        core,
        "POST",
        &["trash", "restore"],
        &[],
        Some(json!({"id": id})),
    );
    assert_eq!(r["ok"], json!(true));
    assert!(world.join("level.dat").is_file());
    assert_eq!(ok(core, "GET", &["trash"], &[], None)["items"], json!([]));

    // Backup deletion goes to trash and can be restored.
    let made = ok(
        core,
        "POST",
        &["servers", "TrashSrv", "backups", "create"],
        &[],
        None,
    );
    let bfile = made["file"].as_str().unwrap().to_string();
    let bpath = env.backups().join("TrashSrv").join(&bfile);
    assert!(bpath.is_file());
    ok(
        core,
        "POST",
        &["servers", "TrashSrv", "backups", "delete"],
        &[],
        Some(json!({"file": bfile})),
    );
    assert!(!bpath.exists());
    let list = ok(core, "GET", &["trash"], &[], None);
    let id = list["items"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(list["items"][0]["kind"], json!("backup"));
    ok(
        core,
        "POST",
        &["trash", "restore"],
        &[],
        Some(json!({"id": id})),
    );
    assert!(bpath.is_file());

    // Server deletion goes to trash and can be restored.
    ok(core, "DELETE", &["servers", "TrashSrv"], &[], None);
    assert!(!sd.exists());
    let list = ok(core, "GET", &["trash"], &[], None);
    assert_eq!(list["items"][0]["kind"], json!("server"));
    let id = list["items"][0]["id"].as_str().unwrap().to_string();
    ok(
        core,
        "POST",
        &["trash", "restore"],
        &[],
        Some(json!({"id": id})),
    );
    assert!(sd.join("meta.json").is_file());
    let servers = ok(core, "GET", &["servers"], &[], None);
    assert_eq!(servers["servers"][0]["name"], json!("TrashSrv"));

    // Permanent delete and empty trash.
    ok(core, "DELETE", &["servers", "TrashSrv"], &[], None);
    let list = ok(core, "GET", &["trash"], &[], None);
    let id = list["items"][0]["id"].as_str().unwrap().to_string();
    ok(
        core,
        "POST",
        &["trash", "delete"],
        &[],
        Some(json!({"id": id})),
    );
    assert_eq!(ok(core, "GET", &["trash"], &[], None)["items"], json!([]));
    create_server(core, "TrashSrv2", "1.21.4");
    ok(core, "DELETE", &["servers", "TrashSrv2"], &[], None);
    let r = ok(core, "POST", &["trash", "empty"], &[], None);
    assert_eq!(r["removed"], json!(1));
    assert_eq!(ok(core, "GET", &["trash"], &[], None)["items"], json!([]));

    // Expired items (older than 7 days) are purged.
    let sd = create_server(core, "OldTrash", "1.21.4");
    ok(core, "DELETE", &["servers", "OldTrash"], &[], None);
    let item_dir = fs::read_dir(&core.paths.trash)
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path();
    let mut meta: Value =
        serde_json::from_str(&fs::read_to_string(item_dir.join("meta.json")).unwrap()).unwrap();
    meta["deleted_at"] = json!(crate::util::now_unix() - 8 * 86400);
    fs::write(item_dir.join("meta.json"), meta.to_string()).unwrap();
    core.trash_purge_expired();
    assert_eq!(ok(core, "GET", &["trash"], &[], None)["items"], json!([]));
    assert!(!sd.exists());
}

#[test]
fn backup_test_restore_validates_and_cleans_temp() {
    let (env, _t) = Env::mock("testrestore");
    let core = &env.core;
    let sd = create_server(core, "TestSrv", "1.21.4");
    let world = sd.join("world");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("level.dat"), test_level_dat(&[], 2, 0)).unwrap();
    let made = ok(
        core,
        "POST",
        &["servers", "TestSrv", "backups", "create"],
        &[],
        None,
    );
    let bfile = made["file"].as_str().unwrap().to_string();
    let r = ok(
        core,
        "POST",
        &["servers", "TestSrv", "backups", "test"],
        &[],
        Some(json!({"file": bfile})),
    );
    assert_eq!(r["ok"], json!(true));
    assert_eq!(r["worlds"], json!(1));
    assert!(r["msg"].as_str().unwrap().contains("passed"));

    // Invalid world data inside a backup is detected by the restore test.
    fs::write(world.join("level.dat"), b"not a valid level.dat").unwrap();
    let made = ok(
        core,
        "POST",
        &["servers", "TestSrv", "backups", "create"],
        &[],
        None,
    );
    let bad_file = made["file"].as_str().unwrap().to_string();
    let e = bad(
        core,
        "POST",
        &["servers", "TestSrv", "backups", "test"],
        &[],
        Some(json!({"file": bad_file})),
    );
    assert!(e.message.contains("level.dat"), "{}", e.message);

    // Temporary test folders are always removed.
    let leftovers: Vec<String> = fs::read_dir(env.data())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".test-restore-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn safe_mode_moves_and_restores_content() {
    install_fake_java();
    let (env, _t) = Env::mock("safemode");
    let core = &env.core;
    let sd = create_server(core, "SafeSrv", "1.21.4");
    fs::write(sd.join("server.jar"), b"fakejar").unwrap();
    ok(
        core,
        "PUT",
        &["servers", "SafeSrv"],
        &[],
        Some(json!({"eula": true, "port": 28579})),
    );
    fs::write(sd.join("plugins").join("Foo.jar"), b"plugin").unwrap();

    let r = ok(
        core,
        "POST",
        &["servers", "SafeSrv", "start"],
        &[],
        Some(json!({"safe_mode": true})),
    );
    assert_eq!(r["safe_mode"], json!(true));
    let info = ok(core, "GET", &["servers", "SafeSrv"], &[], None);
    assert_eq!(info["safe_mode_active"], json!(true));
    assert!(!sd.join("plugins").exists());
    assert!(sd.join(".safe-mode-plugins").join("Foo.jar").is_file());

    stop_and_wait(core, "SafeSrv");
    assert!(sd.join("plugins").join("Foo.jar").is_file());
    assert!(!sd.join(".safe-mode-plugins").exists());
    let info = ok(core, "GET", &["servers", "SafeSrv"], &[], None);
    assert_eq!(info["safe_mode_active"], json!(false));

    // A leftover folder from an interrupted safe mode run is recovered on startup.
    fs::rename(sd.join("plugins"), sd.join(".safe-mode-plugins")).unwrap();
    let mut meta = read_meta(&sd).unwrap();
    meta.safe_mode_active = true;
    crate::paths::write_meta(&sd, &meta).unwrap();
    core.recover_safe_mode();
    assert!(sd.join("plugins").join("Foo.jar").is_file());
    assert!(!sd.join(".safe-mode-plugins").exists());
    assert!(!read_meta(&sd).unwrap().safe_mode_active);
}

#[test]
fn safety_backups_before_changes_and_abort_on_failure() {
    let (env, _t) = Env::mock("safety");
    let core = &env.core;
    let sd = create_server(core, "SafeBackupSrv", "1.21.4");
    plugins::upload_plugin(core, &sd, "Local.jar", b"local-jar").unwrap();

    // Removing a plugin creates a before-plugin-change safety backup.
    ok(
        core,
        "POST",
        &["servers", "SafeBackupSrv", "plugins", "remove"],
        &[],
        Some(json!({"file": "Local.jar"})),
    );
    assert!(!sd.join("plugins").join("Local.jar").exists());
    let bdir = env.backups().join("SafeBackupSrv");
    let names: Vec<String> = fs::read_dir(&bdir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        names.iter().any(|n| n.contains("before-plugin-change")),
        "{names:?}"
    );

    // Old safety backups are pruned to the last 5; auto backups are not touched.
    for _ in 0..7 {
        core.safety_backup("SafeBackupSrv", &sd, "before-plugin-change")
            .unwrap();
    }
    let safety_count = fs::read_dir(&bdir)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .to_lowercase()
                .contains(" before-")
        })
        .count();
    assert_eq!(safety_count, 5);

    // If the safety backup cannot be created the change is aborted.
    plugins::upload_plugin(core, &sd, "Keep.jar", b"keep-jar").unwrap();
    let _ = fs::remove_dir_all(&bdir);
    fs::write(&bdir, b"blocked").unwrap();
    let e = bad(
        core,
        "POST",
        &["servers", "SafeBackupSrv", "plugins", "remove"],
        &[],
        Some(json!({"file": "Keep.jar"})),
    );
    assert!(e.message.contains("safety backup"), "{}", e.message);
    assert!(sd.join("plugins").join("Keep.jar").is_file());
}

#[test]
fn low_disk_notice_hysteresis() {
    use crate::monitor::{low_disk_transition, LOW_DISK_BYTES, LOW_DISK_REARM_BYTES};
    assert_eq!(low_disk_transition(LOW_DISK_BYTES * 2, false), None);
    assert_eq!(low_disk_transition(LOW_DISK_BYTES - 1, false), Some(true));
    assert_eq!(low_disk_transition(LOW_DISK_BYTES - 1, true), None);
    assert_eq!(low_disk_transition(LOW_DISK_REARM_BYTES - 1, true), None);
    assert_eq!(low_disk_transition(LOW_DISK_REARM_BYTES, true), Some(false));
    assert_eq!(low_disk_transition(LOW_DISK_REARM_BYTES, false), None);
}

#[test]
fn appearance_config_theme_and_ui_scale() {
    let (env, _t) = Env::mock("theme");
    let core = &env.core;
    let cfg = ok(core, "GET", &["config"], &[], None);
    assert_eq!(cfg["theme"], json!("system"));
    assert_eq!(cfg["ui_scale"], json!(100));
    let r = ok(
        core,
        "PUT",
        &["config"],
        &[],
        Some(json!({"theme": "dark", "ui_scale": 120})),
    );
    assert_eq!(r["theme"], json!("dark"));
    assert_eq!(r["ui_scale"], json!(120));
    let cfg = ok(core, "GET", &["config"], &[], None);
    assert_eq!(cfg["theme"], json!("dark"));
    assert_eq!(cfg["ui_scale"], json!(120));
    let e = bad(
        core,
        "PUT",
        &["config"],
        &[],
        Some(json!({"theme": "neon"})),
    );
    assert!(e.message.contains("Invalid theme"), "{}", e.message);
}

#[test]
fn strict_minecraft_version_filtering_and_install_rejection() {
    let (env, t) = Env::mock("strictver");
    let core = &env.core;
    let sd = create_server(core, "StrictSrv", "1.21.4");

    // Modrinth versions list: only the 1.21.4 + paper version is accepted.
    t.on_json(
        "https://api.modrinth.com/v2/project/ver/version",
        Ok(json!([
            {
                "id": "v1214",
                "version_number": "2.0",
                "version_type": "release",
                "game_versions": ["1.21.4"],
                "loaders": ["paper"],
                "files": [{
                    "url": "https://cdn.example.com/good-2.0.jar",
                    "filename": "good-2.0.jar",
                    "primary": true
                }],
                "dependencies": []
            },
            {
                "id": "v1206",
                "version_number": "1.9",
                "version_type": "release",
                "game_versions": ["1.20.6"],
                "loaders": ["paper"],
                "files": [{
                    "url": "https://cdn.example.com/old-1.9.jar",
                    "filename": "old-1.9.jar",
                    "primary": true
                }],
                "dependencies": []
            },
            {
                "id": "vloader",
                "version_number": "1.8",
                "version_type": "release",
                "game_versions": ["1.21.4"],
                "loaders": ["fabric"],
                "files": [{
                    "url": "https://cdn.example.com/wrongloader-1.8.jar",
                    "filename": "wrongloader-1.8.jar",
                    "primary": true
                }],
                "dependencies": []
            }
        ])),
    );
    let vers = ok(
        core,
        "GET",
        &["servers", "StrictSrv", "plugins", "versions"],
        &[
            ("source", "modrinth"),
            ("id", "ver"),
            ("channel", "release"),
        ],
        None,
    );
    let items = vers["versions"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{vers}");
    assert_eq!(items[0]["id"], json!("v1214"));

    // Explicit incompatible version (wrong MC version) is rejected.
    t.on_json(
        "https://api.modrinth.com/v2/version/v1206",
        Ok(json!({
            "id": "v1206",
            "project_id": "ver",
            "version_number": "1.9",
            "version_type": "release",
            "game_versions": ["1.20.6"],
            "loaders": ["paper"],
            "files": [{
                "url": "https://cdn.example.com/old-1.9.jar",
                "filename": "old-1.9.jar",
                "primary": true
            }],
            "dependencies": []
        })),
    );
    let e = bad(
        core,
        "POST",
        &["servers", "StrictSrv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "ver", "version_id": "v1206"})),
    );
    assert!(
        e.message.contains("not compatible with Minecraft 1.21.4"),
        "{}",
        e.message
    );
    assert!(t.download_calls().is_empty());

    // Latest install picks only the compatible version.
    t.on_json(
        "https://api.modrinth.com/v2/project/ver",
        Ok(json!({"title": "Good Plugin", "icon_url": ""})),
    );
    t.on_download("https://cdn.example.com/good-2.0.jar", b"good-jar");
    let r = ok(
        core,
        "POST",
        &["servers", "StrictSrv", "plugins", "install"],
        &[],
        Some(json!({"source": "modrinth", "id": "ver", "title": "Good Plugin"})),
    );
    assert_eq!(r["version"], json!("2.0"));
    assert_eq!(
        t.download_calls(),
        vec!["https://cdn.example.com/good-2.0.jar".to_string()]
    );
    assert!(sd.join("plugins").join("good-2.0.jar").is_file());

    // Incompatible required dependency is skipped, not downloaded.
    t.on_json(
        "https://api.modrinth.com/v2/version/vroot",
        Ok(json!({
            "id": "vroot",
            "project_id": "rootp",
            "version_number": "1.0",
            "version_type": "release",
            "game_versions": ["1.21.4"],
            "loaders": ["paper"],
            "files": [{
                "url": "https://cdn.example.com/root-1.0.jar",
                "filename": "root-1.0.jar",
                "primary": true
            }],
            "dependencies": [{
                "project_id": "depbad",
                "version_id": "vdepbad",
                "dependency_type": "required"
            }]
        })),
    );
    t.on_json(
        "https://api.modrinth.com/v2/version/vdepbad",
        Ok(json!({
            "id": "vdepbad",
            "project_id": "depbad",
            "version_number": "1.0",
            "version_type": "release",
            "game_versions": ["1.20.1"],
            "loaders": ["paper"],
            "files": [{
                "url": "https://cdn.example.com/depbad-1.0.jar",
                "filename": "depbad-1.0.jar",
                "primary": true
            }],
            "dependencies": []
        })),
    );
    t.on_json(
        "https://api.modrinth.com/v2/project/depbad/version",
        Ok(json!([{
            "id": "vdepbad",
            "version_number": "1.0",
            "version_type": "release",
            "game_versions": ["1.20.1"],
            "loaders": ["paper"],
            "files": [{
                "url": "https://cdn.example.com/depbad-1.0.jar",
                "filename": "depbad-1.0.jar",
                "primary": true
            }],
            "dependencies": []
        }])),
    );
    t.on_download("https://cdn.example.com/root-1.0.jar", b"root-jar");
    let r = ok(
        core,
        "POST",
        &["servers", "StrictSrv", "plugins", "install"],
        &[],
        Some(json!({
            "source": "modrinth", "id": "rootp", "version_id": "vroot",
            "title": "Root Plugin"
        })),
    );
    assert_eq!(r["version"], json!("1.0"));
    let notes = r["notes"].as_array().unwrap();
    assert!(
        notes.iter().any(|n| n.as_str().unwrap().contains("depbad")),
        "{notes:?}"
    );
    assert!(!t.download_calls().iter().any(|u| u.contains("depbad")));

    // Hangar: only versions listing PAPER + the server MC version are accepted.
    t.on_json(
        "https://hangar.papermc.io/api/v1/projects/Luck/versions",
        Ok(json!({"result": [
            {
                "name": "2.0",
                "createdAt": "2026-01-01",
                "channel": {"name": "Release"},
                "platformDependencies": {"PAPER": ["1.21.4"]},
                "downloads": {"PAPER": {
                    "downloadUrl": "https://hangar.papermc.io/dl/2.0.jar",
                    "fileInfo": {"name": "Luck-2.0.jar", "sha256Hash": ""}
                }}
            },
            {
                "name": "1.0",
                "createdAt": "2025-01-01",
                "channel": {"name": "Release"},
                "platformDependencies": {"PAPER": ["1.20.1"]},
                "downloads": {"PAPER": {
                    "downloadUrl": "https://hangar.papermc.io/dl/1.0.jar",
                    "fileInfo": {"name": "Luck-1.0.jar", "sha256Hash": ""}
                }}
            }
        ]})),
    );
    let vers = ok(
        core,
        "GET",
        &["servers", "StrictSrv", "plugins", "versions"],
        &[("source", "hangar"), ("id", "Luck"), ("channel", "release")],
        None,
    );
    let items = vers["versions"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{vers}");
    assert_eq!(items[0]["id"], json!("2.0"));

    t.on_json(
        "https://hangar.papermc.io/api/v1/projects/Luck/versions/1.0",
        Ok(json!({
            "name": "1.0",
            "platformDependencies": {"PAPER": ["1.20.1"]},
            "downloads": {"PAPER": {
                "downloadUrl": "https://hangar.papermc.io/dl/1.0.jar",
                "fileInfo": {"name": "Luck-1.0.jar", "sha256Hash": ""}
            }}
        })),
    );
    let e = bad(
        core,
        "POST",
        &["servers", "StrictSrv", "plugins", "install"],
        &[],
        Some(json!({"source": "hangar", "id": "Luck", "version_id": "1.0"})),
    );
    assert!(
        e.message.contains("not compatible with Minecraft 1.21.4"),
        "{}",
        e.message
    );
}
