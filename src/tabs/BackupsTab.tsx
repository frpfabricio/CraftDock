import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { BackupEntry, BackupTestResult, ServerMeta } from "../types";
import { useAsk, useRun, useToast } from "../ui";
import { enc, fmtSize } from "../utils";

export function BackupsTab({
  cur,
  meta,
  onReload,
  onOpenSettings,
}: {
  cur: string;
  meta: ServerMeta;
  onReload: () => void;
  onOpenSettings?: () => void;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { busy, run } = useRun();
  const running = meta.status !== "stopped";
  const U = (p: string) => `servers/${enc(cur)}/${p}`;
  const [backups, setBackups] = useState<BackupEntry[] | null>(null);
  const aliveRef = useRef(true);

  const load = async () => {
    try {
      const r = await api.get<{ backups: BackupEntry[] }>(U("backups"));
      if (aliveRef.current) setBackups(r.backups || []);
    } catch (e: any) {
      if (!aliveRef.current) return;
      toast(e.message, true);
      setBackups([]);
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    load();
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const create = async () => {
    const r = await run(
      () => api.post(U("backups/create")),
      (res: any) =>
        t("Backup created ({size})", { size: fmtSize(res.size) }) +
        (res.skipped ? t("\n{n} file(s) in use were skipped.", { n: res.skipped }) : ""),
    );
    if (r) await load();
  };

  const restore = async (b: BackupEntry) => {
    if (
      await ask(
        t('Restore "{file}"?\nThe current state is saved first in a "before-restore" backup.', { file: b.file }),
      )
    ) {
      await run(() => api.post(U("backups/restore"), { file: b.file }), t("Backup restored!"));
      onReload();
    }
  };

  const del = async (b: BackupEntry) => {
    if (
      await ask(
        t('Move the backup "{file}" to the Trash?\nIt can be restored for 7 days.', { file: b.file }),
      )
    ) {
      await run(() => api.post(U("backups/delete"), { file: b.file }), t("Backup moved to the Trash."));
      await load();
    }
  };

  const verify = async (b: BackupEntry) => {
    await run(
      () => api.post<{ msg?: string }>(U("backups/verify"), { file: b.file }),
      (res) => res?.msg || t("Backup is intact."),
    );
  };

  const testRestore = async (b: BackupEntry) => {
    await run(
      () => api.post<BackupTestResult>(U("backups/test"), { file: b.file }),
      (res: BackupTestResult) => {
        const n = res?.worlds ?? 0;
        const names = res?.world_names?.length ? " (" + res.world_names.join(", ") + ")" : "";
        return t('Restore test passed: {n} world(s) can be read from "{file}"{names}.', {
          n,
          file: b.file,
          names,
        });
      },
    );
  };

  if (backups === null) return null;

  return (
    <>
      <div className="row" style={{ marginBottom: 10 }}>
        <button className="primary" disabled={busy} onClick={create}>
          <Icon name="download" size={16} />
          {t("Create backup now")}
        </button>
        <button
          onClick={() => {
            api.post(U("open-folder"), { which: "backups" }).catch((e) => toast(e.message, true));
          }}
        >
          <Icon name="folder" size={16} />
          {t("Open backups folder")}
        </button>
      </div>
      <p className="muted small">
        {running
          ? t("The server is running: CraftDock pauses saving for a few seconds so the backup is consistent.")
          : t("Server stopped: the backup copies everything (world, plugins and settings).")}
      </p>
      <div className="note" style={{ padding: "10px 12px" }}>
        {meta.auto_backup_mins && meta.auto_backup_mins > 0 ? (
          <p className="small" style={{ margin: 0 }}>
            {t("Automatic backups: every {n} min, keeping the last {k} automatic backups.", {
              n: meta.auto_backup_mins,
              k: meta.auto_backup_keep ?? 5,
            })}
          </p>
        ) : (
          <div className="row">
            <span className="small muted grow">{t("Automatic backups are off.")}</span>
            {onOpenSettings && (
              <button onClick={onOpenSettings}>
                <Icon name="clock" size={16} />
                {t("Set up automatic backups")}
              </button>
            )}
          </div>
        )}
      </div>
      {backups.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("Backup")}</th>
              <th>{t("Date")}</th>
              <th>{t("Size")}</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {backups.map((b) => (
              <tr key={b.file}>
                <td>
                  {b.file}
                  {b.auto && (
                    <span className="badge" style={{ marginLeft: 8 }}>
                      {t("auto")}
                    </span>
                  )}
                </td>
                <td>{b.date}</td>
                <td>{fmtSize(b.size)}</td>
                <td className="acts">
                  <button
                    disabled={busy}
                    title={t("Check that this backup archive is not corrupted (nothing is restored)")}
                    onClick={() => verify(b)}
                  >
                    {t("Verify")}
                  </button>
                  <button
                    disabled={busy}
                    title={t("Checks that this backup can be restored into a temporary folder (the server is not changed)")}
                    onClick={() => testRestore(b)}
                  >
                    {t("Test restore")}
                  </button>
                  <button disabled={running} title={running ? t("Stop the server to restore") : ""} onClick={() => restore(b)}>
                    {t("Restore")}
                  </button>
                  <button className="danger" onClick={() => del(b)}>
                    {t("Delete")}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="muted">{t("No backups yet.")}</p>
      )}
    </>
  );
}
