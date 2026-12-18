#!/usr/bin/env node
// Detects and repairs UTF-8 text files that were decoded as Windows-1252/Latin-1 and
// re-saved as UTF-8 ("mojibake": e.g. an emoji turning into four garbled characters).
//
// Usage:
//   node scripts/fix-encoding.mjs            report only, do not modify files
//   node scripts/fix-encoding.mjs --write    repair the affected files in place
//   node scripts/fix-encoding.mjs --check    exit 1 if any file is invalid UTF-8 or needs repair
//
// The repair is conservative: a segment is only replaced when re-encoding it as
// Windows-1252 and decoding the bytes as UTF-8 succeeds and clearly reduces the number of
// garbled sequences. Clean UTF-8 text is left untouched.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const argv = new Set(process.argv.slice(2));
const write = argv.has("--write");
const check = argv.has("--check");

const exts = new Set([
  ".md", ".markdown", ".html", ".htm", ".css", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs",
  ".json", ".yml", ".yaml", ".toml", ".rs", ".txt", ".svg", ".xml",
]);
const skipDirs = new Set(["node_modules", "dist", "dist-release", "release", "target", "portable", ".git", ".idea", ".vscode"]);
const skipFiles = new Set(["package-lock.json", "Cargo.lock"]);

// Windows-1252 characters for bytes 0x80-0x9F (undefined bytes map to the C1 control of the same value).
const CP1252_HIGH = {
  0x80: 0x20ac, 0x82: 0x201a, 0x83: 0x0192, 0x84: 0x201e, 0x85: 0x2026, 0x86: 0x2020,
  0x87: 0x2021, 0x88: 0x02c6, 0x89: 0x2030, 0x8a: 0x0160, 0x8b: 0x2039, 0x8c: 0x0152,
  0x8e: 0x017d, 0x91: 0x2018, 0x92: 0x2019, 0x93: 0x201c, 0x94: 0x201d, 0x95: 0x2022,
  0x96: 0x2013, 0x97: 0x2014, 0x98: 0x02dc, 0x99: 0x2122, 0x9a: 0x0161, 0x9b: 0x203a,
  0x9c: 0x0153, 0x9e: 0x017e, 0x9f: 0x0178,
};
const TO_BYTE = new Map();
for (let b = 0; b < 256; b++) {
  const cp = b >= 0x80 && b <= 0x9f ? (CP1252_HIGH[b] ?? b) : b;
  TO_BYTE.set(cp, b);
}

const decoder = new TextDecoder("utf-8", { fatal: true });

/** Encode a string as Windows-1252 bytes, or return null if it contains characters outside that set. */
function encodeCp1252(str) {
  const bytes = [];
  for (const ch of str) {
    const b = TO_BYTE.get(ch.codePointAt(0));
    if (b === undefined) return null;
    bytes.push(b);
  }
  return Uint8Array.from(bytes);
}

function decodeUtf8(bytes) {
  try {
    return decoder.decode(bytes);
  } catch {
    return null;
  }
}

// Characters Windows-1252 uses for bytes 0x80-0xFF (including C1 controls for undefined bytes).
const CP_HIGH = "\\u0080-\\u00ff\\u0152\\u0153\\u0160\\u0161\\u0178\\u017d\\u017e\\u0192\\u02c6\\u02dc\\u2013\\u2014\\u2018-\\u201e\\u2020-\\u2022\\u2026\\u2030\\u2039\\u203a\\u20ac\\u2122";

/** Heuristic count of classic UTF-8-read-as-Windows-1252 artifacts. */
function mojibakeScore(str) {
  let score = 0;
  // A UTF-8 lead byte (2, 3 or 4-byte sequence) misread as a Windows-1252 character, followed by
  // one or more continuation bytes misread the same way.
  score += (str.match(new RegExp(`[\\u00c2\\u00c3\\u00e2\\u00f0][${CP_HIGH}]`, "g")) || []).length * 3;
  score += (str.match(/[\u0080-\u009f]/g) || []).length * 2;
  return score;
}

function tryRepairSegment(segment) {
  if (!segment || mojibakeScore(segment) === 0) return null;
  const bytes = encodeCp1252(segment);
  if (!bytes) return null;
  const decoded = decodeUtf8(bytes);
  if (decoded === null || decoded === segment) return null;
  return mojibakeScore(decoded) < mojibakeScore(segment) ? decoded : null;
}

function repairLine(line) {
  if (mojibakeScore(line) === 0) return line;
  const whole = tryRepairSegment(line);
  if (whole !== null) return whole;

  // Mixed line (for example real emoji alongside garbled text): repair runs of Windows-1252
  // characters individually and keep characters that are not representable there.
  let out = "";
  let run = "";
  const flush = () => {
    if (run) {
      out += tryRepairSegment(run) ?? run;
      run = "";
    }
  };
  for (const ch of line) {
    if (TO_BYTE.has(ch.codePointAt(0))) {
      run += ch;
    } else {
      flush();
      out += ch;
    }
  }
  flush();
  return out;
}

function repairText(text) {
  const parts = text.split(/(\r\n|\n|\r)/);
  let changed = false;
  for (let i = 0; i < parts.length; i += 2) {
    const fixed = repairLine(parts[i]);
    if (fixed !== parts[i]) {
      parts[i] = fixed;
      changed = true;
    }
  }
  return { text: parts.join(""), changed };
}

function walk(dir, files) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      if (!skipDirs.has(entry.name)) walk(path.join(dir, entry.name), files);
    } else if (entry.isFile() && !skipFiles.has(entry.name) && exts.has(path.extname(entry.name).toLowerCase())) {
      files.push(path.join(dir, entry.name));
    }
  }
}

const files = [];
walk(root, files);
files.sort();

let invalid = 0;
let repairable = 0;
let written = 0;
let suspicious = 0;

for (const file of files) {
  const rel = path.relative(root, file) || path.basename(file);
  const buf = fs.readFileSync(file);
  let text;
  try {
    text = decoder.decode(buf);
  } catch {
    invalid++;
    console.error(`invalid UTF-8: ${rel}`);
    continue;
  }
  const result = repairText(text);
  if (result.changed) {
    repairable++;
    if (write) {
      fs.writeFileSync(file, result.text, "utf8");
      written++;
      console.log(`repaired: ${rel}`);
      if (mojibakeScore(result.text) > 0) console.warn(`  still suspicious after repair: ${rel}`);
    } else {
      console.log(`needs repair: ${rel}`);
    }
  } else if (mojibakeScore(text) > 0) {
    suspicious++;
    console.warn(`suspicious characters (not auto-repairable): ${rel}`);
  }
}

console.log(
  `fix-encoding: scanned ${files.length} files; invalid UTF-8: ${invalid}; ` +
    `${write ? `repaired: ${written}` : `needs repair: ${repairable}`}; still suspicious: ${suspicious}`,
);

const failed = invalid > 0 || suspicious > 0 || (!write && repairable > 0);
if (check && failed) process.exit(1);
if (write && (invalid > 0 || suspicious > 0)) process.exit(1);
