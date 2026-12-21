import { useEffect, useReducer, useRef, useState } from "react";
import { api } from "../api";
import { Icon } from "../icons";
import { useI18n, type TKey } from "../i18n";
import type { PanelState } from "../state";
import {
  isModded,
  typeLabel,
  type DependencyPreview,
  type InstalledPlugin,
  type PluginVersion,
  type ReleaseChannel,
  type SearchResult,
  type ServerMeta,
} from "../types";
import { Modal, PicIcon, useRun, useToast } from "../ui";
import { enc, fmtNum, pageList, timeAgo } from "../utils";

const CHANNELS: { id: ReleaseChannel; label: TKey; desc: TKey }[] = [
  { id: "release", label: "Release", desc: "Tested and stable. Recommended for normal use." },
  { id: "beta", label: "Beta", desc: "Newer features that are still being tested." },
  { id: "alpha", label: "Alpha", desc: "Experimental builds that may break." },
];

export function BrowseView({
  cur,
  meta,
  S,
  onBack,
}: {
  cur: string;
  meta: ServerMeta;
  S: { current: PanelState };
  onBack: () => void;
}) {
  const toast = useToast();
  const { run } = useRun();
  const { t } = useI18n();
  const b = S.current.browse;
  const U = (p: string) => `servers/${enc(cur)}/${p}`;
  const label = typeLabel(meta.server_type);
  const modded = isModded(meta.server_type);
  const hangarOk = meta.server_type === "paper" || meta.server_type === "purpur";
  const bsrc = hangarOk ? b.src : "modrinth";

  const [installed, setInstalled] = useState<Set<string>>(new Set());
  const [last, setLast] = useState<{ results: SearchResult[]; total: number }>({ results: [], total: 0 });
  const [searching, setSearching] = useState(true);
  const [searchErr, setSearchErr] = useState<string | null>(null);
  const [installing, setInstalling] = useState<string | null>(null);
  const [pick, setPick] = useState<SearchResult | null>(null);
  const [channel, setChannel] = useState<ReleaseChannel>("release");
  const [versions, setVersions] = useState<PluginVersion[]>([]);
  const [verSel, setVerSel] = useState("");
  const [loadingVer, setLoadingVer] = useState(false);
  const [verErr, setVerErr] = useState<string | null>(null);
  const [deps, setDeps] = useState<DependencyPreview[]>([]);
  const [depsLoading, setDepsLoading] = useState(false);
  const [depsErr, setDepsErr] = useState<string | null>(null);
  const [qInput, setQInput] = useState(b.q);
  const [, force] = useReducer((x: number) => x + 1, 0);
  const reqIdRef = useRef(0);
  const aliveRef = useRef(true);
  const debRef = useRef<number | undefined>(undefined);

  const loadInstalled = async () => {
    const r = await api.get<{ plugins: InstalledPlugin[] }>(U("plugins"));
    const set = new Set(
      (r.plugins || [])
        .filter((p) => p.id)
        .map((p) => (p.source === "local" ? "manual" : p.source) + ":" + p.id),
    );
    if (aliveRef.current) setInstalled(set);
    return set;
  };

  const load = async () => {
    const id = ++reqIdRef.current;
    setSearching(true);
    setSearchErr(null);
    try {
      const r = await api.get<{ results: SearchResult[]; total: number }>("search", {
        q: b.q,
        source: bsrc,
        type: meta.server_type,
        mc: meta.mc_version,
        sort: b.sort,
        offset: b.page * b.limit,
        limit: b.limit,
      });
      if (id !== reqIdRef.current || !aliveRef.current) return;
      setLast({ results: r.results || [], total: r.total || 0 });
      setSearching(false);
    } catch (e: any) {
      if (id !== reqIdRef.current || !aliveRef.current) return;
      setSearchErr(e.message);
      setSearching(false);
      setLast({ results: [], total: 0 });
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    (async () => {
      try {
        await loadInstalled();
      } catch (e: any) {
        if (aliveRef.current) toast(e.message, true);
      }
      if (!aliveRef.current) return;
      load();
    })();
    return () => {
      aliveRef.current = false;
      window.clearTimeout(debRef.current);
    };
  }, []);

  const onQuery = (v: string) => {
    setQInput(v);
    window.clearTimeout(debRef.current);
    debRef.current = window.setTimeout(() => {
      b.q = v;
      b.page = 0;
      load();
    }, 350);
  };

  const openPicker = (r: SearchResult) => {
    setPick(r);
    setChannel("release");
    setVerSel("");
    setVersions([]);
    setVerErr(null);
    setDeps([]);
    setDepsErr(null);
  };

  useEffect(() => {
    if (!pick) return;
    let alive = true;
    setLoadingVer(true);
    setVerErr(null);
    api
      .get<{ versions: PluginVersion[] }>(U("plugins/versions"), {
        source: pick.source,
        id: pick.id,
        channel,
        limit: 30,
      })
      .then((r) => {
        if (!alive) return;
        setVersions(r.versions || []);
        setLoadingVer(false);
      })
      .catch((e: any) => {
        if (!alive) return;
        setVersions([]);
        setVerErr(e.message);
        setLoadingVer(false);
      });
    return () => {
      alive = false;
    };
  }, [pick, channel, cur]);

  useEffect(() => {
    if (!pick) return;
    let alive = true;
    setDepsLoading(true);
    setDepsErr(null);
    const body: Record<string, unknown> = { source: pick.source, id: pick.id, channel };
    if (verSel) body.version_id = verSel;
    api
      .post<{ dependencies: DependencyPreview[] }>(U("plugins/dependencies"), body)
      .then((r) => {
        if (!alive) return;
        setDeps(r.dependencies || []);
        setDepsLoading(false);
      })
      .catch((e: any) => {
        if (!alive) return;
        setDeps([]);
        setDepsErr(e.message);
        setDepsLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [pick, channel, verSel, cur]);

  const installPicked = async () => {
    if (!pick) return;
    const r = pick;
    const key = r.source + ":" + r.id;
    setInstalling(key);
    try {
      const body: Record<string, unknown> = {
        source: r.source,
        id: r.id,
        title: r.title,
        icon: r.icon || "",
        author: r.author,
        channel,
      };
      if (verSel) body.version_id = verSel;
      const out = await run(
        () => api.post(U("plugins/install"), body),
        (o: any) =>
          t("{title} {version} installed", { title: o.title, version: o.version }) +
          (o.notes && o.notes.length ? "\n" + o.notes.join("\n") : ""),
      );
      if (out) {
        await loadInstalled();
        if (aliveRef.current) setPick(null);
        if (aliveRef.current && meta.status !== "stopped") {
          toast(t(modded ? "Restart the server to load the mod." : "Restart the server to load the plugin."));
        }
      }
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      if (aliveRef.current) setInstalling(null);
    }
  };

  const selectedVersion = versions.find((v) => v.id === verSel) || null;
  const channelInfo = CHANNELS.find((c) => c.id === channel) || CHANNELS[0];

  const pages = Math.ceil(last.total / b.limit);
  const pager = () =>
    pages > 1 ? (
      <>
        <button
          disabled={b.page === 0}
          onClick={() => {
            b.page--;
            load();
          }}
        >
          <Icon name="back" size={16} />
        </button>
        {pageList(b.page, pages).map((i, idx) =>
          i === "…" ? (
            <span key={"e" + idx} className="muted">
              …
            </span>
          ) : (
            <button
              key={i}
              className={i === b.page ? "on" : ""}
              onClick={() => {
                b.page = i as number;
                load();
              }}
            >
              {i + 1}
            </button>
          ),
        )}
        <button
          disabled={b.page >= pages - 1}
          onClick={() => {
            b.page++;
            load();
          }}
        >
          <span style={{ display: "inline-flex", transform: "rotate(180deg)" }}>
            <Icon name="back" size={16} />
          </span>
        </button>
      </>
    ) : null;

  return (
    <>
      <div className="row" style={{ marginBottom: 12 }}>
        <button className="icon-btn" title={t("Back")} onClick={onBack}>
          <Icon name="back" size={18} />
        </button>
        <div>
          <b style={{ fontSize: 17 }}>{t("Browse content")}</b>
          <div className="small muted">
            {t("Installing to {name} · Minecraft {mc} · {label}", { name: meta.name, mc: meta.mc_version, label })}
          </div>
          <div className="small muted">
            <Icon name="lock" size={12} />{" "}
            {t("Only content compatible with Minecraft {mc} on {label} is shown.", {
              mc: meta.mc_version,
              label,
            })}
          </div>
        </div>
      </div>
      <div className="row">
        <div className="seg">
          {(
            [
              ["modrinth", "Modrinth"],
              ...(hangarOk ? [["hangar", "Hangar"]] : []),
            ] as [PanelState["browse"]["src"], string][]
          ).map(([k, lb]) => (
            <button
              key={k}
              className={bsrc === k ? "on" : ""}
              onClick={() => {
                b.src = k;
                b.page = 0;
                force();
                load();
              }}
            >
              {lb}
            </button>
          ))}
        </div>
        <input
          className="grow"
          placeholder={t(modded ? "Search mods…" : "Search plugins…")}
          value={qInput}
          onChange={(e) => onQuery(e.target.value)}
        />
      </div>
      <div className="row" style={{ margin: "10px 0" }}>
        <select
          value={b.sort}
          onChange={(e) => {
            b.sort = e.target.value;
            b.page = 0;
            force();
            load();
          }}
        >
          <option value="relevance">{t("Sort by: Relevance")}</option>
          <option value="downloads">{t("Sort by: Most downloaded")}</option>
          <option value="follows">{t("Sort by: Most followed")}</option>
          <option value="newest">{t("Sort by: Newest")}</option>
          <option value="updated">{t("Sort by: Recently updated")}</option>
        </select>
        <select
          value={b.limit}
          onChange={(e) => {
            b.limit = +e.target.value;
            b.page = 0;
            force();
            load();
          }}
        >
          {[10, 20, 50].map((n) => (
            <option key={n} value={n}>
              {t("Show: {n}", { n })}
            </option>
          ))}
        </select>
        <span className="pill">
          <Icon name="lock" size={12} />
          {meta.mc_version}
        </span>
        <span className="pill">
          <Icon name="lock" size={12} />
          {label}
        </span>
      </div>
      {!searching && !searchErr && <div className="pager" style={{ margin: "0 0 12px" }}>{pager()}</div>}
      {searching ? (
        <p className="muted" style={{ textAlign: "center", padding: 26 }}>
          {t("Searching…")}
        </p>
      ) : searchErr ? (
        <p className="warnbox" style={{ textAlign: "center", padding: 26 }}>
          {searchErr}
        </p>
      ) : last.results.length ? (
        last.results.map((r) => {
          const key = r.source + ":" + r.id;
          const isIn = installed.has(key);
          return (
            <div className="card pcard" key={key}>
              <PicIcon url={r.icon} title={r.title} />
              <div className="pmain">
                <div className="ptitle">
                  <b>{r.title}</b>
                  <span className="muted"> {t("by {author}", { author: r.author })}</span>
                </div>
                <div className="pdesc">{r.description}</div>
                <div className="tags">
                  {(r.tags || []).map((tag, i) => (
                    <span className="tag" key={i}>
                      {tag}
                    </span>
                  ))}
                </div>
              </div>
              <div className="pside">
                {isIn ? (
                  <>
                    <span className="ibadge">
                      <Icon name="check" size={14} />
                      {t("Installed")}
                    </span>
                    <button disabled={installing === key} onClick={() => openPicker(r)}>
                      <Icon name="swap" size={14} />
                      {t("Change version")}
                    </button>
                  </>
                ) : (
                  <button className="primary" disabled={installing === key} onClick={() => openPicker(r)}>
                    <Icon name="download" size={16} />
                    {t("Install")}
                  </button>
                )}
                <div className="stats">
                  <span>
                    <Icon name="download" size={14} />
                    {fmtNum(r.downloads)}
                  </span>
                  <span>
                    <Icon name="heart" size={14} />
                    {fmtNum(r.follows)}
                  </span>
                  {r.updated ? (
                    <span>
                      <Icon name="clock" size={14} />
                      {timeAgo(r.updated)}
                    </span>
                  ) : null}
                </div>
              </div>
            </div>
          );
        })
      ) : (
        <p className="muted" style={{ textAlign: "center", padding: 26 }}>
          {t("No compatible content found for Minecraft {mc} on {label}.", {
            mc: meta.mc_version,
            label,
          })}
        </p>
      )}
      {!searching && !searchErr && <div className="pager" style={{ margin: "12px 0" }}>{pager()}</div>}

      {pick && (
        <Modal className="big" onClose={() => (installing ? undefined : setPick(null))}>
          <div className="dh">
            <PicIcon url={pick.icon} title={pick.title} />
            <h3 style={{ flex: 1, minWidth: 0, margin: 0 }}>{pick.title}</h3>
            <button className="ghost" title={t("Close")} disabled={!!installing} onClick={() => setPick(null)}>
              <Icon name="x" size={20} />
            </button>
          </div>
          <div className="db">
            <p className="small muted" style={{ marginTop: 0 }}>
              {t("Choose which version to install on {name}.", { name: meta.name })}
            </p>
            <p className="small muted" style={{ margin: "0 0 10px" }}>
              {t("Only versions compatible with Minecraft {mc} on {label} are listed.", {
                mc: meta.mc_version,
                label,
              })}
            </p>

            <b>{t("Release channel")}</b>
            <div className="row" style={{ margin: "6px 0 4px" }}>
              <div className="seg">
                {CHANNELS.map((c) => (
                  <button
                    key={c.id}
                    className={channel === c.id ? "on" : ""}
                    disabled={!!installing}
                    onClick={() => {
                      setChannel(c.id);
                      setVerSel("");
                    }}
                  >
                    {t(c.label)}
                  </button>
                ))}
              </div>
            </div>
            <p className="small muted" style={{ margin: "0 0 12px" }}>
              {t(channelInfo.desc)}
            </p>

            <b>{t("Version")}</b>
            <div style={{ margin: "6px 0 4px" }}>
              {loadingVer ? (
                <span className="small muted">{t("Loading versions…")}</span>
              ) : verErr ? (
                <p className="warnbox small">{verErr}</p>
              ) : (
                <select
                  value={verSel}
                  style={{ width: "100%" }}
                  disabled={!!installing}
                  onChange={(e) => setVerSel(e.target.value)}
                >
                  <option value="">
                    {t("Latest {channel} version", { channel: t(channelInfo.label).toLowerCase() })}
                  </option>
                  {versions.map((v) => (
                    <option key={v.id} value={v.id}>
                      {v.version} · {t(CHANNELS.find((c) => c.id === v.type)?.label || "Release")}
                      {v.date ? " · " + String(v.date).slice(0, 10) : ""}
                    </option>
                  ))}
                </select>
              )}
            </div>
            {!loadingVer && !verErr && versions.length === 0 ? (
              <p className="small muted" style={{ margin: "4px 0 10px" }}>
                {t("No {channel} version is compatible with Minecraft {mc}. Try another channel above.", {
                  channel: t(channelInfo.label).toLowerCase(),
                  mc: meta.mc_version,
                })}
              </p>
            ) : null}
            {selectedVersion ? (
              <p className="small muted" style={{ margin: "4px 0 10px" }}>
                {selectedVersion.filename ? selectedVersion.filename + " · " : ""}
                {selectedVersion.date ? t("Published on {date}", { date: String(selectedVersion.date).slice(0, 10) }) : ""}
              </p>
            ) : null}

            <b>{t("Required dependencies")}</b>
            <div className="depbox">
              {depsLoading ? (
                <span className="small muted">{t("Checking dependencies…")}</span>
              ) : depsErr ? (
                <span className="small warnbox">{depsErr}</span>
              ) : deps.length ? (
                deps.map((d) => (
                  <div className="deprow" key={d.project_id + ":" + d.version_id}>
                    <span style={{ minWidth: 0 }}>
                      <b>{d.title || d.project_id}</b>{" "}
                      <span className="muted small">{d.version}</span>
                    </span>
                    {d.installed ? (
                      <span className="badge ok">
                        {t("Already installed ({version})", { version: d.installed_version || "?" })}
                      </span>
                    ) : (
                      <span className="badge up">{t("Will be installed automatically")}</span>
                    )}
                  </div>
                ))
              ) : pick.source === "hangar" ? (
                <span className="small muted">
                  {t("Hangar plugins manage their own dependencies; nothing else will be installed.")}
                </span>
              ) : (
                <span className="small muted">{t("No required dependencies.")}</span>
              )}
            </div>

            <div className="row" style={{ justifyContent: "flex-end", marginTop: 16 }}>
              <button disabled={!!installing} onClick={() => setPick(null)}>
                {t("Cancel")}
              </button>
              <button
                className="primary"
                disabled={!!installing || loadingVer || versions.length === 0}
                onClick={installPicked}
              >
                <Icon name="download" size={16} />
                {installing
                  ? t("Installing…")
                  : selectedVersion
                    ? t("Install {version}", { version: selectedVersion.version })
                    : t("Install")}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </>
  );
}
