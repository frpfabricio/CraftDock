import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, confirmClose } from "./api";
import { Icon } from "./icons";
import { LangProvider, useI18n } from "./i18n";
import { freshPanelState, type PanelState } from "./state";
import {
  DEFAULT_SERVER_TYPES,
  typeLabel,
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
import { Dashboard } from "./Dashboard";
import { EditorModal } from "./EditorModal";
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
  const [dashOpen, setDashOpen] = useState(false);
  const curRef = useRef<string | null>(null);
  const [metaState, setMetaState] = useState<{ name: string; meta: ServerMeta } | null>(null);
  const metaRef = useRef<ServerMeta | null>(null);
  const [tab, setTab] = useState<TabKey>("content");
  const [panelGen, setPanelGen] = useState(0);
  const [reloadTick, setReloadTick] = useState(0);
  const [placeholder, setPlaceholder] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [newOpen, setNewOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [appSettingsPage, setAppSettingsPage] = useState<string | null>(null);
  const [serverSettingsPage, setServerSettingsPage] = useState<string | null>(null);
  const [editor, setEditor] = useState<{ server: string; path: string } | null>(null);
  const [closePrompt, setClosePrompt] = useState(false);
  const [notices, setNotices] = useState<string[]>([]);
  const [javaInfo, setJavaInfo] = useState<JavaInfo | null>(null);

  const S = useRef<PanelState>(freshPanelState());
  const blockReloadRef = useRef(false);

  const meta = metaState && metaState.name === cur ? metaState.meta : null;
  metaRef.current = meta;
  blockReloadRef.current =
    newOpen || importOpen || appSettingsPage !== null || serverSettingsPage !== null || editor !== null;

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

  const fetchNotices = useCallback(async () => {
    try {
      const r = await api.get<{ notices: string[] }>("notices");
      if (r.notices && r.notices.length) {
        setNotices((prev) => [...prev, ...r.notices].slice(-6));
      }
    } catch {
      /* background feature: ignore */
    }
  }, []);

  const loadJavaInfo = useCallback(async () => {
    try {
      const r = await api.get<JavaInfo>("java");
      setJavaInfo(r);
    } catch {
      /* onboarding hint only */
    }
  }, []);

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
    loadJavaInfo();
  }, [refreshList, fetchNotices, loadJavaInfo, toast]);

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
  }, [refreshList, reloadPanel, fetchNotices]);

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
    (name: string) => {
      const same = curRef.current === name;
      setDashOpen(false);
      S.current = freshPanelState();
      setTab("content");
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
    if (!(await ask(t('Delete the server "{name}" and its world? Its backups are kept.', { name })))) return false;
    try {
      await api.del(`servers/${enc(name)}`);
    } catch (e: any) {
      toast(e.message, true);
      return false;
    }
    curRef.current = null;
    setCur(null);
    setMetaState(null);
    setPlaceholder(t("Server deleted."));
    refreshList(true);
    return true;
  }, [ask, toast, refreshList, t]);

  const openServerSettings = (page: string) => setServerSettingsPage(page);

  const closeServerSettings = () => {
    setServerSettingsPage(null);
    refreshList(true);
    reloadPanel();
  };

  const closeAppSettings = () => {
    setAppSettingsPage(null);
    loadJavaInfo();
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
              <h2>{t("Servers")}</h2>
              <button
                className={"dashbtn" + (dashOpen ? " on" : "")}
                onClick={() => {
                  setDashOpen(true);
                  refreshList(true);
                }}
              >
                <Icon name="box" size={16} />
                {t("Dashboard")}
              </button>
              <div className="srv-list">
                {servers.length ? (
                  servers.map((s) => (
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
                      <span className={"dot " + s.status} title={s.status} />
                    </div>
                  ))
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
            {dashOpen ? (
              <Dashboard
                onOpenServer={(name) => {
                  setDashOpen(false);
                  select(name);
                }}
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
                        {t("Choose Paper, Purpur, Fabric, Forge or NeoForge and a Minecraft version. CraftDock downloads the files from their official sources.")}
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
                onSelectTab={selectTab}
                onReload={reloadPanel}
                refreshList={refreshList}
                onOpenSettings={openServerSettings}
                onDeleteServer={deleteServer}
                onEdit={(server, path) => setEditor({ server, path })}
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

      {appSettingsPage !== null && (
        <AppSettingsModal
          key="app-settings"
          initialPage={appSettingsPage}
          onClose={closeAppSettings}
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
              <span>{n}</span>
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
