import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { HistoryInfo, ServerMeta } from "../types";
import { useRun, useToast } from "../ui";
import { enc } from "../utils";

function LineChart({
  label,
  unit,
  values,
  color,
  integer,
}: {
  label: string;
  unit: string;
  values: number[];
  color: string;
  integer?: boolean;
}) {
  const { t } = useI18n();
  const W = 600;
  const H = 120;
  const pad = 8;
  const max = integer ? Math.max(1, ...values) : Math.max(0.0001, ...values);
  const fmt = (n: number) => (integer ? String(Math.round(n)) : n >= 100 ? n.toFixed(0) : n.toFixed(1));
  const pts = values.map((v, i) => {
    const x = values.length <= 1 ? W / 2 : pad + (i / (values.length - 1)) * (W - pad * 2);
    const y = H - pad - Math.min(1, Math.max(0, v / max)) * (H - pad * 2);
    return { x, y };
  });
  const last = values.length ? values[values.length - 1] : 0;
  const peak = values.length ? Math.max(...values) : 0;
  const line = pts.map((p) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ");
  const area =
    pts.length > 0
      ? `M ${pts[0].x.toFixed(1)} ${H - pad} L ${pts
          .map((p) => `${p.x.toFixed(1)} ${p.y.toFixed(1)}`)
          .join(" L ")} L ${pts[pts.length - 1].x.toFixed(1)} ${H - pad} Z`
      : "";
  return (
    <div className="hchart">
      <div className="hchart-head">
        <b>{label}</b>
        <span className="small muted">
          {t("Now: {value}", { value: fmt(last) + " " + unit })} · {t("Peak: {value}", { value: fmt(peak) + " " + unit })}
        </span>
      </div>
      {values.length ? (
        <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" role="img" aria-label={label}>
          <line x1={pad} y1={H / 2} x2={W - pad} y2={H / 2} className="hgrid" />
          <path d={area} fill={color} opacity="0.12" />
          <polyline points={line} fill="none" stroke={color} strokeWidth="2" strokeLinejoin="round" strokeLinecap="round" />
          {pts.length === 1 ? <circle cx={pts[0].x} cy={pts[0].y} r="3" fill={color} /> : null}
          {pts.length > 1 ? <circle cx={pts[pts.length - 1].x} cy={pts[pts.length - 1].y} r="3" fill={color} /> : null}
        </svg>
      ) : (
        <div className="hchart-empty muted small">{t("No samples yet.")}</div>
      )}
    </div>
  );
}

export function HistoryTab({
  cur,
  meta,
  onReload,
}: {
  cur: string;
  meta: ServerMeta;
  onReload: () => void;
}) {
  const toast = useToast();
  const { t } = useI18n();
  const { run } = useRun();
  const [range, setRange] = useState<"day" | "week">("day");
  const [data, setData] = useState<HistoryInfo | null>(null);
  const [loading, setLoading] = useState(true);
  const [alertMb, setAlertMb] = useState(String(meta.ram_alert_mb || 0));
  const aliveRef = useRef(true);

  useEffect(() => {
    setAlertMb(String(meta.ram_alert_mb || 0));
  }, [meta.ram_alert_mb]);

  const load = useCallback(async () => {
    try {
      const r = await api.get<HistoryInfo>(`servers/${enc(cur)}/history`, { range });
      if (aliveRef.current) {
        setData(r);
        setLoading(false);
      }
    } catch (e: any) {
      if (!aliveRef.current) return;
      setLoading(false);
      toast(e.message, true);
    }
  }, [cur, range, toast]);

  useEffect(() => {
    aliveRef.current = true;
    setLoading(true);
    load();
    const timer = window.setInterval(() => {
      if (!document.hidden) load();
    }, 30000);
    return () => {
      aliveRef.current = false;
      window.clearInterval(timer);
    };
  }, [load]);

  const samples = data?.samples || [];
  const mem = samples.map((s) => s.mem_mb);
  const cpu = samples.map((s) => s.cpu);
  const players = samples.map((s) => s.players);
  const avgCpu = cpu.length ? cpu.reduce((a, b) => a + b, 0) / cpu.length : 0;
  const peakMem = mem.length ? Math.max(...mem) : 0;
  const peakPlayers = players.length ? Math.max(...players) : 0;

  const saveAlert = async () => {
    const n = parseInt(alertMb, 10);
    if (isNaN(n) || n < 0 || (n > 0 && n < 128) || n > 65536) {
      toast(t("Use 0 to turn off or a value between 128 and 65536 MB."), true);
      return;
    }
    const r = await run(
      () => api.put(`servers/${enc(cur)}`, { ram_alert_mb: n }),
      t("RAM alert saved."),
    );
    if (r) onReload();
  };

  return (
    <>
      <div className="row" style={{ marginBottom: 12 }}>
        <div className="seg">
          <button className={range === "day" ? "on" : ""} onClick={() => setRange("day")}>
            {t("Last 24 hours")}
          </button>
          <button className={range === "week" ? "on" : ""} onClick={() => setRange("week")}>
            {t("Last 7 days")}
          </button>
        </div>
        <span className="grow" />
        <button onClick={load}>
          <Icon name="refresh" size={16} />
          {t("Refresh")}
        </button>
      </div>

      <p className="small muted" style={{ marginTop: 0 }}>
        {t(
          "CraftDock saves one sample of RAM, CPU and players every 30 seconds while the server is running. History is kept for 7 days.",
        )}
      </p>

      {loading ? (
        <p className="muted" style={{ textAlign: "center", padding: "24px 0" }}>
          {t("Loading…")}
        </p>
      ) : samples.length === 0 ? (
        <div className="note" style={{ margin: "12px 0" }}>
          <b>{t("No usage history yet")}</b>
          <p className="small muted" style={{ margin: "4px 0 0" }}>
            {t("Start the server and wait a little. The first sample appears after about 30 seconds.")}
          </p>
        </div>
      ) : (
        <>
          <div className="statgrid">
            <div className="stat">
              <span className="small muted">{t("Average CPU")}</span>
              <b>{avgCpu.toFixed(1)} %</b>
            </div>
            <div className="stat">
              <span className="small muted">{t("Peak RAM")}</span>
              <b>{peakMem.toFixed(0)} MB</b>
            </div>
            <div className="stat">
              <span className="small muted">{t("Peak players")}</span>
              <b>{peakPlayers}</b>
            </div>
            <div className="stat">
              <span className="small muted">{t("Samples")}</span>
              <b>{samples.length}</b>
            </div>
          </div>
          <LineChart label={t("RAM used (MB)")} unit="MB" values={mem} color="var(--accent)" />
          <LineChart label={t("CPU (%)")} unit="%" values={cpu} color="var(--warn)" />
          <LineChart label={t("Players online")} unit={t("players")} values={players} color="var(--ok, #2f9e6e)" integer />
        </>
      )}

      <div className="note" style={{ marginTop: 16 }}>
        <b>{t("RAM alert")}</b>
        <p className="small muted" style={{ margin: "4px 0 10px" }}>
          {t(
            "CraftDock shows an alert when the server uses more than this amount of RAM. It warns once and only warns again after usage drops below 90% of the limit. Set 0 to turn it off.",
          )}
        </p>
        <div className="row">
          <input
            type="number"
            min={0}
            max={65536}
            step={128}
            value={alertMb}
            onChange={(e) => setAlertMb(e.target.value)}
            style={{ width: 130 }}
          />
          <span className="small muted">MB</span>
          <button className="primary" onClick={saveAlert}>
            {t("Save alert")}
          </button>
          {parseInt(alertMb, 10) > 0 ? (
            <span className="small muted">
              {t("Current limit: {n} MB", { n: meta.ram_alert_mb || 0 })}
            </span>
          ) : (
            <span className="small muted">{t("Alert is off.")}</span>
          )}
        </div>
      </div>
    </>
  );
}
