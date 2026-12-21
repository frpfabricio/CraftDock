#!/usr/bin/env node
// Automated end-to-end smoke test for CraftDock.
//
// Launches the built CraftDock.exe with a throwaway CRAFTDOCK_HOME, connects to the
// WebView2 via the Chrome DevTools Protocol (CDP) and drives both the Tauri backend
// commands and the React UI:
//   - server types, config/language, diagnostics log
//   - import existing server folder (inspect + import + validation errors)
//   - export server as ZIP (incl. errors) and import that ZIP back (incl. ZIP-slip rejection)
//   - modded server creation (mods/ folder) and EULA handling
//   - UI: English -> Portuguese switch, persistence across reload, tabs, settings and modals
//
// Requirements: Node.js 22+ (built-in fetch + WebSocket), Windows, a built CraftDock.exe.
// Usage:
//   node scripts/e2e-smoke.mjs
//   CRAFTDOCK_E2E_EXE=path/to/CraftDock.exe node scripts/e2e-smoke.mjs
//   CRAFTDOCK_E2E_KEEP=1 node scripts/e2e-smoke.mjs   (keep the temp folder for debugging)

import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const exe = path.resolve(process.env.CRAFTDOCK_E2E_EXE || path.join(root, "release", "CraftDock.exe"));
const keepTemp = process.env.CRAFTDOCK_E2E_KEEP === "1";
// The version the app reports (same source as the in-app footer), so version bumps do not break the test.
const appVersion = JSON.parse(fs.readFileSync(path.join(root, "src-tauri", "tauri.conf.json"), "utf8")).version;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let checks = 0;
function check(cond, msg) {
  checks++;
  if (!cond) throw new Error(msg);
}
function eq(actual, expected, label) {
  checks++;
  if (actual !== expected) {
    throw new Error(`${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}
function includes(haystack, needle, label) {
  checks++;
  if (!String(haystack).includes(needle)) {
    throw new Error(`${label}: expected to include ${JSON.stringify(needle)}, got ${JSON.stringify(String(haystack).slice(0, 400))}`);
  }
}
function step(name) {
  console.log(`[e2e] ${name}`);
}
function must(cond, msg) {
  if (!cond) throw new Error(msg);
}

/* ------------------------------- ZIP helper ------------------------------- */

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

/** Builds a minimal ZIP archive with stored (uncompressed) entries. */
function makeStoredZip(entries) {
  const parts = [];
  const central = [];
  let offset = 0;
  for (const e of entries) {
    const data = Buffer.isBuffer(e.data) ? e.data : Buffer.from(e.data);
    const nameBuf = Buffer.from(e.name, "utf8");
    const crc = crc32(data);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(data.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    parts.push(local, nameBuf, data);
    const cd = Buffer.alloc(46);
    cd.writeUInt32LE(0x02014b50, 0);
    cd.writeUInt16LE(20, 4);
    cd.writeUInt16LE(20, 6);
    cd.writeUInt32LE(crc, 16);
    cd.writeUInt32LE(data.length, 20);
    cd.writeUInt32LE(data.length, 24);
    cd.writeUInt16LE(nameBuf.length, 28);
    cd.writeUInt32LE(offset, 42);
    central.push(cd, nameBuf);
    offset += local.length + nameBuf.length + data.length;
  }
  const centralBuf = Buffer.concat(central);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, centralBuf, eocd]);
}

/* --------------------------------- Setup ---------------------------------- */

function freePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
  });
}

function writeFile(file, content) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content);
}

function rmrf(dir) {
  for (let i = 0; i < 20; i++) {
    try {
      fs.rmSync(dir, { recursive: true, force: true });
      return;
    } catch {
      spawnSync("powershell", ["-NoProfile", "-Command", "Start-Sleep -Milliseconds 200"], { stdio: "ignore" });
    }
  }
}

function killTree(pid) {
  if (!pid) return;
  spawnSync("taskkill", ["/PID", String(pid), "/T", "/F"], { stdio: "ignore" });
}

fs.mkdirSync(os.tmpdir(), { recursive: true });
const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "craftdock-e2e-"));
const home = path.join(tempRoot, "home");
const webviewProfile = path.join(tempRoot, "webview2-profile");
const exportDir = path.join(tempRoot, "export");
const fixture = path.join(tempRoot, "SourceSrv");
const noVerFixture = path.join(tempRoot, "NoVer");
const blockerFile = path.join(tempRoot, "not-a-folder.txt");

writeFile(path.join(fixture, "server.properties"), "motd=E2E fixture\nserver-port=25565\npvp=true\n");
writeFile(path.join(fixture, "eula.txt"), "eula=true\n");
writeFile(path.join(fixture, "version_history.json"), JSON.stringify({ currentVersion: "1.21.4 (MC: 1.21.4)" }));
writeFile(path.join(fixture, "world", "level.dat"), Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]));
writeFile(path.join(fixture, "plugins", "old-plugin.txt"), "fixture plugin\n");
writeFile(path.join(noVerFixture, "server.properties"), "motd=no version here\n");
writeFile(blockerFile, "not a folder");
fs.mkdirSync(exportDir, { recursive: true });

let child = null;
let childExited = false;
let ws = null;
let pageTitle = "";
let pageText = "";

async function main() {
  step(`checking ${exe}`);
  must(fs.existsSync(exe), `Executable not found: ${exe}. Build the app first (npm run tauri build) or set CRAFTDOCK_E2E_EXE.`);

  if (process.platform === "win32") {
    const tl = spawnSync("tasklist", ["/FI", "IMAGENAME eq CraftDock.exe", "/NH"], { encoding: "utf8" });
    must(
      !/craftdock\.exe/i.test(tl.stdout || ""),
      "Another CraftDock.exe is already running. Close it before running the E2E test (single-instance app).",
    );
  }

  const port = Number(process.env.CRAFTDOCK_E2E_CDP_PORT || "9222");
  step(`launching CraftDock.exe (CDP port ${port}, home ${home})`);
  child = spawn(exe, [], {
    env: {
      ...process.env,
      CRAFTDOCK_HOME: home,
      WEBVIEW2_USER_DATA_FOLDER: webviewProfile,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --remote-debugging-address=127.0.0.1 --no-sandbox --disable-gpu`,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let processOutput = "";
  child.stdout?.on("data", (chunk) => {
    processOutput += chunk.toString();
  });
  child.stderr?.on("data", (chunk) => {
    processOutput += chunk.toString();
  });
  let exitInfo = null;
  childExited = false;
  child.on("exit", (code, signal) => {
    childExited = true;
    exitInfo = { code, signal };
  });
  child.on("error", (e) => {
    childExited = true;
    exitInfo = { error: String(e) };
  });

  // Wait for the WebView2 page target to show up in CDP.
  let target = null;
  const t0 = Date.now();
  while (Date.now() - t0 < 60000) {
    must(!childExited, `CraftDock exited early (${JSON.stringify(exitInfo)})`);
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      target = list.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
      if (target) break;
    } catch {
      /* not ready yet */
    }
    await sleep(200);
  }
  must(
    target,
    `Timed out waiting for the WebView2 CDP target on port ${port}${processOutput ? `\nProcess output:\n${processOutput.slice(-4000)}` : ""}`,
  );

  ws = new WebSocket(target.webSocketDebuggerUrl);
  let msgId = 0;
  const pending = new Map();
  ws.addEventListener("message", (ev) => {
    let msg;
    try {
      msg = JSON.parse(ev.data);
    } catch {
      return;
    }
    if (msg.id && pending.has(msg.id)) {
      pending.get(msg.id)(msg);
      pending.delete(msg.id);
    }
  });
  await new Promise((res, rej) => {
    ws.addEventListener("open", res, { once: true });
    ws.addEventListener("error", () => rej(new Error("CDP WebSocket connection failed")), { once: true });
  });

  const send = (method, params = {}) =>
    new Promise((res, rej) => {
      const id = ++msgId;
      const timer = setTimeout(() => {
        pending.delete(id);
        rej(new Error(`CDP timeout: ${method}`));
      }, 30000);
      pending.set(id, (m) => {
        clearTimeout(timer);
        res(m);
      });
      ws.send(JSON.stringify({ id, method, params }));
    });

  async function evaluate(expression, timeoutMs = 30000) {
    const r = await Promise.race([
      send("Runtime.evaluate", {
        expression,
        awaitPromise: true,
        returnByValue: true,
        userGesture: true,
      }),
      sleep(timeoutMs).then(() => {
        throw new Error("Page evaluation timed out");
      }),
    ]);
    if (r.result?.exceptionDetails) {
      const d =
        r.result.exceptionDetails.exception?.description ||
        r.result.exceptionDetails.text ||
        JSON.stringify(r.result.exceptionDetails);
      throw new Error(`Page exception: ${d}`);
    }
    return r.result?.result?.value;
  }

  async function waitFor(expr, label, timeoutMs = 15000) {
    const start = Date.now();
    let lastErr = null;
    while (Date.now() - start < timeoutMs) {
      try {
        if (await evaluate(`Boolean(${expr})`)) return true;
      } catch (e) {
        lastErr = e; // page reload in progress, etc.
      }
      await sleep(120);
    }
    throw new Error(`Timed out waiting for ${label}${lastErr ? ` (${lastErr.message})` : ""}`);
  }

  /* --------------------------- backend API helpers -------------------------- */

  function apiExpr(method, seg, query = null, body = null) {
    const args = JSON.stringify({ method, seg, query, body });
    return `(async () => {
      try {
        const value = await window.__TAURI_INTERNALS__.invoke("api", ${args});
        return { ok: true, value };
      } catch (e) {
        return { ok: false, error: typeof e === "string" ? e : e && e.message ? e.message : String(e) };
      }
    })()`;
  }

  async function api(method, seg, query = null, body = null) {
    const res = await evaluate(apiExpr(method, seg, query, body));
    if (!res || !res.ok) throw new Error(`${method} ${seg.join("/")} failed: ${res?.error}`);
    return res.value;
  }

  async function apiError(method, seg, query, body, expected) {
    const res = await evaluate(apiExpr(method, seg, query, body));
    must(res && !res.ok, `${method} ${seg.join("/")} should have failed with "${expected}"`);
    includes(res.error, expected, `${method} ${seg.join("/")} error`);
  }

  async function uploadZip(bytes, headers) {
    const b64 = Buffer.from(bytes).toString("base64");
    const expr = `(async () => {
      try {
        const bin = atob(${JSON.stringify(b64)});
        const bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
        const value = await window.__TAURI_INTERNALS__.invoke("upload_server_zip", bytes, { headers: ${JSON.stringify(headers)} });
        return { ok: true, value };
      } catch (e) {
        return { ok: false, error: typeof e === "string" ? e : e && e.message ? e.message : String(e) };
      }
    })()`;
    return evaluate(expr);
  }

  /* ------------------------------ UI helpers ------------------------------ */

  async function bodyText() {
    return evaluate(`document.body ? document.body.innerText : ""`);
  }

  async function waitText(selector, needle, label, timeoutMs = 15000) {
    const sel = JSON.stringify(selector);
    const txt = JSON.stringify(needle);
    await waitFor(
      `([...document.querySelectorAll(${sel})].map((e) => e.textContent || "").join("\\n")).includes(${txt})`,
      label,
      timeoutMs,
    );
  }

  async function clickByText(selector, text, label) {
    const ok = await evaluate(
      `(() => {
        const els = [...document.querySelectorAll(${JSON.stringify(selector)})];
        const el = els.find((e) => (e.textContent || "").includes(${JSON.stringify(text)}));
        if (!el || el.disabled) return false;
        el.click();
        return true;
      })()`,
    );
    must(ok, `Could not click "${text}" in ${selector} (${label})`);
    await sleep(150);
  }

  async function clickSelector(selector, label) {
    const ok = await evaluate(
      `(() => { const el = document.querySelector(${JSON.stringify(selector)}); if (!el || el.disabled) return false; el.click(); return true; })()`,
    );
    must(ok, `Could not click ${selector} (${label})`);
    await sleep(150);
  }

  async function setSelectValue(selector, value) {
    const ok = await evaluate(
      `(() => {
        const el = document.querySelector(${JSON.stringify(selector)});
        if (!el) return false;
        const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set;
        setter.call(el, ${JSON.stringify(value)});
        el.dispatchEvent(new Event("input", { bubbles: true }));
        el.dispatchEvent(new Event("change", { bubbles: true }));
        return true;
      })()`,
    );
    must(ok, `Could not change select ${selector}`);
  }

  async function reloadPage() {
    try {
      await evaluate("(location.reload(), true)");
    } catch {
      /* context is replaced while reloading */
    }
    await sleep(500);
    await waitFor(
      `document.querySelector(".app") && window.__TAURI_INTERNALS__ && document.querySelectorAll(".srv").length >= 1`,
      "page to reload",
      20000,
    );
  }

  /* ------------------------------ run the test ------------------------------ */

  step("waiting for the React UI");
  await waitFor(
    `document.readyState === "complete" && window.__TAURI_INTERNALS__ && document.querySelector(".app") && document.querySelector(".top h1")`,
    "the app to render",
    30000,
  );
  // The backend config (fresh home => "en") is the source of truth; wait until the UI synced it
  // so a previous run's localStorage value cannot leak into the English checks below.
  await waitFor(`document.documentElement.lang === "en"`, "the initial language to sync from config");

  // ----- 0. first-run onboarding on an empty home -----
  step("checking first-run onboarding");
  await waitFor(`Boolean(document.querySelector(".onboard"))`, "onboarding panel on first run");
  const onboardText = await evaluate(`document.querySelector(".onboard").textContent`);
  includes(onboardText, "Welcome to CraftDock", "onboarding title");
  includes(onboardText, "Java 21", "onboarding Java step");
  includes(onboardText, "Default memory", "onboarding memory step");
  includes(onboardText, "4096 MB", "onboarding default memory value");
  includes(onboardText, "Create a server", "onboarding create step");
  includes(onboardText, "New server", "onboarding new server button");
  includes(onboardText, "Import server", "onboarding import server button");
  includes(onboardText, "not an official Minecraft product", "onboarding legal notice");
  eq(await evaluate(`document.querySelectorAll(".ob-step").length`), 3, "onboarding has 3 steps");
  await clickSelector(".ob-step button", "open app settings from onboarding (Java/Change)");
  await waitText(".mh h3", "App settings", "app settings opened from onboarding");
  await waitText(".mcontent", "Java installation path", "onboarding shortcut opens the Java page");
  await clickSelector('.mh button[title="Close"]', "close app settings opened from onboarding");
  await waitFor(`!document.querySelector(".mh")`, "app settings modal to close after onboarding shortcut");
  await waitFor(`Boolean(document.querySelector(".onboard"))`, "onboarding still visible with no servers");

  // ----- 1. server types, config, diagnostics baseline -----
  step("checking server types, config and diagnostics");
  const typesRes = await api("GET", ["servertypes"]);
  const typeIds = (typesRes.types || []).map((t) => t.id);
  eq(typeIds.length, 7, "servertypes count");
  for (const id of ["paper", "purpur", "fabric", "forge", "neoforge", "quilt", "vanilla"]) {
    check(typeIds.includes(id), `servertypes includes ${id}`);
  }
  for (const t of typesRes.types) {
    check(typeof t.label === "string" && t.label.length > 0, `type ${t.id} label`);
    check(typeof t.modded === "boolean", `type ${t.id} modded flag`);
    check(t.proxy === undefined, `type ${t.id} has no proxy flag`);
    check(typeof t.installer === "boolean", `type ${t.id} installer flag`);
  }
  eq(typesRes.types.find((t) => t.id === "fabric").modded, true, "fabric is modded");
  eq(typesRes.types.find((t) => t.id === "paper").modded, false, "paper is not modded");

  eq((await api("GET", ["config"])).language, "en", "initial config language");
  const emptyList = await api("GET", ["servers"]);
  eq((emptyList.servers || []).length, 0, "initial server list");
  const diag0 = await api("GET", ["diagnostics"], { lines: "100" });
  check(typeof diag0.path === "string" && diag0.path.length > 0, "diagnostics path");
  check(fs.existsSync(diag0.path), `diagnostics log file exists at ${diag0.path}`);
  check(Array.isArray(diag0.lines), "diagnostics lines is an array");

  const ji0 = await api("GET", ["java"]);
  eq(ji0.default_ram, 4096, "java info default_ram");
  check(typeof ji0.system_ram_mb === "number" && ji0.system_ram_mb >= 0, "java info system_ram_mb");
  const jv0 = await api("POST", ["java", "validate"], null, { path: "" });
  check(typeof jv0.valid === "boolean", "java validate returns valid flag");
  const jd0 = await api("POST", ["java", "detect"], null, {});
  check(typeof jd0.found === "boolean", "java detect returns found flag");

  // ----- 2. folder import -----
  step("checking folder import (inspect + import + errors)");
  const insp = await api("POST", ["servers", "import", "inspect"], null, { path: fixture });
  eq(insp.ok, true, "inspect ok");
  eq(insp.name, "SourceSrv", "inspect suggested name");
  eq(insp.server_type, "paper", "inspect detected type");
  eq(insp.type_label, "Paper", "inspect type label");
  eq(insp.mc_version, "1.21.4", "inspect detected version");
  eq(insp.has_meta, false, "inspect has_meta");
  check(insp.files >= 4, `inspect file count (${insp.files})`);
  check(insp.size > 0, "inspect size");

  await apiError("POST", ["servers", "import", "inspect"], null, {}, "Choose the server folder.");
  await apiError(
    "POST",
    ["servers", "import", "inspect"],
    null,
    { path: path.join(tempRoot, "does-not-exist") },
    "Folder not found.",
  );
  const insideDir = path.join(home, "inside-folder");
  fs.mkdirSync(insideDir, { recursive: true });
  await apiError(
    "POST",
    ["servers", "import", "inspect"],
    null,
    { path: insideDir },
    "Choose a folder outside CraftDock's data folder.",
  );

  const imp = await api("POST", ["servers", "import"], null, { path: fixture, name: "E2E Import" });
  eq(imp.ok, true, "import ok");
  eq(imp.name, "E2E Import", "import name");
  eq(imp.server_type, "paper", "import detected type");
  eq(imp.mc_version, "1.21.4", "import detected version");
  check(fs.existsSync(path.join(home, "Servers", "E2E Import", "world", "level.dat")), "world file copied");
  check(fs.existsSync(path.join(home, "Servers", "E2E Import", "plugins", "old-plugin.txt")), "plugin file copied");
  check(fs.existsSync(path.join(home, "Servers", "E2E Import", "meta.json")), "meta.json created");

  await apiError(
    "POST",
    ["servers", "import"],
    null,
    { path: fixture, name: "E2E Import", mc_version: "1.21.4" },
    "A server with this name already exists.",
  );
  await apiError("POST", ["servers", "import"], null, { path: noVerFixture, name: "NoVer" }, "Minecraft version is required.");
  await apiError(
    "POST",
    ["servers", "import"],
    null,
    { path: fixture, name: "BadVer", mc_version: "not-a-version" },
    "Invalid Minecraft version.",
  );
  await apiError(
    "POST",
    ["servers", "import"],
    null,
    { path: fixture, name: "BadType", mc_version: "1.21.4", server_type: "bungee" },
    "Unsupported server type.",
  );

  const meta = await api("GET", ["servers", "E2E Import"]);
  eq(meta.name, "E2E Import", "meta name");
  eq(meta.server_type, "paper", "meta server_type");
  eq(meta.is_proxy, undefined, "meta has no is_proxy");
  eq(meta.mc_version, "1.21.4", "meta mc_version");
  eq(meta.status, "stopped", "meta status");
  eq(meta.eula, true, "meta eula copied from eula.txt");
  eq(meta.has_jar, false, "meta has_jar");
  eq(meta.ram, 4096, "imported server uses app default memory");
  eq(meta.java_path, "", "imported server has no Java path override");
  eq(meta.jvm_flags, null, "imported server uses app default Java flags");
  await apiError(
    "PUT",
    ["servers", "E2E Import"],
    null,
    { java_path: "C:\\missing\\java.exe" },
    "Java not found",
  );

  const list1 = await api("GET", ["servers"]);
  const entry1 = (list1.servers || []).find((s) => s.name === "E2E Import");
  check(!!entry1, "server in list");
  eq(entry1.server_type, "paper", "list server_type");
  eq(entry1.mc_version, "1.21.4", "list mc_version");

  await apiError(
    "PUT",
    ["servers", "E2E Import"],
    null,
    { server_type: "purpur" },
    "The server type cannot be changed after creation.",
  );

  // ----- 3. export -----
  step("checking server export (.zip)");
  const exp1 = await api("POST", ["servers", "E2E Import", "export"], null, { dest: exportDir });
  eq(exp1.ok, true, "export ok");
  eq(exp1.dir, exportDir, "export dir");
  eq(path.basename(exp1.path), "E2E Import.zip", "export filename");
  check(fs.existsSync(exp1.path), "exported zip exists");
  eq(fs.statSync(exp1.path).size, exp1.size, "exported size matches");
  check(exp1.size > 0, "exported zip is not empty");
  equalSkipped(exp1);

  const exp2 = await api("POST", ["servers", "E2E Import", "export"], null, { dest: exportDir });
  eq(path.basename(exp2.path), "E2E Import (2).zip", "second export filename");

  await apiError(
    "POST",
    ["servers", "E2E Import", "export"],
    null,
    { dest: path.join(home, "Servers", "E2E Import") },
    "Choose a destination outside the server folder.",
  );
  await apiError(
    "POST",
    ["servers", "E2E Import", "export"],
    null,
    { dest: blockerFile },
    "Destination must be a folder.",
  );

  // ----- 4. ZIP import -----
  step("checking ZIP import (valid server + errors)");
  const zipBytes = fs.readFileSync(exp1.path);
  const zipRes = await uploadZip(zipBytes, {
    "x-name": "E2E Zip",
    "x-type": "",
    "x-version": "",
    "x-filename": "e2e-export.zip",
  });
  check(zipRes.ok, `ZIP import failed: ${zipRes.error}`);
  eq(zipRes.value.ok, true, "zip import ok");
  eq(zipRes.value.name, "E2E Zip", "zip import name");
  eq(zipRes.value.server_type, "paper", "zip import detected type");
  eq(zipRes.value.mc_version, "1.21.4", "zip import detected version");
  check(fs.existsSync(path.join(home, "Servers", "E2E Zip", "world", "level.dat")), "zip world file extracted");

  const zipDup = await uploadZip(zipBytes, {
    "x-name": "E2E Zip",
    "x-type": "paper",
    "x-version": "1.21.4",
    "x-filename": "e2e-export.zip",
  });
  check(!zipDup.ok, "duplicate ZIP import should fail");
  includes(zipDup.error, "A server with this name already exists.", "duplicate ZIP import error");

  const zipBad = await uploadZip(Buffer.from("this is not a zip file"), {
    "x-name": "Bad Zip",
    "x-filename": "bad.zip",
  });
  check(!zipBad.ok, "invalid ZIP should fail");
  includes(zipBad.error, "Invalid or corrupted ZIP file", "invalid ZIP error");

  const evilZip = makeStoredZip([
    { name: "../evil.txt", data: Buffer.from("evil") },
    { name: "server.properties", data: Buffer.from("motd=evil\n") },
  ]);
  const zipEvil = await uploadZip(evilZip, {
    "x-name": "Evil Zip",
    "x-type": "paper",
    "x-version": "1.21.4",
    "x-filename": "evil.zip",
  });
  check(!zipEvil.ok, "ZIP-slip archive should fail");
  includes(zipEvil.error, "Backup contains invalid paths.", "ZIP-slip error");
  check(!fs.existsSync(path.join(home, "Servers", "evil.txt")), "ZIP-slip file was not written");
  check(!fs.existsSync(path.join(home, "evil.txt")), "ZIP-slip file was not written outside Servers");

  // ----- 5. modded server creation -----
  step("checking modded server creation");
  const fabricName = "E2E Fabric";
  await api("POST", ["servers"], null, { name: fabricName, mc_version: "1.21.4", server_type: "fabric" });
  const fabricMeta = await api("GET", ["servers", fabricName]);
  eq(fabricMeta.server_type, "fabric", "fabric server_type");
  eq(fabricMeta.is_proxy, undefined, "fabric meta has no is_proxy");
  eq(fabricMeta.has_jar, false, "fabric has_jar");
  check(fs.existsSync(path.join(home, "Servers", fabricName, "mods")), "fabric creates mods/");
  check(!fs.existsSync(path.join(home, "Servers", fabricName, "plugins")), "fabric does not create plugins/");
  await apiError(
    "GET",
    ["search"],
    { q: "x", source: "hangar", type: "fabric" },
    null,
    "Hangar is only available for Paper and Purpur servers.",
  );
  const paperSearch = await api("GET", ["search"], { q: "luckperms", source: "modrinth", type: "paper", mc: "", limit: "10" });
  check(Array.isArray(paperSearch.results), "Paper Modrinth plugin search returns results array");

  // No leftover staging directories after successful or failed imports.
  const serverDirs = fs.readdirSync(path.join(home, "Servers"));
  check(
    !serverDirs.some((n) => n.startsWith(".import-")),
    `no leftover import staging folders: ${serverDirs.filter((n) => n.startsWith(".import-")).join(", ")}`,
  );
  eq(serverDirs.filter((n) => !n.startsWith(".")).sort().join("|"), "E2E Fabric|E2E Import|E2E Zip", "servers on disk");

  // ----- 6. config / language / diagnostics -----
  step("checking config, language and diagnostics");
  const langPut = await api("PUT", ["config"], null, { language: "pt-BR" });
  eq(langPut.ok, true, "language put ok");
  eq(langPut.language, "pt-BR", "language put result");
  eq((await api("GET", ["config"])).language, "pt-BR", "config language persisted");
  await apiError("PUT", ["config"], null, { language: "xx" }, "Unsupported language.");
  const cfg = JSON.parse(fs.readFileSync(path.join(home, "config.json"), "utf8"));
  eq(cfg.language, "pt-BR", "config.json language");

  const diag = await api("GET", ["diagnostics"], { lines: "400" });
  const diagText = (diag.lines || []).join("\n");
  includes(diagText, "Imported server \"E2E Import\"", "diagnostics import log line");
  includes(diagText, "Exported server \"E2E Import\"", "diagnostics export log line");
  includes(diagText, "Config updated (language: pt-BR)", "diagnostics config log line");
  includes(diagText, "ERROR POST /servers/import", "diagnostics error log line");

  // ----- 7. UI in English -----
  step("checking the UI in English");
  await waitFor(`document.documentElement.lang === "en"`, "English UI before language switch");
  await waitFor(`document.querySelectorAll(".srv").length === 3`, "server list to show 3 servers");
  eq(await evaluate("document.documentElement.lang"), "en", "initial document lang");
  eq(await evaluate("document.title"), "CraftDock", "initial document title");
  await waitText(".top .tagline", "Local Minecraft server manager", "English tagline");
  await waitText("aside", "Import server", "English Import server button");
  await waitText("aside", "New server", "English New server button");
  await waitText(".srv-list", "E2E Import", "English server card");
  await waitText(".srv-list", "Paper 1.21.4", "English server card type/version");
  eq(await evaluate(`document.querySelector(".side-settings").title`), "App settings", "English bottom-left app settings button");
  check(await evaluate(`document.querySelectorAll(".top button").length === 0`), "header has no settings gear");

  // Server hub (Central do Servidor) is the landing screen with server cards and quick actions.
  await waitText(".dash-hero", "Server hub", "English server hub heading");
  await waitFor(`document.querySelectorAll(".dashcard").length === 3`, "server hub cards");
  check(await evaluate(`Boolean(document.querySelector(".side-bell"))`), "sidebar notifications bell");
  check(await evaluate(`Boolean(document.querySelector(".mode-switch"))`), "sidebar simple/advanced mode switch");

  // Notifications and activity center opens from the sidebar bell and shows the timeline.
  await clickSelector(".side-bell", "open notifications and activity center");
  await waitText(".activity-modal .mh h3", "Notifications and activity", "activity center title");
  await waitText(".activity-body", "E2E Fabric", "activity timeline lists the created server");
  await clickSelector('.activity-modal .mh button[title="Close"]', "close notifications and activity center");
  await waitFor(`!document.querySelector(".mh")`, "activity center to close");

  // New server modal: the EULA must start unchecked and creation stays disabled until accepted.
  await clickByText("aside button", "New server", "open new server modal");
  await waitText(".mh h3", "New server", "English new server modal title");
  await waitText(".mcontent", "Accept the Mojang EULA", "new server modal EULA row");
  await waitFor(`Boolean(document.querySelector(".mcontent .sw input[type=checkbox]"))`, "EULA checkbox");
  eq(
    await evaluate(`document.querySelector(".mcontent .sw input[type=checkbox]").checked`),
    false,
    "EULA checkbox starts unchecked",
  );
  eq(
    await evaluate(`Boolean(document.querySelector(".mfoot button.primary")?.disabled)`),
    true,
    "Create server is disabled before accepting the EULA",
  );
  await evaluate(`(() => { const i = document.querySelector(".mcontent input:not([type=checkbox])"); if (!i) return false; const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set; set.call(i, "E2E UI"); i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  eq(
    await evaluate(`Boolean(document.querySelector(".mfoot button.primary")?.disabled)`),
    true,
    "Create server stays disabled with a name but no EULA",
  );
  await clickSelector('.mh button[title="Close"]', "close new server modal");
  await waitFor(`!document.querySelector(".mh")`, "new server modal to close");

  await clickByText("aside button", "Import server", "open import modal");
  await waitText(".mh h3", "Import server", "English import modal title");
  await waitText(".mcontent", "Import from folder", "import modal folder mode");
  await waitText(".mcontent", "Import from ZIP", "import modal ZIP mode");
  await clickSelector('.mh button[title="Close"]', "close import modal");
  await waitFor(`!document.querySelector(".mh")`, "import modal to close");

  await clickByText(".srv", "E2E Import", "select imported server");
  await waitText(".head h3", "E2E Import", "server panel title");
  await waitText(".head .sub", "Paper 1.21.4", "server panel type/version");
  // Simple mode (default) hides the technical tabs.
  await waitFor(`document.querySelectorAll(".tabs .tab").length === 7`, "7 server tabs in simple mode");
  const simpleTabs = await evaluate(`[...document.querySelectorAll(".tabs .tab")].map((e) => e.textContent.trim())`);
  eq(simpleTabs.join("|"), "Overview|Console|Players|Content|Worlds|Backups|Share", "simple mode tab labels");
  // The grouped tabs are organised by subject (Server, Content, Protection).
  const enGroups = await evaluate(`[...document.querySelectorAll(".tabs .tabgroup-label")].map((e) => e.textContent.trim())`);
  eq(enGroups.join("|"), "Server|Content|Protection", "English tab groups");
  await clickByText(".mode-switch button", "Advanced", "switch to advanced mode");
  await waitFor(`document.querySelectorAll(".tabs .tab").length === 10`, "10 server tabs in advanced mode");
  const enTabs = await evaluate(`[...document.querySelectorAll(".tabs .tab")].map((e) => e.textContent.trim())`);
  eq(enTabs.join("|"), "Overview|Console|Players|Files|Content|Worlds|Packs|Backups|History|Share", "English tab labels");
  await waitText(".head", "Download Paper", "Download Paper button");

  await clickByText(".tabs .tab", "Overview", "open Overview tab");
  await waitText("#tabbody", "Server checklist", "Overview checklist");
  await waitText("#tabbody", "Quick actions", "Overview quick actions");
  await clickByText(".tabs .tab", "Worlds", "open Worlds tab");
  await waitText("#tabbody", "world", "Worlds tab lists world");
  await waitText("#tabbody", "To keep a world safe, use the Backups tab.", "English Worlds hint");
  await clickByText(".tabs .tab", "Files", "open Files tab");
  await waitText("#tabbody", "server.properties", "Files tab lists server.properties");
  await waitText("#tabbody", "world", "Files tab lists world folder");
  await clickByText(".tabs .tab", "Console", "open Console tab");
  await waitText("#tabbody", "Live console", "English Console tab");

  // Select the modded server: it must show the EULA box and mod wording.
  await clickByText(".srv", "E2E Fabric", "select modded server");
  await waitText(".head h3", "E2E Fabric", "modded panel title");
  await waitText(".head .sub", "Fabric 1.21.4", "modded panel type/version");
  const fabricPanelText = await evaluate(`document.querySelector(".panel").innerText`);
  check(fabricPanelText.includes("Mojang EULA"), "modded panel shows the EULA note when not accepted");
  await clickByText(".tabs .tab", "Content", "open Content tab on modded server");
  await waitText("#tabbody", "Browse content", "Content tab visible on modded server");
  const contentText = await evaluate(`document.querySelector("#tabbody").innerText`);
  check(!contentText.includes("Hangar"), "Content tab hides Hangar for modded servers");
  await clickByText(".srv", "E2E Import", "select imported server again");
  await waitText(".head h3", "E2E Import", "server panel title again");

  // ----- 8. app settings: Java and memory defaults + language switch in the UI -----
  step("checking app settings (Java/memory defaults) and switching the language to pt-BR");
  await clickSelector(".side-settings", "open app settings from bottom-left button");
  await waitText(".mh h3", "App settings", "app settings modal title");
  await waitText(".mcontent", "Interface language", "language settings row");
  const appNavEn = await evaluate(`document.querySelector(".mnav").textContent`);
  check(
    appNavEn.includes("Language") &&
      appNavEn.includes("Java and memory") &&
      appNavEn.includes("Updates") &&
      appNavEn.includes("Diagnostics"),
    "app settings nav groups",
  );
  check(!appNavEn.includes("General") && !appNavEn.includes("Network"), "app settings has no server pages");
  includes(
    await evaluate(`document.querySelector(".mnav-foot").textContent`),
    `CraftDock ${appVersion}`,
    "app settings footer version",
  );
  eq(await evaluate(`document.querySelector(".mcontent select").value`), "en", "language select initial value");

  await clickByText(".mnav .item", "Java and memory", "open app Java and memory page");
  await waitText(".mcontent", "Java installation path", "app Java path row");
  await waitFor(`Boolean(document.querySelector("[data-ram-slider]"))`, "app memory slider");
  const slider0 = await evaluate(
    `(() => { const s = document.querySelector("[data-ram-slider]"); return { min: +s.min, max: +s.max, step: +s.step, value: +s.value }; })()`,
  );
  eq(slider0.min, 512, "memory slider min");
  eq(slider0.step, 512, "memory slider step");
  check(slider0.max >= 512 && slider0.max % 512 === 0, `memory slider max snaps to 512 (${slider0.max})`);
  eq(slider0.value, 4096, "memory slider starts at app default");
  await waitFor(`Boolean(document.querySelector("[data-java-valid]"))`, "Java path validity pill");

  // Move the slider: it saves the app default memory after a short debounce.
  await evaluate(
    `(() => { const el = document.querySelector("[data-ram-slider]"); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set; set.call(el, "2048"); el.dispatchEvent(new Event("input", { bubbles: true })); el.dispatchEvent(new Event("change", { bubbles: true })); return el.value; })()`,
  );
  await sleep(1100);
  eq((await api("GET", ["java"])).default_ram, 2048, "slider saved app default memory");

  // The numeric box snaps typed values to multiples of 512 MB.
  await evaluate(
    `(() => { const el = document.querySelector("[data-ram-input]"); el.focus(); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set; set.call(el, "3000"); el.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`,
  );
  await evaluate(`(() => { document.querySelector("[data-ram-input]").blur(); return true; })()`);
  await sleep(1100);
  eq((await api("GET", ["java"])).default_ram, 3072, "numeric memory box snaps to 512 MB");
  await waitFor(`document.querySelector("[data-ram-input]").value === "3072"`, "numeric memory box shows snapped value");
  eq(await evaluate(`document.querySelector("[data-ram-input]").value`), "3072", "numeric memory box shows snapped value");

  // Aikar's flags preset saves and clears like a normal flag text.
  await clickByText(".mcontent button", "Use Aikar's flags", "fill Aikar's flags");
  await clickByText(".mcontent button", "Save flags", "save app Java flags");
  await sleep(500);
  check((await api("GET", ["java"])).jvm_flags.includes("-XX:+UseG1GC"), "Aikar flags saved as app defaults");
  await clickByText(".mcontent button", "Clear", "clear app Java flags");
  await sleep(500);
  eq((await api("GET", ["java"])).jvm_flags, "", "app Java flags cleared");

  // Updates, license and privacy page (no network call: just presence of the page content).
  await clickByText(".mnav .item", "Updates", "open Updates page");
  await waitText(".mcontent", "Current version", "Updates current version row");
  await waitText(".mcontent", `CraftDock ${appVersion}`, "Updates shows app version");
  const updText = await evaluate(`document.querySelector(".mcontent").textContent`);
  includes(updText, "Check for updates", "Updates check button");
  includes(updText, "Legal and privacy", "Updates legal section");
  includes(updText, "MIT License", "Updates license notice");
  includes(updText, "Privacy policy", "Updates privacy link");
  includes(updText, "Not an official Minecraft product.", "Updates trademark notice");
  includes(updText, "Minecraft EULA", "Updates EULA link");
  includes(updText, "Third-party notices", "Updates third-party notices row");
  check(
    await evaluate(`!document.querySelector(".mcontent button")?.disabled`),
    "Updates check button is enabled",
  );

  await clickByText(".mnav .item", "Language", "open Language page");
  await setSelectValue(".mcontent select", "pt-BR");
  await waitFor(`document.documentElement.lang === "pt-BR"`, "language switch to pt-BR");
  await waitFor(
    `document.title === "CraftDock — Gerenciador local de servidores Minecraft"`,
    "Portuguese document title",
  );
  eq(await evaluate(`localStorage.getItem("craftdock.lang")`), "pt-BR", "localStorage language");
  eq((await api("GET", ["config"])).language, "pt-BR", "config language after UI switch");
  await waitText(".mh h3", "Configurações do aplicativo", "Portuguese app settings title");
  await waitText(".mcontent", "Idioma da interface", "Portuguese language row");
  await clickSelector('.mh button[title="Fechar"]', "close settings modal");
  await waitFor(`!document.querySelector(".mh")`, "settings modal to close");
  await waitText(".top .tagline", "Gerenciador local de servidores Minecraft", "Portuguese tagline");

  // ----- 9. persistence across reload + Portuguese UI -----
  step("reloading the app to check persistence and the Portuguese UI");
  await reloadPage();
  await waitFor(`document.documentElement.lang === "pt-BR"`, "pt-BR persisted after reload");
  await waitFor(`document.querySelectorAll(".srv").length === 3`, "server list after reload");
  await waitText(".top .tagline", "Gerenciador local de servidores Minecraft", "Portuguese tagline after reload");
  await waitText("aside", "Importar servidor", "Portuguese Import server button");
  await waitText("aside", "Novo servidor", "Portuguese New server button");
  await waitText(".srv-list", "Paper 1.21.4", "Portuguese server card type/version");
  eq(await evaluate(`document.querySelector(".side-settings").title`), "Configurações do aplicativo", "Portuguese bottom-left app settings button");
  await waitText(".dash-hero", "Central do Servidor", "Portuguese server hub heading");

  await clickByText(".srv", "E2E Import", "select imported server (pt)");
  await waitText(".head h3", "E2E Import", "server panel title (pt)");
  // Advanced mode was chosen in the English checks and is remembered across reloads.
  await waitFor(`document.querySelectorAll(".tabs .tab").length === 10`, "10 server tabs (pt)");
  const ptTabs = await evaluate(`[...document.querySelectorAll(".tabs .tab")].map((e) => e.textContent.trim())`);
  eq(ptTabs.join("|"), "Visão geral|Console|Jogadores|Arquivos|Conteúdo|Mundos|Pacotes|Backups|Histórico|Compartilhar", "Portuguese tab labels");
  const ptGroups = await evaluate(`[...document.querySelectorAll(".tabs .tabgroup-label")].map((e) => e.textContent.trim())`);
  eq(ptGroups.join("|"), "Servidor|Conteúdo|Proteção", "Portuguese tab groups");
  await waitText(".head", "Baixar Paper", "Portuguese Download Paper button");

  await clickByText(".tabs .tab", "Visão geral", "open Overview tab (pt)");
  await waitText("#tabbody", "Checklist do servidor", "Portuguese Overview checklist");
  await clickByText(".tabs .tab", "Mundos", "open Worlds tab (pt)");
  await waitText("#tabbody", "mundo", "Portuguese Worlds tab text");
  await waitText("#tabbody", "Para manter um mundo seguro, use a aba Backups.", "Portuguese Worlds hint");
  await clickByText(".tabs .tab", "Arquivos", "open Files tab (pt)");
  await waitText("#tabbody", "server.properties", "Files tab lists server.properties (pt)");
  await clickByText(".tabs .tab", "Jogadores", "open Players tab (pt)");
  await waitText("#tabbody", "Online agora (0)", "Portuguese Players tab");
  await clickByText(".tabs .tab", "Compartilhar", "open Share tab (pt)");
  await waitText("#tabbody", "Entrar neste servidor", "Portuguese Share tab");

  // ----- 10. app settings (diagnostics, Java/memory, language) and server settings in Portuguese -----
  step("checking app settings and server settings pages in Portuguese");
  await clickSelector(".side-settings", "open app settings from bottom-left button (pt)");
  await waitText(".mh h3", "Configurações do aplicativo", "Portuguese app settings title");
  const appNavPt = await evaluate(`document.querySelector(".mnav").textContent`);
  check(
    appNavPt.includes("Idioma") &&
      appNavPt.includes("Java e memória") &&
      appNavPt.includes("Atualizações") &&
      appNavPt.includes("Diagnósticos"),
    "Portuguese app nav items",
  );
  await clickByText(".mnav .item", "Diagnósticos", "open Diagnostics page");
  await waitText(".mcontent", "Arquivo de log", "Diagnostics log file row");
  await waitFor(`Boolean(document.querySelector("pre.diaglog"))`, "diagnostics log viewer");
  const shownLog = await evaluate(`document.querySelector("pre.diaglog").textContent`);
  includes(shownLog, 'Imported server "E2E Import"', "diagnostics viewer content");
  includes(shownLog, "ERROR POST /servers/import", "diagnostics viewer error content");
  await clickByText(".mcontent button", "Copiar diagnóstico", "copy diagnostics to clipboard");
  await waitFor(
    `document.body.innerText.includes("Diagnóstico copiado para a área de transferência.")`,
    "copy diagnostics toast",
  );

  await clickByText(".mnav .item", "Atualizações", "open Updates page (pt)");
  await waitText(".mcontent", "Versão atual", "Portuguese Updates page");
  await waitText(".mcontent", "Legal e privacidade", "Portuguese legal section");
  const updPt = await evaluate(`document.querySelector(".mcontent").textContent`);
  includes(updPt, "Não é um produto oficial do Minecraft.", "Portuguese trademark notice");
  includes(updPt, "Política de privacidade", "Portuguese privacy link");

  await clickByText(".mnav .item", "Java e memória", "open Java and memory app page (pt)");
  await waitText(".mcontent", "Caminho de instalação do Java", "Portuguese Java path row");
  await waitFor(`Boolean(document.querySelector("[data-ram-slider]"))`, "app memory slider (pt)");
  eq(await evaluate(`document.querySelector("[data-ram-input]").value`), "3072", "app default memory persisted after reload");

  await clickByText(".mnav .item", "Idioma", "open Language page");
  eq(await evaluate(`document.querySelector(".mcontent select").value`), "pt-BR", "language select after reload");
  check(!appNavPt.includes("Geral"), "app settings does not show server pages");
  await clickSelector('.mh button[title="Fechar"]', "close app settings modal (pt)");
  await waitFor(`!document.querySelector(".mh")`, "app settings modal to close (pt)");

  // Server settings: Java path/flags overrides and reset to the app defaults.
  const fakeJava = path.join(tempRoot, "fake-java.exe");
  fs.writeFileSync(fakeJava, "not really java");
  await api("PUT", ["servers", "E2E Import"], null, { java_path: fakeJava, jvm_flags: "-Dfoo=bar" });
  await clickSelector('.head button[title="Configurações do servidor"]', "open server settings from panel gear (pt)");
  await waitText(".mh h3", "Configurações do servidor", "Portuguese server settings title");
  await waitText(".mnav", "Geral", "server settings nav");
  await waitText(".mcontent", "Exportar", "Portuguese Export row");
  await waitText(".mcontent", "Zona de perigo", "Portuguese Danger zone");
  await waitText(".mcontent", "Paper 1.21.4", "type-aware General title");
  check(!(await evaluate(`document.querySelector(".mnav").textContent`)).includes("Idioma"), "server settings has no app pages");

  await clickByText(".mnav .item", "Java e memória", "open server Java and memory page");
  await waitText(".mcontent", "Restaurar padrões do aplicativo", "server reset to app defaults button");
  await waitFor(`Boolean(document.querySelector("[data-ram-slider]"))`, "server memory slider");
  await waitFor(`Boolean(document.querySelector('[data-java-valid="1"]'))`, "server Java path valid indicator");
  eq(await evaluate(`document.querySelector('[data-java-path="1"]').value`), fakeJava, "server Java path override shown");
  eq(
    await evaluate(`document.querySelector('[data-jvm-flags="1"]').value`),
    "-Dfoo=bar",
    "server Java flags override shown",
  );

  // Slider changes save the per-server memory (and snap to 512 MB).
  await evaluate(
    `(() => { const el = document.querySelector("[data-ram-slider]"); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set; set.call(el, "1024"); el.dispatchEvent(new Event("input", { bubbles: true })); el.dispatchEvent(new Event("change", { bubbles: true })); return el.value; })()`,
  );
  await sleep(1100);
  eq((await api("GET", ["servers", "E2E Import"])).ram, 1024, "server slider saved per-server memory");

  // Switching back to app defaults clears the Java flags override but keeps the per-server path.
  await clickByText(".mcontent button", "Usar padrões do aplicativo", "use app default Java flags");
  await sleep(500);
  const afterFlagsReset = await api("GET", ["servers", "E2E Import"]);
  eq(afterFlagsReset.jvm_flags, null, "server JVM flags reset to app defaults");
  eq(afterFlagsReset.java_path, fakeJava, "server Java path kept after flags reset");

  // Reset to app defaults restores the default memory (3072 MB) and clears Java overrides.
  await clickByText(".mcontent button", "Restaurar padrões do aplicativo", "reset server to app defaults");
  await sleep(800);
  const afterReset = await api("GET", ["servers", "E2E Import"]);
  eq(afterReset.ram, 3072, "server memory reset to app default");
  eq(afterReset.java_path, "", "server Java path reset to app default");
  eq(afterReset.jvm_flags, null, "server JVM flags reset to app default");
  await waitFor(`document.querySelector("[data-ram-input]").value === "3072"`, "server slider shows app default memory");
  await clickSelector('.mh button[title="Fechar"]', "close server settings modal (pt)");
  await waitFor(`!document.querySelector(".mh")`, "server settings modal to close (pt)");

  await clickByText("aside button", "Importar servidor", "open import modal (pt)");
  await waitText(".mh h3", "Importar servidor", "Portuguese import modal title");
  await waitText(".mcontent", "Importar da pasta", "Portuguese import folder mode");
  await waitText(".mcontent", "Importar do ZIP", "Portuguese import ZIP mode");
  await clickSelector('.mh button[title="Fechar"]', "close import modal (pt)");
  await waitFor(`!document.querySelector(".mh")`, "import modal to close (pt)");

  // ----- 11. switch back to English via API + reload -----
  step("switching back to English and checking the UI follows the backend config");
  await api("PUT", ["config"], null, { language: "en" });
  await reloadPage();
  await waitFor(`document.documentElement.lang === "en"`, "English restored after reload");
  await waitText(".top .tagline", "Local Minecraft server manager", "English tagline restored");
  await waitText("aside", "Import server", "English Import server restored");
  eq(await evaluate(`localStorage.getItem("craftdock.lang")`), "en", "localStorage language reset by backend");

  // ----- 12. delete servers and verify cleanup -----
  step("deleting the test servers");
  for (const name of ["E2E Import", "E2E Zip", fabricName]) {
    const del = await api("DELETE", ["servers", name]);
    eq(del.ok, true, `delete ${name}`);
  }
  eq(((await api("GET", ["servers"])).servers || []).length, 0, "server list after deletes");
  const leftovers = fs.readdirSync(path.join(home, "Servers"));
  eq(leftovers.join("|"), "", "Servers folder is empty after deletes");

  // ----- 13. close the app gracefully -----
  step("closing CraftDock");
  try {
    await evaluate(`window.__TAURI_INTERNALS__.invoke("confirm_close").then(() => true, () => false)`);
  } catch {
    /* window may close before the reply arrives */
  }
  const tClose = Date.now();
  while (!childExited && Date.now() - tClose < 10000) await sleep(150);
  check(childExited, "CraftDock exited after confirm_close");

  console.log(`[e2e] OK - ${checks} checks passed`);
}

function equalSkipped(res) {
  check(typeof res.skipped === "number" && res.skipped >= 0, "export skipped count");
}

let failure = null;
try {
  await main();
} catch (e) {
  failure = e;
  console.error(`[e2e] FAILED: ${e && e.stack ? e.stack : e}`);
  try {
    if (ws && ws.readyState === 1) pageTitle = await evaluate("document.title");
  } catch {
    /* ignore */
  }
  try {
    if (ws && ws.readyState === 1) pageText = (await evaluate("document.body ? document.body.innerText : ''")).slice(0, 1500);
  } catch {
    /* ignore */
  }
  if (pageTitle) console.error(`[e2e] page title: ${pageTitle}`);
  if (pageText) console.error(`[e2e] page text:\n${pageText}`);
  process.exitCode = 1;
} finally {
  try {
    ws?.close();
  } catch {
    /* ignore */
  }
  if (child && !childExited) killTree(child.pid);
  if (!keepTemp) rmrf(tempRoot);
  else console.log(`[e2e] temp folder kept at ${tempRoot}`);
}

process.exit(failure === null ? 0 : 1);
