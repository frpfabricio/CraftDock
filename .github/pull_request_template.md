## Summary

<!-- What does this pull request change and why? Link related issues with "Fixes #123". -->

## Type of change

- [ ] Bug fix
- [ ] New feature
- [ ] Documentation / website
- [ ] Build / CI / packaging
- [ ] Refactor / chore

## How was it tested?

<!-- Commands you ran and any manual checks (Windows version, server types, upgrade test, etc.). -->

## Checklist

- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --release --all-targets -- -D warnings` passes
- [ ] `cargo test --release` passes
- [ ] `npm run build` passes
- [ ] `npm run test:e2e` passes against the built app (if UI/backend behaviour changed)
- [ ] New user-facing strings are in English and have a Brazilian Portuguese translation in `src/locales/*.ts`
- [ ] Data compatibility with `%APPDATA%\.craftdock` (`Servers`, `Backups`, `AutoBackups`, `meta.json`, `config.json`) and `CRAFTDOCK_HOME` is preserved
- [ ] New downloads verify checksums when the source provides them; new external links are added to the backend allowlist with tests
- [ ] `CHANGELOG.md` updated under `Unreleased` for user-visible changes
- [ ] No build outputs, private keys, tokens, telemetry or personal server data were committed
- [ ] UI changes include before/after screenshots (light and/or dark)
