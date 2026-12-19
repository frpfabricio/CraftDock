# Privacy Policy

_Last updated: 2026-12-19_

CraftDock is a **local** Windows application. It does not have user accounts, analytics, telemetry, crash reporting or advertising, and it does not send your servers, files, logs, settings or personal data to CraftDock's authors.

## What is stored on your PC

Everything CraftDock knows lives in `%APPDATA%\.craftdock` (or the folder set in the `CRAFTDOCK_HOME` environment variable):

- `Servers\` – your Minecraft server folders, worlds, plugins or mods and each `meta.json`.
- `Backups\` and `AutoBackups\` – your backup ZIP files.
- `config.json` – app settings (language, default memory, Java path, JVM flags, notification/tray and Discord options).
- `logs\` – the diagnostics log shown in **App settings → Diagnostics**.
- `java\` – the optional portable Eclipse Temurin JDK 21 you choose to download.
- `pids\` – process IDs of running servers.

CraftDock only reads and writes these files on your machine. Diagnostics are only copied to the clipboard when **you** press **Copy diagnostics** and are never uploaded automatically.

## Network connections

CraftDock only connects to the internet when you ask it to download, search or check something. The requests go directly to these third-party services (subject to their own privacy policies), with a User-Agent that identifies CraftDock and its version:

| When | Service | Purpose |
| --- | --- | --- |
| Create/update a server or list Minecraft versions | PaperMC (`fill.papermc.io`, `api.papermc.io`), Purpur (`api.purpurmc.org`), Fabric (`meta.fabricmc.net`, `maven.fabricmc.net`), Forge (`files.minecraftforge.net`, `maven.minecraftforge.net`), NeoForge (`maven.neoforged.net`) | Version lists and official server/installer downloads |
| Install or update plugins | Modrinth (`api.modrinth.com`, `cdn.modrinth.com`), Hangar (`hangar.papermc.io` and its download hosts) | Search, metadata, checksums and JAR downloads for Paper/Purpur |
| Install or update mods | Modrinth (`api.modrinth.com`, `cdn.modrinth.com`) | Search, metadata, checksums and JAR downloads for Fabric/Forge/NeoForge |
| Download portable Java 21 | Eclipse Adoptium (`api.adoptium.net` and its release download hosts) | Temurin JDK 21 download and SHA-256 checksum |
| Check for CraftDock updates (**App settings → Updates**) | GitHub (`github.com`, `objects.githubusercontent.com`) | Checks the public release feed and downloads a newer signed installer when you choose to install it |
| Open documentation, EULA, license or issue pages | GitHub, `aka.ms` (opens in your default browser) | Opens the page you clicked |
| Whitelist/operator player lookup (`api.mojang.com`, when a username is added) | Mojang | Resolves a Minecraft username to a UUID |
| Public IP button in the Share tab (`api.ipify.org`, only when you click it) | ipify | Shows your public IP address and connection address |

Downloaded files are checked against the checksums published by the service when available (SHA-256 for Paper, Purpur, Temurin and Hangar; SHA-512 for Modrinth). The Tauri updater verifies the cryptographic signature of update packages before installing them.

## Discord Rich Presence (optional)

Rich Presence is **off by default**. If you turn it on in **App settings → Discord**, CraftDock connects to the Discord app that is already running on your PC (through a local pipe/socket, not over the internet) and asks it to show a status such as "2 servers running · 5 players online" with a timer. The Discord app then displays that status on your profile and sends it to Discord, which handles it under [Discord's privacy policy](https://discord.com/privacy).

- Only the number of running servers and the number of online players is shared, plus how long they have been running.
- Server names, world names, player names, IP addresses, file paths and logs are never included.
- If Discord is not running, nothing is sent anywhere; CraftDock just retries quietly.
- Turning the option off, or closing CraftDock, removes the status right away.

## What is never collected

- No analytics, usage statistics, telemetry or crash reports.
- No access to files outside CraftDock's folders and the server folders you choose in CraftDock.
- No background network traffic: there is no automatic phone-home. Update checks only run when you press the button in **App settings → Updates**. (The only exception is the optional Discord Rich Presence above, which is off unless you enable it and is shown through your own Discord app.)

## Your choices

- Delete `%APPDATA%\.craftdock` to remove all CraftDock data, or uninstall CraftDock and remove that folder manually.
- Block network access with your firewall; the app works offline for already-downloaded servers.
- Review what **Copy diagnostics** puts on the clipboard before sharing it publicly.

## Contact

Questions or requests about this policy can be opened as an issue at <https://github.com/frpfabricio/CraftDock/issues> or reported privately as described in [SECURITY.md](SECURITY.md).
