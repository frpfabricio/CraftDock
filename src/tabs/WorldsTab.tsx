import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { ServerMeta, WorldEntry } from "../types";
import { useAsk, useRun, useToast } from "../ui";
import { enc, fmtDate, fmtSize } from "../utils";

export function WorldsTab({
  cur,
  meta,
  onReload,
}: {
  cur: string;
  meta: ServerMeta;
  onReload: () => void;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run } = useRun();
  const running = meta.status !== "stopped";
  const U = (p: string) => `servers/${enc(cur)}/${p}`;
  const [worlds, setWorlds] = useState<WorldEntry[] | null>(null);
  const aliveRef = useRef(true);

  const load = async () => {
    try {
      const r = await api.get<{ worlds: WorldEntry[] }>(U("worlds"));
      if (aliveRef.current) setWorlds(r.worlds || []);
    } catch (e: any) {
      if (!aliveRef.current) return;
      toast(e.message, true);
      setWorlds([]);
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    load();
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const del = async (w: WorldEntry) => {
    if (
      await ask(
        t(
          'Delete the world "{name}"?\nThis cannot be undone (make a backup first if you want to keep it). The server creates a new world on the next start.',
          { name: w.name },
        ),
      )
    ) {
      await run(() => api.post(U("worlds/delete"), { name: w.name }), t("World deleted."));
      onReload();
    }
  };

  if (worlds === null) return null;

  return (
    <>
      {worlds.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("World")}</th>
              <th>{t("Size")}</th>
              <th>{t("Last modified")}</th>
              <th style={{ textAlign: "right" }}>{t("Actions")}</th>
            </tr>
          </thead>
          <tbody>
            {worlds.map((w) => (
              <tr key={w.name}>
                <td>
                  <div className="fname dir" style={{ cursor: "default" }}>
                    <Icon name="globe" size={20} />
                    <b>{w.name}</b>
                  </div>
                </td>
                <td>{fmtSize(w.size)}</td>
                <td>{fmtDate(w.modified)}</td>
                <td className="acts">
                  <button
                    onClick={() => {
                      api.post(U("open-folder"), { which: "path", path: w.name }).catch((e) => toast(e.message, true));
                    }}
                  >
                    <Icon name="folder" size={16} />
                    {t("Open folder")}
                  </button>
                  <button
                    className="danger"
                    disabled={running}
                    title={running ? t("Stop the server first") : ""}
                    onClick={() => del(w)}
                  >
                    <Icon name="trash" size={16} />
                    {t("Delete")}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="muted" style={{ textAlign: "center", padding: "30px 0" }}>
          {t("No worlds yet. One is created the first time the server starts.")}
        </p>
      )}
      <p className="small muted" style={{ marginTop: 12 }}>
        {t("To keep a world safe, use the Backups tab.")}
      </p>
    </>
  );
}
