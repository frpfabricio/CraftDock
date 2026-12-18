#!/usr/bin/env node
// Generates `latest.json`, the static update manifest read by the Tauri updater
// (https://github.com/frpfabricio/CraftDock/releases/latest/download/latest.json).
//
// Usage:
//   node scripts/latest-json.mjs --version 1.0.0 ^
//     --sig src-tauri/target/release/bundle/nsis/CraftDock_1.0.0_x64-setup.exe.sig ^
//     --url https://github.com/frpfabricio/CraftDock/releases/download/v1.0.0/CraftDock_1.0.0_x64-setup.exe ^
//     [--notes "Release notes"] [--pub-date 2026-12-18T12:00:00Z] [--out latest.json]

import fs from "node:fs";
import path from "node:path";

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) continue;
    const key = a.slice(2);
    const next = argv[i + 1];
    if (next === undefined || next.startsWith("--")) {
      out[key] = true;
    } else {
      out[key] = next;
      i++;
    }
  }
  return out;
}

const args = parseArgs(process.argv.slice(2));
const fail = (msg) => {
  console.error(`latest-json: ${msg}`);
  process.exit(1);
};

const version = String(args.version || "").replace(/^v/, "");
if (!/^[0-9]+\.[0-9]+\.[0-9]+([-.+][0-9A-Za-z.-]+)?$/.test(version)) {
  fail("--version is required (for example 1.0.0)");
}
const sigFile = args.sig ? path.resolve(String(args.sig)) : "";
if (!sigFile || !fs.existsSync(sigFile)) fail("--sig <file> is required and must exist");
const url = String(args.url || "");
if (!/^https:\/\/.+\/releases\/download\/.+\/CraftDock_[^/]+_x64-setup\.exe$/.test(url)) {
  fail("--url must be the HTTPS download URL of the CraftDock NSIS installer in a GitHub release");
}
const signature = fs.readFileSync(sigFile, "utf8").trim();
if (!signature || !/^[A-Za-z0-9+/=\s]+$/.test(signature)) {
  fail("the signature file is empty or not a Tauri updater signature");
}
// The .sig file is a base64-encoded minisign signature (untrusted comment + trusted comment).
// The manifest field keeps that same single-line base64 string without surrounding whitespace.
const signatureOneLine = signature.replace(/\s+/g, "");
let decoded = "";
try {
  decoded = Buffer.from(signatureOneLine, "base64").toString("utf8");
} catch {
  /* handled below */
}
if (!signatureOneLine || !decoded.includes("trusted comment:")) {
  fail("the signature file is not a valid Tauri updater signature");
}

const pubDate = String(args["pub-date"] || new Date().toISOString().replace(/\.\d{3}Z$/, "Z"));
if (Number.isNaN(Date.parse(pubDate))) fail("--pub-date must be an ISO date (for example 2026-12-18T12:00:00Z)");
const notes = args.notes
  ? String(args.notes)
  : `CraftDock ${version}. See the release page for the changelog and checksums.`;

const manifest = {
  version,
  notes,
  pub_date: pubDate,
  platforms: {
    "windows-x86_64": {
      signature: signatureOneLine,
      url,
    },
  },
};

const outFile = path.resolve(String(args.out || "latest.json"));
fs.writeFileSync(outFile, JSON.stringify(manifest, null, 2) + "\n", "utf8");
console.log(`latest-json: wrote ${outFile} (version ${version})`);
