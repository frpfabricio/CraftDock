import { useEffect, useRef, useState } from "react";
import { api, openUrl } from "./api";
import { Icon } from "./icons";
import { useI18n, type TKey } from "./i18n";
import { DEFAULT_SERVER_TYPES, typeLabel, type JavaInfo, type ServerTypeInfo } from "./types";
import { MemorySlider, ramMax, snapRam } from "./JavaMemory";
import { Modal, Nav, SRow, STitle, Toggle, useToast, type NavGroups } from "./ui";
import { enc } from "./utils";

const TYPE_KEYS: Record<string, TKey> = {
  paper: "Paper (plugins)",
  purpur: "Purpur (plugins)",
  fabric: "Fabric (mods)",
  forge: "Forge (mods)",
  neoforge: "NeoForge (mods)",
  quilt: "Quilt (mods)",
  vanilla: "Vanilla (official)",
};

interface NewState {
  name: string;
  stype: string;
  mc: string;
  ram: number;
  port: number | string;
  online: boolean;
  eula: boolean;
}

export function NewServerModal({
  types,
  onClose,
  onCreated,
}: {
  types: ServerTypeInfo[];
  onClose: () => void;
  onCreated: (name: string) => void;
}) {
  const toast = useToast();
  const { t } = useI18n();
  const list = types.length ? types : DEFAULT_SERVER_TYPES;
  const [page, setPage] = useState("general");
  const [ns, setNs] = useState<NewState>({
    name: "",
    stype: "paper",
    mc: "",
    ram: 4096,
    port: 25565,
    online: true,
    eula: false,
  });
  const [versions, setVersions] = useState<string[]>([]);
  const [vload, setVload] = useState<"loading" | "ok" | "err">("loading");
  const [creating, setCreating] = useState(false);
  const [sysRam, setSysRam] = useState<number | undefined>(undefined);
  const nameRef = useRef<HTMLInputElement>(null);
  const vreq = useRef(0);

  const info = list.find((x) => x.id === ns.stype) || DEFAULT_SERVER_TYPES[0];
  const label = typeLabel(info.id);
  const isInstaller = !!info.installer;

  const nav: NavGroups = [
    [
      t("Setup"),
      [
        ["general", t("General"), "gear"],
        ["memory", t("Java and memory"), "cpu"],
        ["network", t("Network"), "globe"],
      ],
    ],
  ];

  useEffect(() => {
    const el = window.setTimeout(() => nameRef.current?.focus(), 50);
    return () => window.clearTimeout(el);
  }, []);

  // Start from the app default memory (and know the system RAM for the slider limit).
  useEffect(() => {
    let alive = true;
    api
      .get<JavaInfo>("java")
      .then((ji) => {
        if (!alive) return;
        setSysRam(ji.system_ram_mb);
        if (ji.default_ram >= 512) setNs((p) => ({ ...p, ram: ji.default_ram }));
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  // Versions depend on the selected server type.
  useEffect(() => {
    const id = ++vreq.current;
    setVload("loading");
    api
      .get<{ versions: string[] }>("mcversions", { type: ns.stype })
      .then((r) => {
        if (vreq.current !== id) return;
        const vs = r.versions || [];
        setVersions(vs);
        setVload(vs.length ? "ok" : "err");
        setNs((p) => ({ ...p, mc: vs.includes(p.mc) ? p.mc : vs[0] || "" }));
      })
      .catch(() => {
        if (vreq.current !== id) return;
        setVersions([]);
        setVload("err");
        setNs((p) => ({ ...p, mc: "" }));
      });
  }, [ns.stype]);

  const canCreate = !!ns.name.trim() && ns.eula && !!ns.mc && !creating;

  const create = async () => {
    const name = ns.name.trim();
    if (!name) {
      setPage("general");
      toast(t("Enter a server name."), true);
      return;
    }
    if (!ns.eula) {
      setPage("general");
      toast(t("Accept the Mojang EULA to create the server."), true);
      return;
    }
    if (!ns.mc || creating) return;
    setCreating(true);
    let issue = false;
    try {
      await api.post("servers", { name, mc_version: ns.mc, server_type: ns.stype });
    } catch (e: any) {
      toast(e.message, true);
      setCreating(false);
      return;
    }
    const body: Record<string, unknown> = { online_mode: ns.online, eula: true };
    if (ns.ram) body.ram = ns.ram;
    if (+ns.port) body.port = +ns.port;
    try {
      await api.put(`servers/${enc(name)}`, body);
    } catch (err: any) {
      issue = true;
      toast(t("Server created, but saving its settings failed: {err}", { err: err.message }), true);
    }
    try {
      await api.post(`servers/${enc(name)}/paper`);
    } catch (err: any) {
      issue = true;
      toast(t("Server created, but the {label} download failed: {err}", { label, err: err.message }), true);
    }
    setCreating(false);
    if (!issue) toast(t("Server created!"));
    onCreated(name);
  };

  const eulaLink = (e: React.MouseEvent) => {
    e.preventDefault();
    openUrl("https://aka.ms/MinecraftEULA").catch((err) => toast(err.message, true));
  };

  const versionDesc = isInstaller
    ? t("CraftDock downloads the {label} installer and creates the server files.", { label })
    : t("CraftDock downloads the matching {label} build.", { label });
  const footNote = isInstaller
    ? t("{label} is downloaded and installed automatically after the server is created.", { label })
    : t("{label} is downloaded automatically after the server is created.", { label });

  return (
    <Modal className="compact" onClose={onClose}>
      <div className="mh">
        <h3>{t("New server")}</h3>
        <span className="grow" />
        <button className="icon-btn" title={t("Close")} onClick={onClose}>
          <Icon name="x" size={20} />
        </button>
      </div>
      <div className="mbody">
        <Nav groups={nav} active={page} onPick={setPage} />
        <div className="mcontent">
          {page === "general" && (
            <>
              <STitle>{t("General")}</STitle>
              <SRow label={t("Server name")} desc={t("Letters, numbers, spaces and - _ . only.")}>
                <input
                  ref={nameRef}
                  value={ns.name}
                  placeholder={t("e.g. My world")}
                  style={{ width: 240 }}
                  maxLength={60}
                  onChange={(e) => setNs({ ...ns, name: e.target.value })}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && canCreate) create();
                  }}
                />
              </SRow>
              <SRow label={t("Server type")} desc={t("Cannot be changed after the server is created.")}>
                <select
                  style={{ minWidth: 200 }}
                  value={ns.stype}
                  onChange={(e) => setNs({ ...ns, stype: e.target.value })}
                >
                  {list.map((x) => (
                    <option key={x.id} value={x.id}>
                      {t(TYPE_KEYS[x.id] ?? "Paper (plugins)")}
                    </option>
                  ))}
                </select>
              </SRow>
              <SRow label={t("Minecraft version")} desc={versionDesc}>
                <select style={{ minWidth: 170 }} value={ns.mc} onChange={(e) => setNs({ ...ns, mc: e.target.value })}>
                  {versions.length ? (
                    versions.map((x) => (
                      <option key={x} value={x}>
                        {t("Minecraft {v}", { v: x })}
                      </option>
                    ))
                  ) : (
                    <option value="">
                      {vload === "loading" ? t("Loading…") : t("(version list could not be loaded)")}
                    </option>
                  )}
                </select>
              </SRow>
              <SRow
                label={t("Accept the Mojang EULA")}
                desc={
                  <>
                    {t("Required. A server cannot be created without accepting the")}{" "}
                    <a href="#" onClick={eulaLink}>
                      {t("Mojang EULA")}
                    </a>
                    .
                  </>
                }
              >
                <Toggle checked={ns.eula} onChange={(v) => setNs({ ...ns, eula: v })} />
              </SRow>
            </>
          )}
          {page === "memory" && (
            <>
              <STitle>{t("Java and memory")}</STitle>
              <SRow
                label={t("Memory allocation (MB)")}
                desc={t("Maximum RAM the server can use. 4096 MB (4 GB) is a good start.")}
              >
                {(() => {
                  const max = ramMax(sysRam, ns.ram);
                  return (
                    <MemorySlider
                      value={snapRam(ns.ram, max)}
                      max={max}
                      onLive={(v) => setNs((p) => ({ ...p, ram: v }))}
                      onCommit={(v) => setNs((p) => ({ ...p, ram: v }))}
                    />
                  );
                })()}
              </SRow>
            </>
          )}
          {page === "network" && (
            <>
              <STitle>{t("Network")}</STitle>
              <SRow label={t("Port")} desc={t("The port players connect to. The default is 25565.")}>
                <input
                  type="number"
                  value={ns.port}
                  min={1024}
                  step={1}
                  style={{ width: 130 }}
                  onChange={(e) => setNs({ ...ns, port: e.target.value })}
                />
              </SRow>
              <SRow
                label={t("Online mode")}
                desc={t("Requires players to have a legitimate Minecraft account. Turn off to let offline accounts join.")}
              >
                <Toggle checked={ns.online} onChange={(v) => setNs({ ...ns, online: v })} />
              </SRow>
            </>
          )}
        </div>
      </div>
      <div className="mfoot">
        <span className="muted small grow">{footNote}</span>
        <button onClick={onClose}>{t("Cancel")}</button>
        <button
          className="primary"
          disabled={!canCreate}
          title={!ns.eula ? t("Accept the Mojang EULA to create the server.") : ""}
          onClick={create}
        >
          {creating ? t("Creating…") : t("Create server")}
        </button>
      </div>
    </Modal>
  );
}
