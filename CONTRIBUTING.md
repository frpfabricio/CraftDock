# Contributing to CraftDock

Thanks for your interest in improving CraftDock! Issues and pull requests are welcome.

## Before you start

- Open an issue to discuss larger changes or new features before writing a lot of code.
- For security problems, follow [SECURITY.md](SECURITY.md) instead of opening a public issue.
- By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).

## Development setup

Requirements:

- Windows 10 or 11
- Node.js 20+ (Node.js 22+ to run the end-to-end test)
- Rust stable with the MSVC toolchain (on this machine it may also be built with the GNU toolchain), `rustfmt` and `clippy`
- WebView2 runtime (preinstalled on Windows 10/11)
- Java 21 on `PATH` to actually start servers

```powershell
npm install
npm run tauri dev        # run the app with hot reload
npm run build            # type-check + build the frontend only
npm run test:e2e         # end-to-end smoke test (uses a temporary CRAFTDOCK_HOME)
```

> Keep the repository in a short ASCII path without spaces (for example `C:\cd\craftdock`). Long paths with spaces or accents can break the native linker on machines without admin rights.

## Checks before opening a pull request

Run the same checks as CI:

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --release --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --release
npm run build
npm run tauri build
npm run test:e2e
```

The E2E test launches `release/CraftDock.exe` (or the path in `CRAFTDOCK_E2E_EXE`) using a temporary `CRAFTDOCK_HOME`, so it never touches your real servers.

## Project guidelines

- **UI and backend errors are in English**; Brazilian Portuguese translations live in `src/locales/*.ts`. Every new user-facing string must be added to the English source and to the matching `pt-BR` dictionary.
- Keep the visual style: accent `#ef5a16`, light/dark via `prefers-color-scheme`, Modrinth-style settings modals, existing CSS variables.
- Preserve the `%APPDATA%\.craftdock` data layout (`Servers`, `Backups`, `AutoBackups`, `meta.json`, `config.json`) and `CRAFTDOCK_HOME` compatibility. New fields in `meta.json` / `config.json` must be optional with sensible defaults so old data keeps loading.
- No admin rights required. Store app data under `%APPDATA%\.craftdock`.
- Do not add telemetry, analytics or automatic network calls.
- `server_type` is limited to `paper`, `purpur`, `fabric`, `forge`, `neoforge`. Paper/Purpur use `plugins/`; Fabric/Forge/NeoForge use `mods/`. Modded servers only use Modrinth; Paper/Purpur support Modrinth and Hangar.
- Validate everything coming from the network or the renderer: names/IDs, paths, sizes and checksums. Any new download must go through the existing transport and verify checksums when the source provides them.
- Any new external link opened from the UI must be added to the backend allowlist in `src-tauri/src/util.rs` / `is_allowed_link` and covered by a test.
- Add backend tests in `src-tauri/src/tests.rs` for new behaviour and extend `scripts/e2e-smoke.mjs` for UI changes when practical.
- Update `CHANGELOG.md` under `Unreleased` for user-visible changes.

## Repository layout

See the **Project layout** section in [README.md](README.md). Frontend code is in `src/`, Rust backend in `src-tauri/`, tests and helper scripts in `scripts/`, documentation in the root and `docs/`, and the static website in `site/`.

## Commit and pull request

- Keep commits focused and describe what changed and why.
- Fill in the pull request template, including the checks you ran and screenshots for UI changes.
- Do not commit build outputs (`dist/`, `release/`, `src-tauri/target/`), `node_modules/`, private keys, tokens or personal server data.
