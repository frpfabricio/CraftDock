export const enc = encodeURIComponent;

/** Translator injected by LangProvider (see i18n.tsx); English is the identity. */
let tr: (key: any, vars?: Record<string, string | number>) => string = (k) => k;
export function setI18n(fn: typeof tr) {
  tr = fn;
}

let locale = "en-US";
export function setLocale(lang: string) {
  locale = lang === "pt-BR" ? "pt-BR" : "en-US";
}

export const fmtSize = (b: number): string =>
  b >= 1e9 ? (b / 1e9).toFixed(2) + " GB" : b >= 1e6 ? (b / 1e6).toFixed(1) + " MB" : b >= 1e3 ? Math.round(b / 1e3) + " KB" : b + " B";

export const fmtNum = (n: number): string =>
  new Intl.NumberFormat(locale, { notation: "compact", maximumFractionDigits: 1 }).format(n || 0);

export const fmtDate = (ep: number): string =>
  new Date(ep * 1000).toLocaleString(locale, { dateStyle: "short", timeStyle: "short" });

export function timeAgo(iso: string): string {
  const t = Date.parse(iso);
  if (!t) return "";
  const s = (Date.now() - t) / 1000;
  if (s < 90) return tr("just now");
  if (s < 3600) return tr("{n} min ago", { n: Math.round(s / 60) });
  if (s < 86400) return tr("{n} h ago", { n: Math.round(s / 3600) });
  const d = s / 86400;
  if (d < 30) {
    const n = Math.round(d);
    return n === 1 ? tr("{n} day ago", { n }) : tr("{n} days ago", { n });
  }
  if (d < 365) {
    const n = Math.round(d / 30);
    return n === 1 ? tr("{n} month ago", { n }) : tr("{n} months ago", { n });
  }
  const n = Math.round(d / 365);
  return n === 1 ? tr("{n} year ago", { n }) : tr("{n} years ago", { n });
}

export function fmtUptime(s: number): string {
  const hh = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return hh ? tr("{h} h {m} min", { h: hh, m }) : m ? tr("{m} min", { m }) : tr("less than 1 min");
}

export function vcmp(a: string, b: string): number {
  const x = a.split(".").map(Number);
  const y = b.split(".").map(Number);
  for (let i = 0; i < 3; i++) {
    const d = (x[i] || 0) - (y[i] || 0);
    if (d) return d;
  }
  return 0;
}

export function pageList(cur: number, n: number): (number | "…")[] {
  const s = new Set([0, 1, cur - 1, cur, cur + 1, n - 2, n - 1].filter((i) => i >= 0 && i < n));
  const a = [...s].sort((x, y) => x - y);
  const out: (number | "…")[] = [];
  let prev = -1;
  for (const i of a) {
    if (i - prev > 1) out.push("…");
    out.push(i);
    prev = i;
  }
  return out;
}

export const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
