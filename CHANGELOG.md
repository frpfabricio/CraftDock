# Changelog

All notable changes to CraftDock are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.5.0] - 2026-12-21

### Added

- A Server Hub with server status, player and backup summaries, recent notices, update availability and guided start/setup actions.
- A server overview with quick actions and a six-step setup checklist, plus server tabs grouped by topic.
- Simple and advanced interface modes, rounded card-based settings navigation, and a persistent activity center with a 200-entry history.

## [1.4.0] - 2026-12-21

### Added

- A seven-day Trash with restore and permanent-delete actions for servers, worlds and backups; safe mode for diagnosing mod/plugin issues; and temporary backup-restore testing.
- Automatic safety backups before risky server, world, mod/plugin and pack changes, with a five-backup retention limit for `before-*` backups.
- In-app notices for low disk space and automatic-backup results, plus light/dark/system themes and adjustable interface scaling.
- Strict Minecraft-version and server-type compatibility checks for Modrinth mods/plugins and Paper/Purpur-only Hangar plugins.

## [1.3.0] - 2026-12-20

### Added

- Vanilla and Quilt server types, exact mod/plugin versions and release channels, required dependency previews, and pinned mods/plugins excluded from bulk updates.
- World gameplay controls for gamerules, difficulty, hardcore, world type and structures; world imports, dimension removal and per-world size details.
- Datapack and resource-pack management, including resource-pack sharing settings.
- Server duplication with optional worlds and mods/plugins, plus server-list search, favorites and sorting.
- Server usage history with RAM, CPU and player charts, and configurable RAM alerts.
- In-app update notices that link to releases without downloading or installing automatically.

## [1.2.0] - 2026-12-19

### Added

- Optional Discord Rich Presence (**App settings → Discord**, off by default): shows how many servers are running and how many players are online through the local Discord app. Only generic counts are shared; server names, player names, IPs and paths never are.

## [1.1.0] - 2026-12-19

### Added

- Mod and plugin health checks for invalid files, client-only mods, missing dependencies, loader mismatches and duplicates.
- Modrinth `.mrpack` export for sharing modpacks, including manual mods as overrides when they cannot be resolved through Modrinth.
- Server customization with a 64×64 icon, world seed configuration and Minecraft-colored MOTD preview.
- Windows notifications and system-tray controls, including an option to keep CraftDock in the tray when closing the window.
- Automatic Java selection by Minecraft version and portable Eclipse Temurin downloads for Java 8, 17 and 21.
- Server crash diagnosis using recent logs and crash reports, with suggested causes and remediation.
- Server update checks and assisted updates with automatic pre-update backups.
- A dashboard with server, player and backup summaries, plus per-server status and shortcuts.
- Player statistics for play time, deaths, creature/player kills, online state and last login.

### Changed

- Removed periodic TPS polling and TPS/MSPT indicators to prevent unsupported commands from polluting server consoles and logs.
- Made the console fill the available panel height and follow window resizing; the focus-mode control now toggles between expand and collapse.

## [Unreleased]

### Added

- Application updater (**App settings → Updates**): checks GitHub Releases for signed updates, shows release notes and download progress, verifies the update signature and installs/restarts.
- Legal and privacy pages: MIT `LICENSE`, `PRIVACY.md`, `THIRD-PARTY-NOTICES.md`, in-app license/privacy/notices links and Minecraft trademark disclaimers.
- Onboarding checklist on the home screen when no servers exist: Java status and setup shortcut, default memory summary, and create/import actions.
- **Copy diagnostics** button that copies app version, Java information, log path and recent log lines to the clipboard.
- Public project documentation: rewritten README, `CONTRIBUTING.md`, `SECURITY.md`, release guide, issue/PR templates, Dependabot, changelog.
- Static website in `site/` with a GitHub Pages workflow.
- Winget manifest templates and generator script (`packaging/winget/`, `scripts/winget-manifest.mjs`).
- CI: `cargo audit` and `npm audit`, release workflow with updater signatures, `latest.json`, portable ZIP, `SHA256SUMS.txt`, SBOM and build provenance attestations.

### Changed

- App identifier changed from `com.craftdock.app` to `com.craftdock.desktop`.
- Windows installer now installs for the current user (`currentUser`), offers a language selector (Portuguese/English) and explicitly downloads the WebView2 bootstrapper when needed.
- Installer metadata improved (publisher, copyright, descriptions, category).
- Remote API User-Agent now identifies CraftDock with its version and repository (`CraftDock/<version> (...)`).
- The **New server** dialog no longer pre-checks the Mojang EULA; the user must accept it explicitly before creating a server.
- External link allowlist now includes the project's GitHub pages (releases, license, privacy, issues, security) so the new in-app links work.
- Network tests and docs updated for the new identifier and updater.

### Security

- Update packages are verified with the Tauri updater public key before installation.
- New `updater` and `process` Tauri capabilities scoped to the main window only.

## [1.0.0] - 2026-12-18

First public-ready release.

### Added

- Local Minecraft server manager for Windows built with Tauri 2, Rust and React/TypeScript/Vite.
- Create, download and run **Paper**, **Purpur**, **Fabric**, **Forge** and **NeoForge** servers with automatic version lists and no admin rights.
- Import existing servers from a folder or ZIP backup; export any server as ZIP.
- Plugins from **Modrinth** and **Hangar** for Paper/Purpur; mods from **Modrinth** for Fabric/Forge/NeoForge, with loader/version filtering, upload, enable/disable, update checks, one-click updates, rollback and changelog.
- Players tab: online players, kick/ban/unban, IP bans, whitelist management, operators and join history.
- Files tab: browse, edit text files with automatic backups, upload, rename/move, download, ZIP extraction, global search and delete.
- Worlds tab: inspect, open and delete worlds.
- Backups tab: full ZIP backups, integrity verification, restore, automatic backups with retention and low-disk warnings.
- Console tab: live log with filters/search, command history, Tab completion and server commands.
- Share tab: LAN/public addresses and public IP lookup.
- Server settings: version switching with backup, port check, online mode, gameplay/player options, EULA and automation (scheduled restarts/stops with warnings, crash auto-restart).
- App settings: interface language (English / Portuguese Brazil), Java and memory defaults with a 512 MB snapping memory slider, Java path validation/detection, JVM flags with Aikar preset and portable Eclipse Temurin 21 download.
- Per-server Java path, JVM flags and memory overrides with **Reset to app defaults**.
- Built-in diagnostics log viewer and single-instance app with orphan Java process detection.
- Automated backend tests and an end-to-end CDP smoke test.
