import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { PlayerHistoryEntry, PlayersInfo, PlayerStats, ServerMeta } from "../types";
import { useAsk, useRun, useToast } from "../ui";
import { enc, fmtDate } from "../utils";

export function PlayersTab({ cur, meta }: { cur: string; meta: ServerMeta }) {
  const toast = useToast();
  const ask = useAsk();
  const { t } = useI18n();
  const { run } = useRun();
  const U = (p: string) => `servers/${enc(cur)}/${p}`;
  const [data, setData] = useState<PlayersInfo | null>(null);
  const [wl, setWl] = useState<string[]>([]);
  const [hist, setHist] = useState<PlayerHistoryEntry[] | null>(null);
  const [pstats, setPstats] = useState<PlayerStats | null>(null);
  const [nm, setNm] = useState("");
  const [opName, setOpName] = useState("");
  const [opLevel, setOpLevel] = useState("4");
  const [ip, setIp] = useState("");
  const [ipReason, setIpReason] = useState("");
  const [bulk, setBulk] = useState("");
  const [wlName, setWlName] = useState("");
  const [histQ, setHistQ] = useState("");
  const lastSigRef = useRef("");
  const reloadRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    let cancelled = false;
    let timer = 0;
    const load = async (force: boolean) => {
      if (cancelled) return;
      if (force || !document.hidden) {
        try {
          const d = await api.get<PlayersInfo>(U("players"));
          if (cancelled) return;
          const sig = JSON.stringify(d);
          if (force || sig !== lastSigRef.current) {
            lastSigRef.current = sig;
            setData(d);
          }
        } catch {
          /* retry on next tick */
        }
        try {
          const w = await api.get<{ names?: string[] }>(U("whitelist"));
          if (cancelled) return;
          setWl(w.names || []);
        } catch {
          /* ignore */
        }
        if (force) {
          try {
            const h = await api.get<{ players?: PlayerHistoryEntry[] }>(U("players/history"));
            if (!cancelled) setHist(h.players || []);
          } catch {
            /* ignore */
          }
          try {
            const st = await api.get<PlayerStats>(U("players/stats"));
            if (!cancelled) setPstats(st);
          } catch {
            /* ignore */
          }
        }
      }
      if (!cancelled) timer = window.setTimeout(() => load(false), 3000);
    };
    reloadRef.current = () => load(true);
    load(true);
    return () => {
      cancelled = true;
      reloadRef.current = null;
      window.clearTimeout(timer);
    };
  }, [cur]);

  const reloadSoon = () => window.setTimeout(() => reloadRef.current?.(), 600);

  const act = async (kind: "kick" | "ban" | "unban", name: string) => {
    const reason =
      kind === "unban"
        ? ""
        : await ask(
            kind === "ban"
              ? t("Ban {name}?\nReason (optional):", { name })
              : t("Kick {name}?\nReason (optional):", { name }),
            {
              input: true,
              placeholder: t("Reason"),
            },
          );
    if (reason === null) return;
    await run(
      () => api.post(U("players/" + kind), { name, reason }),
      kind === "ban"
        ? t("Banned: {name}", { name })
        : kind === "kick"
          ? t("Kicked: {name}", { name })
          : t("Unbanned: {name}", { name }),
    );
    reloadSoon();
  };

  const banByName = async () => {
    const name = nm.trim();
    if (!name) {
      toast(t("Enter the player name."), true);
      return;
    }
    const reason = await ask(t("Ban {name}?\nReason (optional):", { name }), {
      input: true,
      placeholder: t("Reason"),
    });
    if (reason === null) return;
    await run(() => api.post(U("players/ban"), { name, reason }), t("Banned: {name}", { name }));
    setNm("");
    reloadSoon();
  };

  const addOp = async () => {
    const name = opName.trim();
    if (!name) {
      toast(t("Enter the player name to make operator."), true);
      return;
    }
    const r = await run(
      () => api.post(U("players/ops"), { action: "add", name, level: +opLevel }),
      t("Operator added: {name}", { name }),
    );
    if (r) setOpName("");
    reloadSoon();
  };

  const removeOp = async (name: string) => {
    if (!(await ask(t("Remove operator status from {name}?", { name })))) return;
    await run(() => api.post(U("players/ops"), { action: "remove", name }), t("Operator removed: {name}", { name }));
    reloadSoon();
  };

  const banIp = async () => {
    const addr = ip.trim();
    if (!addr) {
      toast(t("Enter an IP address."), true);
      return;
    }
    await run(
      () => api.post(U("players/ip-ban"), { action: "ban", ip: addr, reason: ipReason }),
      t("IP banned: {addr}", { addr }),
    );
    setIp("");
    setIpReason("");
    reloadSoon();
  };

  const unbanIp = async (addr: string) => {
    await run(() => api.post(U("players/ip-ban"), { action: "unban", ip: addr }), t("IP unbanned: {addr}", { addr }));
    reloadSoon();
  };

  const addWl = async () => {
    const n = wlName.trim();
    if (!n) return;
    const r = await run(
      () => api.post(U("whitelist/add"), { name: n }),
      t("Added to the whitelist: {name}", { name: n }),
    );
    if (r) setWlName("");
    reloadSoon();
  };

  const removeWl = async (n: string) => {
    await run(() => api.post(U("whitelist/remove"), { name: n }), t("Removed from the whitelist: {name}", { name: n }));
    reloadSoon();
  };

  const bulkWhitelist = async (action: "add" | "remove") => {
    const text = bulk.trim();
    if (!text) {
      toast(t("Enter at least one player name."), true);
      return;
    }
    const r = await run(
      () =>
        api.post<{ results: { name: string; ok: boolean; error?: string }[] }>(U("whitelist/bulk"), {
          action,
          names: text,
        }),
      (res) => {
        const ok = res.results.filter((x) => x.ok).length;
        const bad = res.results.filter((x) => !x.ok);
        let msg =
          action === "add"
            ? t("{ok} player(s) added to the whitelist.", { ok })
            : t("{ok} player(s) removed from the whitelist.", { ok });
        if (bad.length) {
          msg +=
            t("\n{n} failed: ", { n: bad.length }) +
            bad
              .slice(0, 5)
              .map((x) => `${x.name} (${x.error || t("error")})`)
              .join(", ");
          if (bad.length > 5) msg += "…";
        }
        return msg;
      },
    );
    if (r) {
      const ok = r.results.filter((x) => x.ok).length;
      const bad = r.results.filter((x) => !x.ok).map((x) => x.name);
      if (bad.length) {
        // Keep only the names that failed so the user can fix them and try again.
        setBulk(bad.join("\n"));
      } else if (ok) {
        setBulk("");
      }
    }
    reloadSoon();
  };

  if (!data) return null;

  const ops = data.ops || [];
  const ipBanned = data.ip_banned || [];
  const q = histQ.trim().toLowerCase();
  const histShown = (hist || []).filter(
    (h) => !q || h.name.toLowerCase().includes(q) || h.uuid.toLowerCase().includes(q),
  );

  return (
    <>
      <div className="row">
        <h2 style={{ margin: 0, flex: 1 }}>{t("Online now ({n})", { n: data.online.length })}</h2>
        <button
          disabled={!data.ready}
          onClick={() => {
            run(() => api.post(U("players/refresh")));
            reloadSoon();
          }}
        >
          <Icon name="refresh" size={16} />
          {t("Refresh list")}
        </button>
      </div>
      {data.online.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("Player")}</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {data.online.map((n) => (
              <tr key={n}>
                <td>
                  <b>{n}</b>
                </td>
                <td className="acts">
                  <button onClick={() => act("kick", n)}>{t("Kick")}</button>
                  <button className="danger" onClick={() => act("ban", n)}>
                    {t("Ban")}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="muted">
          {data.running
            ? data.ready
              ? t("No one is online.")
              : t("Server starting…")
            : t("Server stopped. Start it to see who is online.")}
        </p>
      )}
      <div className="row" style={{ marginTop: 14 }}>
        <input
          placeholder={t("Player name")}
          style={{ width: 200 }}
          value={nm}
          onChange={(e) => setNm(e.target.value)}
        />
        <button className="danger" onClick={banByName}>
          {t("Ban by name")}
        </button>
      </div>
      <p className="muted small">
        {t('Tip: "Ban by name" also works for players who are offline (the server must be running).')}
      </p>

      <h2 style={{ marginTop: 18 }}>{t("Operators ({n})", { n: ops.length })}</h2>
      {ops.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("Player")}</th>
              <th>{t("Level")}</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {ops.map((o) => (
              <tr key={o.name}>
                <td>
                  <b>{o.name}</b>
                </td>
                <td>{o.level}</td>
                <td className="acts">
                  <button onClick={() => removeOp(o.name)}>{t("Remove")}</button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="muted">{t("No operators yet.")}</p>
      )}
      <div className="row" style={{ marginTop: 10 }}>
        <input
          placeholder={t("Player name")}
          style={{ width: 200 }}
          value={opName}
          onChange={(e) => setOpName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") addOp();
          }}
        />
        <select value={opLevel} onChange={(e) => setOpLevel(e.target.value)} title={t("Operator level")}>
          <option value="4">{t("Level 4 (full control)")}</option>
          <option value="3">{t("Level 3 (manage players)")}</option>
          <option value="2">{t("Level 2 (basic commands)")}</option>
          <option value="1">{t("Level 1 (bypass spawn protection)")}</option>
        </select>
        <button className="primary" onClick={addOp}>
          <Icon name="plus" size={16} />
          {t("Make operator")}
        </button>
      </div>

      <h2 style={{ marginTop: 18 }}>{t("Banned players ({n})", { n: data.banned.length })}</h2>
      {data.banned.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("Player")}</th>
              <th>{t("Reason")}</th>
              <th>{t("Date")}</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {data.banned.map((b) => (
              <tr key={b.name}>
                <td>
                  <b>{b.name}</b>
                </td>
                <td>{b.reason || "—"}</td>
                <td>{b.date}</td>
                <td className="acts">
                  <button onClick={() => act("unban", b.name)}>{t("Unban")}</button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="muted">{t("No banned players.")}</p>
      )}

      <h2 style={{ marginTop: 18 }}>{t("Banned IP addresses ({n})", { n: ipBanned.length })}</h2>
      {ipBanned.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("IP address")}</th>
              <th>{t("Reason")}</th>
              <th>{t("Date")}</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {ipBanned.map((b) => (
              <tr key={b.ip}>
                <td>
                  <b>{b.ip}</b>
                </td>
                <td>{b.reason || "—"}</td>
                <td>{b.date || "—"}</td>
                <td className="acts">
                  <button onClick={() => unbanIp(b.ip)}>{t("Unban")}</button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="muted">{t("No banned IP addresses.")}</p>
      )}
      <div className="row" style={{ marginTop: 10 }}>
        <input
          placeholder={t("IP address (e.g. 203.0.113.7)")}
          style={{ width: 200 }}
          value={ip}
          onChange={(e) => setIp(e.target.value)}
        />
        <input
          className="grow"
          placeholder={t("Reason (optional)")}
          value={ipReason}
          onChange={(e) => setIpReason(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") banIp();
          }}
        />
        <button className="danger" onClick={banIp}>
          {t("Ban IP")}
        </button>
      </div>

      <h2 style={{ marginTop: 18 }}>{t("Whitelist ({n})", { n: wl.length })}</h2>
      {wl.length ? (
        <div className="wl">
          {wl.map((n) => (
            <span key={n} className="wlchip">
              {n}
              <button className="wlx" title={t("Remove {name}", { name: n })} onClick={() => removeWl(n)}>
                <Icon name="x" size={14} />
              </button>
            </span>
          ))}
        </div>
      ) : (
        <p className="muted">{t("No players on the whitelist.")}</p>
      )}
      <div className="row" style={{ marginTop: 10 }}>
        <input
          placeholder={t("Minecraft username")}
          maxLength={16}
          style={{ width: 200 }}
          value={wlName}
          onChange={(e) => setWlName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") addWl();
          }}
        />
        <button onClick={addWl}>
          <Icon name="plus" size={16} />
          {t("Add")}
        </button>
      </div>
      <p className="muted small" style={{ marginBottom: 6 }}>
        {t("Add or remove several players at once (one name per line, or separated by commas or spaces):")}
      </p>
      <textarea
        className="bulkbox"
        rows={3}
        placeholder={"Alice\nBob, Charlie"}
        value={bulk}
        onChange={(e) => setBulk(e.target.value)}
      />
      <div className="row" style={{ marginTop: 8 }}>
        <button className="primary" onClick={() => bulkWhitelist("add")}>
          {t("Add all to whitelist")}
        </button>
        <button onClick={() => bulkWhitelist("remove")}>{t("Remove all from whitelist")}</button>
      </div>

      <div className="row" style={{ marginTop: 18 }}>
        <h2 style={{ margin: 0, flex: 1 }}>{t("Player history ({n})", { n: hist ? hist.length : "…" })}</h2>
        <input
          placeholder={t("Filter players")}
          style={{ width: 200 }}
          value={histQ}
          onChange={(e) => setHistQ(e.target.value)}
        />
      </div>
      <p className="muted small">
        {t(
          "Players who joined before, with the last time their save data changed (from the world files). Works while the server is stopped too.",
        )}
      </p>
      {hist && histShown.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("Player")}</th>
              <th>{t("Last seen")}</th>
            </tr>
          </thead>
          <tbody>
            {histShown.slice(0, 100).map((h) => (
              <tr key={h.uuid}>
                <td>
                  <b>{h.name}</b>
                  <div className="small muted">{h.uuid}</div>
                </td>
                <td>{h.date || "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="muted">
          {hist
            ? hist.length
              ? t("No players match this filter.")
              : t("No player history found yet.")
            : t("Loading…")}
        </p>
      )}
      {hist && histShown.length > 100 && (
        <p className="small muted">{t("Showing the 100 most recent players. Use the filter to find someone specific.")}</p>
      )}
      {histShown.length > 0 && histShown[0].last_seen > 0 && (
        <p className="small muted">{t("Latest activity: {date}", { date: fmtDate(histShown[0].last_seen) })}</p>
      )}

      <div className="row" style={{ marginTop: 18 }}>
        <h2 style={{ margin: 0, flex: 1 }}>{t("Player statistics")}</h2>
        <button
          onClick={() => {
            api
              .get<PlayerStats>(U("players/stats"))
              .then((r) => setPstats(r))
              .catch((e: any) => toast(e.message, true));
          }}
        >
          <Icon name="refresh" size={16} />
          {t("Refresh statistics")}
        </button>
      </div>
      <p className="muted small">
        {t("Read from the world save files. Play time, deaths and kills are updated when the player leaves or the world saves.")}
      </p>
      {pstats && pstats.players.length ? (
        <table>
          <thead>
            <tr>
              <th>{t("Player")}</th>
              <th>{t("Hours played")}</th>
              <th>{t("Deaths")}</th>
              <th>{t("Mob kills")}</th>
              <th>{t("Player kills")}</th>
              <th>{t("Last seen")}</th>
            </tr>
          </thead>
          <tbody>
            {pstats.players.map((p) => (
              <tr key={p.uuid}>
                <td>
                  <b>{p.name}</b>
                  {p.online ? <span className="pill good" style={{ marginLeft: 6 }}>{t("Online")}</span> : null}
                  <div className="small muted">{p.uuid}</div>
                </td>
                <td>{p.play_time_hours.toFixed(1)} h</td>
                <td>{p.deaths}</td>
                <td>{p.mob_kills}</td>
                <td>{p.player_kills}</td>
                <td>{p.last_seen ? fmtDate(p.last_seen) : "—"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="muted">
          {pstats
            ? t("No player statistics yet. Start the server and play once so Minecraft can create them.")
            : t("Loading…")}
        </p>
      )}
    </>
  );
}
