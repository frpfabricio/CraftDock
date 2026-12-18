import { useEffect, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { writeText as clipboardWrite } from "@tauri-apps/plugin-clipboard-manager";
import { api } from "./api";
import { Icon } from "./icons";
import { useI18n } from "./i18n";
import type { JavaInfo } from "./types";
import { SRow, STitle, useToast } from "./ui";

async function copyToClipboard(text: string) {
  try {
    await clipboardWrite(text);
    return true;
  } catch {
    /* fall back to the WebView clipboard API */
  }
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    /* ignore */
  }
  return false;
}

export function DiagnosticsPanel() {
  const { t } = useI18n();
  const toast = useToast();
  const [data, setData] = useState<{ path: string; lines: string[] } | null>(null);
  const [loading, setLoading] = useState(true);
  const [copying, setCopying] = useState(false);
  const aliveRef = useRef(true);

  const load = async () => {
    setLoading(true);
    try {
      const r = await api.get<{ path: string; lines: string[] }>("diagnostics", { lines: 400 });
      if (aliveRef.current) setData({ path: r.path || "", lines: r.lines || [] });
    } catch (e: any) {
      if (aliveRef.current) toast(e.message, true);
    } finally {
      if (aliveRef.current) setLoading(false);
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    load();
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const copyDiagnostics = async () => {
    if (copying) return;
    setCopying(true);
    try {
      let lines = data?.lines || [];
      let path = data?.path || "";
      if (!data) {
        const r = await api.get<{ path: string; lines: string[] }>("diagnostics", { lines: 400 });
        lines = r.lines || [];
        path = r.path || "";
        if (aliveRef.current) setData({ path, lines });
      }
      const version = await getVersion().catch(() => "");
      const ji = await api.get<JavaInfo>("java").catch(() => null);
      const report = [
        "CraftDock diagnostics",
        `Version: ${version || "unknown"}`,
        `Generated: ${new Date().toISOString()}`,
        `Interface language: ${document.documentElement.lang || "unknown"}`,
        `WebView: ${navigator.userAgent || "unknown"}`,
        `Java active: ${ji?.effective_path || "not found"}${ji?.effective_version ? ` (${ji.effective_version})` : ""}`,
        `Java managed: ${ji?.managed_path || "not used"}`,
        `Default RAM (MB): ${ji?.default_ram ?? "unknown"}`,
        `Log file: ${path || "unknown"}`,
        "",
        "--- Recent CraftDock log ---",
        ...lines,
      ].join("\n");
      const ok = await copyToClipboard(report);
      if (ok) toast(t("Diagnostics copied to the clipboard."));
      else toast(t("Could not copy to the clipboard."), true);
    } catch (e: any) {
      toast(e?.message ?? t("Could not copy to the clipboard."), true);
    } finally {
      if (aliveRef.current) setCopying(false);
    }
  };

  return (
    <>
      <STitle>{t("Diagnostics")}</STitle>
      <p className="muted small" style={{ margin: "4px 0 12px" }}>
        {t("Recent CraftDock activity and errors. Useful when asking for help.")}
      </p>
      <SRow label={t("Log file")} desc={data?.path || " "}>
        <button disabled={loading} onClick={load}>
          <Icon name={loading ? "refresh" : "refresh"} size={16} className={loading ? "spin" : undefined} />
          {t("Refresh")}
        </button>
        <button disabled={copying} onClick={copyDiagnostics}>
          <Icon name="copy" size={16} />
          {t("Copy diagnostics")}
        </button>
        <button
          onClick={() => {
            api.post("diagnostics/open").catch((e) => toast(e.message, true));
          }}
        >
          <Icon name="folder" size={16} />
          {t("Open logs folder")}
        </button>
      </SRow>
      <p className="muted small" style={{ margin: "0 0 12px" }}>
        {t("Copies the app version, Java info, log file path and the last log lines. Review it before posting publicly; it never leaves your PC unless you paste it somewhere.")}
      </p>
      {loading && !data ? (
        <p className="muted">{t("Loading log…")}</p>
      ) : data && data.lines.length ? (
        <pre className="diaglog">{data.lines.join("\n")}</pre>
      ) : (
        <p className="muted">{t("No log lines yet.")}</p>
      )}
    </>
  );
}
