import { useEffect, useRef, useState } from "react";
import { api, uploadServerFile } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { PanelState } from "../state";
import type { FileEntry, SearchFileResult, ServerMeta } from "../types";
import { MenuButton, useAsk, useRun, useToast, type MenuItem } from "../ui";
import { enc, fmtDate, fmtSize } from "../utils";

const TEXT_EXT = [
  ".txt",
  ".yml",
  ".yaml",
  ".json",
  ".properties",
  ".toml",
  ".cfg",
  ".conf",
  ".ini",
  ".log",
  ".md",
  ".xml",
  ".csv",
  ".mcmeta",
  ".lang",
  ".sk",
  ".secret",
];

function isTextName(name: string): boolean {
  const low = name.toLowerCase();
  return TEXT_EXT.some((e) => low.endsWith(e));
}

function canExtract(name: string): boolean {
  return /\.(zip|tar|tar\.gz|tgz)$/i.test(name);
}

type DropItem = { file: File; dirs: string[] };

async function readEntry(entry: any, dirs: string[], out: DropItem[]): Promise<void> {
  if (entry.isFile) {
    const file: File = await new Promise((res, rej) => entry.file(res, rej));
    out.push({ file, dirs });
  } else if (entry.isDirectory) {
    const reader = entry.createReader();
    const nextDirs = [...dirs, String(entry.name)];
    // readEntries returns results in batches of up to 100 entries until it returns an empty batch.
    for (;;) {
      const batch: any[] = await new Promise((res, rej) => reader.readEntries(res, rej));
      if (!batch.length) break;
      for (const child of batch) await readEntry(child, nextDirs, out);
    }
  }
}

export function FilesTab({
  cur,
  meta,
  S,
  onEdit,
}: {
  cur: string;
  meta: ServerMeta;
  S: { current: PanelState };
  onEdit: (path: string) => void;
}) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run } = useRun();
  const st = S.current.files;
  const running = meta.status !== "stopped";
  const U = (p: string) => `servers/${enc(cur)}/${p}`;

  const [data, setData] = useState<{ path: string; entries: FileEntry[] }>({ path: st.path, entries: [] });
  const [q, setQ] = useState(st.q);
  const [loaded, setLoaded] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [extracting, setExtracting] = useState<string | null>(null);
  const [searching, setSearching] = useState(false);
  const [search, setSearch] = useState<{ q: string; results: SearchFileResult[]; truncated: boolean } | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const aliveRef = useRef(true);
  const dragN = useRef(0);

  const load = async (target?: string) => {
    try {
      const path = target !== undefined ? target : st.path;
      const d = await api.get<{ path: string; entries: FileEntry[] }>(U("files"), { path });
      if (!aliveRef.current) return;
      st.path = d.path;
      setData({ path: d.path, entries: d.entries || [] });
      setLoaded(true);
    } catch (e: any) {
      if (!aliveRef.current) return;
      toast(e.message, true);
      st.path = "";
      setData({ path: "", entries: [] });
      setLoaded(true);
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    load();
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const sub = (name: string) => (st.path ? st.path + "/" + name : name);

  const openDir = (source: string, name: string) => {
    const next = source ? source + "/" + name : name;
    st.path = next;
    load(next);
  };

  const onFiles = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = Array.from(e.target.files || []);
    for (const f of files) {
      await run(() => uploadServerFile(cur, st.path, f), t("Uploaded: {name}", { name: f.name }));
    }
    e.target.value = "";
    load();
  };

  /* ---------- drag and drop ---------- */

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
    const dt = e.dataTransfer;
    const entries: any[] = [];
    for (let i = 0; i < dt.items.length; i++) {
      const it = dt.items[i];
      if (it.kind !== "file") continue;
      const en = (it as any).webkitGetAsEntry?.();
      if (en) entries.push(en);
    }
    const items: DropItem[] = [];
    try {
      if (entries.length) {
        for (const en of entries) await readEntry(en, [], items);
      } else {
        for (const f of Array.from(dt.files || [])) items.push({ file: f, dirs: [] });
      }
    } catch (err: any) {
      toast(err?.message || t("Could not read the dropped items."), true);
      return;
    }
    if (!items.length) return;
    setUploading(true);
    let okCount = 0;
    const errors: string[] = [];
    for (const item of items) {
      try {
        let target = st.path;
        for (const rawDir of item.dirs) {
          const dir = rawDir.replace(/[\\/:*?"<>|]/g, "_").trim() || "folder";
          const next = target ? target + "/" + dir : dir;
          try {
            await api.post(U("files/mkdir"), { path: target, name: dir });
          } catch {
            /* folder already exists */
          }
          target = next;
        }
        await uploadServerFile(cur, target, item.file);
        okCount++;
      } catch (err: any) {
        errors.push(item.file.name + ": " + (err?.message || String(err)));
      }
    }
    if (aliveRef.current) setUploading(false);
    if (okCount) toast(t("Uploaded {n} file(s).", { n: okCount }));
    if (errors.length) toast(errors.slice(0, 4).join("\n"), true);
    if (okCount) load();
  };

  /* ---------- file actions ---------- */

  const newFolder = async () => {
    const n = await ask(t("New folder name:"), { input: true, placeholder: t("Name") });
    if (n) {
      await run(() => api.post(U("files/mkdir"), { path: st.path, name: n }));
      load();
    }
  };

  const del = async (e: FileEntry) => {
    const path = sub(e.name);
    if (
      await ask(
        t('Delete "{name}"?', { name: e.name }) + (e.dir ? t("\nEverything inside it will be deleted too.") : ""),
      )
    ) {
      await run(() => api.post(U("files/delete"), { path }));
      load();
    }
  };

  const rename = async (e: FileEntry) => {
    const name = await ask(t('New name for "{name}":', { name: e.name }), {
      input: true,
      value: e.name,
      placeholder: t("New name"),
    });
    if (!name || name === e.name) return;
    const r = await run(() => api.post(U("files/rename"), { path: sub(e.name), name }), t("Renamed."));
    if (r) load();
  };

  const move = async (e: FileEntry) => {
    const dest = await ask(
      t(
        'Move "{name}" to which folder?\nType a path relative to the server folder (for example "plugins" or "plugins/MyPlugin"). Leave empty for the server folder.',
        { name: e.name },
      ),
      { input: true, placeholder: t("Folder path (empty = server folder)") },
    );
    if (dest === null) return;
    const r = await run(() => api.post(U("files/move"), { path: sub(e.name), dest }), t("Moved."));
    if (r) load();
  };

  const exportItem = async (e: FileEntry) => {
    await run(
      () => api.post<{ path: string }>(U("files/export"), { path: sub(e.name) }),
      (r) => t("Saved to {path}", { path: r.path }),
    );
  };

  const extract = async (e: FileEntry) => {
    setExtracting(e.name);
    await run(
      () => api.post<{ folder: string; files: number }>(U("files/extract"), { path: sub(e.name) }),
      (r) => t("Extracted {n} file(s) into {folder}.", { n: r.files, folder: r.folder }),
    );
    if (aliveRef.current) setExtracting(null);
    load();
  };

  const showInExplorer = (path: string) => {
    api.post(U("open-folder"), { which: "path", path }).catch((x) => toast(x.message, true));
  };

  const menuItems = (e: FileEntry): MenuItem[] => [
    ...(e.text ? [{ label: t("Edit"), icon: "file" as const, onClick: () => onEdit(sub(e.name)) }] : []),
    ...(!e.dir && canExtract(e.name)
      ? [
          {
            label: extracting === e.name ? t("Extracting…") : t("Extract here"),
            icon: "download" as const,
            disabled: running || extracting !== null,
            onClick: () => extract(e),
          },
        ]
      : []),
    {
      label: e.dir ? t("Download as ZIP") : t("Download to PC"),
      icon: "download",
      onClick: () => exportItem(e),
    },
    { label: t("Rename"), icon: "swap", onClick: () => rename(e) },
    { label: t("Move to…"), icon: "folder", onClick: () => move(e) },
    {
      label: t("Show in file explorer"),
      icon: "folder",
      onClick: () => showInExplorer(sub(e.name)),
    },
    { label: t("Delete"), icon: "trash", danger: true, disabled: running, onClick: () => del(e) },
  ];

  /* ---------- global search ---------- */

  const searchAll = async () => {
    const query = q.trim();
    if (!query) {
      toast(t("Type something to search for."), true);
      return;
    }
    setSearching(true);
    try {
      const r = await api.get<{ results: SearchFileResult[]; truncated: boolean }>(U("files/search"), { q: query });
      if (aliveRef.current) setSearch({ q: query, results: r.results || [], truncated: !!r.truncated });
    } catch (e: any) {
      if (aliveRef.current) toast(e.message, true);
    }
    if (aliveRef.current) setSearching(false);
  };

  const openSearchResult = (r: SearchFileResult) => {
    if (r.dir) {
      setSearch(null);
      st.path = r.path;
      load(r.path);
    } else if (isTextName(r.name)) {
      onEdit(r.path);
    } else {
      const parent = r.path.includes("/") ? r.path.slice(0, r.path.lastIndexOf("/")) : "";
      setSearch(null);
      st.path = parent;
      load(parent);
    }
  };

  const parts = st.path ? st.path.split("/") : [];
  const shownEntries = data.entries.filter((e) => !q || e.name.toLowerCase().includes(q.toLowerCase()));

  return (
    <div
      className={"tabwrap" + (dragging ? " drag" : "")}
      data-drop={t("Drop files or folders to upload them here")}
      onDragEnter={onDragEnter}
      onDragOver={onDragOver}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
    >
      <div className="row">
        {search ? (
          <>
            <div className="crumbs">
              <b>{t("Search results for “{q}”", { q: search.q })}</b>
              <span className="muted small">
                ({search.results.length}
                {search.truncated ? "+" : ""})
              </span>
            </div>
            <span className="grow" />
            <button onClick={() => setSearch(null)}>
              <Icon name="back" size={16} />
              {t("Back to folder")}
            </button>
          </>
        ) : (
          <>
            <div className="crumbs">
              <button
                className="ghost"
                title={t("Server folder")}
                onClick={() => {
                  st.path = "";
                  load("");
                }}
              >
                <Icon name="home" size={18} />
              </button>
              {parts.flatMap((p, i) => [
                <span key={"s" + i} className="muted">
                  /
                </span>,
                <button
                  key={"p" + i}
                  className="ghost"
                  onClick={() => {
                    const next = parts.slice(0, i + 1).join("/");
                    st.path = next;
                    load(next);
                  }}
                >
                  {p}
                </button>,
              ])}
            </div>
            <span className="grow" />
            <input
              className="grow"
              style={{ flex: "0 1 220px", minWidth: 140 }}
              placeholder={t("Filter or search files")}
              value={q}
              onChange={(e) => {
                setQ(e.target.value);
                st.q = e.target.value;
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" && q.trim()) searchAll();
              }}
            />
            <button title={t("Search all folders")} disabled={searching || uploading} onClick={searchAll}>
              <Icon name={searching ? "refresh" : "search"} size={16} className={searching ? "spin" : undefined} />
              {t("All folders")}
            </button>
            <button title={t("Refresh")} onClick={() => load()}>
              <Icon name="refresh" size={16} />
            </button>
            <MenuButton
              className=""
              icon="plus"
              size={16}
              title={t("New")}
              label={t("New")}
              items={[
                { label: t("Upload files"), icon: "upload", onClick: () => fileRef.current?.click() },
                { label: t("New folder"), icon: "folder", onClick: newFolder },
              ]}
            />
            <input ref={fileRef} type="file" multiple style={{ display: "none" }} onChange={onFiles} />
          </>
        )}
      </div>
      <div style={{ marginTop: 8 }}>
        {search ? (
          <>
            {search.truncated && (
              <p className="small muted">{t("Showing only the first matches. Refine the search to see more specific results.")}</p>
            )}
            {search.results.length ? (
              <table>
                <thead>
                  <tr>
                    <th>{t("Name")}</th>
                    <th>{t("Path")}</th>
                    <th>{t("Size")}</th>
                    <th>{t("Modified")}</th>
                    <th style={{ textAlign: "right" }}>{t("Actions")}</th>
                  </tr>
                </thead>
                <tbody>
                  {search.results.map((r) => (
                    <tr key={r.path}>
                      <td>
                        <div className={"fname" + (r.dir ? " dir" : "")} onClick={() => openSearchResult(r)}>
                          <Icon name={r.dir ? "folder" : "file"} size={20} />
                          {r.name}
                        </div>
                      </td>
                      <td className="small muted">{r.path}</td>
                      <td>{r.dir ? "—" : fmtSize(r.size)}</td>
                      <td>{r.modified ? fmtDate(r.modified) : "—"}</td>
                      <td className="acts">
                        <MenuButton
                          title={t("More")}
                          items={[
                            {
                              label: t("Open containing folder"),
                              icon: "folder",
                              onClick: () => {
                                const parent =
                                  r.dir || !r.path.includes("/")
                                    ? r.dir
                                      ? r.path
                                      : ""
                                    : r.path.slice(0, r.path.lastIndexOf("/"));
                                setSearch(null);
                                st.path = parent;
                                load(parent);
                              },
                            },
                            {
                              label: r.dir ? t("Download as ZIP") : t("Download to PC"),
                              icon: "download",
                              onClick: async () => {
                                await run(
                                  () => api.post<{ path: string }>(U("files/export"), { path: r.path }),
                                  (res) => t("Saved to {path}", { path: res.path }),
                                );
                              },
                            },
                          ]}
                        />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            ) : (
              <p className="muted" style={{ textAlign: "center", padding: "28px 0" }}>
                {t("No files or folders match “{q}”.", { q: search.q })}
              </p>
            )}
          </>
        ) : !loaded ? null : shownEntries.length ? (
          <table>
            <thead>
              <tr>
                <th>{t("Name")}</th>
                <th>{t("Size")}</th>
                <th>{t("Modified")}</th>
                <th style={{ textAlign: "right" }}>{t("Actions")}</th>
              </tr>
            </thead>
            <tbody>
              {shownEntries.map((e) => (
                <tr key={e.name}>
                  <td>
                    <div
                      className={"fname" + (e.dir ? " dir" : "")}
                      onClick={() => {
                        if (e.dir) openDir(st.path, e.name);
                        else if (e.text) onEdit(sub(e.name));
                      }}
                    >
                      <Icon name={e.dir ? "folder" : "file"} size={20} />
                      {e.name}
                    </div>
                  </td>
                  <td>{e.dir ? t("{n} item(s)", { n: e.items }) : fmtSize(e.size)}</td>
                  <td>{fmtDate(e.modified)}</td>
                  <td className="acts">
                    <MenuButton title={t("More")} items={menuItems(e)} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <p className="muted" style={{ textAlign: "center", padding: "28px 0" }}>
            {data.entries.length
              ? t("No files match this filter.")
              : t("Empty folder. Drag and drop files here to upload.")}
          </p>
        )}
        {!search && loaded && running && (
          <p className="small muted runwarn">
            {t(
              "The server is running: files cannot be deleted right now, folders cannot be renamed or moved, and config edits only apply on the next start. You can still drag and drop files to upload.",
            )}
          </p>
        )}
      </div>
    </div>
  );
}
