// Appearance settings: interface theme and interface size.
// Stored in the backend config (theme + ui_scale) and cached in localStorage so the
// first frame already uses the right colors while the config request is in flight.

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { api } from "./api";

export type ThemeMode = "system" | "light" | "dark";

export const THEMES: ThemeMode[] = ["system", "light", "dark"];
export const MIN_UI_SCALE = 80;
export const MAX_UI_SCALE = 140;
export const DEFAULT_UI_SCALE = 100;

const THEME_KEY = "craftdock.theme";
const SCALE_KEY = "craftdock.uiScale";

export function normalizeTheme(v: unknown): ThemeMode {
  return v === "light" || v === "dark" ? v : "system";
}

export function normalizeScale(v: unknown): number {
  const n = Number(v);
  if (!Number.isFinite(n)) return DEFAULT_UI_SCALE;
  return Math.min(MAX_UI_SCALE, Math.max(MIN_UI_SCALE, Math.round(n)));
}

/** Applies the theme to <html data-theme="..."> so the CSS colors switch immediately. */
export function applyTheme(theme: unknown) {
  const mode = normalizeTheme(theme);
  if (mode === "system") document.documentElement.removeAttribute("data-theme");
  else document.documentElement.dataset.theme = mode;
  try {
    localStorage.setItem(THEME_KEY, mode);
  } catch {
    /* preferences are optional */
  }
}

/** Zooms the whole app (texts, buttons, tables) to the chosen percentage. */
export function applyUiScale(scale: unknown) {
  const pct = normalizeScale(scale);
  try {
    localStorage.setItem(SCALE_KEY, String(pct));
  } catch {
    /* preferences are optional */
  }
  try {
    Promise.resolve(getCurrentWebview().setZoom(pct / 100)).catch(() => {});
  } catch {
    /* not running inside Tauri (e.g. browser preview) */
  }
}

function cachedTheme(): ThemeMode {
  try {
    return normalizeTheme(localStorage.getItem(THEME_KEY));
  } catch {
    return "system";
  }
}

function cachedScale(): number {
  try {
    return normalizeScale(localStorage.getItem(SCALE_KEY));
  } catch {
    return DEFAULT_UI_SCALE;
  }
}

/** Fast first paint from the localStorage cache (before the config arrives). */
export function applyCachedAppearance() {
  applyTheme(cachedTheme());
  applyUiScale(cachedScale());
}

/** Loads theme and UI size from the backend config and applies them. */
export async function loadAppearance(): Promise<{ theme: ThemeMode; ui_scale: number }> {
  try {
    const c = await api.get<{ theme?: string; ui_scale?: number }>("config");
    const theme = normalizeTheme(c.theme);
    const ui_scale = normalizeScale(c.ui_scale);
    applyTheme(theme);
    applyUiScale(ui_scale);
    return { theme, ui_scale };
  } catch {
    return { theme: cachedTheme(), ui_scale: cachedScale() };
  }
}
