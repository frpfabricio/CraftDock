import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { api, openUrl, uploadPluginFile } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { PanelState } from "../state";
import type { InstalledPlugin, ModHealth, ServerMeta, UpdateInfo } from "../types";
import { isModded } from "../types";
import { MenuButton, Modal, PicIcon, Toggle, useAsk, useRun, useToast, type MenuItem } from "../ui";
import { enc, fmtSize } from "../utils";

const SRC_IDS = ["all", "modrinth", "hangar", "manual"] as const;

export function ContentTab({
  cur,
  meta,
  S,
  onBrowse,
}: {
  cur: string;
  meta: ServerMeta;
  S: { current: PanelState };
  onBrowse: () => void;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run } = useRun();
  const st = S.current.content;
  const running = meta.status !== "stopped";
  const modded = isModded(meta.server_type);
  // Hangar only hosts Paper/Purpur plugins; other server types use Modrinth.
  const hangarOk = meta.server_type === "paper" || meta.server_type === "purpur";
  const srcIds: readonly PanelState["content"]["src"][] = hangarOk
    ? SRC_IDS
    : ["all", "modrinth", "manual"];
  const U = (p: string) => `servers/${enc(cur)}/${p}`;

  const [list, setList] = useState<InstalledPlugin[]>([]);
  const [checking, setChecking] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [changelog, setChangelog] = useState<{
    title: string;
    version: string;
    date: string;
    changelog: string;
    url: string;
    source: string;
  } | null>(null);
  const [rollback, setRollback] = useState<{ plugin: InstalledPlugin; backups: any[] } | null>(null);
  const [health, setHealth] = useState<ModHealth | null>(null);
  const [healthBusy, setHealthBusy] = useState(false);
  const [, force] = useReducer((x: number) => x + 1, 0);
  const aliveRef = useRef(true);
  const fileRef = useRef<HTMLInputElement>(null);
  const dragN = useRef(0);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!hangarOk && st.src === "hangar") {
      st.src = "all";
      force();
    }
  }, [hangarOk]);

  const reload = useCallback(async () => {
    const r = await api.get<{ plugins: InstalledPlugin[] }>(U("plugins"));
    const plugins = r.plugins || [];
    if (!aliveRef.current) return plugins;
    setList(plugins);
    st.sel = new Set([...st.sel].filter((f) => plugins.some((p) => p.file === f)));
    return plugins;
  }, [cur]);

  const refresh = async () => {
    try {
      await reload();
    } catch (e: any) {
      toast(e.message, true);
    }
    if (aliveRef.current) force();
  };

  const checkUpd = async (manual: boolean) => {
    if (st.checking) return;
    st.checking = true;
    if (aliveRef.current) setChecking(true);
    try {
      const r = await api.post<{ updates: Record<string, UpdateInfo> }>(U("plugins/check"));
      st.upd = r.updates || {};
      st.updAt = Date.now();
      if (manual) {
        const ups = Object.values(st.upd).filter((x) => x.update);
        const n = ups.filter((x) => !x.pinned).length;
        const pinnedN = ups.length - n;
        toast(
          n
            ? t("{n} update(s) available.", { n })
            : pinnedN
              ? t("Updates available only for pinned projects: {n}. Unpin them to include them in Update all.", { n: pinnedN })
              : t("Everything is up to date."),
        );
      }
    } catch (e: any) {
      if (manual) toast(e.message, true);
    } finally {
      st.checking = false;
      if (aliveRef.current) {
        setChecking(false);
        force();
      }
    }
  };

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        await reload();
      } catch (e: any) {
        if (!cancelled) toast(e.message, true);
      }
      if (cancelled) return;
      force();
      if (!st.updAt || Date.now() - st.updAt > 600000) checkUpd(false);
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const act = async (fn: () => Promise<any>, okMsg?: string | ((r: any) => string)) => {
    const r = await run(fn, okMsg);
    try {
      await reload();
    } catch (e: any) {
      toast(e.message, true);
    }
    if (aliveRef.current) force();
    return r;
  };

  const onFilesPicked = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = Array.from(e.target.files || []);
    for (const f of files) {
      await run(() => uploadPluginFile(cur, f), t("Imported: {name}", { name: f.name }));
    }
    e.target.value = "";
    await refresh();
  };

  const filtered = () => {
    const items = list.filter((p) => {
      const s = p.source === "local" ? "manual" : p.source;
      return (
        (st.src === "all" || s === st.src) &&
        (!st.q || (p.title + " " + p.file + " " + p.author).toLowerCase().includes(st.q.toLowerCase()))
      );
    });
    const key = (p: InstalledPlugin) => p.title.toLowerCase();
    if (st.sort === "name-desc") items.sort((a, b) => key(b).localeCompare(key(a)));
    else if (st.sort === "upd")
      items.sort(
        (a, b) =>
          (st.upd[b.file]?.update ? 1 : 0) - (st.upd[a.file]?.update ? 1 : 0) || key(a).localeCompare(key(b)),
      );
    else items.sort((a, b) => key(a).localeCompare(key(b)));
    return items;
  };

  const shown = filtered();
  const nUpd = Object.values(st.upd).filter((x) => x.update && !x.pinned).length;
  const anyPinned = list.some((p) => p.pinned);
  const selN = st.sel.size;
  const allChecked = shown.length > 0 && shown.every((p) => st.sel.has(p.file));

  const toggleSel = (file: string, checked: boolean) => {
    if (checked) st.sel.add(file);
    else st.sel.delete(file);
    force();
  };

  const toggleAll = (checked: boolean) => {
    shown.forEach((p) => (checked ? st.sel.add(p.file) : st.sel.delete(p.file)));
    force();
  };

  const updateAll = async () => {
    const files = Object.entries(st.upd)
      .filter(([, x]) => x.update && !x.pinned)
      .map(([f]) => f);
    await act(
      () => api.post(U("plugins/update"), { files }),
      (r: any) => r.results.map((x: any) => `${x.title}: ${x.status}`).join("\n"),
    );
    await checkUpd(false);
  };

  const bulkUpdate = async () => {
    await act(
      () => api.post(U("plugins/update"), { files: [...st.sel] }),
      (r: any) => r.results.map((x: any) => `${x.title}: ${x.status}`).join("\n"),
    );
    await checkUpd(false);
  };

  const bulkToggle = async (enable: boolean) => {
    for (const f of [...st.sel]) {
      const p = list.find((x) => x.file === f);
      if (p && (enable ? !p.enabled : p.enabled)) {
        await run(() => api.post(U("plugins/toggle"), { file: f }));
      }
    }
    await refresh();
    if (running) toast(t("Restart the server to apply."));
  };

  const bulkRemove = async () => {
    if (await ask(t(modded ? "Remove {n} mod(s)?" : "Remove {n} plugin(s)?", { n: selN }))) {
      for (const f of [...st.sel]) {
        await run(() => api.post(U("plugins/remove"), { file: f }));
      }
      st.sel.clear();
      await refresh();
    }
  };

  const rowToggle = async (p: InstalledPlugin) => {
    const r = await run(() => api.post(U("plugins/toggle"), { file: p.file }));
    if (r && running) toast(t("Restart the server to apply."));
    await refresh();
  };

  const rowRemove = async (p: InstalledPlugin) => {
    if (await ask(t("Remove {title}?", { title: p.title }))) {
      await act(() => api.post(U("plugins/remove"), { file: p.file }));
    }
  };

  const rowUpdate = async (p: InstalledPlugin) => {
    await act(
      () => api.post(U("plugins/update"), { files: [p.file] }),
      (r: any) => r.results.map((x: any) => `${x.title}: ${x.status}`).join("\n"),
    );
    await checkUpd(false);
  };

  const rowPin = async (p: InstalledPlugin) => {
    await act(
      () => api.post(U("plugins/pin"), { file: p.file, pinned: !p.pinned }),
      (r: any) => (r.pinned ? t("Pinned: {title}", { title: p.title }) : t("Unpinned: {title}", { title: p.title })),
    );
    await checkUpd(false);
  };

  const checkHealth = async () => {
    setHealthBusy(true);
    try {
      const r = await api.get<ModHealth>(U("health"));
      if (aliveRef.current) setHealth(r);
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      if (aliveRef.current) setHealthBusy(false);
    }
  };

  const openChangelog = async (p: InstalledPlugin) => {
    try {
      const r = await api.get(U("plugins/changelog"), { file: p.file });
      if (aliveRef.current) setChangelog(r);
    } catch (e: any) {
      toast(e.message, true);
    }
  };

  const openConfig = async (p: InstalledPlugin) => {
    try {
      const r = await api.get<{ folder: string }>(U("plugins/config"), { file: p.file });
      if (r.folder) {
        await api.post(U("open-folder"), { which: "path", path: r.folder });
      } else {
        toast(
          t(
            modded
              ? "No config folder was found for this mod yet. Start the server once so the mod can create it."
              : "No config folder was found for this plugin yet. Start the server once so the plugin can create it.",
          ),
        );
      }
    } catch (e: any) {
      toast(e.message, true);
    }
  };

  const openRollback = async (p: InstalledPlugin) => {
    try {
      const r = await api.get<{ backups: any[] }>(U("plugins/rollbacks"), { file: p.file });
      if (!(r.backups || []).length) {
        toast(
          t(
            modded
              ? "There are no previous versions saved for this mod yet."
              : "There are no previous versions saved for this plugin yet.",
          ),
        );
        return;
      }
      if (aliveRef.current) setRollback({ plugin: p, backups: r.backups });
    } catch (e: any) {
      toast(e.message, true);
    }
  };

  const doRollback = async (b: any) => {
    if (!rollback) return;
    if (
      !(await ask(
        t('Roll back "{title}" to version {version}?', {
          title: rollback.plugin.title,
          version: b.version || t("previous"),
        }),
      ))
    )
      return;
    const r = await act(
      () => api.post(U("plugins/rollback"), { file: rollback.plugin.file, backup: b.file }),
      (res: any) =>
        t("Rolled back to {version}.", { version: res.version || t("the previous version") }) +
        (running ? t(" Restart the server to apply.") : ""),
    );
    if (r && aliveRef.current) setRollback(null);
  };

  /* ---------- drag and drop .jar files ---------- */

  const hasFiles = (e: React.DragEvent) => Array.from(e.dataTransfer.types || []).includes("Files");

  const onDragEnter = (e: React.DragEvent) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragN.current += 1;
    setDragging(true);
  };

  const onDragOver = (e: React.DragEvent) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  };

  const onDragLeave = (e: React.DragEvent) => {
    if (!hasFiles(e)) return;
    dragN.current = Math.max(0, dragN.current - 1);
    if (dragN.current === 0) setDragging(false);
  };

  const onDrop = async (e: React.DragEvent) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragN.current = 0;
    setDragging(false);
    const files = Array.from(e.dataTransfer.files || []).filter((f) => f.name.toLowerCase().endsWith(".jar"));
    if (!files.length) {
      toast(t(modded ? "Drop .jar mod files to install them." : "Drop .jar plugin files to install them."), true);
      return;
    }
    for (const f of files) {
      await run(() => uploadPluginFile(cur, f), t("Imported: {name}", { name: f.name }));
    }
    await refresh();
  };

  const menuItems = (p: InstalledPlugin): MenuItem[] => [
    ...(p.source !== "local"
      ? [
          {
            label: p.pinned ? t("Unpin (allow Update all)") : t("Pin this version (skip Update all)"),
            icon: "lock" as const,
            onClick: () => rowPin(p),
          },
          {
            label: t("View changelog"),
            icon: "file" as const,
            onClick: () => openChangelog(p),
          },
        ]
      : []),
    {
      label: t("Previous versions / rollback"),
      icon: "clock",
      onClick: () => openRollback(p),
    },
    {
      label: t("Open config folder"),
      icon: "folder",
      onClick: () => openConfig(p),
    },
    ...(p.url
      ? [
          {
            label: t("Open project page"),
            icon: "external" as const,
            onClick: () => {
              openUrl(p.url).catch((e) => toast(e.message, true));
            },
          },
        ]
      : []),
    {
      label: t(modded ? "Show in mods folder" : "Show in plugins folder"),
      icon: "folder",
      onClick: () => {
        api
          .post(U("open-folder"), { which: "path", path: modded ? "mods" : "plugins" })
          .catch((e) => toast(e.message, true));
      },
    },
  ];

  return (
    <div
      className={"tabwrap" + (dragging ? " drag" : "")}
      data-drop={t(modded ? "Drop .jar mod files to install them" : "Drop .jar files to install them")}
      onDragEnter={onDragEnter}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
    >
      <div className="row">
        <input
          className="grow"
          style={{ minWidth: 200 }}
          placeholder={t("Search {n} project(s)…", { n: list.length })}
          value={st.q}
          onChange={(e) => {
            st.q = e.target.value;
            force();
          }}
        />
        <button onClick={() => fileRef.current?.click()}>
          <Icon name="upload" size={16} />
          {t("Upload files")}
        </button>
        <input ref={fileRef} type="file" accept=".jar" multiple style={{ display: "none" }} onChange={onFilesPicked} />
        <button className="primary" onClick={onBrowse}>
          <Icon name="search" size={16} />
          {t("Browse content")}
        </button>
      </div>
      <div className="row" style={{ margin: "10px 0" }}>
        <select
          value={st.sort}
          onChange={(e) => {
            st.sort = e.target.value as PanelState["content"]["sort"];
            force();
          }}
        >
          <option value="name">{t("Name (A-Z)")}</option>
          <option value="name-desc">{t("Name (Z-A)")}</option>
          <option value="upd">{t("Updates first")}</option>
        </select>
        <div className="chips">
          {srcIds.map((k) => (
            <div
              key={k}
              className={"chipb" + (st.src === k ? " on" : "")}
              onClick={() => {
                st.src = k as PanelState["content"]["src"];
                force();
              }}
            >
              {t(k === "all" ? "All" : k === "modrinth" ? "Modrinth" : k === "hangar" ? "Hangar" : "Manual")}
            </div>
          ))}
        </div>
        <span className="grow" />
        <button
          title={t("Check for common problems")}
          disabled={healthBusy}
          onClick={checkHealth}
        >
          <Icon name="heart" size={16} className={healthBusy ? "spin" : undefined} />
          {t(modded ? "Check mods" : "Check plugins")}
        </button>
        <button title={t("Check for updates")} disabled={checking} onClick={() => checkUpd(true)}>
          <Icon name="refresh" size={16} className={checking ? "spin" : undefined} />
          {t("Check for updates")}
        </button>
        {nUpd > 0 && (
          <button className="primary" onClick={updateAll}>
            <Icon name="swap" size={16} />
            {t("Update all ({n})", { n: nUpd })}
          </button>
        )}
      </div>
      {selN > 0 && (
        <div className="bulk">
          <b>{t("{n} selected", { n: selN })}</b>
          <button onClick={bulkUpdate}>
            <Icon name="swap" size={16} />
            {t("Update")}
          </button>
          <button onClick={() => bulkToggle(true)}>{t("Enable")}</button>
          <button onClick={() => bulkToggle(false)}>{t("Disable")}</button>
          <button className="danger" onClick={bulkRemove}>
            <Icon name="trash" size={16} />
            {t("Remove")}
          </button>
          <button
            className="ghost"
            onClick={() => {
              st.sel.clear();
              force();
            }}
          >
            {t("Clear selection")}
          </button>
        </div>
      )}
      {!shown.length ? (
        <p className="muted" style={{ textAlign: "center", padding: "28px 0" }}>
          {list.length
            ? t("No projects match this filter.")
            : t('Nothing installed yet. Click "Browse content" or upload a .jar.')}
        </p>
      ) : (
        <table>
          <thead>
            <tr>
              <th style={{ width: 34 }}>
                <input type="checkbox" checked={allChecked} onChange={(e) => toggleAll(e.target.checked)} />
              </th>
              <th>{t("Project")}</th>
              <th>{t("Version")}</th>
              <th style={{ textAlign: "right" }}>{t("Actions")}</th>
            </tr>
          </thead>
          <tbody>
            {shown.map((p) => {
              const u = st.upd[p.file];
              return (
                <tr key={p.file} className={p.enabled ? "" : "off"}>
                  <td>
                    <input
                      type="checkbox"
                      checked={st.sel.has(p.file)}
                      onChange={(e) => toggleSel(p.file, e.target.checked)}
                    />
                  </td>
                  <td>
                    <div className="proj">
                      <PicIcon url={p.icon} title={p.title} />
                      <div style={{ minWidth: 0 }}>
                        <b>{p.title}</b>
                        {p.author ? <div className="small muted">{t("by {author}", { author: p.author })}</div> : null}
                        {u?.update ? (
                          <div className="badge up">
                            {t("New version: {latest}", { latest: u.latest || "" })}
                            {p.pinned ? " · " + t("pinned") : ""}
                          </div>
                        ) : null}
                        {p.pinned ? <div className="badge pin">{t("Pinned")}</div> : null}
                      </div>
                    </div>
                  </td>
                  <td>
                    <div>{p.version || "—"}</div>
                    <div className="small muted">
                      {p.file}
                      {p.enabled ? "" : " " + t("(disabled)")}
                    </div>
                  </td>
                  <td className="acts">
                    {u?.update ? (
                      <button
                        className="ghost"
                        title={t("Update to {latest}", { latest: u.latest || "" })}
                        onClick={() => rowUpdate(p)}
                      >
                        <Icon name="swap" size={18} />
                      </button>
                    ) : null}
                    {p.source !== "local" ? (
                      <button
                        className={"ghost pinbtn" + (p.pinned ? " on" : "")}
                        title={p.pinned ? t("Unpin (allow Update all)") : t("Pin this version (skip Update all)")}
                        onClick={() => rowPin(p)}
                      >
                        <Icon name="lock" size={16} />
                      </button>
                    ) : null}
                    <Toggle
                      checked={p.enabled}
                      title={p.enabled ? t("Enabled (click to disable)") : t("Disabled (click to enable)")}
                      onChange={() => rowToggle(p)}
                    />
                    <button className="ghost danger" title={t("Remove")} onClick={() => rowRemove(p)}>
                      <Icon name="trash" size={18} />
                    </button>
                    <MenuButton title={t("More")} items={menuItems(p)} />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {anyPinned ? (
        <p className="small muted" style={{ marginTop: 10 }}>
          {t(
            "Pinned projects stay on their current version when you click Update all. Use the update button on the row to update one anyway.",
          )}
        </p>
      ) : null}

      {changelog && (
        <Modal className="big" onClose={() => setChangelog(null)}>
          <div className="dh">
            <h3 style={{ flex: 1, minWidth: 0, margin: 0 }}>
              {changelog.title} — {changelog.version}
            </h3>
            {changelog.url && (
              <button
                onClick={() => {
                  openUrl(changelog.url).catch((e) => toast(e.message, true));
                }}
              >
                <Icon name="external" size={16} />
                {t("Project page")}
              </button>
            )}
            <button className="ghost" title={t("Close")} onClick={() => setChangelog(null)}>
              <Icon name="x" size={20} />
            </button>
          </div>
          <div className="db">
            <p className="small muted" style={{ marginTop: 0 }}>
              {changelog.date ? t("Published on {date} · ", { date: changelog.date }) : ""}
              {t("Changes in this version:")}
            </p>
            <pre className="changelog">{changelog.changelog}</pre>
          </div>
        </Modal>
      )}

      {health && (
        <Modal className="big" onClose={() => setHealth(null)}>
          <div className="dh">
            <h3 style={{ flex: 1, minWidth: 0, margin: 0 }}>
              {t(modded ? "Mod check" : "Plugin check")}
            </h3>
            <button className="ghost" title={t("Close")} onClick={() => setHealth(null)}>
              <Icon name="x" size={20} />
            </button>
          </div>
          <div className="db">
            <p className="small muted" style={{ marginTop: 0 }}>
              {t("Checked {n} file(s): {errors} error(s), {warnings} warning(s).", {
                n: health.checked,
                errors: health.errors,
                warnings: health.warnings,
              })}
            </p>
            {health.checked === 0 && health.issues.length === 0 ? (
              <p className="muted small">
                {t(modded ? "No mods installed yet." : "No plugins installed yet.")}
              </p>
            ) : null}
            {health.issues.length === 0 && health.checked > 0 ? (
              <p className="note small">
                {t("No problems found! Everything looks compatible with this server.")}
              </p>
            ) : null}
            {health.issues.length > 0 && (
              <div className="healthlist">
                {health.issues.map((it, idx) => (
                  <div key={idx} className={"healthitem " + it.severity}>
                    <b>{it.severity === "error" ? t("Error") : t("Warning")}</b>
                    <span className="small">{it.message}</span>
                    <span className="small muted">{it.file}</span>
                  </div>
                ))}
              </div>
            )}
            {health.invalid.length > 0 && (
              <p className="small muted">{t("Invalid files: {files}", { files: health.invalid.join(", ") })}</p>
            )}
            {health.disabled > 0 && (
              <p className="small muted">{t("{n} disabled file(s) were not checked.", { n: health.disabled })}</p>
            )}
          </div>
        </Modal>
      )}

      {rollback && (
        <Modal className="big" onClose={() => setRollback(null)}>
          <div className="dh">
            <h3 style={{ flex: 1, minWidth: 0, margin: 0 }}>
              {t("Previous versions of {title}", { title: rollback.plugin.title })}
            </h3>
            <button className="ghost" title={t("Close")} onClick={() => setRollback(null)}>
              <Icon name="x" size={20} />
            </button>
          </div>
          <div className="db">
            <p className="small muted" style={{ marginTop: 0 }}>
              {t(
                modded
                  ? "CraftDock keeps the last versions of each mod before an update so you can go back if something breaks. The server must be restarted to apply a rollback."
                  : "CraftDock keeps the last versions of each plugin before an update so you can go back if something breaks. The server must be restarted to apply a rollback.",
              )}
            </p>
            <table>
              <thead>
                <tr>
                  <th>{t("Version")}</th>
                  <th>{t("Saved")}</th>
                  <th>{t("Size")}</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {rollback.backups.map((b) => (
                  <tr key={b.file}>
                    <td>
                      <b>{b.version || t("Unknown version")}</b>
                      <div className="small muted">{b.file}</div>
                    </td>
                    <td>{b.date}</td>
                    <td>{fmtSize(b.size)}</td>
                    <td className="acts">
                      <button onClick={() => doRollback(b)}>{t("Restore this version")}</button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Modal>
      )}
    </div>
  );
}
