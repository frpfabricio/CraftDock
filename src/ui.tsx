import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { Icon, type IconName } from "./icons";
import { useI18n } from "./i18n";

/* ---------- toast (always above modals) ---------- */

type ToastFn = (msg: string, err?: boolean) => void;
const ToastCtx = createContext<ToastFn>(() => {});
export const useToast = () => useContext(ToastCtx);

export function ToastProvider({ children }: { children: ReactNode }) {
  const [t, setT] = useState<{ msg: string; err: boolean; id: number } | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const toast = useCallback<ToastFn>((msg, err = false) => {
    setT({ msg, err, id: Date.now() + Math.random() });
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setT(null), err ? 7000 : 3500);
  }, []);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return (
    <ToastCtx.Provider value={toast}>
      {children}
      {t && (
        <div key={t.id} className={"toast" + (t.err ? " err" : "")} role="status">
          {t.msg}
        </div>
      )}
    </ToastCtx.Provider>
  );
}

/* ---------- modal stack + base modal ---------- */

const modalStack: symbol[] = [];

export function Modal({
  className = "",
  onClose,
  closeOnBackdrop = true,
  top = false,
  children,
}: {
  className?: string;
  onClose: () => void;
  closeOnBackdrop?: boolean;
  top?: boolean;
  children: ReactNode;
}) {
  const idRef = useRef<symbol>(Symbol("modal"));
  const id = idRef.current;
  useEffect(() => {
    modalStack.push(id);
    return () => {
      const i = modalStack.indexOf(id);
      if (i >= 0) modalStack.splice(i, 1);
    };
  }, [id]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && modalStack[modalStack.length - 1] === id) {
        e.preventDefault();
        onClose();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [id, onClose]);
  return (
    <div
      className={"overlay" + (top ? " top" : "")}
      onMouseDown={(e) => {
        if (closeOnBackdrop && e.target === e.currentTarget) onClose();
      }}
    >
      <div className={"modal " + className} role="dialog" aria-modal="true">
        {children}
      </div>
    </div>
  );
}

/* ---------- confirm / prompt dialog ---------- */

export interface AskOpts {
  input?: boolean;
  placeholder?: string;
  value?: string;
  okText?: string;
  cancelText?: string;
  danger?: boolean;
}
type AskFn = (msg: string, opts?: AskOpts) => Promise<any>;

const AskCtx = createContext<AskFn>(async () => false);
export const useAsk = () => useContext(AskCtx);

export function DialogProvider({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  const [dlg, setDlg] = useState<{ msg: string; opts: AskOpts; resolve: (v: any) => void } | null>(null);
  const [val, setVal] = useState("");
  const dlgRef = useRef(dlg);
  dlgRef.current = dlg;

  const ask = useCallback<AskFn>((msg, opts = {}) => {
    return new Promise((resolve) => {
      setVal(opts.value ?? "");
      setDlg({ msg, opts, resolve });
    });
  }, []);

  const finish = useCallback((value: any) => {
    const d = dlgRef.current;
    setDlg(null);
    d?.resolve(value);
  }, []);

  const cancel = useCallback(() => {
    const d = dlgRef.current;
    finish(d?.opts.input ? null : false);
  }, [finish]);

  return (
    <AskCtx.Provider value={ask}>
      {children}
      {dlg && (
        <Modal top className="ask" onClose={cancel}>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              finish(dlg.opts.input ? val : true);
            }}
          >
            <p>{dlg.msg}</p>
            {dlg.opts.input && (
              <input
                autoFocus
                value={val}
                placeholder={dlg.opts.placeholder || ""}
                onChange={(e) => setVal(e.target.value)}
              />
            )}
            <div className="row" style={{ justifyContent: "flex-end" }}>
              <button type="button" onClick={cancel}>
                {dlg.opts.cancelText || t("Cancel")}
              </button>
              <button type="submit" className={dlg.opts.danger ? "stop" : "primary"} autoFocus={!dlg.opts.input}>
                {dlg.opts.okText || t("OK")}
              </button>
            </div>
          </form>
        </Modal>
      )}
    </AskCtx.Provider>
  );
}

/* ---------- async action helper with toast ---------- */

export function useRun() {
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const run = useCallback(
    async <T,>(fn: () => Promise<T>, okMsg?: string | ((r: T) => string)): Promise<T | undefined> => {
      setBusy(true);
      try {
        const r = await fn();
        if (okMsg) toast(typeof okMsg === "function" ? okMsg(r) : okMsg);
        return r;
      } catch (e: any) {
        toast(e?.message ?? String(e), true);
        return undefined;
      } finally {
        setBusy(false);
      }
    },
    [toast],
  );
  return { busy, run };
}

/* ---------- popover menu ---------- */

export interface MenuItem {
  label: string;
  icon?: IconName;
  danger?: boolean;
  disabled?: boolean;
  onClick: () => void;
}

export function MenuButton({
  items,
  icon = "dots",
  size = 18,
  title,
  className = "ghost",
  disabled,
  label,
}: {
  items: MenuItem[];
  icon?: IconName;
  size?: number;
  title?: string;
  className?: string;
  disabled?: boolean;
  label?: string;
}) {
  const { t } = useI18n();
  const btnRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);

  useLayoutEffect(() => {
    if (!rect || !menuRef.current) return;
    const m = menuRef.current;
    const w = m.offsetWidth;
    const h = m.offsetHeight;
    setPos({
      top: Math.min(rect.bottom + 4, window.innerHeight - h - 8),
      left: Math.max(8, Math.min(rect.right - w, window.innerWidth - w - 8)),
    });
  }, [rect]);

  useEffect(() => {
    if (!rect) return;
    const close = (e: Event) => {
      if (e.type === "mousedown" && e.target instanceof Node) {
        if (menuRef.current?.contains(e.target) || btnRef.current?.contains(e.target)) return;
      }
      setRect(null);
      setPos(null);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setRect(null);
        setPos(null);
      }
    };
    const t = window.setTimeout(() => {
      document.addEventListener("mousedown", close);
      document.addEventListener("scroll", close, true);
    }, 0);
    document.addEventListener("keydown", key);
    window.addEventListener("resize", close);
    return () => {
      window.clearTimeout(t);
      document.removeEventListener("mousedown", close);
      document.removeEventListener("scroll", close, true);
      document.removeEventListener("keydown", key);
      window.removeEventListener("resize", close);
    };
  }, [rect]);

  const close = () => {
    setRect(null);
    setPos(null);
  };

  return (
    <>
      <button
        ref={btnRef}
        type="button"
        className={className}
        title={title ?? t("More")}
        disabled={disabled}
        onClick={(e) => {
          if (rect) {
            close();
            return;
          }
          setPos(null);
          setRect(e.currentTarget.getBoundingClientRect());
        }}
      >
        <Icon name={icon} size={size} />
        {label ? <span>{label}</span> : null}
      </button>
      {rect &&
        createPortal(
          <div
            className="menu"
            ref={menuRef}
            style={pos ? { top: pos.top, left: pos.left } : { top: -9999, left: -9999 }}
          >
            {items.map((it, i) => (
              <button
                key={i}
                type="button"
                className={"mi" + (it.danger ? " danger" : "")}
                disabled={it.disabled}
                onClick={() => {
                  close();
                  it.onClick();
                }}
              >
                {it.icon ? <Icon name={it.icon} size={16} /> : null}
                {it.label}
              </button>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}

/* ---------- shared bits ---------- */

export function Toggle({
  checked,
  disabled,
  onChange,
  title,
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: (v: boolean) => void;
  title?: string;
}) {
  return (
    <label className="sw" title={title}>
      <input type="checkbox" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
      <span />
    </label>
  );
}

export function SRow({ label, desc, children }: { label: ReactNode; desc?: ReactNode; children?: ReactNode }) {
  return (
    <div className="srow">
      <div className="lbl">
        <b>{label}</b>
        {desc ? <div className="d">{desc}</div> : null}
      </div>
      {children != null ? <div className="ctl">{children}</div> : null}
    </div>
  );
}

export function STitle({ children }: { children: ReactNode }) {
  return <div className="stitle">{children}</div>;
}

export type NavGroups = [string, [string, string, IconName][]][];

export function Nav({
  groups,
  active,
  onPick,
  footer,
}: {
  groups: NavGroups;
  active: string;
  onPick: (key: string) => void;
  footer?: ReactNode;
}) {
  return (
    <nav className="mnav">
      <div className="mnav-groups">
        {groups.map(([g, items]) => (
          <div className="mgroup" key={g}>
            <div className="grp">{g}</div>
            <div className="mitems">
              {items.map(([k, l, ic]) => (
                <button
                  type="button"
                  key={k}
                  className={"item" + (k === active ? " on" : "")}
                  onClick={() => onPick(k)}
                >
                  <Icon name={ic} size={17} />
                  <span>{l}</span>
                </button>
              ))}
            </div>
          </div>
        ))}
      </div>
      {footer ? <div className="mnav-foot">{footer}</div> : null}
    </nav>
  );
}

export function PicIcon({ url, title, cls = "" }: { url?: string; title?: string; cls?: string }) {
  const [err, setErr] = useState(false);
  const ch = (title || "?")[0]?.toUpperCase() || "?";
  if (typeof url === "string" && url.startsWith("https://") && !err) {
    return <img className={"pic " + cls} src={url} alt="" referrerPolicy="no-referrer" onError={() => setErr(true)} />;
  }
  return <div className={"pic " + cls}>{ch}</div>;
}
