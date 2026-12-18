// Public project links. Every URL here is opened through the backend `open-url` command,
// which only allows the URLs in `util.rs` (`URL_PROJECT_RE`, Modrinth, Hangar and the EULA).
// Keep them in sync with `src-tauri/src/util.rs` and the docs when renaming the repository.

const REPO = "https://github.com/frpfabricio/CraftDock";

export const REPO_URL = REPO;
export const RELEASES_URL = `${REPO}/releases`;
export const LATEST_RELEASE_URL = `${REPO}/releases/latest`;
export const ISSUES_URL = `${REPO}/issues`;
export const README_URL = `${REPO}/blob/main/README.md`;
export const PRIVACY_URL = `${REPO}/blob/main/PRIVACY.md`;
export const LICENSE_URL = `${REPO}/blob/main/LICENSE`;
export const THIRD_PARTY_URL = `${REPO}/blob/main/THIRD-PARTY-NOTICES.md`;
export const SECURITY_URL = `${REPO}/blob/main/SECURITY.md`;
export const CHANGELOG_URL = `${REPO}/blob/main/CHANGELOG.md`;
export const EULA_URL = "https://aka.ms/MinecraftEULA";
