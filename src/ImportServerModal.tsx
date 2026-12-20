import { useRef, useState } from "react";
import { api, uploadServerZip } from "./api";
import { Icon } from "./icons";
import { useI18n, type TKey } from "./i18n";
import {
  DEFAULT_SERVER_TYPES,
  typeLabel,
  type ImportInspect,
  type ServerTypeInfo,
} from "./types";
import { Modal, SRow, STitle, useRun, useToast } from "./ui";
import { fmtSize } from "./utils";

const TYPE_KEYS: Record<string, TKey> = {
  paper: "Paper (plugins)",
  purpur: "Purpur (plugins)",
  fabric: "Fabric (mods)",
  forge: "Forge (mods)",
  neoforge: "NeoForge (mods)",
  quilt: "Quilt (mods)",
  vanilla: "Vanilla (official)",
};

export function ImportServerModal({
  types,
  onClose,
  onImported,
}: {
  types: ServerTypeInfo[];
  onClose: () => void;
  onImported: (name: string) => void;
}) {
  const toast = useToast();
  const { t } = useI18n();
  const list = types.length ? types : DEFAULT_SERVER_TYPES;
  const { busy: inspecting, run: runInspect } = useRun();
  const { busy: importing, run: runImport } = useRun();

  const [mode, setMode] = useState<"folder" | "zip">("folder");

  // Folder import state
  const [path, setPath] = useState("");
  const [ins, setIns] = useState<ImportInspect | null>(null);
  const [name, setName] = useState("");
  const [stype, setStype] = useState("paper");
  const [version, setVersion] = useState("");
  const inspectSeq = useRef(0);

  // ZIP import state
  const [file, setFile] = useState<File | null>(null);
  const [zipName, setZipName] = useState("");
  const [zipType, setZipType] = useState("");
  const [zipVersion, setZipVersion] = useState("");
  const fileRef = useRef<HTMLInputElement>(null);

  const doInspect = async () => {
    const p = path.trim();
    if (!p) {
      toast(t("Choose the server folder."), true);
      return;
    }
    const seq = ++inspectSeq.current;
    const r = await runInspect(async () => {
      const res = await api.post<ImportInspect>("servers/import/inspect", { path: p });
      setIns(res);
      setName(res.name || "");
      setStype(res.server_type || "paper");
      setVersion(res.mc_version || "");
      return res;
    });
    if (!r && seq !== inspectSeq.current) return;
  };

  const changePath = (v: string) => {
    setPath(v);
    if (ins) setIns(null);
  };

  const doFolderImport = async () => {
    if (!ins) return;
    const finalName = name.trim() || ins.name;
    const r = await runImport(() =>
      api.post<{ ok: boolean; name: string }>("servers/import", {
        path: ins.path,
        name: finalName,
        server_type: stype,
        mc_version: version.trim(),
      }),
    );
    if (!r) return;
    toast(t("Server imported!"));
    onImported(r.name);
  };

  const doZipImport = async () => {
    if (!file) {
      toast(t("Choose a .zip file."), true);
      return;
    }
    const r = await runImport(() => uploadServerZip(file, zipName, zipType, zipVersion));
    if (!r) return;
    toast(t("Server imported!"));
    onImported(r.name);
  };

  const canFolder = !!ins && !!(name.trim() || ins.name) && !!version.trim() && !importing && !inspecting;
  const canZip = !!file && !importing;

  return (
    <Modal className="compact" onClose={onClose}>
      <div className="mh">
        <h3>{t("Import server")}</h3>
        <span className="grow" />
        <button className="icon-btn" title={t("Close")} onClick={onClose}>
          <Icon name="x" size={20} />
        </button>
      </div>
      <div className="mbody">
        <div className="mcontent import-pane">
          <div className="row" style={{ gap: 8, marginBottom: 6 }}>
            <button
              className={mode === "folder" ? "primary" : ""}
              onClick={() => setMode("folder")}
            >
              <Icon name="folder" size={16} />
              {t("Import from folder")}
            </button>
            <button className={mode === "zip" ? "primary" : ""} onClick={() => setMode("zip")}>
              <Icon name="file" size={16} />
              {t("Import from ZIP")}
            </button>
          </div>

          {mode === "folder" && (
            <>
              <STitle>{t("Folder")}</STitle>
              <SRow label={t("Server folder path")} desc={t("Choose the server folder.")}>
                <input
                  value={path}
                  placeholder={t("e.g. C:\\Servers\\my-server")}
                  style={{ width: 300 }}
                  spellCheck={false}
                  onChange={(e) => changePath(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !inspecting) doInspect();
                  }}
                />
                <button disabled={inspecting || !path.trim()} onClick={doInspect}>
                  <Icon name={inspecting ? "refresh" : "search"} size={16} className={inspecting ? "spin" : undefined} />
                  {inspecting ? t("Inspecting…") : t("Inspect folder")}
                </button>
              </SRow>
              {ins && (
                <>
                  <div className="note" style={{ margin: "4px 0 14px", padding: "10px 12px" }}>
                    <b>
                      {ins.mc_version
                        ? t("Detected: {type} {version}", { type: typeLabel(ins.server_type), version: ins.mc_version })
                        : t("Detected: {type} (version not detected — choose one)", {
                            type: typeLabel(ins.server_type),
                          })}
                    </b>
                    <p className="small muted" style={{ margin: "4px 0 0" }}>
                      {t("{files} files, {size}", { files: ins.files, size: fmtSize(ins.size) })}
                    </p>
                    <p className="small muted" style={{ margin: "4px 0 0" }}>
                      {ins.has_meta ? t("meta.json found: existing settings (RAM, port, automation) are kept.") : t("Fill in the name and version, then import.")}
                    </p>
                  </div>
                  <SRow label={t("Server name")}>
                    <input
                      value={name}
                      style={{ width: 240 }}
                      maxLength={60}
                      onChange={(e) => setName(e.target.value)}
                    />
                  </SRow>
                  <SRow label={t("Server type")} desc={t("Cannot be changed after the server is created.")}>
                    <select style={{ minWidth: 200 }} value={stype} onChange={(e) => setStype(e.target.value)}>
                      {list.map((x) => (
                        <option key={x.id} value={x.id}>
                          {t(TYPE_KEYS[x.id] ?? "Paper (plugins)")}
                        </option>
                      ))}
                    </select>
                  </SRow>
                  <SRow label={t("Minecraft version")}>
                    <input
                      value={version}
                      placeholder={t("Minecraft version (e.g. 1.21.4)")}
                      style={{ width: 180 }}
                      onChange={(e) => setVersion(e.target.value)}
                    />
                  </SRow>
                </>
              )}
            </>
          )}

          {mode === "zip" && (
            <>
              <STitle>{t("ZIP file")}</STitle>
              <p className="muted small" style={{ margin: "0 0 12px" }}>
                {t(
                  "Choose a ZIP file with the server folder contents. It may be at the archive root or inside a single folder.",
                )}
              </p>
              <SRow label={t("ZIP file")}>
                <input
                  ref={fileRef}
                  type="file"
                  accept=".zip,application/zip"
                  style={{ display: "none" }}
                  onChange={(e) => setFile(e.target.files?.[0] || null)}
                />
                <button onClick={() => fileRef.current?.click()}>
                  <Icon name="upload" size={16} />
                  {t("Choose file")}
                </button>
                <span className="muted small" style={{ maxWidth: 180, overflow: "hidden", textOverflow: "ellipsis" }}>
                  {file ? file.name : t("No file selected")}
                </span>
              </SRow>
              <SRow label={t("Server name (optional)")}>
                <input
                  value={zipName}
                  placeholder={t("e.g. My world")}
                  style={{ width: 240 }}
                  maxLength={60}
                  onChange={(e) => setZipName(e.target.value)}
                />
              </SRow>
              <SRow label={t("Type (optional)")}>
                <select style={{ minWidth: 200 }} value={zipType} onChange={(e) => setZipType(e.target.value)}>
                  <option value="">{t("Detect automatically")}</option>
                  {list.map((x) => (
                    <option key={x.id} value={x.id}>
                      {t(TYPE_KEYS[x.id] ?? "Paper (plugins)")}
                    </option>
                  ))}
                </select>
              </SRow>
              <SRow label={t("Version (optional)")}>
                <input
                  value={zipVersion}
                  placeholder={t("Detected when empty")}
                  style={{ width: 180 }}
                  onChange={(e) => setZipVersion(e.target.value)}
                />
              </SRow>
            </>
          )}
        </div>
      </div>
      <div className="mfoot">
        <span className="muted small grow" />
        <button onClick={onClose}>{t("Cancel")}</button>
        {mode === "folder" ? (
          <button className="primary" disabled={!canFolder} onClick={doFolderImport}>
            {importing ? t("Importing…") : t("Import")}
          </button>
        ) : (
          <button className="primary" disabled={!canZip} onClick={doZipImport}>
            {importing ? t("Uploading…") : t("Import ZIP")}
          </button>
        )}
      </div>
    </Modal>
  );
}
