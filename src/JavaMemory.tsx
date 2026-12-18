import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { api } from "./api";
import { Icon } from "./icons";
import { useI18n } from "./i18n";
import type { JavaCheck, JavaDetectResult } from "./types";

export const RAM_STEP = 512;
export const RAM_MIN = 512;
export const RAM_MAX = 65536;

/** Rounds a memory value to the nearest multiple of 512 MB inside [512, max]. */
export function snapRam(value: number, max: number): number {
  const cap = Math.max(RAM_MIN, Math.floor(max / RAM_STEP) * RAM_STEP);
  const raw = Number.isFinite(value) ? value : RAM_MIN;
  const clamped = Math.min(Math.max(raw, RAM_MIN), cap);
  return Math.round(clamped / RAM_STEP) * RAM_STEP;
}

export function ramMax(systemRamMb: number | undefined, current = RAM_MIN): number {
  const sys = systemRamMb && systemRamMb > 0 ? systemRamMb : 16384;
  const cap = Math.max(RAM_MIN, Math.floor(Math.min(sys, RAM_MAX) / RAM_STEP) * RAM_STEP);
  const need = Math.max(current, RAM_MIN);
  if (need <= cap) return cap;
  return Math.min(RAM_MAX, Math.ceil(need / RAM_STEP) * RAM_STEP);
}

export function formatRam(mb: number): string {
  if (mb >= 1024) {
    const gb = mb / 1024;
    return `${Number.isInteger(gb) ? gb : gb.toFixed(1)} GB`;
  }
  return `${mb} MB`;
}

function MemorySliderInner({
  value,
  max,
  disabled,
  onCommit,
  onLive,
}: {
  value: number;
  max: number;
  disabled?: boolean;
  onCommit: (v: number) => void;
  onLive?: (v: number) => void;
}) {
  const { t } = useI18n();
  const cap = useMemo(() => Math.max(RAM_MIN, Math.floor(max / RAM_STEP) * RAM_STEP), [max]);
  const [local, setLocal] = useState(() => snapRam(value, cap));
  const [draft, setDraft] = useState<string | null>(null);
  const first = useRef(true);

  // Follow the stored value when it changes from the outside (reload/reset).
  useEffect(() => {
    setLocal(snapRam(value, cap));
  }, [value, cap]);

  // Save automatically a moment after the user stops moving the slider/typing.
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    if (local === value) return;
    const id = window.setTimeout(() => {
      if (local !== value) onCommit(local);
    }, 450);
    return () => window.clearTimeout(id);
  }, [local]);

  const update = (raw: number) => {
    if (disabled) return;
    const next = snapRam(raw, cap);
    setLocal(next);
    onLive?.(next);
  };

  const pct = cap > RAM_MIN ? ((local - RAM_MIN) / (cap - RAM_MIN)) * 100 : 100;
  const trackStyle = { "--pct": `${pct}%` } as CSSProperties;

  return (
    <div className="memslider">
      <div className="memtop">
        <input
          type="range"
          min={RAM_MIN}
          max={cap}
          step={RAM_STEP}
          value={local}
          disabled={disabled}
          style={trackStyle}
          aria-label={t("Memory allocation (MB)")}
          data-ram-slider="1"
          onChange={(e) => update(+e.target.value)}
        />
        <div className="membox">
          <input
            type="number"
            min={RAM_MIN}
            max={cap}
            step={RAM_STEP}
            value={draft ?? String(local)}
            disabled={disabled}
            data-ram-input="1"
            onFocus={(e) => setDraft(e.currentTarget.value)}
            onChange={(e) => {
              const text = e.target.value;
              setDraft(text);
              const n = +text;
              if (text !== "" && Number.isFinite(n)) update(n);
            }}
            onBlur={() => {
              const n = draft === null || draft === "" ? NaN : +draft;
              const s = Number.isFinite(n) ? snapRam(n, cap) : local;
              setDraft(null);
              if (s !== local) {
                setLocal(s);
                onLive?.(s);
              }
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.currentTarget.blur();
            }}
          />
          <span>MB</span>
        </div>
      </div>
      <div className="memticks">
        <span>{RAM_MIN} MB</span>
        <span className="membadge">{formatRam(local)}</span>
        <span>{formatRam(cap)}</span>
      </div>
      <div className="memnums" aria-hidden="true">
        {local > RAM_MIN && local < cap ? (
          <span style={{ "--at": `${pct}%` } as CSSProperties} />
        ) : null}
      </div>
      <p className="muted small memhint">
        {t("Moves in steps of 512 MB. Maximum: {max} MB.", { max: cap })}
      </p>
    </div>
  );
}

/** Slider + numeric box that always snaps to multiples of 512 MB. */
export function MemorySlider(props: {
  value: number;
  max: number;
  disabled?: boolean;
  onCommit: (v: number) => void;
  onLive?: (v: number) => void;
}) {
  return <MemorySliderInner key={props.max} {...props} />;
}

export function JavaPathField({
  value,
  onChange,
  onSave,
  onClear,
  onDetect,
  disabled,
  busy,
  placeholder,
  refreshKey,
}: {
  value: string;
  onChange: (v: string) => void;
  onSave: () => void;
  onClear: () => void;
  onDetect: () => void;
  disabled?: boolean;
  busy?: boolean;
  placeholder?: string;
  refreshKey?: string | number;
}) {
  const { t } = useI18n();
  const [check, setCheck] = useState<JavaCheck | null>(null);
  const [checking, setChecking] = useState(true);

  useEffect(() => {
    let alive = true;
    setChecking(true);
    const timer = window.setTimeout(async () => {
      try {
        const r = await api.post<JavaCheck>("java/validate", { path: value.trim() });
        if (alive) {
          setCheck(r);
          setChecking(false);
        }
      } catch (e: any) {
        if (alive) {
          setCheck({ valid: false, path: value.trim(), version: null, error: e?.message ?? "" });
          setChecking(false);
        }
      }
    }, 220);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [value, refreshKey]);

  const title = check?.valid
    ? [check.path, check.version].filter(Boolean).join(" · ")
    : check?.error || "";

  return (
    <div className="pathfield">
      <div className="pathrow">
        <input
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder={placeholder || "C:\\Program Files\\Java\\jdk-21\\bin\\java.exe"}
          disabled={disabled}
          spellCheck={false}
          data-java-path="1"
        />
        <button type="button" disabled={disabled || busy} onClick={onDetect}>
          <Icon name="search" size={15} />
          {t("Detect")}
        </button>
      </div>
      <div className="pathrow pathactions">
        <button type="button" className="primary" disabled={disabled || busy} onClick={onSave}>
          {t("Save")}
        </button>
        {value.trim() ? (
          <button type="button" disabled={disabled || busy} onClick={onClear}>
            {t("Clear")}
          </button>
        ) : null}
        <span className="grow" />
        {checking && !check ? (
          <span className="muted small">{t("Checking…")}</span>
        ) : check ? (
          check.valid ? (
            <span className="pill good" title={title} data-java-valid="1">
              <Icon name="check" size={14} />
              {t("Valid")}
              {check.version ? ` ${check.version}` : ""}
            </span>
          ) : (
            <span className="pill bad" title={title} data-java-valid="0">
              <Icon name="x" size={14} />
              {t("Invalid")}
            </span>
          )
        ) : null}
      </div>
    </div>
  );
}

export function JavaFlagsEditor({
  value,
  onChange,
  onSave,
  onClear,
  onUseDefaults,
  onUseAikar,
  disabled,
  busy,
  usingDefault,
  note,
}: {
  value: string;
  onChange: (v: string) => void;
  onSave: () => void;
  onClear: () => void;
  onUseDefaults?: () => void;
  onUseAikar: () => void;
  disabled?: boolean;
  busy?: boolean;
  usingDefault?: boolean;
  note?: string;
}) {
  const { t } = useI18n();
  return (
    <div className="flagsblock">
      {usingDefault && note ? (
        <div className="note" style={{ margin: "0 0 10px", padding: "9px 12px" }}>
          <span className="small muted">{note}</span>
        </div>
      ) : null}
      <textarea
        className="jvmflags"
        rows={4}
        spellCheck={false}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
        placeholder={t("(no extra flags)")}
        data-jvm-flags="1"
      />
      <div className="row" style={{ marginTop: 8 }}>
        <button type="button" className="primary" disabled={disabled || busy} onClick={onSave}>
          {t("Save flags")}
        </button>
        <button type="button" disabled={disabled} onClick={onUseAikar}>
          {t("Use Aikar's flags")}
        </button>
        {onUseDefaults && !usingDefault ? (
          <button type="button" disabled={disabled || busy} onClick={onUseDefaults}>
            {t("Use app defaults")}
          </button>
        ) : null}
        {onUseDefaults && usingDefault ? null : (
          <button type="button" disabled={disabled || busy} onClick={onClear}>
            {t("Clear")}
          </button>
        )}
        <span className="grow" />
      </div>
      <p className="muted small" style={{ margin: "8px 0 0" }}>
        {t(
          "Aikar's flags are a widely used preset for Paper servers that reduces lag spikes with the G1 garbage collector.",
        )}
      </p>
    </div>
  );
}

export async function detectJava(): Promise<JavaDetectResult> {
  return api.post<JavaDetectResult>("java/detect");
}
