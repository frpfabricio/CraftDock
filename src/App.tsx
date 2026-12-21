import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { check as checkAppUpdate } from "@tauri-apps/plugin-updater";
import { api, confirmClose, openUrl } from "./api";
import { CHANGELOG_URL, LATEST_RELEASE_URL } from "./links";
import { Icon } from "./icons";
import { LangProvider, useI18n } from "./i18n";
import { freshPanelState, type PanelState } from "./state";
import {
  DEFAULT_SERVER_TYPES,
  typeLabel,
  type ActivityItem,
  type JavaInfo,
  type ServerListEntry,
  type ServerMeta,
  type ServerTypeInfo,
} from "./types";
import { DialogProvider, Modal, ToastProvider, useAsk, useToast } from "./ui";
import { enc } from "./utils";
import { ServerPanel, type TabKey } from "./ServerPanel";
import { NewServerModal } from "./NewServerModal";
import { ImportServerModal } from "./ImportServerModal";
import { SettingsModal } from "./SettingsModal";
import { AppSettingsModal } from "./AppSettingsModal";
import { loadAppearance } from "./appearance";
import { Dashboard } from "./Dashboard";
import { EditorModal } from "./EditorModal";
import { localizeNotice } from "./notices";
import { TrashModal } from "./TrashModal";
import { ActivityCenter } from "./ActivityCenter";
import { loadMode, saveMode, type UiMode } from "./mode";
import logoWhite from "./assets/logo-white.png";

export default function App() {
  return (
    <LangProvider>
      <ToastProvider>
        <DialogProvider>
          <Shell />
        </DialogProvider>
      </ToastProvider>
    </LangProvider>
  );
}

function Shell() {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();

  const [types, setTypes] = useState<ServerTypeInfo[]>(DEFAULT_SERVER_TYPES);
  const [servers, setServers] = useState<ServerListEntry[]>([]);
  const [cur, setCur] = useState<string | null>(null);
  const [dashOpen, setDashOpen] = useState(true);
  const curRef = useRef<string | null>(null);
  const [metaState, setMetaState] = useState<{ name: string; meta: ServerMeta } | null>(null);
  const metaRef = useRef<ServerMeta | null>(null);
  const [tab, setTab] = useState<TabKey>("overview");
  const [panelGen, setPanelGen] = useState(0);
  const [reloadTick, setReloadTick] = useState(0);
  const [placeholder, setPlaceholder] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [newOpen, setNewOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [appSettingsPage, setAppSettingsPage] = useState<string | null>(null);
  const [serverSettingsPage, setServerSettingsPage] = useState<string | null>(null);
  const [trashOpen, setTrashOpen] = useState(false);
  const [editor, setEditor] = useState<{ server: string; path: string } | null>(null);
  const [closePrompt, setClosePrompt] = useState(false);
  const [notices, setNotices] = useState<string[]>([]);
  const [activity, setActivity] = useState<ActivityItem[]>([]);
  const [activityOpen, setActivityOpen] = useState(false);
  const [actSeen, setActSeen] = useState<number>(() => {
    try {
      return Number(localStorage.getItem("craftdock.seenActivity") || 0) || 0;
    } catch {
      return 0;
    }
  });
  const [mode, setModeState] = useState<UiMode>(loadMode);
  const simple = mode === "simple";
  const [javaInfo, setJavaInfo] = useState<JavaInfo | null>(null);
  const [appUpdate, setAppUpdate] = useState<{ version: string; date?: string; body?: string } | null>(null);
  const [appVersion, setAppVersion] = useState("");
  const [srvQ, setSrvQ] = useState("");
  const [favOnly, setFavOnly] = useState(false);
  const [srvSort, setSrvSort] = useState<"name" | "name-desc" | "status">(() => {
    try {
      const v = localStorage.getItem("craftdock.srvSort");
      return v === "name-desc" || v === "status" ? v : "name";
    } catch {
      return "name";
    }
  });
  const [favs, setFavs] = useState<Set<string>>(() => {
    try {
      const raw = JSON.parse(localStorage.getItem("craftdock.favs") || "[]");
      return new Set(Array.isArray(raw) ? raw.filter((x) => typeof x === "string") : []);
    } catch {
      return new Set();
    }
  });

  const S = useRef<PanelState>(freshPanelState());
  const blockReloadRef = useRef(false);

  const meta = metaState && metaState.name === cur ? metaState.meta : null;
  metaRef.current = meta;
  blockReloadRef.current =
    newOpen ||
    importOpen ||
    appSettingsPage !== null ||
    serverSettingsPage !== null ||
    trashOpen ||
    activityOpen ||
    editor !== null;

  const listSigRef = useRef("");
  const refreshList = useCallback(
    async (silent = false): Promise<ServerListEntry[]> => {
      try {
        const r = await api.get<{ servers: ServerListEntry[] }>("servers");
        const list = r.servers || [];
        const sig = JSON.stringify([curRef.current, list]);
        if (sig !== listSigRef.current) {
          listSigRef.current = sig;
          setServers(list);
        }
        return list;
      } catch (e: any) {
        if (!silent) toast(e.message, true);
        return [];
      }
    },
    [toast],
  );

  const reloadPanel = useCallback(() => setReloadTick((x) => x + 1), []);

  const fetchActivity = useCallback(async () => {
    try {
      const r = await api.get<{ items: ActivityItem[] }>("activity");
      setActivity(r.items || []);
    } catch {
      /* background feature: ignore */
    }
  }, []);

  const fetchNotices = useCallback(async () => {
    try {
      const r = await api.get<{ notices: string[] }>("notices");
      if (r.notices && r.notices.length) {
        setNotices((prev) => [...prev, ...r.notices].slice(-6));
        fetchActivity();
      }
    } catch {
      /* background feature: ignore */
    }
  }, [fetchActivity]);

  const loadJavaInfo = useCallback(async () => {
    try {
      const r = await api.get<JavaInfo>("java");
      setJavaInfo(r);
    } catch {
      /* onboarding hint only */
    }
  }, []);

  // Save favorites and sort choice locally.
  useEffect(() => {
    try {
      localStorage.setItem("craftdock.favs", JSON.stringify([...favs]));
    } catch {
      /* preferences are optional */
    }
  }, [favs]);

  useEffect(() => {
    try {
      localStorage.setItem("craftdock.srvSort", srvSort);
    } catch {
      /* preferences are optional */
    }
  }, [srvSort]);

  useEffect(() => {
    saveMode(mode);
  }, [mode]);

  useEffect(() => {
    try {
      localStorage.setItem("craftdock.seenActivity", String(actSeen));
    } catch {
      /* preferences are optional */
    }
  }, [actSeen]);

  // While the notifications/activity panel is open, new entries are marked as seen.
  useEffect(() => {
    if (!activityOpen || !activity.length) return;
    const max = activity.reduce((m, i) => Math.max(m, i.ts), 0);
    if (max > actSeen) setActSeen(max);
  }, [activity, activityOpen, actSeen]);

  // In-app update notice on startup: checks silently, never downloads anything.
  useEffect(() => {
    let alive = true;
    getVersion()
      .then((v) => {
        if (alive && v) setAppVersion(v);
      })
      .catch(() => {});
    const timer = window.setTimeout(async () => {
      try {
        const u = await checkAppUpdate({ timeout: 15000 });
        if (!u) return;
        const info = { version: u.version, date: u.date, body: u.body };
        u.close().catch(() => {});
        if (!alive) return;
        let dismissed = "";
        try {
          dismissed = localStorage.getItem("craftdock.dismissedUpdate") || "";
        } catch {
          /* ignore */
        }
        if (dismissed && dismissed === info.version) return;
        setAppUpdate(info);
      } catch {
        /* update check is optional */
      }
    }, 1800);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, []);

  const dismissUpdate = (forever: boolean) => {
    if (forever && appUpdate) {
      try {
        localStorage.setItem("craftdock.dismissedUpdate", appUpdate.version);
      } catch {
        /* ignore */
      }
    }
    setAppUpdate(null);
  };

  const toggleFav = (name: string) => {
    setFavs((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  const visibleServers = servers
    .filter((s) => !favOnly || favs.has(s.name))
    .filter((s) => {
      const q = srvQ.trim().toLowerCase();
      if (!q) return true;
      return `${s.name} ${typeLabel(s.server_type)} ${s.mc_version}`.toLowerCase().includes(q);
    })
    .sort((a, b) => {
      if (srvSort === "status") {
        const rank = (s: ServerListEntry) => (s.status === "ready" ? 0 : s.status === "starting" ? 1 : 2);
        return rank(a) - rank(b) || a.name.localeCompare(b.name);
      }
      return srvSort === "name-desc" ? b.name.localeCompare(a.name) : a.name.localeCompare(b.name);
    });

  // Initial data: supported server types, the server list and Java status for onboarding.
  useEffect(() => {
    api
      .get<{ types: ServerTypeInfo[] }>("servertypes")
      .then((r) => {
        if (r.types && r.types.length) setTypes(r.types);
      })
      .catch(() => {});
    refreshList();
    fetchNotices();
    fetchActivity();
    loadJavaInfo();
    loadAppearance();
  }, [refreshList, fetchNotices, fetchActivity, loadJavaInfo, toast]);

  // Load the selected server's metadata. Every load bumps panelGen so tabs refetch.
  useEffect(() => {
    if (!cur) return;
    let alive = true;
    (async () => {
      try {
        const m = await api.get<ServerMeta>(`servers/${enc(cur)}`);
        if (!alive) return;
        setMetaState({ name: cur, meta: m });
        setPanelGen((g) => g + 1);
        setLoadError(null);
      } catch (e: any) {
        if (!alive) return;
        setLoadError(e.message);
        toast(e.message, true);
      }
    })();
    return () => {
      alive = false;
    };
  }, [cur, reloadTick, toast]);

  // Background status polling (every 4 s, slower when hidden).
  useEffect(() => {
    let cancelled = false;
    const poll = async () => {
      if (document.hidden) return;
      const list = await refreshList(true);
      if (cancelled) return;
      fetchNotices();
      fetchActivity();
      const name = curRef.current;
      const m = metaRef.current;
      const s = list.find((x) => x.name === name);
      if (m && s && s.status !== m.status && !blockReloadRef.current) reloadPanel();
    };
    const timer = window.setInterval(poll, 4000);
    const onVis = () => {
      if (!document.hidden) poll();
    };
    document.addEventListener("visibilitychange", onVis);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [refreshList, reloadPanel, fetchNotices, fetchActivity]);

  // Native close request from the Rust side: only fires when a server is running.
  useEffect(() => {
    let dead = false;
    let unlisten: (() => void) | undefined;
    listen("close-requested", () => setClosePrompt(true))
      .then((f) => {
        if (dead) f();
        else unlisten = f;
      })
      .catch(() => {});
    return () => {
      dead = true;
      unlisten?.();
    };
  }, []);

  const select = useCallback(
    (name: string, initialTab?: TabKey) => {
      const same = curRef.current === name;
      setDashOpen(false);
      S.current = freshPanelState();
      setTab(initialTab ?? "overview");
      setPlaceholder(null);
      setLoadError(null);
      if (!same) {
        curRef.current = name;
        setMetaState(null);
        setCur(name);
      } else {
        reloadPanel();
      }
      refreshList(true);
    },
    [refreshList, reloadPanel],
  );

  const selectTab = useCallback(
    (k: TabKey) => {
      if (k === "content") S.current.cview = "installed";
      setTab(k);
      reloadPanel();
    },
    [reloadPanel],
  );

  const deleteServer = useCallback(async (): Promise<boolean> => {
    const name = curRef.current;
    if (!name) return false;
    if (
      !(await ask(
        t(
          'Delete the server "{name}"? It is moved to the Trash and can be restored for 7 days. Its backups are kept.',
          { name },
        ),
      ))
    )
      return false;
    try {
      await api.del(`servers/${enc(name)}`);
    } catch (e: any) {
      toast(e.message, true);
      return false;
    }
    curRef.current = null;
    setCur(null);
    setMetaState(null);
    setPlaceholder(t("Server moved to the Trash."));
    setDashOpen(true);
    refreshList(true);
    fetchActivity();
    return true;
  }, [ask, toast, refreshList, t, fetchActivity]);

  const changeMode = useCallback(
    (m: UiMode) => {
      setModeState(m);
      if (m === "simple" && (tab === "files" || tab === "packs" || tab === "history")) {
        setTab("overview");
      }
    },
    [tab],
  );

  const openActivity = () => {
    setActivityOpen(true);
    fetchActivity();
    const max = activity.reduce((m, i) => Math.max(m, i.ts), 0);
    if (max > actSeen) setActSeen(max);
  };

  const clearActivity = async () => {
    try {
      await api.del("activity");
      setActivity([]);
      setActSeen(0);
      toast(t("History cleared."));
    } catch (e: any) {
      toast(e.message, true);
      throw e;
    }
  };

  const openServerSettings = (page: string) => setServerSettingsPage(page);

  const closeServerSettings = () => {
    setServerSettingsPage(null);
    refreshList(true);
    reloadPanel();
    fetchActivity();
  };

  const closeAppSettings = () => {
    setAppSettingsPage(null);
    loadJavaInfo();
    reloadPanel();
    fetchActivity();
  };

  const doClose = async () => {
    try {
      await confirmClose();
    } catch (e: any) {
      toast(e?.message ?? String(e), true);
      setClosePrompt(false);
    }
  };

  const runningCount = servers.filter((s) => s.status !== "stopped").length;
  const unseen = activity.reduce((n, i) => (i.ts > actSeen ? n + 1 : n), 0);

  return (
    <>
      <div className="app">
        <header className="top">
          <div className="brand">
            <span className="logo">
              <img src={logoWhite} alt="" draggable={false} />
            </span>
            <h1>CraftDock</h1>
            <span className="tagline">{t("Local Minecraft server manager")}</span>
          </div>
          <span className="grow" />
          {runningCount > 0 && (
            <span className="chip ok">
              <span className="dot ready" />
              {t("{n} running", { n: runningCount })}
            </span>
          )}
        </header>
        <main>
          <aside>
            <div className="card side-card">
              <div className="side-head">
                <h2>{t("Servers")}</h2>
                <button
                  className={"icon-btn side-bell" + (unseen > 0 ? " has-new" : "")}
                  title={t("Notifications and activity")}
                  onClick={openActivity}
                >
                  <Icon name="bell" size={17} />
                  {unseen > 0 ? <span className="bell-badge">{unseen > 9 ? "9+" : unseen}</span> : null}
                </button>
              </div>
              <div
                className="mode-switch"
                role="group"
                aria-label={t("Interface mode")}
                title={t("Simple mode hides advanced tabs and options.")}
              >
                <button
                  type="button"
                  className={simple ? "on" : ""}
                  title={t("Simple mode: fewer buttons and tabs, friendly for beginners.")}
                  onClick={() => changeMode("simple")}
                >
                  <Icon name="shield" size={14} />
                  {t("Simple")}
                </button>
                <button
                  type="button"
                  className={!simple ? "on" : ""}
                  title={t("Advanced mode: show every tab and technical option.")}
                  onClick={() => changeMode("advanced")}
                >
                  <Icon name="sliders" size={14} />
                  {t("Advanced")}
                </button>
              </div>
              <button
                className={"dashbtn" + (dashOpen ? " on" : "")}
                onClick={() => {
                  setDashOpen(true);
                  refreshList(true);
                  fetchActivity();
                }}
              >
                <Icon name="home" size={16} />
                {t("Server hub")}
              </button>
              <div className="srv-tools">
                <input
                  className="srv-search"
                  placeholder={t("Search servers…")}
                  value={srvQ}
                  onChange={(e) => setSrvQ(e.target.value)}
                />
                <div className="row" style={{ gap: 6 }}>
                  <select
                    className="grow"
                    value={srvSort}
                    title={t("Sort servers")}
                    onChange={(e) => setSrvSort(e.target.value as "name" | "name-desc" | "status")}
                  >
                    <option value="name">{t("Name (A-Z)")}</option>
                    <option value="name-desc">{t("Name (Z-A)")}</option>
                    <option value="status">{t("Running first")}</option>
                  </select>
                  <button
                    className={"icon-btn favfilter" + (favOnly ? " on" : "")}
                    title={favOnly ? t("Show all servers") : t("Show favorites only")}
                    onClick={() => setFavOnly((v) => !v)}
                  >
                    <Icon name="star" size={16} />
                  </button>
                </div>
              </div>
              <div className="srv-list">
                {visibleServers.length ? (
                  visibleServers.map((s) => (
                    <div
                      key={s.name}
                      className={"srv" + (s.name === cur ? " sel" : "")}
                      onClick={() => select(s.name)}
                    >
                      <span className="srv-info">
                        <b>{s.name}</b>
                        <span className="muted small">
                          {typeLabel(s.server_type)} {s.mc_version}
                        </span>
                      </span>
                      <span className="srv-right">
                        <button
                          className={"favstar" + (favs.has(s.name) ? " on" : "")}
                          title={favs.has(s.name) ? t("Remove from favorites") : t("Add to favorites")}
                          onClick={(e) => {
                            e.stopPropagation();
                            toggleFav(s.name);
                          }}
                        >
                          <Icon name="star" size={14} />
                        </button>
                        <span className={"dot " + s.status} title={s.status} />
                      </span>
                    </div>
                  ))
                ) : servers.length ? (
                  <p className="muted small" style={{ margin: 0 }}>
                    {t("No servers match this filter.")}
                  </p>
                ) : (
                  <p className="muted small" style={{ margin: 0 }}>
                    {t("No servers yet.")}
                  </p>
                )}
              </div>
            </div>
            <button className="primary newbtn" onClick={() => setNewOpen(true)}>
              <Icon name="plus" size={18} />
              {t("New server")}
            </button>
            <button className="newbtn" onClick={() => setImportOpen(true)}>
              <Icon name="upload" size={18} />
              {t("Import server")}
            </button>
            <div className="side-foot">
              <button className="side-trash" title={t("Trash")} onClick={() => setTrashOpen(true)}>
                <Icon name="trash" size={18} />
                <span>{t("Trash")}</span>
              </button>
              <button
                className="side-settings"
                title={t("App settings")}
                onClick={() => setAppSettingsPage("language")}
              >
                <Icon name="gear" size={18} />
                <span>{t("App settings")}</span>
              </button>
            </div>
          </aside>
          <section className={"card panel" + (cur && meta && tab === "logs" && !dashOpen ? " console-panel" : "")}>
            {dashOpen && servers.length > 0 ? (
              <Dashboard
                onOpenServer={(name, initialTab) => {
                  setDashOpen(false);
                  select(name, initialTab);
                }}
                onOpenActivity={openActivity}
                onNewServer={() => setNewOpen(true)}
                onImportServer={() => setImportOpen(true)}
                activity={activity}
              />
            ) : !cur && servers.length === 0 && !placeholder ? (
              <div className="onboard">
                <div className="ob-head">
                  <span className="ob-logo">
                    <img src={logoWhite} alt="" draggable={false} />
                  </span>
                  <div>
                    <h2>{t("Welcome to CraftDock")}</h2>
                    <p className="muted">{t("Create your first local Minecraft server in a few steps.")}</p>
                  </div>
                </div>
                <ol className="ob-steps">
                  <li className={"ob-step" + (javaInfo?.effective_path ? " ok" : "")}>
                    <span className="ob-mark">
                      {javaInfo?.effective_path ? <Icon name="check" size={16} /> : <Icon name="cpu" size={16} />}
                    </span>
                    <div className="ob-body">
                      <b>{t("Java 21")}</b>
                      <span className="muted small">
                        {javaInfo?.effective_path
                          ? javaInfo.effective_version
                            ? t("Java {version} is ready.", { version: javaInfo.effective_version })
                            : t("Java is ready.")
                          : javaInfo
                            ? t("No Java was found. Download portable Java 21 (no admin rights needed) or set a path.")
                            : t("Checking Java…")}
                      </span>
                    </div>
                    <button onClick={() => setAppSettingsPage("java")}>
                      {javaInfo?.effective_path ? t("Java settings") : t("Set up Java")}
                    </button>
                  </li>
                  <li className="ob-step">
                    <span className="ob-mark">
                      <Icon name="sliders" size={16} />
                    </span>
                    <div className="ob-body">
                      <b>{t("Default memory")}</b>
                      <span className="muted small">
                        {t("New servers start with {ram} MB of RAM. You can change it for each server later.", {
                          ram: javaInfo?.default_ram || 4096,
                        })}
                      </span>
                    </div>
                    <button onClick={() => setAppSettingsPage("java")}>{t("Change")}</button>
                  </li>
                  <li className="ob-step">
                    <span className="ob-mark">
                      <Icon name="cube" size={16} />
                    </span>
                    <div className="ob-body">
                      <b>{t("Create a server")}</b>
                      <span className="muted small">
                        {t("Choose Paper, Purpur, Vanilla, Fabric, Quilt, Forge or NeoForge and a Minecraft version. CraftDock downloads the files from their official sources.")}
                      </span>
                    </div>
                    <div className="ob-actions">
                      <button className="primary" onClick={() => setNewOpen(true)}>
                        <Icon name="plus" size={16} />
                        {t("New server")}
                      </button>
                      <button onClick={() => setImportOpen(true)}>
                        <Icon name="upload" size={16} />
                        {t("Import server")}
                      </button>
                    </div>
                  </li>
                </ol>
                <p className="ob-legal muted small">
                  {t("CraftDock is not an official Minecraft product and is not approved by or associated with Mojang or Microsoft.")}{" "}
                  <button className="linkbtn" onClick={() => setAppSettingsPage("updates")}>
                    {t("License and privacy")}
                  </button>
                </p>
              </div>
            ) : !cur ? (
              <div className="empty">
                <div className="empty-icon">
                  {placeholder ? <Icon name="check" size={28} /> : <Icon name="cube" size={30} />}
                </div>
                <p className="muted">{placeholder || t("Create or select a server on the left.")}</p>
                {!placeholder && (
                  <div className="row" style={{ gap: 10 }}>
                    <button className="primary" onClick={() => setNewOpen(true)}>
                      <Icon name="plus" size={16} />
                      {t("New server")}
                    </button>
                    <button onClick={() => setImportOpen(true)}>
                      <Icon name="upload" size={16} />
                      {t("Import server")}
                    </button>
                  </div>
                )}
              </div>
            ) : !meta ? (
              loadError ? (
                <div className="empty">
                  <p className="warnbox">{loadError}</p>
                  <button onClick={reloadPanel}>{t("Retry")}</button>
                </div>
              ) : (
                <div className="empty">
                  <p className="muted">{t("Loading…")}</p>
                </div>
              )
            ) : (
              <ServerPanel
                key={cur}
                cur={cur}
                meta={meta}
                tab={tab}
                panelGen={panelGen}
                S={S}
                simple={simple}
                javaReady={!!javaInfo?.effective_path}
                onSelectTab={selectTab}
                onReload={reloadPanel}
                refreshList={refreshList}
                onOpenSettings={openServerSettings}
                onOpenAppSettings={(page) => setAppSettingsPage(page)}
                onDeleteServer={deleteServer}
                onEdit={(server, path) => setEditor({ server, path })}
                onOpenServer={select}
              />
            )}
          </section>
        </main>
      </div>

      {newOpen && (
        <NewServerModal
          types={types}
          onClose={() => setNewOpen(false)}
          onCreated={(name) => {
            setNewOpen(false);
            select(name);
          }}
        />
      )}

      {importOpen && (
        <ImportServerModal
          types={types}
          onClose={() => setImportOpen(false)}
          onImported={(name) => {
            setImportOpen(false);
            refreshList(true);
            select(name);
          }}
        />
      )}

      {serverSettingsPage !== null && cur && (
        <SettingsModal
          key={cur}
          cur={cur}
          initialPage={serverSettingsPage}
          onClose={closeServerSettings}
          onDeleteServer={deleteServer}
        />
      )}

      {activityOpen && (
        <ActivityCenter
          items={activity}
          onClose={() => {
            setActivityOpen(false);
            fetchActivity();
          }}
          onOpenServer={(name) => {
            setActivityOpen(false);
            select(name);
          }}
          onClear={clearActivity}
        />
      )}

      {trashOpen && (
        <TrashModal
          onClose={() => setTrashOpen(false)}
          onChanged={() => {
            refreshList(true);
            reloadPanel();
          }}
        />
      )}

      {appSettingsPage !== null && (
        <AppSettingsModal
          key="app-settings"
          initialPage={appSettingsPage}
          onClose={closeAppSettings}
          mode={mode}
          onModeChange={changeMode}
        />
      )}

      {editor && (
        <EditorModal
          key={editor.server + ":" + editor.path}
          cur={editor.server}
          path={editor.path}
          running={cur === editor.server && meta ? meta.status !== "stopped" : false}
          onClose={() => setEditor(null)}
        />
      )}

      {notices.length > 0 && (
        <div className="notice-stack">
          {notices.map((n, i) => (
            <div className="notice" key={i} role="status">
              <span>{localizeNotice(n, t)}</span>
              <button
                className="icon-btn"
                title={t("Dismiss")}
                onClick={() => setNotices((p) => p.filter((_, j) => j !== i))}
              >
                <Icon name="x" size={16} />
              </button>
            </div>
          ))}
        </div>
      )}

      {appUpdate && (
        <Modal className="big" onClose={() => dismissUpdate(false)}>
          <div className="dh">
            <h3 style={{ flex: 1, minWidth: 0, margin: 0 }}>
              {t("CraftDock {version} is available", { version: appUpdate.version })}
            </h3>
            <button className="ghost" title={t("Close")} onClick={() => dismissUpdate(false)}>
              <Icon name="x" size={20} />
            </button>
          </div>
          <div className="db">
            <p>
              {appVersion
                ? t("You are using version {current}. The new version {version} can be downloaded from GitHub.", {
                    current: appVersion,
                    version: appUpdate.version,
                  })
                : t("A new version of CraftDock can be downloaded from GitHub.")}
            </p>
            {appUpdate.date ? (
              <p className="small muted">
                {t("Published on {date}", { date: String(appUpdate.date).slice(0, 10) })}
              </p>
            ) : null}
            {appUpdate.body ? (
              <>
                <b>{t("What's new")}</b>
                <pre className="changelog">{appUpdate.body}</pre>
              </>
            ) : null}
            <p className="small muted">
              {t(
                "CraftDock does not download updates by itself. Open the download page to get the new version and install it over the old one.",
              )}
            </p>
            <div className="row" style={{ flexWrap: "wrap", marginTop: 12 }}>
              <button
                className="primary"
                onClick={() => openUrl(LATEST_RELEASE_URL).catch((e) => toast(e.message, true))}
              >
                <Icon name="external" size={16} />
                {t("Open download page")}
              </button>
              <button onClick={() => openUrl(CHANGELOG_URL).catch((e) => toast(e.message, true))}>
                <Icon name="file" size={16} />
                {t("See what changed")}
              </button>
              <span className="grow" />
              <button onClick={() => dismissUpdate(false)}>{t("Later")}</button>
              <button onClick={() => dismissUpdate(true)}>{t("Do not show this version again")}</button>
            </div>
          </div>
        </Modal>
      )}

      {closePrompt && (
        <Modal top className="ask" onClose={() => setClosePrompt(false)}>
          <p>
            {t(
              "A server is still running. Closing CraftDock will stop it (the world is saved, this can take a few seconds).\n\nClose anyway?",
            )}
          </p>
          <div className="row" style={{ justifyContent: "flex-end" }}>
            <button onClick={() => setClosePrompt(false)}>{t("Cancel")}</button>
            <button className="stop" onClick={doClose}>
              {t("Close")}
            </button>
          </div>
        </Modal>
      )}
    </>
  );
}
