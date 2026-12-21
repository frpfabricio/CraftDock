import { useEffect, useState } from "react";
import { api, openUrl } from "./api";
import { Icon, type IconName } from "./icons";
import { useI18n } from "./i18n";
import type { PanelState } from "./state";
import type { Diagnosis, ExportResult, ServerIcon, ServerListEntry, ServerMeta, ServerStats, UpdateCheck, UpdateInstallResult } from "./types";
import { typeLabel } from "./types";
import { MenuButton, Modal, useAsk, useRun, useToast } from "./ui";
import { enc, fmtSize, fmtUptime } from "./utils";
import { ContentTab } from "./tabs/ContentTab";
import { BrowseView } from "./tabs/BrowseView";
import { PlayersTab } from "./tabs/PlayersTab";
import { FilesTab } from "./tabs/FilesTab";
import { WorldsTab } from "./tabs/WorldsTab";
import { BackupsTab } from "./tabs/BackupsTab";
import { ConsoleTab } from "./tabs/ConsoleTab";
import { ShareTab } from "./tabs/ShareTab";
import { PacksTab } from "./tabs/PacksTab";
import { HistoryTab } from "./tabs/HistoryTab";
import { OverviewTab } from "./tabs/OverviewTab";

export type TabKey =
  | "overview"
  | "content"
  | "players"
  | "files"
  | "worlds"
  | "packs"
  | "history"
  | "backups"
  | "logs"
  | "share";

interface TabDef {
  key: TabKey;
  label: string;
  icon: IconName;
  /** Hidden in simple mode to keep the interface friendly for beginners. */
  technical?: boolean;
}

const TAB_GROUPS: { id: string; label: string; tabs: TabDef[] }[] = [
  {
    id: "server",
    label: "Server",
    tabs: [
      { key: "overview", label: "Overview", icon: "home" },
      { key: "logs", label: "Console", icon: "file" },
      { key: "players", label: "Players", icon: "cube" },
      { key: "files", label: "Files", icon: "folder", technical: true },
    ],
  },
  {
    id: "content",
    label: "Content",
    tabs: [
      { key: "content", label: "Content", icon: "box" },
      { key: "worlds", label: "Worlds", icon: "globe" },
      { key: "packs", label: "Packs", icon: "package", technical: true },
    ],
  },
  {
    id: "protection",
    label: "Protection",
    tabs: [
      { key: "backups", label: "Backups", icon: "download" },
      { key: "history", label: "History", icon: "chart", technical: true },
      { key: "share", label: "Share", icon: "external" },
    ],
  },
];

interface Props {
  cur: string;
  meta: ServerMeta;
  tab: TabKey;
  panelGen: number;
  S: { current: PanelState };
  simple: boolean;
  javaReady: boolean;
  onSelectTab: (k: TabKey) => void;
  onReload: () => void;
  refreshList: (silent?: boolean) => Promise<ServerListEntry[]>;
  onOpenSettings: (page: string) => void;
  onOpenAppSettings: (page: string) => void;
  onDeleteServer: () => Promise<boolean>;
  onEdit: (server: string, path: string) => void;
  onOpenServer: (name: string) => void;
}

export function ServerPanel({
  cur,
  meta,
  tab,
  panelGen,
  S,
  simple,
  javaReady,
  onSelectTab,
  onReload,
  refreshList,
  onOpenSettings,
  onOpenAppSettings,
  onDeleteServer,
  onEdit,
  onOpenServer,
}: Props) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { busy, run } = useRun();
  const { run: runBg } = useRun();
  const { run: runExport } = useRun();
  const running = meta.status !== "stopped";
  const U = (p: string) => (p ? `servers/${enc(cur)}/${p}` : `servers/${enc(cur)}`);
  const label = typeLabel(meta.server_type);

  const [stats, setStats] = useState<ServerStats | null>(null);
  const [freePort, setFreePort] = useState<number | null>(null);
  const [iconUrl, setIconUrl] = useState<string | null>(null);
  const [diag, setDiag] = useState<Diagnosis | null>(null);
  const [upd, setUpd] = useState<UpdateCheck | null>(null);
  const [checkingUpd, setCheckingUpd] = useState(false);
  const [updating, setUpdating] = useState(false);
  const [dupOpen, setDupOpen] = useState(false);
  const [dupName, setDupName] = useState("");
  const [dupContent, setDupContent] = useState(true);
  const [dupWorlds, setDupWorlds] = useState(true);
  const [dupBusy, setDupBusy] = useState(false);

  // Switching to simple mode while on a technical tab falls back to the overview.
  useEffect(() => {
    if (simple && (tab === "files" || tab === "packs" || tab === "history")) {
      onSelectTab("overview");
    }
  }, [simple, tab, onSelectTab]);

  useEffect(() => {
    let alive = true;
    api
      .get<ServerIcon>(U("icon"))
      .then((r) => {
        if (alive) setIconUrl(r.exists && r.data_url ? r.data_url : null);
      })
      .catch(() => {});
    api
      .get<Diagnosis>(U("diagnosis"))
      .then((r) => {
        if (alive) setDiag(r.available ? r : null);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [cur, panelGen]);

  const runDiagnose = async () => {
    const r = await run(() => api.post<Diagnosis>(U("diagnose")), t("Diagnosis updated."));
    if (r) setDiag(r.available ? r : null);
  };

  const checkUpdates = async () => {
    setCheckingUpd(true);
    try {
      const r = await api.get<UpdateCheck>(U("update-check"));
      setUpd(r);
      toast(r.note);
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setCheckingUpd(false);
    }
  };

  const installUpdate = async () => {
    if (!upd) return;
    if (!(await ask(t("Install the latest {label} build? CraftDock creates a backup first.", { label: upd.label })))) return;
    setUpdating(true);
    try {
      const r = await api.post<UpdateInstallResult>(U("update"));
      toast(r.msg + (r.backup ? " · " + t("Backup: {file}", { file: r.backup }) : ""));
      setUpd(null);
      refreshList(true);
      onReload();
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setUpdating(false);
    }
  };

  useEffect(() => {
    if (!running) {
      setStats(null);
      return;
    }
    let alive = true;
    const poll = async () => {
      if (document.hidden) return;
      try {
        const s = await api.get<ServerStats>(U("stats"));
        if (alive) setStats(s);
      } catch {
        /* live stats are optional */
      }
    };
    poll();
    const timer = window.setInterval(poll, 2000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [running, cur]);

  useEffect(() => {
    if (meta.status !== "stopped" || !meta.port_in_use) {
      setFreePort(null);
      return;
    }
    let alive = true;
    api
      .get<{ free: number | null }>("port", { port: Math.min(meta.port + 1, 65535) })
      .then((r) => {
        if (alive && r.free) setFreePort(r.free);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [meta.status, meta.port_in_use, meta.port]);

  const stTxt = running
    ? (meta.status === "ready" ? t("Running") : t("Starting…")) +
      (meta.uptime ? " " + t("for {uptime}", { uptime: fmtUptime(meta.uptime) }) : "")
    : t("Stopped");

  const doStop = async () => {
    const r = await run(() => api.post(U("stop")));
    if (!r) return;
    window.setTimeout(() => {
      refreshList(true);
      onReload();
    }, 3000);
  };

  const doRestart = async () => {
    const r = await run(() => api.post(U("restart")));
    if (!r) return;
    toast(t("Restarting the server…"));
    window.setTimeout(() => {
      refreshList(true);
      onReload();
    }, 3000);
  };

  const doForceStop = async () => {
    const r = await run(() => api.post(U("orphan-stop")), t("Old server process stopped."));
    if (r) {
      refreshList(true);
      onReload();
    }
  };

  const useFreePort = async () => {
    if (!freePort) return;
    const r = await run(() => api.put(U(""), { port: freePort }), t("Port changed to {port}.", { port: freePort }));
    if (r) onReload();
  };

  const doPaper = async () => {
    const r = await run(() => api.post(U("paper")), (res: any) => res.msg);
    if (r) onReload();
  };

  const doStart = async () => {
    const r = await run(() => api.post(U("start")));
    if (!r) return;
    const st = S.current;
    st.logs.lines = [];
    st.logs.next = 0;
    st.logs.file = "live";
    await refreshList(true);
    onSelectTab("logs");
  };

  const doStartSafe = async () => {
    if (
      !(await ask(
        t(
          'Start "{name}" in safe mode?\nMods and plugins are temporarily disabled to check whether the server starts without them. Everything is restored automatically when the server stops.',
          { name: meta.name },
        ),
      ))
    )
      return;
    const r = await run(
      () => api.post(U("start"), { safe_mode: true }),
      t("Server started in safe mode."),
    );
    if (!r) return;
    const st = S.current;
    st.logs.lines = [];
    st.logs.next = 0;
    st.logs.file = "live";
    await refreshList(true);
    onSelectTab("logs");
  };

  const doExport = async () => {
    const r = await runExport(
      () => api.post<ExportResult>(U("export"), {}),
      (res) => t("Server exported: {path} ({size})", { path: res.path, size: fmtSize(res.size) }),
    );
    if (r) onReload();
  };

  const openFolder = (which: string) => {
    api.post(U("open-folder"), { which }).catch((e) => toast(e.message, true));
  };

  const openDuplicate = () => {
    setDupName(`${meta.name}-copy`);
    setDupContent(true);
    setDupWorlds(true);
    setDupOpen(true);
  };

  const doDuplicate = async () => {
    const name = dupName.trim();
    if (!name) {
      toast(t("Enter a server name."), true);
      return;
    }
    setDupBusy(true);
    try {
      const r = await api.post<{ ok: boolean; name: string; port: number }>(U("duplicate"), {
        name,
        include_content: dupContent,
        include_worlds: dupWorlds,
      });
      toast(t("Server duplicated as {name} (port {port}).", { name: r.name, port: r.port }));
      setDupOpen(false);
      await refreshList(true);
      onOpenServer(r.name);
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setDupBusy(false);
    }
  };

  const toggleEula = async (checked: boolean) => {
    await runBg(() => api.put(U(""), { eula: checked }));
    onReload();
  };

  const eulaLink = (e: React.MouseEvent) => {
    e.preventDefault();
    openUrl("https://aka.ms/MinecraftEULA").catch((err) => toast(err.message, true));
  };

  return (
    <>
      <div className="head">
        <div className="sicon">
          {iconUrl ? <img src={iconUrl} alt="" /> : <Icon name="cube" size={30} />}
        </div>
        <div className="hmain">
          <h3>{meta.name}</h3>
          <div className="sub">
            <span>
              {label} {meta.mc_version}
            </span>
            <span className="sep">·</span>
            <span className={"dot " + meta.status} />
            <span>{stTxt}</span>
          </div>
        </div>
        {running && meta.status === "ready" && stats?.running && (
          <div className="chips hstats">
            {stats.cpu != null && (
              <span className="chip" title={t("CPU used by the server process")}>
                CPU {stats.cpu.toFixed(0)}%
              </span>
            )}
            {stats.mem != null && (
              <span className="chip" title={t("Memory used by the server")}>
                {Math.round(stats.mem / 1048576)} / {Math.round((stats.mem_max || 0) / 1048576)} MB
              </span>
            )}
          </div>
        )}
        {running ? (
          <>
            <button title={t("Restart the server")} disabled={busy} onClick={doRestart}>
              <Icon name="swap" size={16} />
              {t("Restart")}
            </button>
            <button className="stop" disabled={busy} onClick={doStop}>
              <Icon name="stop" size={16} />
              {t("Stop")}
            </button>
          </>
        ) : !meta.has_jar ? (
          <button className="primary" disabled={busy} onClick={doPaper}>
            <Icon name="download" size={16} />
            {t("Download {label}", { label })}
          </button>
        ) : (
          <>
            <button className="primary" disabled={busy} onClick={doStart}>
              <Icon name="play" size={16} />
              {t("Start")}
            </button>
            {!simple && (
              <button
                disabled={busy}
                title={t("Start without mods/plugins (safe mode)")}
                onClick={doStartSafe}
              >
                <Icon name="play" size={16} />
                {t("Safe mode")}
              </button>
            )}
          </>
        )}
        <button className="icon-btn" title={t("Server settings")} onClick={() => onOpenSettings("general")}>
          <Icon name="gear" size={20} />
        </button>
        <MenuButton
          className="icon-btn"
          title={t("More options")}
          icon="dots"
          size={20}
          items={[
            {
              label: t("Check server updates"),
              icon: "refresh",
              disabled: checkingUpd,
              onClick: checkUpdates,
            },
            ...(simple
              ? []
              : [
                  { label: t("Open server folder"), icon: "folder" as IconName, onClick: () => openFolder("server") },
                  { label: t("Export server (.zip)"), icon: "download" as IconName, onClick: doExport },
                  {
                    label: t("Duplicate server (copy settings)"),
                    icon: "copy" as IconName,
                    disabled: running || busy || dupBusy,
                    onClick: openDuplicate,
                  },
                  { label: t("Open backups folder"), icon: "download" as IconName, onClick: () => openFolder("backups") },
                ]),
            {
              label: t("Delete server"),
              icon: "trash",
              danger: true,
              disabled: running,
              onClick: () => {
                onDeleteServer();
              },
            },
          ]}
        />
      </div>

      {meta.safe_mode_active ? (
        <div className="note" style={{ margin: "14px 0 0" }}>
          <b>{t("Safe mode is active")}</b>
          <p className="small muted" style={{ margin: "4px 0 0" }}>
            {t(
              "This server is running without its mods and plugins. They are restored automatically when the server stops.",
            )}
          </p>
        </div>
      ) : null}

      {meta.orphan_pid ? (
        <div className="note" style={{ margin: "14px 0 0" }}>
          <b>{t("Old server process still running")}</b>
          <p className="small muted" style={{ margin: "4px 0 8px" }}>
            {t(
              "An instance of this server from a previous CraftDock session is still running (PID {pid}). It may be holding port {port}. Stop it before starting the server again.",
              { pid: meta.orphan_pid, port: meta.port },
            )}
          </p>
          <button className="stop" disabled={busy} onClick={doForceStop}>
            <Icon name="stop" size={16} />
            {t("Force stop")}
          </button>
        </div>
      ) : null}

      {meta.status === "stopped" && meta.port_in_use && !meta.orphan_pid ? (
        <div className="note" style={{ margin: "14px 0 0" }}>
          <b>{t("Port {port} is already in use", { port: meta.port })}</b>
          <p className="small muted" style={{ margin: "4px 0 8px" }}>
            {t("Another program is using port {port}, so the server will not start.", { port: meta.port })}
            {freePort && freePort !== meta.port ? " " + t("A free port is {port}.", { port: freePort }) : ""}
          </p>
          {freePort && freePort !== meta.port && (
            <button className="primary" onClick={useFreePort}>
              {t("Use port {port}", { port: freePort })}
            </button>
          )}
        </div>
      ) : null}

      {upd && (
        <div className="note" style={{ margin: "14px 0 0" }}>
          <div className="row">
            <span className="small" style={{ flex: 1 }}>
              {upd.note}
            </span>
            {upd.update_available && upd.installed && (
              <button
                className="primary"
                disabled={running || updating || busy}
                title={running ? t("Stop the server before updating.") : undefined}
                onClick={installUpdate}
              >
                <Icon name="download" size={16} />
                {updating ? t("Updating…") : t("Update to {version}", { version: upd.latest })}
              </button>
            )}
            {upd.update_available && !upd.installed ? (
              <span className="small muted">{t("Use the Download button above.")}</span>
            ) : null}
          </div>
        </div>
      )}

      {diag?.available && diag.kind ? (
        <div className="note diag" style={{ margin: "14px 0 0" }}>
          <div className="row">
            <b style={{ flex: 1 }}>
              <Icon name="cpu" size={15} /> {t("Last problem")}: {diag.title}
            </b>
            {!running && (
              <button onClick={runDiagnose} disabled={busy}>
                <Icon name="refresh" size={15} />
                {t("Analyze again")}
              </button>
            )}
          </div>
          <p className="small" style={{ margin: "6px 0 4px" }}>
            {diag.summary}
          </p>
          {diag.advice ? (
            <p className="small muted" style={{ margin: "0 0 6px" }}>
              {diag.advice}
            </p>
          ) : null}
          {diag.culprit ? (
            <p className="small" style={{ margin: "0 0 6px" }}>
              <b>{t("Likely culprit")}:</b> <code>{diag.culprit}</code>
            </p>
          ) : null}
          {diag.details && diag.details.length > 0 ? (
            <pre className="diaglog small">{diag.details.join("\n")}</pre>
          ) : null}
        </div>
      ) : null}

      {!meta.eula && (
        <label className="note" style={{ display: "block", margin: "14px 0 0" }}>
          <input type="checkbox" checked={meta.eula} onChange={(e) => toggleEula(e.target.checked)} /> {t("I accept the")}{" "}
          <a href="#" onClick={eulaLink}>
            {t("Mojang EULA")}
          </a>{" "}
          {t("(required to start).")}
        </label>
      )}

      <div className="tabs">
        {TAB_GROUPS.map((group) => {
          const visible = group.tabs.filter((tb) => !(simple && tb.technical));
          if (!visible.length) return null;
          return (
            <div className="tabgroup" key={group.id}>
              <span className="tabgroup-label">{t(group.label as any)}</span>
              <div className="tabgroup-items">
                {visible.map((tb) => (
                  <div
                    key={tb.key}
                    className={"tab" + (tab === tb.key ? " on" : "")}
                    onClick={() => onSelectTab(tb.key)}
                  >
                    <Icon name={tb.icon} size={16} />
                    {t(tb.label as any)}
                  </div>
                ))}
              </div>
            </div>
          );
        })}
      </div>

      <div id="tabbody" className="tabbody">
        {tab === "overview" && (
          <OverviewTab
            key={`overview:${panelGen}`}
            cur={cur}
            meta={meta}
            stats={stats}
            simple={simple}
            javaReady={javaReady}
            onSelectTab={onSelectTab}
            onReload={onReload}
            onOpenSettings={onOpenSettings}
            onOpenAppSettings={onOpenAppSettings}
          />
        )}
        {tab === "content" &&
          (S.current.cview === "browse" ? (
            <BrowseView
              key={`browse:${panelGen}`}
              cur={cur}
              meta={meta}
              S={S}
              onBack={() => {
                S.current.cview = "installed";
                onReload();
              }}
            />
          ) : (
            <ContentTab
              key={`content:${panelGen}`}
              cur={cur}
              meta={meta}
              S={S}
              onBrowse={() => {
                S.current.cview = "browse";
                onReload();
              }}
            />
          ))}
        {tab === "players" && <PlayersTab key={`players:${panelGen}`} cur={cur} meta={meta} />}
        {tab === "files" && (
          <FilesTab
            key={`files:${panelGen}`}
            cur={cur}
            meta={meta}
            S={S}
            onEdit={(path) => onEdit(cur, path)}
          />
        )}
        {tab === "worlds" && (
          <WorldsTab
            key={`worlds:${panelGen}`}
            cur={cur}
            meta={meta}
            onReload={onReload}
            onOpenSettings={onOpenSettings}
          />
        )}
        {tab === "packs" && <PacksTab key={`packs:${panelGen}`} cur={cur} meta={meta} />}
        {tab === "history" && (
          <HistoryTab key={`history:${panelGen}`} cur={cur} meta={meta} onReload={onReload} />
        )}
        {tab === "backups" && (
          <BackupsTab
            key={`backups:${panelGen}`}
            cur={cur}
            meta={meta}
            onReload={onReload}
            onOpenSettings={() => onOpenSettings("network")}
          />
        )}
        {tab === "logs" && <ConsoleTab key={`logs:${panelGen}`} cur={cur} meta={meta} S={S} />}
        {tab === "share" && <ShareTab key={`share:${panelGen}`} cur={cur} meta={meta} />}
      </div>

      {dupOpen && (
        <Modal className="compact" onClose={() => (dupBusy ? undefined : setDupOpen(false))}>
          <div className="dh">
            <h3 style={{ flex: 1, minWidth: 0, margin: 0 }}>{t("Duplicate server")}</h3>
            <button className="ghost" title={t("Close")} disabled={dupBusy} onClick={() => setDupOpen(false)}>
              <Icon name="x" size={20} />
            </button>
          </div>
          <div className="db">
            <p className="small muted" style={{ marginTop: 0 }}>
              {t(
                "Creates a copy of this server to test a new version or a new setup without touching the original. The copy is stopped, gets a new free port and never copies logs, cache or backups.",
              )}
            </p>
            <label style={{ display: "block", marginBottom: 12 }}>
              <span className="small muted">{t("Name of the copy")}</span>
              <input
                autoFocus
                value={dupName}
                onChange={(e) => setDupName(e.target.value)}
                maxLength={64}
                style={{ width: "100%", marginTop: 4 }}
                disabled={dupBusy}
                placeholder={t("e.g. My server - test")}
              />
            </label>
            <label className="row" style={{ gap: 8, marginBottom: 8 }}>
              <input
                type="checkbox"
                checked={dupContent}
                onChange={(e) => setDupContent(e.target.checked)}
                disabled={dupBusy}
              />
              <span>
                {t("Copy mods/plugins and their configs")}
                <span className="small muted"> — {t("uncheck to start clean with only the server settings")}</span>
              </span>
            </label>
            <label className="row" style={{ gap: 8, marginBottom: 12 }}>
              <input
                type="checkbox"
                checked={dupWorlds}
                onChange={(e) => setDupWorlds(e.target.checked)}
                disabled={dupBusy}
              />
              <span>
                {t("Copy worlds")}
                <span className="small muted"> — {t("uncheck for a fresh new world")}</span>
              </span>
            </label>
            <div className="row" style={{ justifyContent: "flex-end" }}>
              <button disabled={dupBusy} onClick={() => setDupOpen(false)}>
                {t("Cancel")}
              </button>
              <button className="primary" disabled={dupBusy} onClick={doDuplicate}>
                <Icon name="copy" size={16} />
                {dupBusy ? t("Duplicating…") : t("Duplicate")}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </>
  );
}
