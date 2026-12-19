# Releasing CraftDock

This guide describes how to publish a new version. Code signing (Authenticode) is intentionally not configured yet; the updater signing key is separate and **is** required for the in-app updater.

## 1. One-time repository setup

1. Replace every `frpfabricio` placeholder (and `frpfabricio` in Winget templates) with the GitHub account/organization name:
   - `src-tauri/tauri.conf.json` (`plugins.updater.endpoints`)
   - `src-tauri/Cargo.toml` (`repository`)
   - `src/links.ts` (`REPO`)
   - `src-tauri/src/util.rs` (`UA` and `URL_PROJECT_RE`) and `src-tauri/src/tests.rs` (allowlist tests)
   - `package.json`, `README.md`, `site/index.html`, `.github/ISSUE_TEMPLATE/config.yml`
   - `SECURITY.md`, `PRIVACY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`
   - `packaging/winget/templates/*` (or pass `--repo-owner <name>` to the generator)
   - `scripts/latest-json.mjs` and `docs/RELEASE.md` (comments/checklist examples)
   - Re-run `cargo fmt` if needed and the tests (the allowlist tests use `frpfabricio/CraftDock`).
   - If the repository is not named `craftdock`, replace `frpfabricio/CraftDock` consistently in all files above, in the README Pages badge URL (`https://frpfabricio.github.io/CraftDock/`), and in the regex/allowed-URL tests.
2. Repository secrets (**Settings → Secrets and variables → Actions**):
   - `TAURI_SIGNING_PRIVATE_KEY` – the **contents** of the private key file (`craftdock.key`), or a path only if the file exists on the runner (not the case on GitHub-hosted runners, so paste the contents).
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` – the key password, or an empty value if the key has no password.
   - Never commit the private key. Back it up somewhere safe; if it is lost, existing installs cannot verify future updates, and a new keypair means users must reinstall once.
3. Repository settings:
   - **Pages → Build and deployment → Source: GitHub Actions** (the `pages.yml` workflow deploys `site/`).
   - **Code security → Dependabot alerts**, **Private vulnerability reporting** and **Dependabot security updates** enabled.
   - **Actions → General → Workflow permissions**: read/write is enough; workflows request the exact permissions they need.
4. The updater public key is already embedded in `tauri.conf.json` (`plugins.updater.pubkey`). Only change it together with a new keypair.

## 2. Prepare the version

1. Update the version in:
   - `package.json` (`version`)
   - `src-tauri/Cargo.toml` (`[package] version`)
   - `src-tauri/tauri.conf.json` (`version`)
2. Update `CHANGELOG.md`: move `Unreleased` entries under `## [X.Y.Z] - YYYY-MM-DD`.
3. Run checks locally:

   ```powershell
   cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
   cargo clippy --manifest-path src-tauri/Cargo.toml --release --all-targets -- -D warnings
   cargo test --manifest-path src-tauri/Cargo.toml --release
   npm run build
   npm run tauri build
   npm run test:e2e
   ```

4. Test the signed build locally (needed to produce `.sig` and confirm the updater key works):

   ```powershell
   $env:TAURI_SIGNING_PRIVATE_KEY = "C:\path\to\craftdock.key"
   $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
   npm run tauri build -- --config src-tauri/tauri.release.conf.json
   ```

   `tauri.release.conf.json` enables `createUpdaterArtifacts`. The normal build leaves it disabled so contributors can build without the private key.

5. Commit and push the version bump, then wait for the `Build Windows installer` CI workflow to pass.
6. Merge the version bump PR into `main`. The **Release after version bump merge** workflow creates the `vX.Y.Z` tag from the merged commit and dispatches **Release Windows installer** automatically. If that version tag already exists, the automatic release is skipped. To run a release manually, create and push the matching tag or dispatch **Release Windows installer** with an existing tag.

## 3. What the release workflow publishes

`.github/workflows/release.yml` runs on tags `v*` and can also be started manually with an existing tag:

- Runs formatting, clippy, backend tests and builds the frontend (through `npm run tauri build`).
- Builds the NSIS installer with updater artifacts enabled, signing with `TAURI_SIGNING_PRIVATE_KEY`.
- Runs the end-to-end smoke test against the built executable.
- Generates `latest.json`, `SHA256SUMS.txt` and the SBOM (`craftdock.spdx.json`).
- Attests build provenance for the installer and portable ZIP.
- Creates or updates a **published** GitHub Release for the tag and uploads:
  - `CraftDock_<version>_x64-setup.exe` (installer)
  - `CraftDock_<version>_x64-setup.exe.sig` (updater signature)
  - `CraftDock_<version>_x64-portable.zip` (`CraftDock.exe` + `WebView2Loader.dll`)
  - `latest.json` (Tauri updater manifest used by installed apps)
  - `SHA256SUMS.txt` (checksums of the release files)
  - `craftdock.spdx.json` (SBOM)
- The release is published automatically after the build succeeds. Installed apps can see it immediately (non-draft, non-prerelease); complete the clean-VM verification below before merging a version bump if you require manual release approval.

The in-app updater endpoint points to `https://github.com/frpfabricio/CraftDock/releases/latest/download/latest.json`, so the latest non-draft, non-prerelease GitHub Release must always contain `latest.json`, the installer and its `.sig`.

## 4. Manual verification checklist

On a clean Windows 10 and Windows 11 VM (snapshot before each test):

- [ ] Run the installer as a normal user (no admin rights): NSIS language selector appears, installs per-user and creates shortcuts.
- [ ] Machine without WebView2: installer downloads and silently installs the WebView2 bootstrapper, app starts.
- [ ] First run shows the onboarding checklist; **Set up Java** can download portable Temurin 21 (checksum verified) without admin rights.
- [ ] Create a Paper server, accept the EULA explicitly, start it, connect with a Minecraft client, stop it.
- [ ] Create/import each type (Purpur, Fabric, Forge, NeoForge); mods go to `mods/`, plugins to `plugins/`.
- [ ] Install, update, rollback and remove a plugin (Modrinth/Hangar) and a mod (Modrinth).
- [ ] Backup/restore, export/import ZIP, edit a file, delete a server.
- [ ] Copy diagnostics and paste it: contains version, Java info, log path and recent lines.
- [ ] App settings → Updates → Check for updates: shows "You are using the latest version." (or the next version).
- [ ] Install the previous version, publish a new release and use **Download and install**: the app downloads, verifies the signature, installs and restarts, keeping `%APPDATA%\.craftdock` data.
- [ ] Uninstall: app files are removed; decide/document that `%APPDATA%\.craftdock` (servers and backups) is kept, and deleting it removes all data.
- [ ] Check the legal links (license, privacy, third-party notices, EULA) open in the browser.
- [ ] Verify `SHA256SUMS.txt` matches downloaded files (`Get-FileHash -Algorithm SHA256`).
- [ ] Verify GitHub artifact attestations on the release (`gh attestation verify <file> -R frpfabricio/CraftDock`).
- [ ] SmartScreen warning appears (expected until code signing is added); note the exact behavior.

## 5. Portable build

The portable ZIP contains `CraftDock.exe` and `WebView2Loader.dll` side by side. Both files must stay together; the app needs the WebView2 runtime, which is preinstalled on current Windows 10/11. Portable users can use the same **App settings → Updates** page; the updater installs the NSIS update into the per-user install location if the portable copy is not managed by the installer.

## 6. Winget (after the release is public)

Generate manifests for the released installer (requires the SHA-256 of the published installer):

```powershell
node scripts/winget-manifest.mjs --version 1.0.0 --sha256 <SHA256> --out packaging/winget/generated
```

Or let the script hash a local copy: `--file release\CraftDock_1.0.0_x64-setup.exe`. It writes the version, installer and default-locale manifests (identifier `CraftDock.CraftDock`). Validate with `winget validate --manifest packaging\winget\generated` and submit via `winget install wingetcreate` → `wingetcreate submit packaging\winget\generated` (or open a PR against `microsoft/winget-pkgs`). Do not package the portable ZIP for Winget; use the NSIS installer (`InstallerType: nullsoft`, `Scope: user`).

## 7. Code signing (deferred)

Code signing (Authenticode) is not configured yet. When chosen later:

- Obtain a certificate (Azure Trusted Signing, an OV/EV certificate, or a free open-source option such as SignPath if eligible).
- Add the signing configuration/secrets to the release workflow and `tauri.conf.json` (`bundle.windows.certificateThumbprint` / `digestAlgorithm` / `timestampUrl`, or `signCommand`). The updater signature (minisign) is independent from Authenticode and must remain enabled.
- Test SmartScreen reputation on a clean VM before announcing the release.

## 8. Rollback / bad release

1. If an update is harmful, mark the GitHub Release as a draft or delete `latest.json` from it immediately so installed apps stop seeing it.
2. Fix forward with a new patch release (never reuse a version number; the updater compares versions).
3. If the signing key is compromised, rotate the keypair, publish the new public key in a release and warn users that they may need to reinstall manually.
