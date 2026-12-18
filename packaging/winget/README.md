# Winget packaging

Winget manifests are generated from the templates in `templates/` with `scripts/winget-manifest.mjs`.
The generated files are not committed (they are written to `generated/`, ignored by git).

After a GitHub Release is published, run from the repository root:

```powershell
node scripts/winget-manifest.mjs --version 1.0.0 --sha256 <SHA256-OF-THE-RELEASE-INSTALLER> --out packaging/winget/generated
```

Or hash a local copy of the published installer:

```powershell
node scripts/winget-manifest.mjs --version 1.0.0 --file release\CraftDock_1.0.0_x64-setup.exe --out packaging/winget/generated
```

The templates in `templates/` use the `frpfabricio` placeholder. Replace it with the real GitHub
account/organization before submitting (or pass `--repo-owner <name>`), and make sure the generated
installer URL exists in the public release. Change `frpfabricio` in the command below to the real owner as well.

Validate and submit (requires the `wingetcreate` tool):

```powershell
winget install Microsoft.WingetCreate
winget validate --manifest packaging\winget\generated
wingetcreate submit packaging\winget\generated
```

Notes:

- Package identifier: `CraftDock.CraftDock` (publisher `CraftDock`). Change both the templates and the
  identifier together if the project moves to a different publisher name.
- Installer type is `nullsoft` (NSIS) with `Scope: user` because CraftDock installs per-user without
  admin rights. Do not submit the portable ZIP.
- Update `ReleaseNotesUrl` in `locale.en-US.yaml.tmpl` if the release tag pattern changes.
