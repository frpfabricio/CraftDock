import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { api } from "./api";
import {
  applyTheme,
  applyUiScale,
  DEFAULT_UI_SCALE,
  MAX_UI_SCALE,
  MIN_UI_SCALE,
  normalizeScale,
  normalizeTheme,
  type ThemeMode,
} from "./appearance";
import { DiagnosticsPanel } from "./DiagnosticsPanel";
import { Icon } from "./icons";
import { useI18n, type Lang } from "./i18n";
import { detectJava, JavaFlagsEditor, JavaPathField, MemorySlider, ramMax, snapRam } from "./JavaMemory";
import type { AppConfig, JavaInfo } from "./types";
import type { UiMode } from "./mode";
import { UpdatesPanel } from "./UpdatesPanel";
import { Modal, Nav, SRow, STitle, Toggle, useRun, useToast, type NavGroups } from "./ui";
import { fmtSize } from "./utils";

export function AppSettingsModal({
  initialPage,
  onClose,
  mode,
  onModeChange,
}: {
  initialPage: string;
  onClose: () => void;
  mode?: UiMode;
  onModeChange?: (mode: UiMode) => void;
}) {
  const toast = useToast();
  const { t, lang, setLang } = useI18n();
  const { busy: javaBusy, run: runJava } = useRun();
  const { busy: installBusy, run: runInstall } = useRun();

  const [page, setPage] = useState(
    ["language", "appearance", "behavior", "discord", "java", "updates", "diagnostics"].includes(initialPage)
      ? initialPage
      : "language",
  );
  const [ji, setJi] = useState<JavaInfo | null>(null);
  const [cfg, setCfg] = useState<AppConfig | null>(null);
  const [scale, setScale] = useState(DEFAULT_UI_SCALE);
  const [installingMajor, setInstallingMajor] = useState<number | null>(null);
  const [loading, setLoading] = useState(true);
  const [javaPath, setJavaPath] = useState("");
  const [jvmFlags, setJvmFlags] = useState("");
  const [appVersion, setAppVersion] = useState("1.0.0");

  const boxRef = useRef<HTMLDivElement>(null);
  const aliveRef = useRef(true);

  useEffect(() => {
    let alive = true;
    getVersion()
      .then((v) => {
        if (alive && v) setAppVersion(v);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const nav: NavGroups = [
    [
      t("Interface"),
      [
        ["language", t("Language"), "globe"],
        ["appearance", t("Appearance"), "sliders"],
        ["behavior", t("Notifications and tray"), "sliders"],
        ["discord", t("Discord"), "users"],
      ],
    ],
    [
      t("System"),
      [
        ["java", t("Java and memory"), "cpu"],
        ["updates", t("Updates"), "download"],
        ["diagnostics", t("Diagnostics"), "file"],
      ],
    ],
  ];

  const loadJava = async () => {
    try {
      const r = await api.get<JavaInfo>("java");
      if (!aliveRef.current) return;
      setJi(r);
    } catch (e: any) {
      if (aliveRef.current) toast(e.message, true);
    } finally {
      if (aliveRef.current) setLoading(false);
    }
  };

  const loadConfig = async () => {
    try {
      const c = await api.get<AppConfig>("config");
      if (aliveRef.current) setCfg(c);
    } catch {
      /* optional settings */
    }
  };

  // Follow the stored interface size when the config loads or reloads.
  useEffect(() => {
    if (cfg) setScale(normalizeScale(cfg.ui_scale));
  }, [cfg?.ui_scale]);

  const saveTheme = async (v: ThemeMode) => {
    if (!cfg) return;
    const prev = normalizeTheme(cfg.theme);
    applyTheme(v);
    const r = await runJava(
      () => api.put<{ theme?: string }>("config", { theme: v }),
      t("Theme saved."),
    );
    if (r) {
      applyTheme(r.theme ?? v);
      await loadConfig();
    } else {
      applyTheme(prev);
    }
  };

  const saveUiScale = async (v: number) => {
    if (!cfg) return;
    applyUiScale(v);
    const r = await runJava(
      () => api.put<{ ok?: boolean; ui_scale?: number }>("config", { ui_scale: v }),
      t("Interface size saved."),
    );
    if (r) {
      await loadConfig();
    } else {
      const old = normalizeScale(cfg.ui_scale);
      setScale(old);
      applyUiScale(old);
    }
  };

  // Save the interface size a moment after the slider stops moving.
  useEffect(() => {
    if (!cfg) return;
    const saved = normalizeScale(cfg.ui_scale);
    if (scale === saved) return;
    const id = window.setTimeout(() => {
      saveUiScale(scale);
    }, 500);
    return () => window.clearTimeout(id);
  }, [scale, cfg?.ui_scale]);

  useEffect(() => {
    aliveRef.current = true;
    loadJava();
    loadConfig();
    return () => {
      aliveRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (ji) {
      setJavaPath(ji.custom || "");
      setJvmFlags(ji.jvm_flags || "");
    }
  }, [ji?.custom, ji?.jvm_flags]);

  useLayoutEffect(() => {
    if (boxRef.current) boxRef.current.scrollTop = 0;
  }, [page]);

  const pick = (k: string) => {
    if (k === page) {
      if (boxRef.current) boxRef.current.scrollTop = 0;
      return;
    }
    setPage(k);
  };

  const saveJavaConfig = async (body: Record<string, unknown>, msg?: string) => {
    const r = await runJava(() => api.put("java", body), msg ?? t("Java settings saved."));
    if (r) await loadJava();
    return r;
  };

  const installJava = async (major: number) => {
    setInstallingMajor(major);
    const r = await runInstall(
      () => api.post<{ msg?: string }>("java/install", { major }),
      (res) => res?.msg || t("Java {major} installed.", { major }),
    );
    setInstallingMajor(null);
    if (r) await loadJava();
    return r;
  };

  const saveConfigField = async (body: Record<string, unknown>) => {
    const r = await runJava(() => api.put("config", body), t("Saved"));
    if (r) await loadConfig();
    return r;
  };

  const doDetect = async () => {
    try {
      const r = await detectJava();
      if (!r.found || !r.path) {
        toast(t("No Java installation was found."), true);
        return;
      }
      setJavaPath(r.path);
      await saveJavaConfig({ java_path: r.path }, t("Java settings saved."));
    } catch (e: any) {
      toast(e.message, true);
    }
  };

  const renderJava = () => {
    if (loading && !ji) {
      return (
        <>
          <STitle>{t("Java and memory")}</STitle>
          <p className="muted">{t("Loading…")}</p>
        </>
      );
    }
    if (!ji) {
      return (
        <>
          <STitle>{t("Java and memory")}</STitle>
          <p className="muted">{t("Could not read the Java settings.")}</p>
        </>
      );
    }
    const max = ramMax(ji.system_ram_mb, ji.default_ram);
    const val = snapRam(ji.default_ram, max);
    return (
      <>
        <div className="phead">
          <div>
            <STitle>{t("Java and memory")}</STitle>
            <p className="muted small" style={{ margin: "4px 0 0" }}>
              {t("Default Java and memory settings for new servers and servers that use the app defaults.")}
            </p>
          </div>
          <button
            type="button"
            disabled={javaBusy}
            onClick={() => {
              setJavaPath("");
              setJvmFlags("");
              saveJavaConfig({ default_ram: 4096, java_path: "", jvm_flags: "" }, t("Defaults restored."));
            }}
          >
            <Icon name="refresh" size={15} />
            {t("Reset to defaults")}
          </button>
        </div>

        <h4 className="ssub">{t("Memory")}</h4>
        <SRow
          label={t("Memory allocation (MB)")}
          desc={t("Default maximum RAM for servers. You can override it in each server's settings.")}
        >
          <MemorySlider
            value={val}
            max={max}
            disabled={javaBusy}
            onCommit={(v) => saveJavaConfig({ default_ram: v }, t("Memory saved."))}
          />
        </SRow>

        <h4 className="ssub">{t("Java installation")}</h4>
        <SRow
          label={t("Java installation path")}
          desc={
            (ji.system_path
              ? t("Java on this PC: {path}{ver}. ", {
                  path: ji.system_path,
                  ver: ji.system_version ? " (" + ji.system_version + ")" : "",
                })
              : t("No Java was found on PATH. ")) +
            t("Leave empty to use the portable Java or the Java on PATH. A custom path overrides both.")
          }
        >
          <JavaPathField
            value={javaPath}
            onChange={setJavaPath}
            disabled={javaBusy}
            busy={javaBusy}
            placeholder={ji.effective_path || "C:\\Program Files\\Java\\jdk-21\\bin\\java.exe"}
            refreshKey={ji.effective_path + "|" + ji.managed_path + "|" + ji.custom}
            onSave={() => saveJavaConfig({ java_path: javaPath }, t("Java settings saved."))}
            onClear={() => {
              setJavaPath("");
              saveJavaConfig({ java_path: "" }, t("Custom Java path cleared."));
            }}
            onDetect={doDetect}
          />
        </SRow>
        <SRow
          label={t("Active Java")}
          desc={
            ji.effective_path
              ? ji.effective_path
              : t("No Java was found yet. Download the portable Java 8, 17 or 21 below or set a custom path.")
          }
        >
          <span className={"pill" + (ji.effective_path ? " good" : " bad")}>
            {ji.effective_version
              ? t("Java {version}", { version: ji.effective_version })
              : ji.effective_path
                ? t("Java")
                : t("Not found")}
          </span>
        </SRow>
        {(
          [
            [8, t("up to Minecraft 1.16.5")],
            [17, t("Minecraft 1.17 to 1.20.4")],
            [21, t("Minecraft 1.20.5 and newer")],
          ] as [number, string][]
        ).map(([major, need]) => {
          const info = ji.managed_majors?.[String(major)];
          const installed = !!info?.installed;
          const busyThis = installingMajor === major;
          return (
            <SRow
              key={major}
              label={t("Portable Java {major} (Temurin)", { major })}
              desc={
                installed
                  ? t(
                      "Installed in CraftDock's data folder{ver}. Used automatically by {need}. No admin rights needed.",
                      { ver: info?.version ? " (" + info.version + ")" : "", need },
                    )
                  : t(
                      "Needed by {need}. Downloads Eclipse Temurin {major} (64-bit) into CraftDock's data folder and verifies its SHA-256 checksum. No admin rights needed.",
                      { major, need },
                    )
              }
            >
              {installed ? (
                <span className="pill good">
                  <Icon name="check" size={14} />
                  {t("Installed")}
                </span>
              ) : (
                <button className="primary" disabled={installBusy} onClick={() => installJava(major)}>
                  <Icon
                    name={busyThis ? "refresh" : "download"}
                    size={16}
                    className={busyThis ? "spin" : undefined}
                  />
                  {busyThis ? t("Downloading…") : t("Download Java {major}", { major })}
                </button>
              )}
            </SRow>
          );
        })}

        <h4 className="ssub">{t("Java arguments")}</h4>
        <SRow
          label={t("Default Java arguments")}
          desc={t(
            "Extra options passed to Java when servers start (they apply on the next start). Memory above is set with -Xmx automatically, so do not add -Xmx here.",
          )}
        />
        <JavaFlagsEditor
          value={jvmFlags}
          onChange={setJvmFlags}
          disabled={javaBusy}
          busy={javaBusy}
          onSave={() => saveJavaConfig({ jvm_flags: jvmFlags })}
          onClear={() => {
            setJvmFlags("");
            saveJavaConfig({ jvm_flags: "" }, t("JVM flags cleared."));
          }}
          onUseAikar={() => setJvmFlags(ji.aikar_flags)}
        />

        <SRow
          label={t("Disk space")}
          desc={
            ji.total
              ? t("{free} free of {total} on the drive that holds CraftDock's data.", {
                  free: fmtSize(ji.free),
                  total: fmtSize(ji.total),
                })
              : t("Free space on the data drive.")
          }
        >
          <span className="pill">{ji.free ? t("{size} free", { size: fmtSize(ji.free) }) : t("Unknown")}</span>
        </SRow>
        <p className="muted small" style={{ marginTop: 14 }}>
          {t("Changes are saved automatically and apply the next time the server starts.")}
        </p>
      </>
    );
  };

  const pageContent = () => {
    if (page === "language") {
      return (
        <>
          <STitle>{t("Language")}</STitle>
          <p className="muted small" style={{ margin: "4px 0 0" }}>
            {t("Choose the language used by CraftDock's interface.")}
          </p>
          <SRow label={t("Interface language")}>
            <select
              style={{ minWidth: 200 }}
              value={lang}
              onChange={(e) => {
                const l = e.target.value as Lang;
                setLang(l).catch((err: any) =>
                  toast(t("Could not save the language: {err}", { err: err.message }), true),
                );
              }}
            >
              <option value="en">English</option>
              <option value="pt-BR">Português (Brasil)</option>
            </select>
          </SRow>
        </>
      );
    }
    if (page === "appearance") {
      const theme = normalizeTheme(cfg?.theme);
      const themeChoices: [ThemeMode, string][] = [
        ["system", t("System")],
        ["light", t("Light")],
        ["dark", t("Dark")],
      ];
      const pct = ((scale - MIN_UI_SCALE) / (MAX_UI_SCALE - MIN_UI_SCALE)) * 100;
      return (
        <>
          <STitle>{t("Appearance")}</STitle>
          <p className="muted small" style={{ margin: "4px 0 0" }}>
            {t("Choose the colors and the size of the interface. Changes apply immediately.")}
          </p>
          {mode && onModeChange ? (
            <SRow
              label={t("Interface mode")}
              desc={t("Simple hides advanced tabs and options. Advanced shows every tool in CraftDock.")}
            >
              <div className="seg">
                <button
                  type="button"
                  className={mode === "simple" ? "on" : ""}
                  onClick={() => onModeChange("simple")}
                >
                  {t("Simple")}
                </button>
                <button
                  type="button"
                  className={mode === "advanced" ? "on" : ""}
                  onClick={() => onModeChange("advanced")}
                >
                  {t("Advanced")}
                </button>
              </div>
            </SRow>
          ) : null}
          <SRow label={t("Theme")} desc={t("System follows the Windows light or dark mode.")}>
            <div className="seg">
              {themeChoices.map(([id, lb]) => (
                <button
                  key={id}
                  type="button"
                  className={theme === id ? "on" : ""}
                  disabled={!cfg || javaBusy}
                  onClick={() => saveTheme(id)}
                >
                  {lb}
                </button>
              ))}
            </div>
          </SRow>
          <SRow
            label={t("Interface size")}
            desc={t("Zoom the whole app (text, buttons and tables) from 80% to 140%.")}
          >
            <div className="memslider" style={{ width: 280 }}>
              <div className="memtop">
                <input
                  type="range"
                  min={MIN_UI_SCALE}
                  max={MAX_UI_SCALE}
                  step={5}
                  value={scale}
                  disabled={!cfg || javaBusy}
                  style={{ "--pct": `${pct}%` } as CSSProperties}
                  aria-label={t("Interface size")}
                  onChange={(e) => {
                    const v = normalizeScale(+e.target.value);
                    setScale(v);
                    applyUiScale(v);
                  }}
                />
                <div className="membox">
                  <span>{scale}%</span>
                </div>
              </div>
              <div className="memticks">
                <span>80%</span>
                <span className="membadge">{scale}%</span>
                <span>140%</span>
              </div>
            </div>
          </SRow>
          <div className="row" style={{ marginTop: 12 }}>
            <button
              type="button"
              disabled={!cfg || javaBusy || scale === DEFAULT_UI_SCALE}
              onClick={() => {
                setScale(DEFAULT_UI_SCALE);
                applyUiScale(DEFAULT_UI_SCALE);
              }}
            >
              <Icon name="refresh" size={15} />
              {t("Reset to 100%")}
            </button>
          </div>
        </>
      );
    }
    if (page === "behavior") {
      return (
        <>
          <STitle>{t("Notifications and tray")}</STitle>
          <p className="muted small" style={{ margin: "4px 0 0" }}>
            {t("Choose how CraftDock behaves when servers start, stop or when you close the window.")}
          </p>
          <SRow
            label={t("Windows notifications")}
            desc={t("Show a Windows notification when a server is ready, crashes or a scheduled action runs.")}
          >
            <Toggle
              checked={cfg?.notifications ?? true}
              disabled={!cfg || javaBusy}
              onChange={(v) => saveConfigField({ notifications: v })}
            />
          </SRow>
          <SRow
            label={t("Keep running in the tray")}
            desc={t(
              "When no server is running, closing the window hides CraftDock to the system tray instead of quitting. Click the tray icon to open it again.",
            )}
          >
            <Toggle
              checked={cfg?.close_to_tray ?? true}
              disabled={!cfg || javaBusy}
              onChange={(v) => saveConfigField({ close_to_tray: v })}
            />
          </SRow>
          <p className="muted small" style={{ marginTop: 14 }}>
            {t("When a server is running, closing the window still asks before stopping it.")}
          </p>
        </>
      );
    }
    if (page === "discord") {
      const available = cfg?.discord_presence_available ?? true;
      return (
        <>
          <STitle>{t("Discord")}</STitle>
          <p className="muted small" style={{ margin: "4px 0 0" }}>
            {t("Show what CraftDock is doing as your Discord status.")}
          </p>
          <SRow
            label={t("Discord Rich Presence")}
            desc={t(
              "Shows how many servers are running and how many players are online on your Discord profile while the Discord app is open. Off by default.",
            )}
          >
            <Toggle
              checked={cfg?.discord_presence ?? false}
              disabled={!cfg || javaBusy || !available}
              onChange={(v) => saveConfigField({ discord_presence: v })}
            />
          </SRow>
          {!available && (
            <p className="muted small" style={{ marginTop: 14 }}>
              {t("This build of CraftDock has no Discord application configured, so Rich Presence is unavailable.")}
            </p>
          )}
          <p className="muted small" style={{ marginTop: 14 }}>
            {t(
              "Only the number of running servers and online players is shared. Server names, player names, IP addresses and file paths are never sent. CraftDock talks to the Discord app on this PC, which then shows the status.",
            )}
          </p>
        </>
      );
    }
    if (page === "java") return renderJava();
    if (page === "updates") return <UpdatesPanel />;
    if (page === "diagnostics") return <DiagnosticsPanel />;
    return null;
  };

  return (
    <Modal className="wide settings settings-app" onClose={onClose}>
      <div className="mh">
        <span className="mh-badge">
          <Icon name="gear" size={19} />
        </span>
        <h3>{t("App settings")}</h3>
        <span className="grow" />
        <button className="icon-btn" title={t("Close")} onClick={onClose}>
          <Icon name="x" size={20} />
        </button>
      </div>
      <div className="mbody">
        <Nav groups={nav} active={page} onPick={pick} footer={<span>CraftDock {appVersion}</span>} />
        <div className="mcontent" ref={boxRef}>
          {pageContent()}
        </div>
      </div>
    </Modal>
  );
}
