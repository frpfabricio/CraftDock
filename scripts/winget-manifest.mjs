#!/usr/bin/env node
// Generates Winget manifests (version, installer and default locale) for a CraftDock release
// from the templates in packaging/winget/templates.
//
// Usage:
//   node scripts/winget-manifest.mjs --version 1.0.0 --sha256 <64-hex> [--out packaging/winget/generated]
//   node scripts/winget-manifest.mjs --version 1.0.0 --file release/CraftDock_1.0.0_x64-setup.exe
//   options: --url <installer-url> (defaults to the GitHub release URL for --version)
//            --repo-owner frpfabricio (defaults to frpfabricio placeholder or $GITHUB_REPOSITORY owner)

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const templateDir = path.join(root, "packaging", "winget", "templates");

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) continue;
    const key = a.slice(2);
    const next = argv[i + 1];
    if (next === undefined || next.startsWith("--")) out[key] = true;
    else {
      out[key] = next;
      i++;
    }
  }
  return out;
}

const args = parseArgs(process.argv.slice(2));
const fail = (msg) => {
  console.error(`winget-manifest: ${msg}`);
  process.exit(1);
};

const version = String(args.version || "").replace(/^v/, "");
if (!/^[0-9]+\.[0-9]+\.[0-9]+([-.+][0-9A-Za-z.-]+)?$/.test(version)) {
  fail("--version is required (for example 1.0.0)");
}

let sha = String(args.sha256 || "").toLowerCase();
if (args.file) {
  const file = path.resolve(String(args.file));
  if (!fs.existsSync(file)) fail(`installer file not found: ${file}`);
  sha = crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
}
if (!/^[0-9a-f]{64}$/.test(sha)) {
  fail("provide --file <installer.exe> or --sha256 <64 hex chars> of the published installer");
}

const owner =
  String(args["repo-owner"] || (process.env.GITHUB_REPOSITORY ? process.env.GITHUB_REPOSITORY.split("/")[0] : "frpfabricio"));
const installerName = `CraftDock_${version}_x64-setup.exe`;
const url = String(
  args.url || `https://github.com/${owner}/craftdock/releases/download/v${version}/${installerName}`,
);
if (!/^https:\/\//.test(url)) fail("--url must be an HTTPS URL");

const outDir = path.resolve(String(args.out || path.join(root, "packaging", "winget", "generated")));
fs.mkdirSync(outDir, { recursive: true });

const vars = {
  VERSION: version,
  INSTALLER_URL: url,
  INSTALLER_SHA256: sha.toUpperCase(),
  frpfabricio: owner,
};
const outNames = {
  "version.yaml.tmpl": "CraftDock.CraftDock.yaml",
  "installer.yaml.tmpl": "CraftDock.CraftDock.installer.yaml",
  "locale.en-US.yaml.tmpl": "CraftDock.CraftDock.locale.en-US.yaml",
};

for (const [tmpl, outName] of Object.entries(outNames)) {
  const source = path.join(templateDir, tmpl);
  if (!fs.existsSync(source)) fail(`template not found: ${source}`);
  let text = fs.readFileSync(source, "utf8");
  for (const [k, v] of Object.entries(vars)) text = text.replaceAll(`__${k}__`, v);
  if (/__[A-Z_]+__/.test(text)) fail(`unreplaced placeholder in ${tmpl}`);
  fs.writeFileSync(path.join(outDir, outName), text, "utf8");
  console.log(`winget-manifest: wrote ${path.join(outDir, outName)}`);
}
