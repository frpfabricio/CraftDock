#!/usr/bin/env node
// Writes a SHA256SUMS.txt file for the files in a directory (sha256sum-compatible format).
//
// Usage:
//   node scripts/checksums.mjs <dir> [output-file]
//   node scripts/checksums.mjs dist-release            -> dist-release/SHA256SUMS.txt

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const dir = path.resolve(process.argv[2] || "dist-release");
if (!fs.existsSync(dir) || !fs.statSync(dir).isDirectory()) {
  console.error(`checksums: directory not found: ${dir}`);
  process.exit(1);
}
const outFile = path.resolve(process.argv[3] || path.join(dir, "SHA256SUMS.txt"));

const skip = new Set(["SHA256SUMS.txt", "SHA256SUMS", ".DS_Store", "Thumbs.db"]);
const files = fs
  .readdirSync(dir, { withFileTypes: true })
  .filter((e) => e.isFile() && !skip.has(e.name) && !e.name.startsWith("."))
  .map((e) => e.name)
  .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));

if (!files.length) {
  console.error(`checksums: no files found in ${dir}`);
  process.exit(1);
}

const lines = files.map((name) => {
  const hash = crypto.createHash("sha256");
  hash.update(fs.readFileSync(path.join(dir, name)));
  return `${hash.digest("hex")}  ${name}`;
});

fs.writeFileSync(outFile, lines.join("\n") + "\n", "utf8");
console.log(`checksums: wrote ${outFile}`);
for (const line of lines) console.log("  " + line);
