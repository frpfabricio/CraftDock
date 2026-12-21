/**
 * Simple / advanced interface mode.
 *
 * Simple mode is meant for beginners: technical tabs, buttons and options are
 * hidden, while every feature stays reachable after switching to advanced mode.
 * The preference lives in the browser (localStorage) so it never changes the
 * shape of the backend config file.
 */
export type UiMode = "simple" | "advanced";

const KEY = "craftdock.mode";

export function loadMode(): UiMode {
  try {
    const raw = localStorage.getItem(KEY);
    return raw === "advanced" ? "advanced" : "simple";
  } catch {
    return "simple";
  }
}

export function saveMode(mode: UiMode) {
  try {
    localStorage.setItem(KEY, mode);
  } catch {
    /* preference is optional */
  }
}
