import { useEffect, useRef, useState } from "react";
import { api, uploadWorldZip } from "../api";
import { Icon } from "../icons";
import { useI18n, type TKey } from "../i18n";
import type { ServerMeta, WorldDetails } from "../types";
import { Modal, Toggle, useAsk, useRun, useToast } from "../ui";
import { enc, fmtDate, fmtSize } from "../utils";

const BOOL_RULES: { key: string; label: TKey; desc: TKey; def: boolean }[] = [
  {
    key: "keepInventory",
    label: "Keep inventory after death",
    desc: "Players do not drop their items when they die.",
    def: false,
  },
  {
    key: "doDaylightCycle",
    label: "Day and night cycle",
    desc: "Time passes and the sun goes down. Turn off for eternal day.",
    def: true,
  },
  {
    key: "doWeatherCycle",
    label: "Weather changes",
    desc: "Rain and thunderstorms happen naturally. Turn off for clear skies.",
    def: true,
  },
  {
    key: "doMobSpawning",
    label: "Natural mob spawning",
    desc: "Animals and monsters appear on their own.",
    def: true,
  },
  {
    key: "mobGriefing",
    label: "Mobs can change blocks",
    desc: "Creepers destroy blocks, endermen pick up blocks and villagers farm.",
    def: true,
  },
  {
    key: "doFireTick",
    label: "Fire spreads",
    desc: "Fire can spread and burn down builds.",
    def: true,
  },
  {
    key: "naturalRegeneration",
    label: "Natural health regeneration",
    desc: "Players slowly heal when their hunger bar is full.",
    def: true,
  },
  {
    key: "fallDamage",
    label: "Fall damage",
    desc: "Players take damage when falling from a height.",
    def: true,
  },
  {
    key: "announceAdvancements",
    label: "Announce advancements",
    desc: "Show advancements in the chat.",
    def: true,
  },
  {
    key: "showDeathMessages",
    label: "Show death messages",
    desc: "Tell everyone in the chat when a player dies.",
    def: true,
  },
  {
    key: "doImmediateRespawn",
    label: "Respawn immediately",
    desc: "Skip the death screen and respawn right away.",
    def: false,
  },
];

const DIFFICULTIES: [string, TKey][] = [
  ["peaceful", "Peaceful"],
  ["easy", "Easy"],
  ["normal", "Normal"],
  ["hard", "Hard"],
];

type EditState = {
  world: string;
  difficulty: string;
  hardcore: boolean;
  rules: Record<string, boolean>;
  tick: string;
};

export function WorldsTab({
  cur,
  meta,
  onReload,
  onOpenSettings,
}: {
  cur: string;
  meta: ServerMeta;
  onReload: () => void;
  onOpenSettings?: (page: string) => void;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run } = useRun();
  const running = meta.status !== "stopped";
  const U = (p: string) => `servers/${enc(cur)}/${p}`;
  const [worlds, setWorlds] = useState<WorldDetails[] | null>(null);
  const [edit, setEdit] = useState<EditState | null>(null);
  const [saving, setSaving] = useState(false);
  const [importing, setImporting] = useState(false);
  const aliveRef = useRef(true);
  const zipRef = useRef<HTMLInputElement>(null);

  const load = async () => {
    try {
      const r = await api.get<{ worlds: WorldDetails[] }>(U("worlds/details"));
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

  const del = async (w: WorldDetails) => {
    if (
      await ask(
        t(
          'Delete the world "{name}"?\nIt is moved to the Trash and can be restored for 7 days. The server creates a new world on the next start.',
          { name: w.name },
        ),
      )
    ) {
      const r = await run(
        () => api.post(U("worlds/delete"), { name: w.name }),
        t("World moved to the Trash."),
      );
      if (r) {
        await load();
        onReload();
      }
    }
  };

  const delDimension = async (w: WorldDetails, dim: "nether" | "end") => {
    const which = dim === "nether" ? t("Nether") : t("The End (dimension)");
    if (
      await ask(
        t(
          'Delete only the {dim} of the world "{name}"?\nThe rest of the world is kept. Minecraft creates that dimension again the next time a player enters it.',
          { dim: which, name: w.name },
        ),
      )
    ) {
      const r = await run(
        () => api.post(U("worlds/delete-dimension"), { world: w.name, dimension: dim }),
        t("{dim} deleted.", { dim: which }),
      );
      if (r) await load();
    }
  };

  const openEdit = (w: WorldDetails) => {
    const rules: Record<string, boolean> = {};
    for (const r of BOOL_RULES) {
      const raw = w.gamerules?.[r.key];
      rules[r.key] = raw === undefined ? r.def : raw === "true";
    }
    setEdit({
      world: w.name,
      difficulty: w.difficulty || "normal",
      hardcore: !!w.hardcore,
      rules,
      tick: w.gamerules?.randomTickSpeed ?? "3",
    });
  };

  const saveEdit = async () => {
    if (!edit) return;
    const w = worlds?.find((x) => x.name === edit.world);
    if (!w) return;
    const gamerules: Record<string, boolean | number> = {};
    for (const r of BOOL_RULES) {
      const raw = w.gamerules?.[r.key];
      const before = raw === undefined ? r.def : raw === "true";
      if (edit.rules[r.key] !== before) gamerules[r.key] = edit.rules[r.key];
    }
    const oldTick = String(w.gamerules?.randomTickSpeed ?? "3");
    const newTick = edit.tick.trim();
    if (newTick !== oldTick) {
      if (!/^\d{1,9}$/.test(newTick)) {
        toast(t("Random tick speed must be a whole number (0 or more)."), true);
        return;
      }
      gamerules.randomTickSpeed = parseInt(newTick, 10);
    }
    const body: Record<string, unknown> = { world: edit.world };
    if (Object.keys(gamerules).length) body.gamerules = gamerules;
    if (edit.difficulty !== (w.difficulty || "normal")) body.difficulty = edit.difficulty;
    if (edit.hardcore !== !!w.hardcore) body.hardcore = edit.hardcore;
    if (
      !body.gamerules &&
      body.difficulty === undefined &&
      body.hardcore === undefined
    ) {
      toast(t("Nothing changed."));
      return;
    }
    setSaving(true);
    try {
      const r = await run(() => api.post(U("worlds/gameplay"), body), t("World settings saved."));
      if (r) {
        setEdit(null);
        await load();
      }
    } finally {
      if (aliveRef.current) setSaving(false);
    }
  };

  const onZipPicked = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const f = (e.target.files || [])[0];
    e.target.value = "";
    if (!f) return;
    setImporting(true);
    try {
      const r = await run(
        () => uploadWorldZip(cur, f),
        (res: any) => t('World "{name}" imported.', { name: res.name }),
      );
      if (r) await load();
    } finally {
      if (aliveRef.current) setImporting(false);
    }
  };

  if (worlds === null) return null;

  return (
    <>
      <div className="row" style={{ marginBottom: 10 }}>
        <span className="small muted grow">
          {t("Import a ready world from a .zip file (it must contain level.dat).")}
        </span>
        <button
          disabled={running || importing}
          title={running ? t("Stop the server first") : undefined}
          onClick={() => zipRef.current?.click()}
        >
          <Icon name="upload" size={16} />
          {t("Import world (.zip)")}
        </button>
        <input ref={zipRef} type="file" accept=".zip" style={{ display: "none" }} onChange={onZipPicked} />
      </div>
      {onOpenSettings && (
        <div className="row" style={{ marginBottom: 10 }}>
          <span className="small muted grow">
            {t("World type (normal, flat, amplified), hardcore mode and structures are in Server settings → Gameplay.")}
          </span>
          <button onClick={() => onOpenSettings("gameplay")}>
            <Icon name="sliders" size={16} />
            {t("Open gameplay settings")}
          </button>
        </div>
      )}
      {worlds.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("World")}</th>
              <th>{t("Size")}</th>
              <th>{t("Gameplay")}</th>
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
                    <span style={{ minWidth: 0 }}>
                      <b>{w.name}</b>
                      {!w.readable ? (
                        <div className="small muted">{t("level.dat could not be read")}</div>
                      ) : null}
                    </span>
                  </div>
                </td>
                <td>
                  <div>
                    <b>{fmtSize(w.total_size)}</b>
                  </div>
                  <div className="small muted">
                    {t("Overworld: {size}", { size: fmtSize(w.size) })}
                    {w.has_nether ? " · " + t("Nether: {size}", { size: fmtSize(w.nether_size) }) : ""}
                    {w.has_end ? " · " + t("End: {size}", { size: fmtSize(w.end_size) }) : ""}
                  </div>
                </td>
                <td>
                  <div className="small">
                    {t(DIFFICULTIES.find(([k]) => k === w.difficulty)?.[1] || "Normal")}
                    {w.hardcore ? " · " + t("Hardcore") : ""}
                  </div>
                  <div className="small muted">
                    {t("Keep inventory")}: {w.gamerules?.keepInventory === "true" ? t("on") : t("off")}
                  </div>
                </td>
                <td>{fmtDate(w.modified)}</td>
                <td className="acts">
                  <button
                    disabled={running || !w.readable}
                    title={running ? t("Stop the server first") : undefined}
                    onClick={() => openEdit(w)}
                  >
                    <Icon name="sliders" size={16} />
                    {t("Gameplay")}
                  </button>
                  <button
                    onClick={() => {
                      api.post(U("open-folder"), { which: "path", path: w.name }).catch((e) => toast(e.message, true));
                    }}
                  >
                    <Icon name="folder" size={16} />
                    {t("Open folder")}
                  </button>
                  {w.has_nether && (
                    <button
                      disabled={running}
                      title={running ? t("Stop the server first") : t("Delete only the Nether")}
                      onClick={() => delDimension(w, "nether")}
                    >
                      <Icon name="trash" size={16} />
                      {t("Nether")}
                    </button>
                  )}
                  {w.has_end && (
                    <button
                      disabled={running}
                      title={running ? t("Stop the server first") : t("Delete only the End")}
                      onClick={() => delDimension(w, "end")}
                    >
                      <Icon name="trash" size={16} />
                      {t("End")}
                    </button>
                  )}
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

      {edit && (
        <Modal className="big" onClose={() => (saving ? undefined : setEdit(null))}>
          <div className="dh">
            <h3 style={{ flex: 1, minWidth: 0, margin: 0 }}>
              {t("Gameplay settings: {world}", { world: edit.world })}
            </h3>
            <button className="ghost" title={t("Close")} disabled={saving} onClick={() => setEdit(null)}>
              <Icon name="x" size={20} />
            </button>
          </div>
          <div className="db">
            <p className="small muted" style={{ marginTop: 0 }}>
              {t(
                "These options are saved inside the world (level.dat) and work even without server plugins. The server must be stopped to change them.",
              )}
            </p>
            <div className="row" style={{ gap: 18, flexWrap: "wrap", marginBottom: 14 }}>
              <label className="row" style={{ gap: 8 }}>
                <span>{t("Difficulty")}</span>
                <select
                  value={edit.difficulty}
                  onChange={(e) => setEdit({ ...edit, difficulty: e.target.value })}
                >
                  {DIFFICULTIES.map(([v, l]) => (
                    <option key={v} value={v}>
                      {t(l)}
                    </option>
                  ))}
                </select>
              </label>
              <label className="row" style={{ gap: 8 }}>
                <Toggle
                  checked={edit.hardcore}
                  onChange={(v) => setEdit({ ...edit, hardcore: v })}
                />
                <span>{t("Hardcore")}</span>
                <span className="small muted">{t("(when a player dies, they can only watch)")}</span>
              </label>
            </div>
            <div className="rulelist">
              {BOOL_RULES.map((r) => (
                <div className="rulerow" key={r.key}>
                  <div style={{ minWidth: 0 }}>
                    <b>{t(r.label)}</b>
                    <div className="small muted">{t(r.desc)}</div>
                  </div>
                  <Toggle
                    checked={!!edit.rules[r.key]}
                    onChange={(v) => setEdit({ ...edit, rules: { ...edit.rules, [r.key]: v } })}
                  />
                </div>
              ))}
              <div className="rulerow">
                <div style={{ minWidth: 0 }}>
                  <b>{t("Random tick speed")}</b>
                  <div className="small muted">
                    {t("How fast plants grow and ice melts. 3 is the default; higher values use more CPU.")}
                  </div>
                </div>
                <input
                  type="number"
                  min={0}
                  max={1000000}
                  value={edit.tick}
                  style={{ width: 100 }}
                  onChange={(e) => setEdit({ ...edit, tick: e.target.value })}
                />
              </div>
            </div>
            <div className="row" style={{ justifyContent: "flex-end", marginTop: 14 }}>
              <button disabled={saving} onClick={() => setEdit(null)}>
                {t("Cancel")}
              </button>
              <button className="primary" disabled={saving} onClick={saveEdit}>
                <Icon name="check" size={16} />
                {saving ? t("Saving…") : t("Save world settings")}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </>
  );
}
