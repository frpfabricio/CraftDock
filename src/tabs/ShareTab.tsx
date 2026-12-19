import { useEffect, useRef, useState } from "react";
import { writeText as clipboardWrite } from "@tauri-apps/plugin-clipboard-manager";
import { api } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { MrpackResult, ServerMeta, ShareInfo } from "../types";
import { isModded } from "../types";
import { useRun, useToast } from "../ui";
import { enc } from "../utils";

export function ShareTab({ cur, meta }: { cur: string; meta: ServerMeta }) {
  const toast = useToast();
  const { t } = useI18n();
  const { run } = useRun();
  const U = (p: string) => `servers/${enc(cur)}/${p}`;
  const [d, setD] = useState<ShareInfo | null>(null);
  const [publicIp, setPublicIp] = useState<string | null>(null);
  const [mrpack, setMrpack] = useState<MrpackResult | null>(null);
  const [packing, setPacking] = useState(false);
  const aliveRef = useRef(true);
  const modded = isModded(meta.server_type);

  const exportPack = async () => {
    setPacking(true);
    try {
      const r = await api.post<MrpackResult>(U("mrpack"));
      setMrpack(r);
      toast(r.warning ? t("Package saved with warnings: {file}", { file: r.file }) : t("Package saved: {file}", { file: r.file }));
    } catch (e: any) {
      toast(e.message, true);
    } finally {
      setPacking(false);
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    api
      .get<ShareInfo>(U("share"))
      .then((r) => {
        if (aliveRef.current) setD(r);
      })
      .catch((e) => {
        if (aliveRef.current) toast(e.message, true);
      });
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const copyText = async (val: string) => {
    const okMsg = t("Copied: {t}", { t: val });
    // Native clipboard first: it works regardless of window focus and WebView2 quirks.
    try {
      await clipboardWrite(val);
      toast(okMsg);
      return;
    } catch {
      /* fall back to the WebView clipboard APIs below */
    }
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(val);
        toast(okMsg);
        return;
      }
    } catch {
      /* fall back to the legacy copy path below */
    }
    try {
      const ta = document.createElement("textarea");
      ta.value = val;
      ta.setAttribute("readonly", "");
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      ta.style.pointerEvents = "none";
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand("copy");
      ta.remove();
      if (ok) {
        toast(okMsg);
        return;
      }
    } catch {
      /* fall through to the error toast */
    }
    toast(t("Could not copy. Select the text and copy it manually."), true);
  };

  const findPublicIp = async () => {
    const r = await run(() => api.post<{ ip: string }>(U("share/public-ip")));
    if (r) setPublicIp(r.ip);
  };

  if (!d) return null;

  const addr = (host: string) => (d.port === 25565 ? host : `${host}:${d.port}`);
  const row = (label: string, a: string) => (
    <div className="copyrow" key={label + a}>
      <span className="small muted" style={{ minWidth: 210 }}>
        {label}
      </span>
      <code>{a}</code>
      <button className="ghost" title={t("Copy")} onClick={() => copyText(a)}>
        <Icon name="copy" size={16} />
      </button>
    </div>
  );

  return (
    <>
      <div className="note">
        <h2>{t("Join this server")}</h2>
        {row(t("On this computer"), addr("localhost"))}
        {d.ips.map((ip) => row(t("On the same network (Wi-Fi/LAN)"), addr(ip)))}
        {publicIp && row(t("Over the internet (port forwarded)"), addr(publicIp))}
        <button style={{ marginTop: 8 }} onClick={findPublicIp}>
          <Icon name="globe" size={16} />
          {t("Find my public IP")}
        </button>
      </div>
      {modded && (
        <div className="note">
          <h2>{t("Play with friends (same mods)")}</h2>
          <p className="small">
            {t(
              "Export your mods as a .mrpack file. Your friends can import it in the Modrinth App or Prism Launcher to get the same mods with one click.",
            )}
          </p>
          <button disabled={packing} onClick={exportPack}>
            <Icon name="download" size={16} />
            {packing ? t("Creating package…") : t("Export mods package (.mrpack)")}
          </button>
          {mrpack && (
            <div style={{ marginTop: 10 }}>
              <p className="small" style={{ margin: "0 0 4px" }}>
                <b>{mrpack.file}</b>
              </p>
              <p className="small muted" style={{ margin: "0 0 4px" }}>
                {t("Mods from Modrinth: {m} · Extra files included: {o} · Saved in {path}", {
                  m: mrpack.modrinth,
                  o: mrpack.overrides,
                  path: mrpack.path,
                })}
              </p>
              {mrpack.warning ? (
                <p className="small" style={{ color: "var(--warn)", margin: "4px 0" }}>
                  {mrpack.warning}
                </p>
              ) : null}
              {mrpack.loader_missing ? (
                <p className="small" style={{ color: "var(--warn)", margin: "4px 0" }}>
                  {t(
                    "The loader version was not detected; your friends may need to choose it when importing.",
                  )}
                </p>
              ) : null}
            </div>
          )}
        </div>
      )}
      <div className="note">
        <h2>{t("How to play with friends")}</h2>
        <p className="small">
          {t('• On the same network: they use the "same network" address above, in Multiplayer → Direct Connection.')}
        </p>
        <p className="small">
          {t(
            "• From outside your home: you need to forward TCP port {port} on your router to this computer, and they use your public IP. Some internet providers do not allow this; tunnel services are an alternative.",
            { port: d.port },
          )}
        </p>
        <p className="small">
          {d.online_mode
            ? t("• Online mode is on: only players with a legitimate Minecraft account can join.")
            : t("• Online mode is off: anyone with the address can join. Consider turning on the whitelist in Settings.")}
        </p>
      </div>
    </>
  );
}
