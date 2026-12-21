import { useEffect, useRef, useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { useI18n } from "./i18n";
import type { TrashItem } from "./types";
import { Modal, useAsk, useRun, useToast } from "./ui";
import { fmtDate, fmtSize } from "./utils";

export function TrashModal({
  onClose,
  onChanged,
}: {
  onClose: () => void;
  /** Called after a restore or permanent deletion so the app can refresh lists and panels. */
  onChanged: () => void;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { busy, run } = useRun();
  const [items, setItems] = useState<TrashItem[] | null>(null);
  const aliveRef = useRef(true);

  const load = async () => {
    try {
      const r = await api.get<{ items: TrashItem[] }>("trash");
      if (aliveRef.current) setItems(r.items || []);
    } catch (e: any) {
      if (!aliveRef.current) return;
      toast(e.message, true);
      setItems([]);
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    load();
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const kindLabel = (k: string) =>
    k === "server" ? t("Server") : k === "world" ? t("World") : k === "backup" ? t("Backup") : k;

  const subtitle = (it: TrashItem) => {
    if (it.kind === "world" && it.server) return t("World from server {server}", { server: it.server });
    if (it.kind === "backup" && it.server) return t("Backup of server {server}", { server: it.server });
    return "";
  };

  const restore = async (it: TrashItem) => {
    if (!(await ask(t('Restore {kind} "{name}" from the trash?', { kind: kindLabel(it.kind).toLowerCase(), name: it.name })))) return;
    const r = await run(
      () => api.post<{ ok: boolean; name: string }>("trash/restore", { id: it.id }),
      (res: any) => t('Restored "{name}".', { name: res?.name || it.name }),
    );
    if (r) {
      await load();
      onChanged();
    }
  };

  const del = async (it: TrashItem) => {
    if (
      !(await ask(
        t('Permanently delete {kind} "{name}"?\nThis cannot be undone.', {
          kind: kindLabel(it.kind).toLowerCase(),
          name: it.name,
        }),
        { danger: true },
      ))
    )
      return;
    const r = await run(() => api.post("trash/delete", { id: it.id }), t("Deleted permanently."));
    if (r) {
      await load();
      onChanged();
    }
  };

  const empty = async () => {
    const n = items?.length || 0;
    if (!n) return;
    if (
      !(await ask(
        t("Permanently delete all {n} item(s) in the trash?\nThis cannot be undone.", { n }),
        { danger: true },
      ))
    )
      return;
    const r = await run(
      () => api.post<{ ok: boolean; removed?: number }>("trash/empty"),
      (res: any) => t("Trash emptied ({n} item(s)).", { n: res?.removed ?? n }),
    );
    if (r) {
      await load();
      onChanged();
    }
  };

  return (
    <Modal className="big" onClose={onClose}>
      <div className="mh">
        <h3>{t("Trash")}</h3>
        <span className="grow" />
        <button className="icon-btn" title={t("Close")} onClick={onClose}>
          <Icon name="x" size={20} />
        </button>
      </div>
      <div className="mbody">
        <div className="mcontent" style={{ padding: "14px 22px 22px" }}>
          <p className="muted small" style={{ marginTop: 0 }}>
            {t(
              "Deleted servers, worlds and backups stay here for 7 days and can be restored by mistake. After that they are removed automatically.",
            )}
          </p>
          <div className="row" style={{ marginBottom: 12 }}>
            <button className="primary" disabled={busy} onClick={() => load()}>
              <Icon name="refresh" size={16} />
              {t("Refresh")}
            </button>
            <span className="grow" />
            <button className="danger" disabled={busy || !items || items.length === 0} onClick={empty}>
              <Icon name="trash" size={16} />
              {t("Empty trash")}
            </button>
          </div>
          {items === null ? (
            <p className="muted">{t("Loading…")}</p>
          ) : items.length === 0 ? (
            <p className="muted" style={{ textAlign: "center", padding: "24px 0" }}>
              {t("The trash is empty.")}
            </p>
          ) : (
            <table>
              <thead>
                <tr>
                  <th>{t("Item")}</th>
                  <th>{t("Deleted on")}</th>
                  <th>{t("Size")}</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {items.map((it) => (
                  <tr key={it.id}>
                    <td>
                      <div>
                        <span className="badge">{kindLabel(it.kind)}</span> <b>{it.name}</b>
                      </div>
                      {subtitle(it) ? <div className="small muted">{subtitle(it)}</div> : null}
                    </td>
                    <td>
                      <div>{fmtDate(it.deleted_at)}</div>
                      <div className="small muted">
                        {t("Removed automatically on {date}", { date: fmtDate(it.expires_at) })}
                      </div>
                    </td>
                    <td>{fmtSize(it.size)}</td>
                    <td className="acts">
                      <button className="primary" disabled={busy} onClick={() => restore(it)}>
                        <Icon name="refresh" size={15} />
                        {t("Restore")}
                      </button>
                      <button className="danger" disabled={busy} onClick={() => del(it)}>
                        {t("Delete forever")}
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>
    </Modal>
  );
}
