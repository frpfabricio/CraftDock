import { useEffect, useRef, useState } from "react";
import { api, uploadPackFile } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { PackItem, PacksInfo, ResourcePackConfig, ServerMeta } from "../types";
import { useAsk, useRun, useToast } from "../ui";
import { enc, fmtDate, fmtSize } from "../utils";

type PackKind = "datapack" | "resourcepack";

export function PacksTab({
  cur,
  meta,
}: {
  cur: string;
  meta: ServerMeta;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run } = useRun();
  const running = meta.status !== "stopped";
  const U = (p: string) => `servers/${enc(cur)}/${p}`;
  const [info, setInfo] = useState<PacksInfo | null>(null);
  const [cfg, setCfg] = useState<ResourcePackConfig>({ url: "", sha1: "", prompt: "", require: false });
  const [dragKind, setDragKind] = useState<PackKind | null>(null);
  const [busy, setBusy] = useState(false);
  const aliveRef = useRef(true);
  const dpInput = useRef<HTMLInputElement>(null);
  const rpInput = useRef<HTMLInputElement>(null);

  const apply = (r: PacksInfo) => {
    setInfo(r);
    const c = r.resourcepack_config || { url: "", sha1: "", prompt: "", require: false };
    setCfg({ url: c.url || "", sha1: c.sha1 || "", prompt: c.prompt || "", require: !!c.require });
  };

  const load = async () => {
    try {
      const r = await api.get<PacksInfo>(U("packs"));
      if (aliveRef.current) apply(r);
    } catch (e: any) {
      if (!aliveRef.current) return;
      toast(e.message, true);
      setInfo({ world: "world", datapacks: [], resourcepacks: [], datapacks_folder: "", resourcepacks_folder: "", resourcepack_config: cfg });
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    load();
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const upload = async (kind: PackKind, files: File[]) => {
    const zips = files.filter((f) => f.name.toLowerCase().endsWith(".zip"));
    if (!zips.length) {
      toast(t("Only .zip files work for datapacks and resource packs."), true);
      return;
    }
    setBusy(true);
    try {
      for (const f of zips) {
        await run(() => uploadPackFile(cur, kind, f), t("Pack added: {name}", { name: f.name }));
      }
    } finally {
      await load();
      if (aliveRef.current) setBusy(false);
    }
  };

  const toggle = async (kind: PackKind, p: PackItem) => {
    const r = await run(
      () => api.post(U("packs/toggle"), { kind, name: p.name }),
      (res: any) => (res.enabled ? t("Enabled: {name}", { name: p.name }) : t("Disabled: {name}", { name: p.name })),
    );
    await load();
    if (r && running) toast(t("Restart the server to apply."));
  };

  const del = async (kind: PackKind, p: PackItem) => {
    if (!(await ask(t('Remove the pack "{name}"?', { name: p.name })))) return;
    const r = await run(() => api.post(U("packs/delete"), { kind, name: p.name }), t("Pack removed."));
    await load();
    if (r && running) toast(t("Restart the server to apply."));
  };

  const saveConfig = async () => {
    const r = await run(
      () => api.post(U("packs/resourcepack"), cfg),
      t("Resource pack settings saved."),
    );
    await load();
    if (r && running) toast(t("Restart the server to apply."));
  };

  const hasFiles = (e: React.DragEvent) => Array.from(e.dataTransfer.types || []).includes("Files");

  const dropProps = (kind: PackKind) => ({
    onDragEnter: (e: React.DragEvent) => {
      if (!hasFiles(e) || (kind === "datapack" && running)) return;
      e.preventDefault();
      setDragKind(kind);
    },
    onDragOver: (e: React.DragEvent) => {
      if (!hasFiles(e) || (kind === "datapack" && running)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
      setDragKind(kind);
    },
    onDragLeave: (e: React.DragEvent) => {
      if (!e.currentTarget.contains(e.relatedTarget as Node)) {
        setDragKind((k) => (k === kind ? null : k));
      }
    },
    onDrop: (e: React.DragEvent) => {
      if (!hasFiles(e)) return;
      e.preventDefault();
      setDragKind(null);
      if (kind === "datapack" && running) {
        toast(t("Stop the server before changing datapacks."), true);
        return;
      }
      upload(kind, Array.from(e.dataTransfer.files || []));
    },
  });

  const section = (kind: PackKind) => {
    const isDp = kind === "datapack";
    const items = isDp ? info?.datapacks || [] : info?.resourcepacks || [];
    const locked = isDp && running;
    const folder = isDp
      ? t("Folder: {folder} (world {world})", { folder: info?.datapacks_folder || "", world: info?.world || "world" })
      : t("Folder: {folder}", { folder: info?.resourcepacks_folder || "" });
    return (
      <div
        key={kind}
        className={"packs-section" + (dragKind === kind ? " drag" : "")}
        {...dropProps(kind)}
      >
        <div className="row" style={{ marginBottom: 8 }}>
          <div style={{ flex: 1, minWidth: 180 }}>
            <b>{isDp ? t("Datapacks") : t("Resource packs")}</b>
            <div className="small muted">{folder}</div>
          </div>
          <button
            disabled={locked || busy}
            title={locked ? t("Stop the server first") : undefined}
            onClick={() => (isDp ? dpInput.current : rpInput.current)?.click()}
          >
            <Icon name="upload" size={16} />
            {t("Add .zip")}
          </button>
          <input
            ref={isDp ? dpInput : rpInput}
            type="file"
            accept=".zip"
            multiple
            style={{ display: "none" }}
            onChange={(e) => {
              const files = Array.from(e.target.files || []);
              e.target.value = "";
              upload(kind, files);
            }}
          />
        </div>
        <p className="small muted" style={{ margin: "0 0 8px" }}>
          {isDp
            ? t("Drop .zip datapacks here. Datapacks belong to the active world and can be turned on or off. The server must be stopped to change them.")
            : t("Drop .zip resource packs here. To send a pack to players automatically, host the ZIP online and fill in the link below.")}
        </p>
        {items.length ? (
          <table>
            <thead>
              <tr>
                <th>{t("Pack")}</th>
                <th>{t("Size")}</th>
                <th>{t("Last modified")}</th>
                <th style={{ textAlign: "right" }}>{t("Actions")}</th>
              </tr>
            </thead>
            <tbody>
              {items.map((p) => (
                <tr key={p.name} className={p.enabled ? "" : "off"}>
                  <td>
                    <div className="fname dir" style={{ cursor: "default" }}>
                      <Icon name="package" size={18} />
                      <span style={{ minWidth: 0 }}>
                        <b>{p.name}</b>
                        {p.sha1 ? <div className="small muted mono">{p.sha1}</div> : null}
                      </span>
                    </div>
                  </td>
                  <td>{fmtSize(p.size)}</td>
                  <td>{fmtDate(p.modified)}</td>
                  <td className="acts">
                    {p.sha1 ? (
                      <button
                        title={t("Use this pack's SHA-1 in the settings below")}
                        onClick={() => setCfg((c) => ({ ...c, sha1: p.sha1 || "" }))}
                      >
                        <Icon name="copy" size={16} />
                        {t("Use SHA-1")}
                      </button>
                    ) : null}
                    <button
                      disabled={locked}
                      title={locked ? t("Stop the server first") : undefined}
                      onClick={() => toggle(kind, p)}
                    >
                      <Icon name={p.enabled ? "x" : "check"} size={16} />
                      {p.enabled ? t("Disable") : t("Enable")}
                    </button>
                    <button
                      className="danger"
                      disabled={locked}
                      title={locked ? t("Stop the server first") : undefined}
                      onClick={() => del(kind, p)}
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
          <p className="muted small" style={{ margin: "10px 0 2px" }}>
            {isDp ? t("No datapacks in this world yet.") : t("No resource packs yet.")}
          </p>
        )}
      </div>
    );
  };

  if (!info) return null;

  return (
    <>
      {section("datapack")}
      {section("resourcepack")}

      <div className="note" style={{ marginTop: 16 }}>
        <b>{t("Send a resource pack to players")}</b>
        <p className="small muted" style={{ margin: "4px 0 10px" }}>
          {t(
            "Minecraft asks players to download the pack from a web link. Upload the ZIP to a file host and paste the direct link here. The SHA-1 lets the game check that the file is correct.",
          )}
        </p>
        <div className="formgrid">
          <label>
            <span className="small muted">{t("Pack link (URL)")}</span>
            <input
              value={cfg.url}
              onChange={(e) => setCfg({ ...cfg, url: e.target.value })}
              placeholder="https://example.com/pack.zip"
              disabled={running}
            />
          </label>
          <label>
            <span className="small muted">{t("SHA-1 (optional, 40 characters)")}</span>
            <input
              value={cfg.sha1}
              onChange={(e) => setCfg({ ...cfg, sha1: e.target.value })}
              placeholder="0123456789abcdef0123456789abcdef01234567"
              maxLength={40}
              disabled={running}
            />
          </label>
          <label>
            <span className="small muted">{t("Message shown to players (optional)")}</span>
            <input
              value={cfg.prompt}
              onChange={(e) => setCfg({ ...cfg, prompt: e.target.value })}
              placeholder={t("Please use the resource pack")}
              maxLength={256}
              disabled={running}
            />
          </label>
        </div>
        <div className="row" style={{ marginTop: 10 }}>
          <label className="row" style={{ gap: 8 }}>
            <input
              type="checkbox"
              checked={cfg.require}
              onChange={(e) => setCfg({ ...cfg, require: e.target.checked })}
              disabled={running}
            />
            {t("Require players to use the resource pack")}
          </label>
          <span className="grow" />
          <button className="primary" disabled={running || busy} onClick={saveConfig}>
            <Icon name="check" size={16} />
            {t("Save resource pack settings")}
          </button>
        </div>
        {running ? (
          <p className="small muted" style={{ margin: "8px 0 0" }}>
            {t("Stop the server before changing these settings.")}
          </p>
        ) : null}
      </div>
    </>
  );
}
