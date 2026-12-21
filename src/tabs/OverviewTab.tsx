import { useCallback, useEffect, useState, type CSSProperties } from "react";
import { api } from "../api";
import { Icon, type IconName } from "../icons";
import { useI18n } from "../i18n";
import { typeLabel, type BackupEntry, type Diagnosis, type ServerMeta, type ServerStats, type WorldEntry } from "../types";
import { useToast } from "../ui";
import { enc, fmtSize, fmtUptime } from "../utils";
import type { TabKey } from "../ServerPanel";

interface Props {
  cur: string;
  meta: ServerMeta;
  stats: ServerStats | null;
  simple: boolean;
  javaReady: boolean;
  onSelectTab: (k: TabKey) => void;
  onReload: () => void;
  onOpenSettings: (page: string) => void;
  onOpenAppSettings: (page: string) => void;
}

type StepId = "java" | "eula" | "jar" | "world" | "autobackup" | "backup";

const STEP_ICONS: Record<StepId, IconName> = {
  java: "cpu",
  eula: "file",
  jar: "download",
  world: "globe",
  autobackup: "clock",
  backup: "shield",
};

export function OverviewTab({
  cur,
  meta,
  stats,
  simple,
  javaReady,
  onSelectTab,
  onReload,
  onOpenSettings,
  onOpenAppSettings,
}: Props) {
  const { t } = useI18n();
  const toast = useToast();
  const U = (p: string) => `servers/${enc(cur)}/${p}`;
  const running = meta.status !== "stopped";

  const [worlds, setWorlds] = useState<WorldEntry[] | null>(null);
  const [backups, setBackups] = useState<BackupEntry[] | null>(null);
  const [diag, setDiag] = useState<Diagnosis | null>(null);
  const [showProblems, setShowProblems] = useState(false);
  const [diagBusy, setDiagBusy] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);

  const loadChecklist = useCallback(async () => {
    const [w, b, d] = await Promise.all([
      api.get<{ worlds?: WorldEntry[] }>(U("worlds")).catch(() => ({ worlds: [] })),
      api.get<{ backups?: BackupEntry[] }>(U("backups")).catch(() => ({ backups: [] })),
      api.get<Diagnosis>(U("diagnosis")).catch(() => null),
    ]);
    setWorlds(w.worlds || []);
    setBackups(b.backups || []);
    if (d && d.available) {
      setDiag(d);
      setShowProblems(true);
    }
  }, [cur]);

  useEffect(() => {
    loadChecklist();
  }, [loadChecklist]);

  const diagnose = async () => {
    setDiagBusy(true);
    try {
      const r = await api.post<Diagnosis>(U("diagnose"));
      setDiag(r && r.available ? r : null);
      setShowProblems(true);
      if (r && r.available) toast(t("Problem analysis finished."));
      else toast(t("No problems were found."));
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setDiagBusy(false);
    }
  };

  const backupNow = async () => {
    setBusy("backup");
    try {
      const r = await api.post<{ file?: string }>(U("backups/create"));
      toast(t("Backup created: {file}", { file: r?.file || "" }));
      await loadChecklist();
      onReload();
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setBusy(null);
    }
  };

  const runStep = async (id: StepId) => {
    if (id === "java") {
      onOpenAppSettings("java");
      return;
    }
    if (id === "autobackup") {
      onOpenSettings("automation");
      return;
    }
    if (id === "backup") {
      await backupNow();
      return;
    }
    if (id === "world" && !meta.eula) {
      toast(t("Accept the Mojang EULA before starting the server."), true);
      return;
    }
    // Starting needs the server files first, so download them before starting.
    const action: StepId = id === "world" && !meta.has_jar ? "jar" : id;
    setBusy(action);
    try {
      if (action === "eula") {
        await api.put(`servers/${enc(cur)}`, { eula: true });
        toast(t("EULA accepted."));
        onReload();
      } else if (action === "jar") {
        await api.post(U("paper"));
        toast(t("Server files downloaded."));
        onReload();
      } else if (action === "world") {
        await api.post(U("start"));
        toast(t("Server is starting…"));
        onReload();
      }
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setBusy(null);
    }
  };

  const worldCount = worlds?.length ?? 0;
  const backupCount = backups?.length ?? 0;
  const lastBackup = backups && backups.length ? backups[0] : null;

  const steps: {
    id: StepId;
    done: boolean;
    label: string;
    desc: string;
    action: string;
  }[] = [
    {
      id: "java",
      done: javaReady,
      label: t("Java installed"),
      desc: javaReady
        ? t("Java is ready to start Minecraft servers.")
        : t("CraftDock needs Java to run Minecraft. Download the portable Java or pick a path."),
      action: t("Next step"),
    },
    {
      id: "eula",
      done: !!meta.eula,
      label: t("EULA accepted"),
      desc: meta.eula
        ? t("The Mojang EULA was accepted for this server.")
        : t("Accept the Mojang EULA before starting the server."),
      action: t("Accept EULA"),
    },
    {
      id: "jar",
      done: !!meta.has_jar,
      label: t("Server downloaded"),
      desc: meta.has_jar
        ? t("The server files are ready to use.")
        : t("Download the {label} files for Minecraft {version}.", {
            label: typeLabel(meta.server_type),
            version: meta.mc_version,
          }),
      action: t("Download files"),
    },
    {
      id: "world",
      done: worldCount > 0,
      label: t("World created"),
      desc:
        worldCount > 0
          ? t("Your world is ready to play.")
          : t("Start the server once to create the first world."),
      action: t("Start server"),
    },
    {
      id: "autobackup",
      done: (meta.auto_backup_mins || 0) > 0,
      label: t("Automatic backup enabled"),
      desc:
        (meta.auto_backup_mins || 0) > 0
          ? t("CraftDock creates backups every {n} minutes.", { n: meta.auto_backup_mins || 0 })
          : t("Turn on automatic backups so your world is always safe."),
      action: t("Next step"),
    },
    {
      id: "backup",
      done: backupCount > 0,
      label: t("First backup done"),
      desc:
        backupCount > 0
          ? lastBackup
            ? t("Last backup: {file} ({size})", { file: lastBackup.file, size: fmtSize(lastBackup.size) })
            : t("At least one backup is stored.")
          : t("Create your first backup now. It only takes a few seconds."),
      action: t("Back up now"),
    },
  ];

  const doneCount = steps.filter((s) => s.done).length;
  const nextStep = steps.find((s) => !s.done)?.id;
  const pct = Math.round((doneCount / steps.length) * 100);

  return (
    <div className="ov">
      <div className="ov-hero">
        <div className="ov-hero-main">
          <div className="ov-status-line">
            <span className={"pill " + (meta.status === "ready" ? "good" : running ? "warn" : "")}>
              <span className={"dot " + meta.status} />
              {meta.status === "ready" ? t("Running") : running ? t("Starting…") : t("Stopped")}
            </span>
            {meta.uptime ? (
              <span className="muted small">{t("for {uptime}", { uptime: fmtUptime(meta.uptime) })}</span>
            ) : null}
          </div>
          <h3>{t("Everything about your server in one place.")}</h3>
          <p className="muted small" style={{ margin: "4px 0 0" }}>
            {t("Use the shortcuts below or follow the checklist to get your server ready to play.")}
          </p>
        </div>
        <div className="ov-progress" title={t("Server checklist")}>
          <div className="ov-ring" style={{ "--pct": `${pct}%` } as CSSProperties}>
            <b>{doneCount}/{steps.length}</b>
          </div>
          <div>
            <b className="small">{t("Server checklist")}</b>
            <div className="muted small">{t("{n}% ready", { n: pct })}</div>
          </div>
        </div>
      </div>

      <div className="ov-stats">
        <div className="ov-stat">
          <span className="ov-stat-ico">
            <Icon name="users" size={18} />
          </span>
          <div>
            <span className="muted small">{t("Players online")}</span>
            <b>{running ? stats?.players ?? 0 : 0}</b>
          </div>
        </div>
        <div className="ov-stat">
          <span className="ov-stat-ico">
            <Icon name="cpu" size={18} />
          </span>
          <div>
            <span className="muted small">{t("Memory")}</span>
            <b>{meta.ram} MB</b>
          </div>
        </div>
        <div className="ov-stat">
          <span className="ov-stat-ico">
            <Icon name="globe" size={18} />
          </span>
          <div>
            <span className="muted small">{t("Port")}</span>
            <b>{meta.port}</b>
          </div>
        </div>
        <div className="ov-stat">
          <span className="ov-stat-ico">
            <Icon name="download" size={18} />
          </span>
          <div>
            <span className="muted small">{t("Backups")}</span>
            <b>{backupCount}</b>
          </div>
        </div>
      </div>

      <div className="ov-section-title">
        <h4>{t("Quick actions")}</h4>
      </div>
      <div className="ov-actions">
        <button type="button" className="ov-action" disabled={busy !== null} onClick={backupNow}>
          <span className="ov-action-ico accent">
            <Icon name="download" size={20} />
          </span>
          <span>
            <b>{busy === "backup" ? t("Creating backup…") : t("Back up now")}</b>
            <span className="muted small">{t("Save your world safely in one click.")}</span>
          </span>
        </button>
        <button type="button" className="ov-action" onClick={() => onSelectTab("logs")}>
          <span className="ov-action-ico">
            <Icon name="file" size={20} />
          </span>
          <span>
            <b>{t("Open console")}</b>
            <span className="muted small">{t("See what the server is doing live.")}</span>
          </span>
        </button>
        <button type="button" className="ov-action" onClick={() => onSelectTab("share")}>
          <span className="ov-action-ico">
            <Icon name="users" size={20} />
          </span>
          <span>
            <b>{t("Invite friends")}</b>
            <span className="muted small">{t("See the address and port to share.")}</span>
          </span>
        </button>
        <button type="button" className="ov-action" disabled={diagBusy} onClick={diagnose}>
          <span className="ov-action-ico">
            <Icon name={diag?.available ? "alert" : "shield"} size={20} />
          </span>
          <span>
            <b>{diagBusy ? t("Checking…") : t("See problems")}</b>
            <span className="muted small">
              {diag?.available && diag.title
                ? diag.title
                : t("Check the logs for errors and crashes.")}
            </span>
          </span>
        </button>
      </div>

      <div className="ov-grid">
        <div className="ov-card checklist">
          <div className="ov-card-head">
            <div>
              <h4>{t("Server checklist")}</h4>
              <p className="muted small" style={{ margin: "2px 0 0" }}>
                {t("Follow these steps from top to bottom. Everything can be changed later.")}
              </p>
            </div>
            <span className={"pill " + (doneCount === steps.length ? "good" : "")}>
              {doneCount === steps.length ? t("All set!") : t("{n} of {total} done", { n: doneCount, total: steps.length })}
            </span>
          </div>
          <div className="ov-progressbar">
            <span style={{ width: `${pct}%` }} />
          </div>
          <div className="checklist-list">
            {steps.map((s, idx) => {
              const isNext = s.id === nextStep;
              const stepBusy = busy === s.id;
              return (
                <div key={s.id} className={"check-item" + (s.done ? " done" : "") + (isNext ? " next" : "")}>
                  <span className="check-mark">
                    {s.done ? <Icon name="check" size={15} /> : <span>{idx + 1}</span>}
                  </span>
                  <span className="check-ico">
                    <Icon name={STEP_ICONS[s.id]} size={17} />
                  </span>
                  <div className="check-body">
                    <b>
                      {s.label}
                      {isNext ? <span className="next-tag">{t("Do this next")}</span> : null}
                    </b>
                    <span className="muted small">{s.desc}</span>
                  </div>
                  {s.done ? (
                    <span className="check-done small">
                      <Icon name="check" size={13} /> {t("Done")}
                    </span>
                  ) : (
                    <button
                      type="button"
                      className={isNext ? "primary" : ""}
                      disabled={busy !== null || stepBusy}
                      onClick={() => runStep(s.id)}
                    >
                      {stepBusy ? t("Working…") : s.action}
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        </div>

        <div className="ov-side">
          <div className="ov-card">
            <div className="ov-card-head">
              <h4>{t("Last backup")}</h4>
              <Icon name="download" size={17} />
            </div>
            {lastBackup ? (
              <>
                <b className="ov-backup-file">{lastBackup.file}</b>
                <span className="muted small">
                  {lastBackup.date} · {fmtSize(lastBackup.size)}
                </span>
              </>
            ) : (
              <span className="muted small">{t("No backups yet. Create your first backup.")}</span>
            )}
            <button type="button" disabled={busy !== null} onClick={backupNow}>
              <Icon name="plus" size={15} />
              {t("Back up now")}
            </button>
          </div>

          {(showProblems || diag?.available) && (
            <div className={"ov-card problems" + (diag?.available ? " has-problem" : "")}>
              <div className="ov-card-head">
                <h4>{t("Problems")}</h4>
                <span className={"pill " + (diag?.available ? "bad" : "good")}>
                  {diag?.available ? t("Attention") : t("All good")}
                </span>
              </div>
              {diag?.available ? (
                <>
                  <b>{diag.title}</b>
                  {diag.summary ? <p className="small" style={{ margin: "4px 0 0" }}>{diag.summary}</p> : null}
                  {diag.advice ? (
                    <p className="small muted" style={{ margin: "4px 0 0" }}>
                      {diag.advice}
                    </p>
                  ) : null}
                  {diag.culprit ? (
                    <p className="small" style={{ margin: "4px 0 0" }}>
                      <b>{t("Likely culprit")}:</b> <code>{diag.culprit}</code>
                    </p>
                  ) : null}
                  {diag.details && diag.details.length > 0 ? (
                    <pre className="diaglog small">{diag.details.join("\n")}</pre>
                  ) : null}
                </>
              ) : (
                <p className="small muted" style={{ margin: 0 }}>
                  {t("No problems were found in the server logs.")}
                </p>
              )}
              <div className="row" style={{ marginTop: 4 }}>
                <button type="button" disabled={diagBusy} onClick={diagnose}>
                  <Icon name="refresh" size={15} className={diagBusy ? "spin" : undefined} />
                  {t("Analyze again")}
                </button>
              </div>
            </div>
          )}

          {!simple && (
            <div className="ov-card tips">
              <div className="ov-card-head">
                <h4>{t("Next steps")}</h4>
                <Icon name="chart" size={17} />
              </div>
              <p className="small muted" style={{ margin: 0 }}>
                {t("Want more control? Open Console to run commands, Files to edit configs, or Content to add plugins and mods.")}
              </p>
              <div className="row">
                <button type="button" onClick={() => onSelectTab("content")}>
                  <Icon name="box" size={15} />
                  {t("Browse content")}
                </button>
                <button type="button" onClick={() => onSelectTab("files")}>
                  <Icon name="folder" size={15} />
                  {t("Open files")}
                </button>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
