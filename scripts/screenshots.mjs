#!/usr/bin/env node
// Captures README/website screenshots from a real CraftDock build using a throwaway home and CDP.
//
// Usage:
//   CRAFTDOCK_E2E_EXE=path/to/CraftDock.exe node scripts/screenshots.mjs
//   node scripts/screenshots.mjs            (uses release/CraftDock.exe)
// Options:
//   CRAFTDOCK_SHOTS_OUT=dir   output folder (default: site/screenshots)
//   CRAFTDOCK_SHOTS_KEEP=1    keep the temporary folder (fixture + home)
//
// The script downloads one official Paper 1.21.4 jar (about 50 MB) the first time and caches it
// in the temp folder so the server panel screenshot shows a complete server. It never touches
// your real %APPDATA%\.craftdock data.

import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const exe = path.resolve(process.env.CRAFTDOCK_E2E_EXE || path.join(root, "release", "CraftDock.exe"));
const outDir = path.resolve(process.env.CRAFTDOCK_SHOTS_OUT || path.join(root, "site", "screenshots"));
const keep = process.env.CRAFTDOCK_SHOTS_KEEP === "1";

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

async function ensurePaperJar(cacheDir) {
  const dest = path.join(cacheDir, "paper-1.21.4.jar");
  if (fs.existsSync(dest) && fs.statSync(dest).size > 10 * 1024 * 1024) return dest;
  fs.mkdirSync(cacheDir, { recursive: true });
  console.log("[shots] fetching Paper 1.21.4 build info");
  const info = await (await fetch("https://fill.papermc.io/v3/projects/paper/versions/1.21.4/builds/latest")).json();
  const dl = info?.downloads?.["server:default"];
  if (!dl?.url || !dl?.checksums?.sha256) throw new Error("Unexpected Paper API response");
  console.log(`[shots] downloading ${dl.name} (${Math.round(dl.size / 1024 / 1024)} MB)`);
  const res = await fetch(dl.url);
  if (!res.ok) throw new Error(`Paper download failed: HTTP ${res.status}`);
  const buf = Buffer.from(await res.arrayBuffer());
  const { createHash } = await import("node:crypto");
  const sha = createHash("sha256").update(buf).digest("hex");
  if (sha !== dl.checksums.sha256) throw new Error("Paper jar checksum mismatch");
  fs.writeFileSync(dest, buf);
  return dest;
}

async function main() {
  if (!fs.existsSync(exe)) throw new Error(`Executable not found: ${exe}. Build with npm run tauri build or set CRAFTDOCK_E2E_EXE.`);
  if (process.platform === "win32") {
    const tl = spawnSync("tasklist", ["/FI", "IMAGENAME eq CraftDock.exe", "/NH"], { encoding: "utf8" });
    if (/craftdock\.exe/i.test(tl.stdout || "")) throw new Error("Another CraftDock.exe is already running. Close it first (single-instance app).");
  }

  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "craftdock-shots-"));
  const home = path.join(tempRoot, "home");
  const cacheDir = path.join(os.tmpdir(), "craftdock-shots-cache");
  const jar = await ensurePaperJar(cacheDir);

  // Realistic standalone Paper server fixture.
  const fixture = path.join(tempRoot, "SurvivalSMP");
  writeFile(
    path.join(fixture, "server.properties"),
    [
      "motd=A cozy survival world",
      "server-port=25565",
      "max-players=20",
      "difficulty=normal",
      "gamemode=survival",
      "pvp=true",
      "online-mode=true",
      "level-name=world",
      "view-distance=10",
      "",
    ].join("\n"),
  );
  writeFile(path.join(fixture, "eula.txt"), "eula=true\n");
  writeFile(path.join(fixture, "version_history.json"), JSON.stringify({ currentVersion: "1.21.4 (MC: 1.21.4)" }));
  writeFile(path.join(fixture, "world", "level.dat"), Buffer.alloc(2048, 7));
  writeFile(path.join(fixture, "world", "region", "r.0.0.mca"), Buffer.alloc(8192, 1));
  writeFile(path.join(fixture, "world", "playerdata", "00000000-0000-0000-0000-000000000000.dat"), Buffer.alloc(256, 1));
  writeFile(path.join(fixture, "plugins", ".gitkeep"), "");
  fs.copyFileSync(jar, path.join(fixture, "paper.jar"));

  fs.mkdirSync(outDir, { recursive: true });

  const port = await freePort();
  console.log(`[shots] launching ${exe} (CDP ${port})`);
  const child = spawn(exe, [], {
    env: { ...process.env, CRAFTDOCK_HOME: home, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` },
    stdio: "ignore",
  });
  let ws = null;
  let msgId = 0;
  const pending = new Map();

  try {
    let target = null;
    const t0 = Date.now();
    while (Date.now() - t0 < 30000) {
      try {
        const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
        target = list.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
        if (target) break;
      } catch {
        /* not ready */
      }
      await sleep(200);
    }
    if (!target) throw new Error("Timed out waiting for the WebView2 CDP target");

    ws = new WebSocket(target.webSocketDebuggerUrl);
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
      ws.addEventListener("error", () => rej(new Error("CDP WebSocket failed")), { once: true });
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

    async function evaluate(expression) {
      const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true });
      if (r.result?.exceptionDetails) {
        throw new Error(`Page exception: ${r.result.exceptionDetails.exception?.description || r.result.exceptionDetails.text}`);
      }
      return r.result?.result?.value;
    }

    async function waitFor(expr, label, timeoutMs = 20000) {
      const start = Date.now();
      while (Date.now() - start < timeoutMs) {
        try {
          if (await evaluate(`Boolean(${expr})`)) return;
        } catch {
          /* reload in progress */
        }
        await sleep(150);
      }
      throw new Error(`Timed out waiting for ${label}`);
    }

    async function shot(name) {
      await evaluate("document.fonts && document.fonts.ready ? document.fonts.ready.then(() => true) : true");
      await sleep(350);
      const r = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
      const data = r.result?.data;
      if (!data) throw new Error(`Screenshot failed: ${name}`);
      const file = path.join(outDir, name);
      fs.writeFileSync(file, Buffer.from(data, "base64"));
      console.log(`[shots] wrote ${file}`);
    }

    async function api(method, seg, body = null) {
      const res = await evaluate(`(async () => {
        try {
          return { ok: true, value: await window.__TAURI_INTERNALS__.invoke("api", ${JSON.stringify({ method, seg, query: null, body })}) };
        } catch (e) { return { ok: false, error: String(e && e.message ? e.message : e) }; }
      })()`);
      if (!res?.ok) throw new Error(`${method} ${seg.join("/")} failed: ${res?.error}`);
      return res.value;
    }

    await send("Page.enable");
    await waitFor(
      `document.readyState === "complete" && window.__TAURI_INTERNALS__ && document.querySelector(".onboard")`,
      "onboarding screen",
      30000,
    );
    await waitFor(`document.documentElement.lang === "en"`, "English UI");
    // Let the Java check and fonts settle.
    await waitFor(`!document.querySelector(".ob-step").textContent.includes("Checking Java")`, "Java status", 8000).catch(() => {});
    await shot("onboarding.png");

    // New server dialog.
    await evaluate(`(() => { const b = [...document.querySelectorAll("aside button")].find((x) => x.textContent.includes("New server")); b && b.click(); return true; })()`);
    await waitFor(`document.querySelector(".mh h3") && document.querySelector(".mh h3").textContent === "New server"`, "new server modal");
    await sleep(1200);
    await shot("new-server.png");
    await evaluate(`(() => { const b = document.querySelector('.mh button[title="Close"]'); b && b.click(); return true; })()`);
    await waitFor(`!document.querySelector(".mh")`, "new server modal closed");

    // Import the fixture server and reload so the list picks it up immediately.
    await api("POST", ["servers", "import"], { path: fixture, name: "Survival SMP" });
    try {
      await evaluate("(location.reload(), true)");
    } catch {
      /* context replaced */
    }
    await sleep(700);
    await waitFor(`document.querySelectorAll(".srv").length >= 1`, "imported server in the sidebar", 25000);
    await evaluate(`(() => { const s = [...document.querySelectorAll(".srv")].find((x) => x.textContent.includes("Survival SMP")); s && s.click(); return true; })()`);
    await waitFor(`document.querySelector(".head h3") && document.querySelector(".head h3").textContent.includes("Survival SMP")`, "server panel");
    await waitFor(`document.querySelectorAll(".tabs .tab").length === 7`, "server tabs");
    await sleep(900);
    await shot("server-panel.png");

    // App settings: Java and memory defaults.
    await evaluate(`(() => { document.querySelector(".side-settings").click(); return true; })()`);
    await waitFor(`document.querySelector(".mh h3") && document.querySelector(".mh h3").textContent === "App settings"`, "app settings modal");
    await evaluate(`(() => { const i = [...document.querySelectorAll(".mnav .item")].find((x) => x.textContent.includes("Java and memory")); i && i.click(); return true; })()`);
    await waitFor(`Boolean(document.querySelector("[data-ram-slider]"))`, "memory slider");
    await waitFor(`document.querySelector(".mcontent").textContent.includes("Java installation path")`, "Java page");
    await sleep(500);
    await shot("app-settings.png");

    // Updates + legal page.
    await evaluate(`(() => { const i = [...document.querySelectorAll(".mnav .item")].find((x) => x.textContent.includes("Updates")); i && i.click(); return true; })()`);
    await waitFor(`document.querySelector(".mcontent").textContent.includes("Legal and privacy")`, "Updates page");
    await sleep(400);
    await shot("updates.png");
  } finally {
    try {
      ws?.close();
    } catch {
      /* ignore */
    }
    try {
      child.kill();
    } catch {
      /* ignore */
    }
    if (process.platform === "win32" && child.pid) {
      spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore" });
    }
    await sleep(400);
    if (!keep) {
      for (let i = 0; i < 10; i++) {
        try {
          fs.rmSync(tempRoot, { recursive: true, force: true });
          break;
        } catch {
          await sleep(250);
        }
      }
    } else {
      console.log(`[shots] kept temp folder: ${tempRoot}`);
    }
  }
}

main().catch((e) => {
  console.error(`[shots] FAILED: ${e?.message || e}`);
  process.exit(1);
});
