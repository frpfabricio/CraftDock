# Security Policy

## Supported versions

Only the latest CraftDock release receives security fixes. Please update through **App settings → Updates** or the latest GitHub Release.

## Reporting a vulnerability

Please **do not** open a public issue for security problems, and never include private information (server worlds, player data, logs with personal paths, tokens or keys) in a public issue.

Use GitHub's private vulnerability reporting:

1. Go to the repository's **Security** tab.
2. Click **Report a vulnerability**.
3. Describe the problem, the CraftDock version (shown in **App settings**), steps to reproduce and the impact.

If private reporting is not enabled, open a minimal issue asking the maintainer to enable it or to provide a private contact channel, without any sensitive details.

You can expect an initial response within a few days. Please give the maintainer a reasonable time to release a fix before publishing details.

## Scope

CraftDock is a local desktop app. In scope are issues such as:

- Path traversal, arbitrary file write/delete or unsafe ZIP extraction through imports, uploads, backups or the file editor.
- Server-side request forgery or unsafe download handling (redirects, private IPs, unbounded sizes) in the Rust backend.
- Bypassing the `open-url` allowlist or Tauri capability permissions.
- Update signature verification or update feed trust issues.
- Leaking or executing untrusted content from plugins, mods, server logs or shared files in the UI.
- Command injection when launching Java or server processes.

Out of scope: vulnerabilities in Minecraft, Java, Paper/Purpur/Fabric/Forge/NeoForge, plugins or mods themselves (report those to their own projects), and issues that require an attacker to already control your Windows account or `%APPDATA%\.craftdock`.

## Security measures in CraftDock

- Downloads use a dedicated HTTP transport with size limits, timeouts, redirect checks and blocking of private/loopback/link-local addresses.
- ZIP imports/extractions reject absolute paths, `..` segments, symlinks and oversized/too-many entries.
- Server/plugin/mod names and file paths are validated before touching the filesystem.
- External links use an allowlist in the backend (`open-url` command).
- Plugins, mods, server software and Java are verified against published checksums when the source provides them; update packages are verified with the Tauri updater public key.
- The Tauri app uses a strict Content Security Policy and minimal capability permissions.
- Code dependencies are audited in CI (`cargo audit` and `npm audit`).
