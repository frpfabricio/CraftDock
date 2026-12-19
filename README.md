# CraftDock

<img src="site/logo-orange.png" width="104" align="right" alt="CraftDock logo" />

[![Build](https://github.com/frpfabricio/CraftDock/actions/workflows/build.yml/badge.svg)](https://github.com/frpfabricio/CraftDock/actions/workflows/build.yml)
[![Latest release](https://img.shields.io/github/v/release/frpfabricio/CraftDock)](https://github.com/frpfabricio/CraftDock/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Website](https://img.shields.io/badge/website-GitHub%20Pages-ef5a16.svg)](https://frpfabricio.github.io/CraftDock/)

A lightweight desktop manager for local Minecraft servers on Windows.
Built with **Tauri 2** (Rust backend) and **React + TypeScript + Vite** (frontend). The app is small (portable exe under 8 MB, installer around 3 MB), starts fast and needs **no admin rights**.

![CraftDock main window](site/screenshots/server-panel.png)

## Download

Get the latest version from [GitHub Releases](https://github.com/frpfabricio/CraftDock/releases/latest):

| File | Description |
| --- | --- |
| `CraftDock_<version>_x64-setup.exe` | **Recommended.** Per-user Windows installer (NSIS) with Portuguese/English language selection. Installs or updates WebView2 automatically when missing. |
| `CraftDock_<version>_x64-portable.zip` | Portable build: extract `CraftDock.exe` **and** `WebView2Loader.dll` together and run `CraftDock.exe`. |
| `SHA256SUMS.txt` | SHA-256 checksums for the files above. |
| `latest.json` + `*.sig` | Tauri updater manifest and signature used by installed apps. |
| `craftdock.spdx.json` | Software bill of materials (SBOM). |

Requirements: Windows 10 or 11 (64-bit), WebView2 runtime (preinstalled on current Windows; the installer can fetch it), and an internet connection to download server/plugin/mod/Java files. Java is **not** required system-wide: CraftDock can download a portable Eclipse Temurin 21 into its data folder, or use Java 21 on your `PATH` / a custom path.

> Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft. See [Legal and trademark notice](#legal-and-trademark-notice).

## Features

- **Server types**: create, download and run **Paper**, **Purpur**, **Fabric**, **Forge** and **NeoForge**, with automatic version lists and installers per type (official installers for Fabric/Forge/NeoForge, portable Java 8/17/21 / Temurin option). Paper and Purpur use plugins (`plugins/`); Fabric, Forge and NeoForge use mods (`mods/`).
- **Import and export**: import an existing server from a folder (auto-detects type, name and Minecraft version; keeps existing settings from `meta.json`) or from a `.zip` backup, and export any server as a ZIP to Downloads or a chosen folder.
- **Content**: install plugins from Modrinth or Hangar on Paper/Purpur servers, and server-compatible mods from Modrinth on Fabric/Forge/NeoForge servers (filtered by loader and Minecraft version). Upload `.jar` files (or drag-and-drop), enable/disable, bulk actions, update checks, one-click updates, update-all, backup before update, rollback to the previous version, view changelog and open the config folder. Downloads verify the checksums published by the source (SHA-512 for Modrinth, SHA-256 for Hangar).
- **Players**: see who is online, kick/ban/unban, ban by name, ban/unban IP addresses, whitelist management (single or bulk add/remove), operator levels, join history from the world files and per-player statistics (hours played, deaths, mob and player kills, last seen).
- **Files**: browse the server folder, edit text files in a built-in editor (with automatic `.bak` and "Revert last edit"), upload files/folders by drag-and-drop, rename, move, download to PC, download folder as ZIP, extract `.zip`/`.tar`/`.tar.gz`, global search and delete.
- **Worlds**: inspect worlds, open their folders, delete them safely.
- **Backups**: full zipped backups (pauses saving while the server is running), verify integrity, restore and delete; scheduled automatic backups with configurable retention and low-disk-space warnings.
- **Console**: live log with level filters and search, command history and Tab autocomplete, copy/save/clear, old log files, send commands.
- **Share**: local/LAN/public addresses with one-click copy, a public IP lookup and export of modded servers as a `.mrpack` modpack so friends can install the same mods in the Modrinth App or Prism Launcher.
- **Settings**: the gear button at the bottom-left corner opens **App settings** (Language, Notifications and tray, Java and memory defaults, Updates, Diagnostics), while the gear in a server's header opens **Server settings** (General with server icon, Version, Java and memory, Network, Automation, Gameplay with world seed, Players with MOTD color preview).
- **Dashboard**: a **Dashboard** button at the top of the left panel shows all servers at a glance (status, players, RAM/CPU, backups, last problem) with on-demand update checks for each server.
- **Java and memory**: a Modrinth-style page with a memory slider + numeric box that snaps to multiples of 512 MB and a Valid/Invalid indicator for the Java path with a Detect button. **App settings → Java and memory** defines the global defaults (memory, Java path, JVM flags with Aikar's preset, portable Java 8, 17 and 21 downloads) and can be reset to defaults; each server can override memory, Java path and JVM flags and has a **Reset to app defaults** button. CraftDock automatically uses the right Java for each Minecraft version (8, 17 or 21).
- **Server settings details**: version switching with backup, port (with in-use check and free port suggestion), online mode, gameplay and player options, EULA, and **Automation** (automatic backups, scheduled restarts/stops with in-game warnings, crash detection and optional auto-restart).
- **Languages**: English and Portuguese (Brazil), switchable in App settings → Language and saved in the global config.
- **Updates**: **App settings → Updates** checks GitHub Releases for a newer version, shows release notes and download progress, verifies the update signature and installs/restarts. Updates are only checked when you click the button.
- **First-run onboarding**: when no servers exist, the home screen shows a checklist with Java status/setup, default memory and create/import actions.
- **Crash diagnosis and updates**: when a server exits unexpectedly, CraftDock reads the log/crash report, shows a plain-language diagnosis with the likely culprit and advice (and can send a Windows notification), and can check/download the latest build of the server software with a backup first. The Content tab also has a mod/plugin check for common problems (wrong loader, missing dependencies, client-only mods, duplicates).
- **Diagnostics**: built-in recent activity/error log viewer (App settings → Diagnostics) with **Copy diagnostics** (app version, Java info, log path and recent lines) and a button to open the logs folder, handy when asking for help. Nothing is uploaded automatically.
- **Tray and notifications**: optional Windows notifications and close-to-tray behavior (when no server is running) can be toggled in **App settings → Notifications and tray**.
- **Discord Rich Presence** (optional, off by default): **App settings → Discord** shows how many servers are running and how many players are online on your Discord profile. It only uses the Discord app already open on your PC and never shares server names, player names, IP addresses or paths.
- **Explicit EULA**: creating a server requires ticking the Mojang EULA checkbox yourself; CraftDock never includes Minecraft files and only downloads from official sources.
- **Monitoring and safety**: live RAM/CPU stats and optional Windows notifications (server ready, crash diagnosis, scheduled actions), orphan Java process detection with force stop, single-instance app, path traversal/SSRF/size guards on downloads, uploads and ZIP extraction.

## Screenshots

| First run | New server |
| --- | --- |
| ![Onboarding](site/screenshots/onboarding.png) | ![New server](site/screenshots/new-server.png) |
| **App settings** | **Updates, license and privacy** |
| ![App settings](site/screenshots/app-settings.png) | ![Updates](site/screenshots/updates.png) |

## Data location

Everything is stored in `%APPDATA%\.craftdock` (same layout as the previous version, so existing servers, worlds and backups are picked up automatically):

```
%APPDATA%\.craftdock\
  Servers\<name>\      meta.json, server.jar / libraries, plugins\ or mods\, world files, ...
  Backups\<name>\      backup .zip files
  AutoBackups\<name>\  automatic backups
  config.json          global settings (Java path, JVM flags, default memory, interface language)
  logs\                diagnostics log
  java\                optional portable Temurin JDK 21
  pids\<name>.pid      running server PIDs (used to detect/stop orphan Java processes)
```

Set the `CRAFTDOCK_HOME` environment variable to use a different folder (handy for tests).

### Uninstall and removing your data

Uninstall CraftDock from **Settings → Apps → Installed apps** (or the Start menu shortcut). The uninstaller removes the app but **keeps** `%APPDATA%\.craftdock` so your servers and backups are not lost. To delete everything, close CraftDock and remove that folder manually; backups you exported elsewhere are not touched.

## Privacy and security

- CraftDock runs locally. There is **no telemetry, analytics, crash reporting or advertising**, and no automatic phone-home.
- Network requests happen only when you download/search/check something, directly to the official services listed in [PRIVACY.md](PRIVACY.md) (PaperMC, Purpur, Fabric, Forge, NeoForge, Modrinth, Hangar, Eclipse Adoptium, GitHub, Mojang, ipify). Every request sends an identifiable User-Agent: `CraftDock/<version> (local Minecraft server manager; <repo URL>)`.
- Update packages are verified with the updater public key embedded in the app before installation.
- To report a vulnerability privately, follow [SECURITY.md](SECURITY.md). Do not paste private server data or logs in public issues; use **Copy diagnostics** and review the text first.

### Verifying downloads

- Compare the SHA-256 of downloaded files with `SHA256SUMS.txt` in the release:
  ```powershell
  Get-FileHash .\CraftDock_1.0.0_x64-setup.exe -Algorithm SHA256
  ```
- Installer and portable ZIP have GitHub build provenance attestations (see the release workflow):
  ```powershell
  gh attestation verify .\CraftDock_1.0.0_x64-setup.exe -R frpfabricio/CraftDock
  ```
- Windows SmartScreen may warn about unknown publishers until code signing is added; the checksums, updater signature and provenance attestations let you verify the files independently.

## Build from source

Requirements: Windows 10/11, Node.js 20+ (Node.js 22+ for the end-to-end test), Rust stable (MSVC toolchain recommended on Windows, `rustfmt` and `clippy`), WebView2 runtime and Java 21 on `PATH` to actually run servers.

```powershell
npm install
npm run tauri dev        # hot-reload development app
npm run build            # type-check + build the frontend only
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --release --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
cargo test --release --manifest-path src-tauri/Cargo.toml
npm run tauri build      # release build + NSIS installer
npm run test:e2e         # end-to-end smoke test against release/CraftDock.exe
```

`npm run test:e2e` launches the built app with a temporary `CRAFTDOCK_HOME`, talks to the WebView2 through the DevTools protocol and exercises the backend commands and UI (server types, folder/ZIP import, export, ZIP-slip rejection, modded server creation and mods folder, language switch and persistence, diagnostics log, app/server settings, Java/memory defaults and overrides, updates/legal page and modals). Point it at another build with `CRAFTDOCK_E2E_EXE=path\to\CraftDock.exe` and keep the temp folder with `CRAFTDOCK_E2E_KEEP=1`. Close any running CraftDock first (single-instance app).

The installer is written to `src-tauri/target/release/bundle/nsis/` and the executables to `src-tauri/target/release/`. The release profile is tuned for size (`opt-level = "s"`, LTO, `panic = "abort"`, stripped symbols), so the installer stays around 3 MB.

The portable build is a folder with `CraftDock.exe` **and** `WebView2Loader.dll` side by side (Windows needs that DLL to start the app). Copy both files together; the NSIS installer bundles the DLL automatically. Prebuilt files for the current version are in `release/` (ignored by git).

> On machines without admin rights a long path with spaces or accents can break the native linker. Building from a short ASCII path (for example `C:\cd\craftdock`) avoids that.

### Signed updates and releases

Public releases are produced by `.github/workflows/release.yml` on version tags (`v*`) using `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` repository secrets and `--config src-tauri/tauri.release.conf.json`, which enables updater artifacts (`createUpdaterArtifacts`). See [docs/RELEASE.md](docs/RELEASE.md) for the complete checklist (replace `frpfabricio`, secrets, local signed build, VM tests, checksums, Winget, deferred Authenticode code signing).

## Continuous integration

- `.github/workflows/build.yml` – pushes to `main`/`master`, pull requests and manual dispatch: `npm ci`, `npm audit --audit-level=high`, `cargo audit`, `cargo fmt --check`, `cargo clippy -- -D warnings`, frontend build, `cargo test --release`, `npm run tauri build` and the end-to-end smoke test.
- `.github/workflows/release.yml` – tags `v*` or manual dispatch: tests, signed release build with updater artifacts, GitHub Release (installer, `.sig`, portable ZIP, `latest.json`, `SHA256SUMS.txt`, SBOM), build provenance attestations and end-to-end test.
- `.github/workflows/pages.yml` – deploys the static website in `site/` to GitHub Pages.
- Dependabot (`.github/dependabot.yml`) keeps npm, Cargo and GitHub Actions dependencies updated.

## Legal and trademark notice

CraftDock is free and open-source software released under the [MIT License](LICENSE). It is **not** an official Minecraft product and is **not approved by or associated with Mojang or Microsoft**. Minecraft is a trademark of Mojang Synergies AB. Paper, Purpur, Fabric, Forge, NeoForge, Modrinth, Hangar, Eclipse Temurin and all other names are trademarks of their respective owners.

CraftDock does not include Minecraft, Java, server software, plugins or mods. When you create a server, CraftDock downloads the files you choose from their official sources, and you are responsible for accepting the [Minecraft EULA](https://aka.ms/MinecraftEULA). You are also responsible for following the terms of the server software, plugins, mods and services you download.

See [PRIVACY.md](PRIVACY.md) for what is stored locally and which services are contacted, and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for the licenses of the libraries CraftDock uses.

## Contributing

Contributions are welcome! Read [CONTRIBUTING.md](CONTRIBUTING.md), open an issue to discuss larger changes, and follow [SECURITY.md](SECURITY.md) for vulnerabilities. Release notes are in [CHANGELOG.md](CHANGELOG.md).

## Project layout

```
src/                      React frontend
  App.tsx                 shell: server list, onboarding, polling, modals wiring, close confirmation, dashboard toggle
  Dashboard.tsx           all-servers overview with totals and on-demand update checks
  ServerPanel.tsx         server header + tabs
  tabs/                   Content, Browse, Players, Files, Worlds, Backups, Console, Share
  NewServerModal.tsx      "New server" window (server type + version list, explicit EULA)
  ImportServerModal.tsx   "Import server" window (folder or ZIP)
  AppSettingsModal.tsx    "App settings" window (Language, Notifications and tray, Java and memory, Updates, Diagnostics)
  SettingsModal.tsx       "Server settings" window (server pages, server icon, MOTD preview, world seed, per-server Java/memory overrides)
  JavaMemory.tsx          shared snapping memory slider, Java path field with validate/detect, JVM flags editor
  UpdatesPanel.tsx        updater UI, release links and legal/privacy notice
  DiagnosticsPanel.tsx    recent activity/error log viewer + Copy diagnostics
  links.ts                public project URLs (replace frpfabricio)
  EditorModal.tsx         text file editor
  i18n.tsx                language context, translation helper and locale sync
  locales/                pt-BR dictionaries (core, settings, content, tabs)
  api.ts                  Tauri invoke wrapper (api command + raw uploads)
  ui.tsx                  toasts, modal stack, confirm/prompt dialogs, menus, shared controls
  styles.css              theme (light/dark, accent #ef5a16)
src-tauri/                Rust backend
  tauri.conf.json         app config, bundle metadata, NSIS, updater endpoint/public key
  tauri.release.conf.json release-only override enabling updater artifacts
  capabilities/           Tauri permissions (core, clipboard, updater, process)
  Cargo.toml              Rust dependencies, license and repository metadata
  src/lib.rs              Tauri commands and API dispatch
  src/core.rs             paths, locks, processes, scheduler/monitor, notices, HTTP transport
  src/server.rs           server lifecycle, version change, properties, stats
  src/servertypes.rs      server types, version sources, installers and launch plans
  src/import.rs           folder/ZIP import and server export
  src/java.rs             Java resolution per Minecraft version, portable JDK 8/17/21 install, JVM flags, validation/detection
  src/plugins.rs          Modrinth/Hangar clients, install to mods/ or plugins/, updates, backups/rollback
  src/modcheck.rs         mod/plugin health check (wrong loader, missing dependencies, client-only mods, duplicates)
  src/mrpack.rs           .mrpack modpack export for friends
  src/customize.rs        server icon validation/save
  src/players.rs          online players, kick/ban, IP bans, whitelist, operators, history, stats, share info
  src/backup.rs           zip backups, verify, auto-backups/retention, restore
  src/files.rs            file browser/editor, upload, rename/move, extract, search, download/export, worlds
  src/net.rs              HTTP transport with SSRF / redirect / size guards and checksum verification
  src/proc.rs             child process handling and log capture
  src/monitor.rs          background scheduler/monitor (auto-backup, restarts/stops, crash detection, notifications)
  src/presence.rs         optional Discord Rich Presence (own worker thread, generic status only)
  src/crash.rs            crash diagnosis from latest.log and crash reports
  src/update_assist.rs    checks and installs newer server software builds
  src/dashboard.rs        all-servers overview and player statistics from world saves
  src/win.rs              Windows job object (kill Java with the app), single instance, focus window, RAM
  src/util.rs             shared helpers, User-Agent, URL allowlist regexes, timing regexes
  src/tests.rs            backend integration tests (temp dirs, mock transport, fake java)
scripts/                  E2E test, notice generator, checksums, Winget manifests, screenshots
site/                     Static website (GitHub Pages)
docs/                     Release guide and maintainer notes
packaging/winget/         Winget manifest templates
.github/                  CI/release/pages workflows, issue templates, PR template, Dependabot
release/                  Local ready-to-run build output (ignored by git)
```
