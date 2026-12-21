import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { useI18n } from "./i18n";
import { localizeNotice } from "./notices";
import type { ActivityItem, DashboardInfo, DashboardServer, ServerIcon, UpdateCheck } from "./types";
import type { TabKey } from "./ServerPanel";
import { useAsk, useRun, useToast } from "./ui";
import { enc, fmtSize, fmtUptime } from "./utils";

export function Dashboard({
  onOpenServer,
  onOpenActivity,
  onNewServer,
  onImportServer,
  activity = [],
}: {
  onOpenServer: (name: string, tab?: TabKey) => void;
  onOpenActivity?: () => void;
  onNewServer?: () => void;
  onImportServer?: () => void;
  activity?: ActivityItem[];
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run, busy } = useRun();
  const [data, setData] = useState<DashboardInfo | null>(null);
  const [icons, setIcons] = useState<Record<string, string>>({});
  const [checks, setChecks] = useState<Record<string, UpdateCheck | "loading" | "error">>({});
  const [starting, setStarting] = useState<Record<string, boolean>>({});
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
    }, 6000);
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

  const startServer = async (s: DashboardServer) => {
    setStarting((v) => ({ ...v, [s.name]: true }));
    try {
      await api.post(`servers/${enc(s.name)}/start`);
      toast(t("Server is starting…"));
      onOpenServer(s.name, "overview");
      load(true);
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      if (aliveRef.current) setStarting((v) => ({ ...v, [s.name]: false }));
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
  const recentNotices = activity.filter((a) => a.kind === "notice").slice(0, 3);

  return (
    <div className="dashwrap">
      <div className="dash-hero">
        <div className="dash-hero-main">
          <span className="dash-hero-ico">
            <Icon name="home" size={24} />
          </span>
          <div>
            <h2>{t("Server hub")}</h2>
            <p className="muted small" style={{ margin: "3px 0 0" }}>
              {t("Your servers at a glance: start playing, check backups and see what needs attention.")}
            </p>
          </div>
        </div>
        <button onClick={() => load()} title={t("Refresh")}>
          <Icon name="refresh" size={16} className={loading ? "spin" : undefined} />
          {t("Refresh")}
        </button>
      </div>

      <div className="dashstats">
        <div className="dashstat">
          <span className="dashstat-ico">
            <Icon name="cube" size={18} />
          </span>
          <div>
            <span className="muted small">{t("Servers")}</span>
            <b>{totals.servers}</b>
          </div>
        </div>
        <div className="dashstat">
          <span className="dashstat-ico good">
            <Icon name="play" size={18} />
          </span>
          <div>
            <span className="muted small">{t("Running")}</span>
            <b>{totals.running}</b>
          </div>
        </div>
        <div className="dashstat">
          <span className="dashstat-ico">
            <Icon name="users" size={18} />
          </span>
          <div>
            <span className="muted small">{t("Players online")}</span>
            <b>{totals.players_online}</b>
          </div>
        </div>
        <div className="dashstat">
          <span className="dashstat-ico">
            <Icon name="download" size={18} />
          </span>
          <div>
            <span className="muted small">{t("Backups")}</span>
            <b>{totals.backups}</b>
          </div>
        </div>
      </div>

      {recentNotices.length > 0 && (
        <div className="dash-notices">
          <div className="dash-notices-head">
            <b>
              <Icon name="bell" size={15} /> {t("Recent notices")}
            </b>
            {onOpenActivity ? (
              <button className="linkbtn" onClick={onOpenActivity}>
                {t("See all")}
              </button>
            ) : null}
          </div>
          {recentNotices.map((n) => (
            <div className="dash-notice" key={n.id || n.ts}>
              <Icon name="alert" size={14} />
              <span>{localizeNotice(n.detail, t)}</span>
            </div>
          ))}
        </div>
      )}

      {data.servers.length ? (
        <div className="dashgrid">
          {data.servers.map((s) => {
            const st = s.stats || ({ running: false } as DashboardServer["stats"]);
            const check = checks[s.name];
            const running = s.status !== "stopped";
            const ready = s.status === "ready";
            const canStart = s.has_jar !== false && s.eula !== false;
            const lastBackup = s.last_backup;
            const isStarting = !!starting[s.name];
            const needsPrep = !running && !canStart;
            return (
              <div
                className={
                  "card dashcard" +
                  (running ? " is-running" : "") +
                  (s.diagnosis?.available ? " has-problem" : "")
                }
                key={s.name}
              >
                <div className="dcard-top">
                  <div className="sicon" onClick={() => onOpenServer(s.name)} title={t("Open server")}>
                    {icons[s.name] ? <img src={icons[s.name]} alt="" /> : <Icon name="cube" size={28} />}
                  </div>
                  <div className="dcard-title">
                    <b>{s.name}</b>
                    <span className="muted small">
                      {s.label} {s.mc_version}
                    </span>
                  </div>
                  <span className={"pill " + (ready ? "good" : running ? "warn" : "")}>
                    <span className={"dot " + s.status} />
                    {ready ? t("Running") : running ? t("Starting…") : t("Stopped")}
                  </span>
                </div>

                <div className="dcard-facts">
                  <div className="dcard-fact">
                    <span className="df-ico">
                      <Icon name="users" size={17} />
                    </span>
                    <div>
                      <span className="muted small">{t("Players online")}</span>
                      <b>{running ? st.players ?? 0 : 0}</b>
                      {ready && st.uptime ? (
                        <span className="muted small">
                          {st.cpu != null ? `CPU ${Math.round(st.cpu)}% · ` : ""}
                          {fmtUptime(st.uptime)}
                        </span>
                      ) : (
                        <span className="muted small">{t("Port {port}", { port: s.port })}</span>
                      )}
                    </div>
                  </div>
                  <div className="dcard-fact">
                    <span className="df-ico">
                      <Icon name="download" size={17} />
                    </span>
                    <div>
                      <span className="muted small">{t("Last backup")}</span>
                      {lastBackup ? (
                        <>
                          <b className="dcard-file" title={lastBackup.file}>
                            {lastBackup.file}
                          </b>
                          <span className="muted small">
                            {lastBackup.date} · {fmtSize(lastBackup.size)}
                          </span>
                        </>
                      ) : (
                        <b className="muted small" style={{ fontWeight: 500 }}>
                          {t("No backups yet.")}
                        </b>
                      )}
                    </div>
                  </div>
                </div>

                {s.diagnosis?.available ? (
                  <div className="dcard-note warn">
                    <Icon name="alert" size={16} />
                    <div>
                      <b>{s.diagnosis.title || t("Problem found")}</b>
                      <span>{t("Open the server to see what happened and how to fix it.")}</span>
                    </div>
                    <button onClick={() => onOpenServer(s.name)}>{t("See problems")}</button>
                  </div>
                ) : needsPrep ? (
                  <div className="dcard-note warn">
                    <Icon name="shield" size={16} />
                    <div>
                      <b>{t("Almost ready")}</b>
                      <span>
                        {s.has_jar === false
                          ? t("The server files still need to be downloaded.")
                          : t("Accept the Mojang EULA to start this server.")}
                      </span>
                    </div>
                  </div>
                ) : null}

                {check && check !== "loading" && check !== "error" ? (
                  <div className={"dcard-note" + (check.update_available ? " accent" : "")}>
                    <Icon name={check.update_available ? "download" : "check"} size={16} />
                    <div>
                      <b>
                        {check.update_available
                          ? t("Update available: {version}", { version: check.latest })
                          : t("Up to date")}
                      </b>
                      <span>{check.note}</span>
                    </div>
                    {check.update_available && check.installed ? (
                      <button
                        className="primary"
                        disabled={busy || running}
                        title={running ? t("Stop the server before updating.") : undefined}
                        onClick={() => installUpdate(s)}
                      >
                        {t("Update to {version}", { version: check.latest })}
                      </button>
                    ) : check.update_available && !check.installed ? (
                      <button onClick={() => onOpenServer(s.name)}>{t("Open")}</button>
                    ) : null}
                  </div>
                ) : null}

                <div className="dcard-actions">
                  {running ? (
                    ready ? (
                      <button
                        className="primary dcard-play"
                        onClick={() => onOpenServer(s.name, "share")}
                        title={t("See the address and port to invite friends.")}
                      >
                        <Icon name="play" size={18} />
                        {t("Play")}
                      </button>
                    ) : (
                      <button className="primary dcard-play" disabled>
                        <Icon name="refresh" size={18} className="spin" />
                        {t("Starting…")}
                      </button>
                    )
                  ) : needsPrep ? (
                    <button className="primary dcard-play" onClick={() => onOpenServer(s.name)}>
                      <Icon name="sliders" size={18} />
                      {t("Prepare server")}
                    </button>
                  ) : (
                    <button
                      className="primary dcard-play"
                      disabled={isStarting || busy}
                      onClick={() => startServer(s)}
                    >
                      <Icon name={isStarting ? "refresh" : "play"} size={18} className={isStarting ? "spin" : undefined} />
                      {isStarting ? t("Starting…") : t("Start")}
                    </button>
                  )}
                  <button onClick={() => onOpenServer(s.name)}>
                    <Icon name="external" size={15} />
                    {t("Open")}
                  </button>
                  <button
                    disabled={check === "loading"}
                    title={t("Check for updates")}
                    onClick={() => checkUpdates(s.name)}
                  >
                    <Icon name="refresh" size={15} className={check === "loading" ? "spin" : undefined} />
                    {check === "loading" ? t("Checking…") : t("Updates")}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      ) : (
        <div className="empty">
          <div className="empty-icon">
            <Icon name="cube" size={30} />
          </div>
          <p className="muted">{t("No servers yet. Create your first server to get started.")}</p>
          <div className="row" style={{ gap: 10 }}>
            {onNewServer ? (
              <button className="primary" onClick={onNewServer}>
                <Icon name="plus" size={16} />
                {t("New server")}
              </button>
            ) : null}
            {onImportServer ? (
              <button onClick={onImportServer}>
                <Icon name="upload" size={16} />
                {t("Import server")}
              </button>
            ) : null}
          </div>
        </div>
      )}
    </div>
  );
}
