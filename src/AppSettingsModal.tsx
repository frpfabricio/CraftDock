import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { api } from "./api";
import { DiagnosticsPanel } from "./DiagnosticsPanel";
import { Icon } from "./icons";
import { useI18n, type Lang } from "./i18n";
import { detectJava, JavaFlagsEditor, JavaPathField, MemorySlider, ramMax, snapRam } from "./JavaMemory";
import type { JavaInfo } from "./types";
import { UpdatesPanel } from "./UpdatesPanel";
import { Modal, Nav, SRow, STitle, useRun, useToast, type NavGroups } from "./ui";
import { fmtSize } from "./utils";

export function AppSettingsModal({
  initialPage,
  onClose,
}: {
  initialPage: string;
  onClose: () => void;
}) {
  const toast = useToast();
  const { t, lang, setLang } = useI18n();
  const { busy: javaBusy, run: runJava } = useRun();
  const { busy: installBusy, run: runInstall } = useRun();

  const [page, setPage] = useState(
    ["language", "java", "updates", "diagnostics"].includes(initialPage) ? initialPage : "language",
  );
  const [ji, setJi] = useState<JavaInfo | null>(null);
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
      [["language", t("Language"), "globe"]],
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

  useEffect(() => {
    aliveRef.current = true;
    loadJava();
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

  const installJava = async () => {
    const r = await runInstall(
      () => api.post<{ msg?: string }>("java/install"),
      (res) => res?.msg || t("Java 21 installed."),
    );
    if (r) await loadJava();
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
              : t("No Java was found yet. Download the portable Java 21 below or set a custom path.")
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
        <SRow
          label={t("Portable Java 21 (Temurin)")}
          desc={
            ji.managed_installed
              ? t(
                  "Installed in CraftDock's data folder{ver}. Works without installing Java system-wide and needs no admin rights.",
                  { ver: ji.managed_version ? " (" + ji.managed_version + ")" : "" },
                )
              : t(
                  "Downloads Eclipse Temurin 21 (64-bit) into CraftDock's data folder and verifies its SHA-256 checksum. {extra}",
                  {
                    extra: ji.free
                      ? t("About {size} free on this drive.", { size: fmtSize(ji.free) })
                      : t("About 200 MB download."),
                  },
                )
          }
        >
          {ji.managed_installed ? (
            <span className="pill good">
              <Icon name="check" size={14} />
              {t("Installed")}
            </span>
          ) : (
            <button className="primary" disabled={installBusy} onClick={installJava}>
              <Icon
                name={installBusy ? "refresh" : "download"}
                size={16}
                className={installBusy ? "spin" : undefined}
              />
              {installBusy ? t("Downloading…") : t("Download Java 21")}
            </button>
          )}
        </SRow>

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
    if (page === "java") return renderJava();
    if (page === "updates") return <UpdatesPanel />;
    if (page === "diagnostics") return <DiagnosticsPanel />;
    return null;
  };

  return (
    <Modal className="wide settings settings-app" onClose={onClose}>
      <div className="mh">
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
