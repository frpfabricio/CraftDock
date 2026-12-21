import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { useI18n } from "./i18n";
import { detectJava, JavaFlagsEditor, JavaPathField, MemorySlider, ramMax, snapRam } from "./JavaMemory";
import { isModded, typeLabel } from "./types";
import type { ExportResult, JavaInfo, ServerIcon, ServerMeta } from "./types";
import { Modal, Nav, SRow, STitle, Toggle, useAsk, useRun, useToast, type NavGroups } from "./ui";
import { enc, fmtSize, vcmp } from "./utils";

interface SD {
  props: Record<string, string>;
  javaInfo: JavaInfo | null;
  wl: string[];
  icon: string;
}

const onEnterBlur = (e: React.KeyboardEvent<HTMLInputElement>) => {
  if (e.key === "Enter") e.currentTarget.blur();
};

const MC_COLORS: Record<string, string> = {
  "0": "#000000",
  "1": "#0000AA",
  "2": "#00AA00",
  "3": "#00AAAA",
  "4": "#AA0000",
  "5": "#AA00AA",
  "6": "#FFAA00",
  "7": "#AAAAAA",
  "8": "#555555",
  "9": "#5555FF",
  a: "#55FF55",
  b: "#55FFFF",
  c: "#FF5555",
  d: "#FF55FF",
  e: "#FFFF55",
  f: "#FFFFFF",
};

function MotdPreview({ text }: { text: string }) {
  const parts: React.ReactNode[] = [];
  let color = "#AAAAAA";
  let bold = false;
  let italic = false;
  let underline = false;
  let strike = false;
  let buf = "";
  let k = 0;
  const push = () => {
    if (!buf) return;
    parts.push(
      <span
        key={k++}
        style={{
          color,
          fontWeight: bold ? 700 : 400,
          fontStyle: italic ? "italic" : "normal",
          textDecoration:
            [underline ? "underline" : "", strike ? "line-through" : ""].filter(Boolean).join(" ") || undefined,
        }}
      >
        {buf}
      </span>,
    );
    buf = "";
  };
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if ((ch === "§" || ch === "&") && i + 1 < text.length) {
      const code = text[i + 1].toLowerCase();
      if (MC_COLORS[code]) {
        push();
        color = MC_COLORS[code];
        bold = italic = underline = strike = false;
        i++;
        continue;
      }
      if ("klmno".includes(code)) {
        push();
        if (code === "l") bold = true;
        if (code === "m") strike = true;
        if (code === "n") underline = true;
        if (code === "o") italic = true;
        i++;
        continue;
      }
      if (code === "r") {
        push();
        color = "#AAAAAA";
        bold = italic = underline = strike = false;
        i++;
        continue;
      }
    }
    buf += ch;
  }
  push();
  return <span className="motdprev">{parts.length ? parts : <span style={{ color }}>{text}</span>}</span>;
}

const SERVER_PAGES = ["general", "version", "memory", "network", "automation", "gameplay", "players"];

export function SettingsModal({
  cur,
  initialPage,
  onClose,
  onDeleteServer,
}: {
  cur: string;
  initialPage: string;
  onClose: () => void;
  onDeleteServer: () => Promise<boolean>;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run } = useRun();
  const { busy: paperBusy, run: runPaper } = useRun();
  const { busy: javaBusy, run: runJava } = useRun();

  const [page, setPage] = useState(SERVER_PAGES.includes(initialPage) ? initialPage : "general");
  const [meta, setMeta] = useState<ServerMeta | null>(null);
  const [sd, setSd] = useState<SD | null>(null);
  const [vers, setVers] = useState<string[]>([]);
  const [verSel, setVerSel] = useState("");
  const [wlInput, setWlInput] = useState("");
  const [refreshSeq, setRefreshSeq] = useState(0);
  const [javaPath, setJavaPath] = useState("");
  const [jvmFlags, setJvmFlags] = useState("");
  const [portInfo, setPortInfo] = useState<{ port: number; in_use: boolean; free: number | null } | null>(null);
  const [exporting, setExporting] = useState(false);
  const [iconBusy, setIconBusy] = useState(false);
  const [motd, setMotd] = useState("");

  const boxRef = useRef<HTMLDivElement>(null);
  const pendingScroll = useRef<number | null>(null);
  const wlRef = useRef<HTMLInputElement>(null);
  const aliveRef = useRef(true);
  const verTypeRef = useRef("");

  const U = (p: string) => (p ? `servers/${enc(cur)}/${p}` : `servers/${enc(cur)}`);

  const nav: NavGroups = [
    [
      t("Server"),
      [
        ["general", t("General"), "gear"],
        ["version", t("Version"), "swap"],
        ["memory", t("Java and memory"), "cpu"],
        ["network", t("Network"), "globe"],
        ["automation", t("Automation"), "clock"],
      ],
    ],
    [
      t("Game"),
      [
        ["gameplay", t("Gameplay"), "sliders"],
        ["players", t("Players"), "users"],
      ],
    ],
  ];

  const loadSD = async () => {
    const m = await api.get<ServerMeta>(U(""));
    if (!aliveRef.current) return;
    const stype = m.server_type || "paper";
    const needVers = verTypeRef.current !== stype;
    const [pr, jinfo, wl, vr, ic] = await Promise.all([
      api.get<{ props: Record<string, string> }>(U("properties")),
      api.get<JavaInfo>("java").catch(() => null),
      api.get<{ names?: string[] }>(U("whitelist")).catch(() => ({ names: [] })),
      needVers
        ? api.get<{ versions: string[] }>("mcversions", { type: stype }).catch(() => null)
        : Promise.resolve(null),
      api.get<ServerIcon>(U("icon")).catch(() => null),
    ]);
    if (!aliveRef.current) return;
    if (needVers) {
      verTypeRef.current = stype;
      if (vr) setVers(vr.versions || []);
    }
    setMeta(m);
    setMotd(pr.props?.motd || "");
    setSd({
      props: pr.props || {},
      javaInfo: jinfo,
      wl: wl.names || [],
      icon: ic && ic.exists && ic.data_url ? ic.data_url : "",
    });
    setRefreshSeq((s) => s + 1);
  };

  useEffect(() => {
    aliveRef.current = true;
    (async () => {
      try {
        await loadSD();
      } catch (e: any) {
        if (aliveRef.current) {
          toast(e.message, true);
          onClose();
        }
      }
    })();
    return () => {
      aliveRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (meta) setVerSel(meta.mc_version);
  }, [meta?.mc_version]);

  useEffect(() => {
    setJavaPath(meta?.java_path || "");
  }, [meta?.java_path]);

  useEffect(() => {
    setJvmFlags(meta?.jvm_flags ?? sd?.javaInfo?.jvm_flags ?? "");
  }, [meta?.jvm_flags, sd?.javaInfo?.jvm_flags]);

  useEffect(() => {
    if (page !== "network" || !meta) return;
    let alive = true;
    api
      .get<{ port: number; in_use: boolean; free: number | null }>("port", { port: meta.port })
      .then((r) => {
        if (alive) setPortInfo(r);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [page, meta?.port, refreshSeq]);

  useLayoutEffect(() => {
    const box = boxRef.current;
    if (!box) return;
    box.scrollTop = pendingScroll.current ?? 0;
    pendingScroll.current = null;
  }, [page, sd, meta, refreshSeq]);

  const refreshSettings = async (keep = true) => {
    if (keep) pendingScroll.current = boxRef.current?.scrollTop ?? 0;
    try {
      await loadSD();
    } catch (e: any) {
      toast(e.message, true);
    }
  };

  const pick = (k: string) => {
    if (k === page) {
      if (boxRef.current) boxRef.current.scrollTop = 0;
      return;
    }
    pendingScroll.current = null;
    setPage(k);
  };

  const saveMeta = async (body: Record<string, unknown>) => {
    const r = await run(() => api.put(U(""), body), t("Saved"));
    await refreshSettings();
    return r;
  };

  const saveProp = async (body: Record<string, unknown>) => {
    const r = await run(() => api.put(U("properties"), body), t("Saved. Applies on the next start."));
    await refreshSettings();
    return r;
  };

  const openFolder = (which: string) => {
    api.post(U("open-folder"), { which }).catch((e) => toast(e.message, true));
  };

  const updatePaper = async () => {
    await runPaper(() => api.post(U("paper")), (r: any) => r.msg);
    await refreshSettings();
  };

  const doExport = async () => {
    if (exporting) return;
    setExporting(true);
    try {
      const res = await api.post<ExportResult>(U("export"), {});
      toast(t("Server exported: {path} ({size})", { path: res.path, size: fmtSize(res.size) }));
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setExporting(false);
    }
  };

  const uploadIcon = async (file: File | undefined) => {
    if (!file) return;
    if (file.size > 100 * 1024) {
      toast(t("The server icon is too large (maximum 100 KB)."), true);
      return;
    }
    setIconBusy(true);
    try {
      const dataUrl = await new Promise<string>((resolve, reject) => {
        const fr = new FileReader();
        fr.onload = () => resolve(String(fr.result || ""));
        fr.onerror = () => reject(new Error("read error"));
        fr.readAsDataURL(file);
      });
      const b64 = dataUrl.split(",")[1] || "";
      await api.post(U("icon"), { data_base64: b64 });
      toast(t("Server icon updated. Restart the server to show it to players."));
      await refreshSettings();
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setIconBusy(false);
    }
  };

  const removeIcon = async () => {
    setIconBusy(true);
    try {
      await api.del(U("icon"));
      toast(t("Server icon removed."));
      await refreshSettings();
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setIconBusy(false);
    }
  };

  const del = async () => {
    if (await onDeleteServer()) onClose();
  };

  const addWl = async () => {
    const v = wlInput.trim();
    if (!v) return;
    if (!/^[A-Za-z0-9_.]{1,16}$/.test(v)) {
      toast(t("Enter a valid Minecraft username (up to 16 letters, numbers or _)."), true);
      return;
    }
    const ok = await run(() => api.post(U("whitelist/add"), { name: v }), t("Added to the whitelist: {name}", { name: v }));
    setWlInput("");
    await refreshSettings();
    if (ok) window.setTimeout(() => wlRef.current?.focus(), 30);
  };

  const rmWl = async (n: string) => {
    await run(() => api.post(U("whitelist/remove"), { name: n }), t("Removed from the whitelist: {name}", { name: n }));
    await refreshSettings();
  };

  if (!meta || !sd) {
    return (
      <Modal className="wide settings settings-server" onClose={onClose}>
        <div className="mh">
          <h3>{t("Server settings")}</h3>
          <span className="muted grow">{cur}</span>
          <button className="icon-btn" title={t("Close")} onClick={onClose}>
            <Icon name="x" size={20} />
          </button>
        </div>
        <div className="mbody">
          <Nav groups={nav} active={page} onPick={pick} />
          <div className="mcontent" ref={boxRef}>
            <p className="muted" style={{ paddingTop: 20 }}>
              {t("Loading…")}
            </p>
          </div>
        </div>
      </Modal>
    );
  }

  const dis = meta ? meta.status !== "stopped" : true;
  const P = sd?.props ?? {};
  const label = meta ? typeLabel(meta.server_type) : "";
  const modded = isModded(meta?.server_type);
  const foot = () => (
    <p className="muted small" style={{ marginTop: 14 }}>
      {t("Changes are saved automatically and apply the next time the server starts.")}
    </p>
  );

  const sel = (key: string, opts: [string, string][]) => (
    <select
      key={key + "-" + refreshSeq}
      disabled={dis}
      defaultValue={P[key] ?? ""}
      onChange={(e) => saveProp({ [key]: e.target.value })}
    >
      {opts.map(([v, l]) => (
        <option key={v} value={v}>
          {l}
        </option>
      ))}
    </select>
  );

  const numField = (key: string, min: number, max: number) => (
    <input
      key={key + "-" + refreshSeq}
      type="number"
      defaultValue={P[key]}
      min={min}
      max={max}
      style={{ width: 120 }}
      disabled={dis}
      onBlur={(e) => saveProp({ [key]: e.target.value })}
      onKeyDown={(e) => {
        if (e.key === "Enter") e.currentTarget.blur();
      }}
    />
  );

  const tog = (key: string) => (
    <Toggle checked={P[key] === "true"} disabled={dis} onChange={(v) => saveProp({ [key]: v })} />
  );

  const changeVersion = async () => {
    if (!meta) return;
    const v = verSel;
    const down = vcmp(v, meta.mc_version) < 0;
    if (
      !(await ask(
        (down ? t("Go back to") : t("Switch to")) +
          " Minecraft " +
          v +
          "?" +
          t("\nCraftDock creates a backup first and downloads the {label} build for that version.", { label }) +
          (down ? t("\n\nRemember: going back to an older version can break the world.") : ""),
      ))
    )
      return;
    const r = await run(
      () => api.post(U("version"), { mc_version: v }),
      (res: any) => res.msg + "\nBackup: " + res.backup,
    );
    if (!r) return;
    await refreshSettings();
    if (
      await ask(
        t(
          modded
            ? "Version changed. Check now whether your installed mods have a version compatible with Minecraft {v}?"
            : "Version changed. Check now whether your installed plugins have a version compatible with Minecraft {v}?",
          { v },
        ),
      )
    ) {
      const u = await run(() => api.post(U("plugins/update")));
      if (u) {
        toast(
          u.results.length
            ? u.results.map((x: any) => `${x.title}: ${x.status}`).join("\n")
            : t(modded ? "No mods with an automatic source." : "No plugins with an automatic source."),
        );
      }
    }
  };

  const pageContent = () => {
    if (!meta || !sd) return null;
    switch (page) {
      case "general":
        return (
          <>
            <STitle>{t("General")}</STitle>
            <SRow
              label={label + " " + meta.mc_version}
              desc={
                meta.has_jar
                  ? t("Downloads the latest {label} build for this Minecraft version.", { label })
                  : t("{label} has not been downloaded for this server yet.", { label })
              }
            >
              <button className="primary" disabled={dis || paperBusy} onClick={updatePaper}>
                <Icon name="download" size={16} />
                {meta.has_jar
                  ? t("Update {label}", { label })
                  : t("Download {label}", { label })}
              </button>
            </SRow>
            <SRow label={t("Mojang EULA")} desc={t("Required to start the server.")}>
              <Toggle checked={meta.eula} onChange={(v) => saveMeta({ eula: v })} />
            </SRow>
            <SRow
              label={t("Server icon")}
              desc={t("A 64×64 PNG image shown next to the server name in the multiplayer list. Maximum 100 KB.")}
            >
              <div className="iconprev">
                {sd.icon ? <img src={sd.icon} alt="" /> : <Icon name="cube" size={24} />}
              </div>
              <label className={"filebtn" + (dis || iconBusy ? " off" : "")}>
                <Icon name="upload" size={15} />
                {iconBusy ? t("Uploading…") : t("Choose PNG")}
                <input
                  type="file"
                  accept="image/png"
                  style={{ display: "none" }}
                  disabled={dis || iconBusy}
                  onChange={(e) => {
                    const f = e.target.files?.[0];
                    e.target.value = "";
                    uploadIcon(f);
                  }}
                />
              </label>
              {sd.icon ? (
                <button disabled={dis || iconBusy} onClick={removeIcon}>
                  {t("Remove icon")}
                </button>
              ) : null}
            </SRow>
            <SRow label={t("Server folder")} desc={meta.folder}>
              <button onClick={() => openFolder("server")}>
                <Icon name="folder" size={16} />
                {t("Open")}
              </button>
            </SRow>
            <SRow label={t("Backups folder")} desc={meta.backups_folder}>
              <button onClick={() => openFolder("backups")}>
                <Icon name="folder" size={16} />
                {t("Open")}
              </button>
            </SRow>
            <SRow
              label={t("Export server (.zip)")}
              desc={t("Save a copy of the entire server folder as a ZIP file in your Downloads folder.")}
            >
              <button disabled={exporting} onClick={doExport}>
                <Icon name="download" size={16} />
                {exporting ? t("Exporting…") : t("Export")}
              </button>
            </SRow>
            <STitle>{t("Danger zone")}</STitle>
            <SRow
              label={t("Delete this server")}
              desc={t(
                "Deletes the server and its world (moved to the Trash for 7 days, where you can restore them). Its backups are kept.",
              )}
            >
              <button className="danger" disabled={dis} onClick={del}>
                <Icon name="trash" size={16} />
                {t("Delete server")}
              </button>
            </SRow>
          </>
        );
      case "version": {
        const vs = vers.includes(meta.mc_version) ? vers : [meta.mc_version, ...vers];
        const down = verSel !== meta.mc_version && vcmp(verSel, meta.mc_version) < 0;
        const versionWarning = down
          ? t(
              "Warning: Minecraft does not support moving a world back to an older version. If the world was already opened in a newer version, it may not load or may be corrupted. CraftDock makes a backup first. If the world was created in the older version, there is no problem.",
            )
          : "";
        return (
          <>
            <STitle>{t("Version")}</STitle>
            <SRow
              label={t("Minecraft version")}
              desc={t(
                "Picked the wrong version? Change it here. CraftDock downloads the matching {label} build and keeps your world.",
                { label },
              )}
            >
              <select
                disabled={dis}
                value={verSel}
                onChange={(e) => setVerSel(e.target.value)}
                style={{ minWidth: 170 }}
              >
                {vs.map((x) => (
                  <option key={x} value={x}>
                    {t("Minecraft {v}", { v: x })}
                    {x === meta.mc_version ? " " + t("(current)") : ""}
                  </option>
                ))}
              </select>
              <button className="primary" disabled={verSel === meta.mc_version || dis} onClick={changeVersion}>
                {t("Change version")}
              </button>
            </SRow>
            <div>
              <p className="warnbox" style={{ display: versionWarning ? "block" : "none" }}>
                {versionWarning}
              </p>
            </div>
          </>
        );
      }
      case "memory": {
        const ji = sd.javaInfo;
        const appRam = ji?.default_ram ?? 4096;
        const max = ramMax(ji?.system_ram_mb, meta.ram);
        const val = snapRam(meta.ram, max);
        const usingDefaultFlags = meta.jvm_flags == null;
        const defaultPath = ji?.effective_path || ji?.custom || "";
        const saveJavaField = async (body: Record<string, unknown>, msg?: string) => {
          const r = await runJava(() => api.put(U(""), body), msg ?? t("Saved"));
          await refreshSettings();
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
            await saveJavaField({ java_path: r.path }, t("Java settings saved."));
          } catch (e: any) {
            toast(e.message, true);
          }
        };
        return (
          <>
            <div className="phead">
              <div>
                <STitle>{t("Java and memory")}</STitle>
                <p className="muted small" style={{ margin: "4px 0 0" }}>
                  {t("These settings apply only to this server. App defaults are configured in the app settings.")}
                </p>
              </div>
              <button type="button" disabled={dis || javaBusy} onClick={() => saveJavaField({ ram: appRam, java_path: "", jvm_flags: null }, t("App defaults restored."))}>
                <Icon name="refresh" size={15} />
                {t("Reset to app defaults")}
              </button>
            </div>
            {!ji ? (
              <p className="muted" style={{ paddingTop: 12 }}>
                {t("Could not read the Java settings.")}
              </p>
            ) : null}
            <h4 className="ssub">{t("Memory")}</h4>
            <SRow
              label={t("Memory allocation (MB)")}
              desc={t(
                modded
                  ? "Maximum RAM the server can use. Add more if you run many mods or players."
                  : "Maximum RAM the server can use. Add more if you run many plugins or players.",
              )}
            >
              <MemorySlider
                value={val}
                max={max}
                disabled={dis || javaBusy}
                onCommit={(v) => saveJavaField({ ram: v }, t("Memory saved."))}
              />
            </SRow>
            <h4 className="ssub">{t("Java installation")}</h4>
            <SRow
              label={t("Java installation path")}
              desc={
                defaultPath
                  ? t("App default: {path}. Leave empty to use it.", { path: defaultPath })
                  : t("No Java was found yet. Set the Java path in the app settings or use Detect.")
              }
            >
              <JavaPathField
                value={javaPath}
                onChange={setJavaPath}
                disabled={dis}
                busy={javaBusy}
                placeholder={defaultPath || "C:\\Program Files\\Java\\jdk-21\\bin\\java.exe"}
                refreshKey={defaultPath + "|" + javaPath}
                onSave={() => saveJavaField({ java_path: javaPath }, t("Java settings saved."))}
                onClear={() => {
                  setJavaPath("");
                  saveJavaField({ java_path: "" }, t("Custom Java path cleared."));
                }}
                onDetect={doDetect}
              />
            </SRow>
            <h4 className="ssub">{t("Java arguments")}</h4>
            <SRow
              label={t("Java arguments")}
              desc={t("Extra options passed to Java when this server starts. Leave this server on the app defaults to follow the app settings.")}
            />
            <JavaFlagsEditor
              value={jvmFlags}
              onChange={setJvmFlags}
              disabled={dis}
              busy={javaBusy}
              usingDefault={usingDefaultFlags}
              note={t("Using app default Java arguments. Edit and save to override them for this server.")}
              onSave={() => saveJavaField({ jvm_flags: jvmFlags }, t("Java settings saved."))}
              onClear={() => {
                setJvmFlags("");
                saveJavaField({ jvm_flags: "" }, t("JVM flags cleared."));
              }}
              onUseDefaults={() => saveJavaField({ jvm_flags: null }, t("App defaults restored."))}
              onUseAikar={() => setJvmFlags(ji?.aikar_flags || "")}
            />
            {foot()}
          </>
        );
      }
      case "network":
        return (
          <>
            <STitle>{t("Network")}</STitle>
            <SRow
              label={t("Port")}
              desc={t("The port players connect to. The default is 25565 (allowed range 1024 to 65535).")}
            >
              <input
                key={"port-" + refreshSeq}
                type="number"
                defaultValue={meta.port}
                min={1024}
                max={65535}
                style={{ width: 130 }}
                disabled={dis}
                onBlur={(e) => {
                  const v = +e.target.value;
                  if (v !== meta.port) saveMeta({ port: v });
                }}
                onKeyDown={onEnterBlur}
              />
            </SRow>
            {portInfo && (
              <div className="note" style={{ margin: "10px 0 0", padding: "10px 12px" }}>
                {portInfo.in_use ? (
                  <div className="row">
                    <span className="small grow">
                      {t("Port {port} is already in use by another program, so the server will not start on it.", {
                        port: portInfo.port,
                      })}
                    </span>
                    {portInfo.free && portInfo.free !== portInfo.port && (
                      <button className="primary" onClick={() => saveMeta({ port: portInfo.free })}>
                        {t("Use free port {port}", { port: portInfo.free })}
                      </button>
                    )}
                  </div>
                ) : (
                  <span className="small muted">
                    {t("Port {port} is free and ready to use.", { port: portInfo.port })}
                  </span>
                )}
              </div>
            )}
            <SRow
              label={t("Online mode")}
              desc={t("Requires players to have a legitimate Minecraft account. Turn off to let offline accounts join.")}
            >
              <Toggle checked={meta.online_mode} disabled={dis} onChange={(v) => saveMeta({ online_mode: v })} />
            </SRow>
            <STitle>{t("Automatic backups")}</STitle>
            <SRow
              label={t("Backup every (minutes)")}
              desc={t(
                "Creates a backup on this interval while the server is running. Set to 0 to turn automatic backups off. A backup is also created whenever the server stops normally.",
              )}
            >
              <input
                key={"abm-" + refreshSeq}
                type="number"
                min={0}
                max={10080}
                defaultValue={meta.auto_backup_mins ?? 0}
                style={{ width: 120 }}
                onBlur={(e) => {
                  const v = Math.max(0, Math.trunc(+e.target.value || 0));
                  if (v !== (meta.auto_backup_mins ?? 0)) saveMeta({ auto_backup_mins: v });
                }}
                onKeyDown={onEnterBlur}
              />
            </SRow>
            <SRow
              label={t("Keep automatic backups")}
              desc={t(
                "How many scheduled backups are kept. Older automatic backups are deleted after each new one. Manual backups are never removed.",
              )}
            >
              <input
                key={"abk-" + refreshSeq}
                type="number"
                min={1}
                max={50}
                defaultValue={meta.auto_backup_keep ?? 5}
                style={{ width: 120 }}
                onBlur={(e) => {
                  const v = Math.max(1, Math.trunc(+e.target.value || 1));
                  if (v !== (meta.auto_backup_keep ?? 5)) saveMeta({ auto_backup_keep: v });
                }}
                onKeyDown={onEnterBlur}
              />
            </SRow>
            {meta.auto_backup_mins && meta.auto_backup_mins > 0 ? (
              <p className="muted small" style={{ marginTop: 10 }}>
                {t("Automatic backups run every {n} min and keep the last {k}. CraftDock warns you if the drive is almost full.", {
                  n: meta.auto_backup_mins,
                  k: meta.auto_backup_keep ?? 5,
                })}
              </p>
            ) : null}
            {foot()}
          </>
        );
      case "automation":
        return (
          <>
            <STitle>{t("Restart policy")}</STitle>
            <SRow
              label={t("Restart after a crash")}
              desc={t(
                "If the server closes unexpectedly, start it again automatically after 5 seconds. Paused after 3 crashes in 10 minutes to avoid a restart loop.",
              )}
            >
              <Toggle checked={!!meta.auto_restart_crash} onChange={(v) => saveMeta({ auto_restart_crash: v })} />
            </SRow>
            <STitle>{t("Scheduled restart and stop")}</STitle>
            <SRow
              label={t("Restart every (minutes)")}
              desc={t(
                "Restart the running server on this interval (for example 360 = every 6 hours). Set to 0 to turn it off.",
              )}
            >
              <input
                key={"arm-" + refreshSeq}
                type="number"
                min={0}
                max={10080}
                defaultValue={meta.auto_restart_mins ?? 0}
                style={{ width: 120 }}
                onBlur={(e) => {
                  const v = Math.max(0, Math.trunc(+e.target.value || 0));
                  if (v !== (meta.auto_restart_mins ?? 0)) saveMeta({ auto_restart_mins: v });
                }}
                onKeyDown={onEnterBlur}
              />
            </SRow>
            <SRow
              label={t("Daily restart time")}
              desc={t("Restart the server every day at this time (24-hour clock). Leave empty to turn it off.")}
            >
              <input
                key={"art-" + refreshSeq}
                type="time"
                defaultValue={meta.auto_restart_time || ""}
                style={{ width: 130 }}
                onChange={(e) => {
                  const v = e.target.value;
                  if (v !== (meta.auto_restart_time || "")) saveMeta({ auto_restart_time: v });
                }}
              />
            </SRow>
            <SRow
              label={t("Daily stop time")}
              desc={t("Stop the server every day at this time (24-hour clock). Leave empty to turn it off.")}
            >
              <input
                key={"ast-" + refreshSeq}
                type="time"
                defaultValue={meta.auto_stop_time || ""}
                style={{ width: 130 }}
                onChange={(e) => {
                  const v = e.target.value;
                  if (v !== (meta.auto_stop_time || "")) saveMeta({ auto_stop_time: v });
                }}
              />
            </SRow>
            <SRow
              label={t("Warn players before (minutes)")}
              desc={t(
                "Players see a chat warning this many minutes before a scheduled restart or stop. A 1 minute and a 10 second warning are always sent. Set to 0 to skip the extra warning.",
              )}
            >
              <input
                key={"warn-" + refreshSeq}
                type="number"
                min={0}
                max={60}
                defaultValue={meta.warn_mins ?? 5}
                style={{ width: 120 }}
                onBlur={(e) => {
                  const v = Math.max(0, Math.trunc(+e.target.value || 0));
                  if (v !== (meta.warn_mins ?? 5)) saveMeta({ warn_mins: v });
                }}
                onKeyDown={onEnterBlur}
              />
            </SRow>
            <p className="muted small" style={{ marginTop: 14 }}>
              {t(
                "Schedules run while CraftDock is open (the server must be running). Scheduled restarts save the world and start the server again automatically. Automatic backups are configured under Network.",
              )}
            </p>
          </>
        );
      case "gameplay":
        return (
          <>
            <STitle>{t("Gameplay")}</STitle>
            <SRow label={t("Game mode")} desc={t("The default mode for players who join.")}>
              {sel("gamemode", [
                ["survival", t("Survival")],
                ["creative", t("Creative")],
                ["adventure", t("Adventure")],
                ["spectator", t("Spectator")],
              ])}
            </SRow>
            <SRow label={t("Difficulty")} desc={t("How hard the game is.")}>
              {sel("difficulty", [
                ["peaceful", t("Peaceful")],
                ["easy", t("Easy")],
                ["normal", t("Normal")],
                ["hard", t("Hard")],
              ])}
            </SRow>
            <SRow
              label={t("Hardcore")}
              desc={t("When a player dies, they become a spectator and can only watch the world.")}
            >
              {tog("hardcore")}
            </SRow>
            <SRow
              label={t("World type")}
              desc={t(
                "Normal: standard world. Flat: superflat. Large biomes: bigger biomes. Amplified: tall extreme terrain. Used when a new world is created.",
              )}
            >
              <select
                key={"level-type-" + refreshSeq}
                disabled={dis}
                defaultValue={(P["level-type"] || "minecraft:normal").replace(/^minecraft:/, "")}
                onChange={(e) => saveProp({ "level-type": e.target.value })}
              >
                <option value="normal">{t("Normal")}</option>
                <option value="flat">{t("Flat")}</option>
                <option value="large_biomes">{t("Large biomes")}</option>
                <option value="amplified">{t("Amplified")}</option>
              </select>
            </SRow>
            <SRow
              label={t("Generate structures")}
              desc={t("Villages, temples and other structures appear in new chunks. Turn off for a world with no structures.")}
            >
              {tog("generate-structures")}
            </SRow>
            <SRow label={t("PvP")} desc={t("Let players damage each other.")}>
              {tog("pvp")}
            </SRow>
            <SRow
              label={t("Allow flight")}
              desc={t("Stops the server from kicking players for flying (needed by some mods and plugins).")}
            >
              {tog("allow-flight")}
            </SRow>
            <SRow
              label={t("View distance")}
              desc={t("How many chunks the server sends to each player (2 to 32). Lower values use less CPU and memory.")}
            >
              {numField("view-distance", 2, 32)}
            </SRow>
            <SRow
              label={t("World seed")}
              desc={t(
                "Seed used when the world is first created. Leave empty for a random world. Only letters, numbers, - and _ (up to 64 characters).",
              )}
            >
              <input
                key={"seed-" + refreshSeq}
                defaultValue={P["level-seed"] || ""}
                maxLength={64}
                style={{ width: 220 }}
                disabled={dis}
                placeholder={t("Empty = random")}
                onBlur={(e) => saveProp({ "level-seed": e.target.value })}
                onKeyDown={onEnterBlur}
              />
            </SRow>
            {foot()}
          </>
        );
      case "players":
        return (
          <>
            <STitle>{t("Players")}</STitle>
            <SRow label={t("Server message (MOTD)")} desc={t("Shown under the server name in the multiplayer list. Use colors with § or & codes, e.g. §aGreen §lBold.")}>
              <input
                key={"motd-" + refreshSeq}
                value={motd}
                onChange={(e) => setMotd(e.target.value)}
                maxLength={120}
                style={{ width: 260 }}
                disabled={dis}
                onBlur={(e) => saveProp({ motd: e.target.value })}
                onKeyDown={onEnterBlur}
              />
            </SRow>
            <div className="motdrow">
              <span className="small muted">{t("Preview")}:</span>
              <MotdPreview text={motd} />
            </div>
            <SRow label={t("Max players")} desc={t("How many players can be online at once.")}>
              {numField("max-players", 1, 1000)}
            </SRow>
            <SRow label={t("Whitelist")} desc={t("Only players on the whitelist can join.")}>
              {tog("white-list")}
            </SRow>
            <SRow
              label={t("Whitelisted players")}
              desc={t("Add the usernames that are allowed to join. This works while the server is running or stopped.")}
            >
              <input
                ref={wlRef}
                placeholder={t("Minecraft username")}
                maxLength={16}
                style={{ width: 200 }}
                value={wlInput}
                onChange={(e) => setWlInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") addWl();
                }}
              />
              <button className="primary" onClick={addWl}>
                <Icon name="plus" size={16} />
                {t("Add")}
              </button>
            </SRow>
            <div className="wl">
              {sd.wl.length ? (
                sd.wl.map((n) => (
                  <span key={n} className="wlchip">
                    {n}
                    <button className="wlx" title={t("Remove {name}", { name: n })} onClick={() => rmWl(n)}>
                      <Icon name="x" size={14} />
                    </button>
                  </span>
                ))
              ) : (
                <span className="muted small">{t("No players on the whitelist yet.")}</span>
              )}
            </div>
            {P["white-list"] === "true" ? null : (
              <p className="muted small">
                {t("The whitelist is turned off, so everyone can join. Turn it on above to use this list.")}
              </p>
            )}
            {foot()}
          </>
        );
      default:
        return null;
    }
  };

  return (
    <Modal className="wide settings settings-server" onClose={onClose}>
      <div className="mh">
        <span className="mh-badge">
          <Icon name="sliders" size={19} />
        </span>
        <h3>{t("Server settings")}</h3>
        <span className="muted grow">{cur}</span>
        <button className="icon-btn" title={t("Close")} onClick={onClose}>
          <Icon name="x" size={20} />
        </button>
      </div>
      <div className="mbody">
        <Nav groups={nav} active={page} onPick={pick} />
        <div className="mcontent" ref={boxRef}>
          {dis && meta && (page === "general" || page === "version" || page === "network" || page === "gameplay" || page === "players") && (
            <div className="note" style={{ margin: "18px 0 0" }}>
              {t("The server is running. Stop it to change these settings.")}
            </div>
          )}
          {pageContent()}
        </div>
      </div>
    </Modal>
  );
}
