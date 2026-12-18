import { useEffect, useRef, useState } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { useI18n } from "./i18n";
import { Modal, useAsk, useRun, useToast } from "./ui";
import { enc } from "./utils";

export function EditorModal({
  cur,
  path,
  running,
  onClose,
}: {
  cur: string;
  path: string;
  running: boolean;
  onClose: () => void;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { busy, run } = useRun();
  const [text, setText] = useState<string | null>(null);
  const [hasBak, setHasBak] = useState(false);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    api
      .get<{ text: string; has_bak?: boolean }>(`servers/${enc(cur)}/files/read`, { path })
      .then((r) => {
        if (aliveRef.current) {
          setText(r.text);
          setHasBak(!!r.has_bak);
        }
      })
      .catch((e) => {
        if (!aliveRef.current) return;
        toast(e.message, true);
        onClose();
      });
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const save = async () => {
    if (text == null) return;
    const r = await run(() => api.put(`servers/${enc(cur)}/files/write`, { path, text }), t("File saved."));
    if (r) onClose();
  };

  const revert = async () => {
    if (
      !(await ask(
        t("Revert to the version from before the last save?\nThe current content of the editor will be replaced."),
      ))
    )
      return;
    const r = await run(
      () => api.post<{ text: string; has_bak?: boolean }>(`servers/${enc(cur)}/files/revert`, { path }),
      t("Previous version restored."),
    );
    if (r) {
      setText(r.text);
      setHasBak(!!r.has_bak);
    }
  };

  return (
    <Modal className="big" closeOnBackdrop={false} onClose={onClose}>
      <div className="dh">
        <h3>{path}</h3>
        <button className="ghost" title={t("Close")} onClick={onClose}>
          <Icon name="x" size={20} />
        </button>
      </div>
      <div className="db">
        {running && (
          <p className="small muted">
            {t(
              "The server is running: it may overwrite this file when it shuts down. It is best to edit with the server stopped.",
            )}
          </p>
        )}
        <textarea className="ed" spellCheck={false} value={text ?? ""} onChange={(e) => setText(e.target.value)} />
        <div className="row" style={{ justifyContent: "space-between", marginTop: 12 }}>
          <button
            disabled={busy || !hasBak}
            title={
              hasBak
                ? t("Restore the version from before the last save")
                : t("There is no previous version of this file yet")
            }
            onClick={revert}
          >
            {t("Revert last edit")}
          </button>
          <span className="row" style={{ gap: 8 }}>
            <button onClick={onClose}>{t("Cancel")}</button>
            <button className="primary" disabled={busy || text == null} onClick={save}>
              {t("Save")}
            </button>
          </span>
        </div>
      </div>
    </Modal>
  );
}
