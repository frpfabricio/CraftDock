import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { useI18n } from "./i18n";
import type { DashboardInfo, DashboardServer, ServerIcon, UpdateCheck } from "./types";
import { useAsk, useRun, useToast } from "./ui";
import { enc, fmtDate, fmtSize, fmtUptime } from "./utils";

export function Dashboard({ onOpenServer }: { onOpenServer: (name: string) => void }) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run, busy } = useRun();
  const [data, setData] = useState<DashboardInfo | null>(null);
  const [icons, setIcons] = useState<Record<string, string>>({});
  const [checks, setChecks] = useState<Record<string, UpdateCheck | "loading" | "error">>({});
  const [loading, setLoading] = useState(true);
  const aliveRef = useRef(true);

  const load = useCallback(async (quiet = false) => {
    try {
      const d = await api.get<DashboardInfo>("dashboard");
      if (!aliveRef.current) return;
      setData(d);
      const withIcon = (d.servers || []).filter((s) => s.has_icon).map((s) => s.name);
      const entries = await Promise.all(
        withIcon.map(async (name) => {
          try {
            const r = await api.get<ServerIcon>(`servers/${enc(name)}/icon`);
            return [name, r.exists && r.data_url ? r.data_url : ""] as const;
          } catch {
            return [name, ""] as const;
          }
        }),
      );
      if (aliveRef.current) setIcons(Object.fromEntries(entries.filter(([, v]) => v)));
    } catch (e: any) {
      if (!quiet && aliveRef.current) toast(e.message, true);
    } finally {
      if (aliveRef.current) setLoading(false);
    }
  }, [toast]);

  useEffect(() => {
    aliveRef.current = true;
    load();
    const timer = window.setInterval(() => {
      if (!document.hidden) load(true);
    }, 8000);
    return () => {
      aliveRef.current = false;
      window.clearInterval(timer);
    };
  }, [load]);

  const checkUpdates = async (name: string) => {
    setChecks((c) => ({ ...c, [name]: "loading" }));
    try {
      const r = await api.get<UpdateCheck>(`servers/${enc(name)}/update-check`);
      if (aliveRef.current) setChecks((c) => ({ ...c, [name]: r }));
    } catch (e: any) {
      if (aliveRef.current) {
        setChecks((c) => ({ ...c, [name]: "error" }));
        toast(e.message, true);
      }
    }
  };

  const installUpdate = async (s: DashboardServer) => {
    const ok = await ask(
      t("Install the latest {label} build for \"{name}\"? CraftDock creates a backup first.", {
        label: s.label,
        name: s.name,
      }),
    );
    if (!ok) return;
    const r = await run(
      () => api.post<{ msg: string; backup: string }>(`servers/${enc(s.name)}/update`),
      (res: { msg: string; backup: string }) => `${res.msg}${res.backup ? "\nBackup: " + res.backup : ""}`,
    );
    if (r) {
      setChecks((c) => {
        const next = { ...c };
        delete next[s.name];
        return next;
      });
      load(true);
    }
  };

  if (loading && !data) {
    return (
      <div className="empty">
        <p className="muted">{t("Loading…")}</p>
      </div>
    );
  }
  if (!data) {
    return (
      <div className="empty">
        <p className="muted">{t("Could not load the dashboard.")}</p>
        <button onClick={() => load()}>{t("Retry")}</button>
      </div>
    );
  }

  const totals = data.totals;
  return (
    <div className="dashwrap">
      <div className="row" style={{ marginBottom: 14 }}>
        <div style={{ flex: 1, minWidth: 0 }}>
          <h2 style={{ margin: 0 }}>{t("Dashboard")}</h2>
          <p className="muted small" style={{ margin: "4px 0 0" }}>
            {t("All your servers at a glance. Updates are only checked when you click the button.")}
          </p>
        </div>
        <button onClick={() => load()} title={t("Refresh")}>
          <Icon name="refresh" size={16} />
          {t("Refresh")}
        </button>
      </div>

      <div className="dashstats">
        <div className="dashstat">
          <span className="muted small">{t("Servers")}</span>
          <b>{totals.servers}</b>
        </div>
        <div className="dashstat">
          <span className="muted small">{t("Running")}</span>
          <b>{totals.running}</b>
        </div>
        <div className="dashstat">
          <span className="muted small">{t("Players online")}</span>
          <b>{totals.players_online}</b>
        </div>
        <div className="dashstat">
          <span className="muted small">{t("Backups")}</span>
          <b>{totals.backups}</b>
        </div>
      </div>

      {data.servers.length ? (
        <div className="dashgrid">
          {data.servers.map((s) => {
            const st = s.stats || ({ running: false } as DashboardServer["stats"]);
            const check = checks[s.name];
            const running = s.status !== "stopped";
            return (
              <div className="card dashcard" key={s.name}>
                <div className="row" style={{ gap: 10 }}>
                  <div className="sicon" onClick={() => onOpenServer(s.name)} title={t("Open server")}>
                    {icons[s.name] ? <img src={icons[s.name]} alt="" /> : <Icon name="cube" size={26} />}
                  </div>
                  <div style={{ flex: 1, minWidth: 0 }}>
                    <b style={{ display: "block", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {s.name}
                    </b>
                    <span className="muted small">
                      {s.label} {s.mc_version}
                    </span>
                  </div>
                  <span className={"pill " + (s.status === "ready" ? "good" : running ? "warn" : "")}>
                    <span className={"dot " + s.status} />
                    {s.status === "ready" ? t("Running") : running ? t("Starting…") : t("Stopped")}
                  </span>
                </div>

                <div className="dashmeta small muted">
                  {running && st.pid ? (
                    <span>
                      {t("Players: {n}", { n: st.players ?? 0 })} · CPU {st.cpu != null ? Math.round(st.cpu) + "%" : "—"}
                      {s.ram ? ` · ${s.ram} MB` : ""}
                      {st.uptime ? " · " + fmtUptime(st.uptime) : ""}
                    </span>
                  ) : (
                    <span>{t("{ram} MB allocated · port {port}", { ram: s.ram, port: s.port })}</span>
                  )}
                  <span>
                    {s.last_backup
                      ? t("Last backup: {file} ({size})", {
                          file: s.last_backup.file,
                          size: fmtSize(s.last_backup.size),
                        })
                      : t("No backups yet.")}
                  </span>
                  {s.diagnosis?.available && s.diagnosis.title ? (
                    <span className="dashdiag">
                      <Icon name="cpu" size={13} /> {s.diagnosis.title}
                    </span>
                  ) : null}
                </div>

                <div className="row" style={{ gap: 8, marginTop: "auto" }}>
                  <button className="primary" onClick={() => onOpenServer(s.name)}>
                    {t("Open server")}
                  </button>
                  <button
                    disabled={check === "loading"}
                    title={t("Check for updates")}
                    onClick={() => checkUpdates(s.name)}
                  >
                    <Icon name="refresh" size={15} className={check === "loading" ? "spin" : undefined} />
                    {t("Check for updates")}
                  </button>
                </div>

                {check && check !== "loading" && check !== "error" ? (
                  <div className="note" style={{ margin: "10px 0 0" }}>
                    <span className="small">{check.note}</span>
                    {check.update_available && !check.installed ? (
                      <span className="small muted"> {t("Use the Download button in the server panel.")}</span>
                    ) : null}
                    {check.update_available && check.installed ? (
                      <div className="row" style={{ marginTop: 8 }}>
                        <button
                          className="primary"
                          disabled={busy || running}
                          title={running ? t("Stop the server before updating.") : undefined}
                          onClick={() => installUpdate(s)}
                        >
                          <Icon name="download" size={15} />
                          {t("Update to {version}", { version: check.latest })}
                        </button>
                        {running ? <span className="small muted">{t("Stop the server before updating.")}</span> : null}
                      </div>
                    ) : null}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      ) : (
        <div className="empty">
          <p className="muted">{t("No servers yet. Create your first server from the left panel.")}</p>
        </div>
      )}
    </div>
  );
}
