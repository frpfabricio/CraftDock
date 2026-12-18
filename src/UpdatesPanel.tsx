import { useEffect, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { openUrl } from "./api";
import { Icon } from "./icons";
import { useI18n, type TKey } from "./i18n";
import {
  CHANGELOG_URL,
  EULA_URL,
  ISSUES_URL,
  LATEST_RELEASE_URL,
  LICENSE_URL,
  PRIVACY_URL,
  SECURITY_URL,
  THIRD_PARTY_URL,
} from "./links";
import { SRow, STitle, useToast } from "./ui";

type Phase = "idle" | "checking" | "latest" | "available" | "downloading" | "installing" | "error";

interface Available {
  version: string;
  date?: string;
  body?: string;
}

const STATUS_KEYS: Record<Phase, TKey> = {
  idle: "Check whether a newer version of CraftDock is available.",
  checking: "Checking for updates…",
  latest: "You are using the latest version.",
  available: "A new version is available.",
  downloading: "Downloading the update…",
  installing: "Installing the update… CraftDock may restart.",
  error: "Could not check for updates. Check your internet connection and try again.",
};

export function UpdatesPanel() {
  const { t } = useI18n();
  const toast = useToast();
  const [version, setVersion] = useState("1.0.0");
  const [phase, setPhase] = useState<Phase>("idle");
  const [available, setAvailable] = useState<Available | null>(null);
  const [error, setError] = useState("");
  const [done, setDone] = useState(0);
  const [total, setTotal] = useState(0);
  const updateRef = useRef<Update | null>(null);
  const aliveRef = useRef(true);
  const activeRef = useRef(false);

  useEffect(() => {
    aliveRef.current = true;
    getVersion()
      .then((v) => {
        if (aliveRef.current && v) setVersion(v);
      })
      .catch(() => {});
    return () => {
      aliveRef.current = false;
      const u = updateRef.current;
      updateRef.current = null;
      if (u && !activeRef.current) u.close().catch(() => {});
    };
  }, []);

  const openLink = (url: string) => {
    openUrl(url).catch((e: any) => toast(e?.message ?? String(e), true));
  };

  const dropUpdate = () => {
    const u = updateRef.current;
    updateRef.current = null;
    if (u) u.close().catch(() => {});
  };

  const doCheck = async () => {
    if (phase === "checking" || phase === "downloading" || phase === "installing") return;
    setPhase("checking");
    setError("");
    setAvailable(null);
    dropUpdate();
    try {
      const u = await check({ timeout: 15000 });
      if (!aliveRef.current) {
        if (u) u.close().catch(() => {});
        return;
      }
      if (!u) {
        setPhase("latest");
        return;
      }
      updateRef.current = u;
      setAvailable({ version: u.version, date: u.date, body: u.body });
      setPhase("available");
    } catch (e: any) {
      if (!aliveRef.current) return;
      setError(String(e?.message ?? e ?? ""));
      setPhase("error");
    }
  };

  const doInstall = async () => {
    const u = updateRef.current;
    if (!u) return;
    setError("");
    setDone(0);
    setTotal(0);
    activeRef.current = true;
    setPhase("downloading");
    try {
      await u.downloadAndInstall(
        (ev) => {
          if (!aliveRef.current) return;
          if (ev.event === "Started") {
            setTotal(ev.data.contentLength || 0);
          } else if (ev.event === "Progress") {
            setDone((d) => d + ev.data.chunkLength);
          } else if (ev.event === "Finished") {
            setPhase("installing");
          }
        },
        { timeout: 180000, restartAfterInstall: true },
      );
      // On Windows the installer normally takes over and closes the app before this resolves.
      if (!aliveRef.current) return;
      setPhase("installing");
      updateRef.current = null;
      activeRef.current = false;
      toast(t("Update installed. Restarting CraftDock…"));
      await relaunch();
    } catch (e: any) {
      activeRef.current = false;
      if (!aliveRef.current) return;
      setError(String(e?.message ?? e ?? ""));
      setPhase("error");
    }
  };

  const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;
  const busy = phase === "checking" || phase === "downloading" || phase === "installing";

  return (
    <>
      <STitle>{t("Updates")}</STitle>
      <p className="muted small" style={{ margin: "4px 0 12px" }}>
        {t("CraftDock checks GitHub Releases for a newer version, downloads it and verifies its signature before installing.")}
      </p>

      <SRow label={t("Current version")} desc={t("Installed version of CraftDock.")}>
        <span className="pill good">CraftDock {version}</span>
      </SRow>

      <SRow
        label={t("Check for updates")}
        desc={phase === "error" && error ? t("Could not check for updates. Check your internet connection and try again.") : t(STATUS_KEYS[phase])}
      >
        {phase === "available" ? (
          <button className="primary" onClick={doInstall}>
            <Icon name="download" size={16} />
            {t("Download and install")}
          </button>
        ) : (
          <button disabled={busy} onClick={doCheck}>
            <Icon
              name={phase === "checking" ? "refresh" : "download"}
              size={16}
              className={phase === "checking" ? "spin" : undefined}
            />
            {phase === "checking" ? t("Checking…") : t("Check for updates")}
          </button>
        )}
      </SRow>

      {phase === "available" && available && (
        <div className="updbox">
          <div className="updhead">
            <b>{t("Version {version} is available.", { version: available.version })}</b>
            {available.date && <span className="muted small">{available.date.slice(0, 10)}</span>}
          </div>
          {available.body && available.body.trim() ? (
            <pre className="updnotes">{available.body.trim()}</pre>
          ) : null}
        </div>
      )}

      {(phase === "downloading" || phase === "installing") && (
        <div className="updbox">
          <div className="updhead">
            <b>
              {phase === "installing"
                ? t("Installing the update… CraftDock may restart.")
                : t("Downloading the update…")}
            </b>
            {total > 0 && <span className="muted small">{pct}%</span>}
          </div>
          <div className="updbar" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct}>
            <span style={{ width: (total > 0 ? pct : 30) + "%" }} className={total > 0 ? undefined : "indet"} />
          </div>
        </div>
      )}

      {phase === "error" && error && (
        <div className="updbox bad">
          <pre className="updnotes">{error}</pre>
        </div>
      )}

      {phase === "latest" && (
        <p className="muted small" style={{ margin: "0 0 12px" }}>
          {t("You are using the latest version.")}
        </p>
      )}

      <SRow label={t("Releases")} desc={t("Release notes, older versions, installers and checksums.")}>
        <button onClick={() => openLink(LATEST_RELEASE_URL)}>
          <Icon name="external" size={15} />
          {t("All releases")}
        </button>
      </SRow>
      <SRow label={t("Changelog")} desc={t("What changed in each version of CraftDock.")}>
        <button onClick={() => openLink(CHANGELOG_URL)}>
          <Icon name="external" size={15} />
          {t("View changelog")}
        </button>
      </SRow>

      <h4 className="ssub">{t("Legal and privacy")}</h4>
      <SRow
        label={t("License")}
        desc={t("CraftDock is free and open-source software released under the MIT License.")}
      >
        <button onClick={() => openLink(LICENSE_URL)}>
          <Icon name="external" size={15} />
          {t("View license")}
        </button>
      </SRow>
      <SRow
        label={t("Privacy")}
        desc={t("CraftDock runs locally and has no telemetry. Your servers and settings stay on this PC. Downloads contact the official sources listed in the privacy policy.")}
      >
        <button onClick={() => openLink(PRIVACY_URL)}>
          <Icon name="external" size={15} />
          {t("Privacy policy")}
        </button>
      </SRow>
      <SRow
        label={t("Third-party notices")}
        desc={t("Credits and licenses of the libraries and services CraftDock uses.")}
      >
        <button onClick={() => openLink(THIRD_PARTY_URL)}>
          <Icon name="external" size={15} />
          {t("View notices")}
        </button>
      </SRow>
      <SRow
        label={t("Help and security")}
        desc={t("Report a bug or a security issue without sharing private data publicly.")}
      >
        <button onClick={() => openLink(ISSUES_URL)}>
          <Icon name="external" size={15} />
          {t("Report an issue")}
        </button>
        <button onClick={() => openLink(SECURITY_URL)}>
          <Icon name="external" size={15} />
          {t("Security policy")}
        </button>
      </SRow>

      <div className="legalnote">
        <p>
          <b>{t("Not an official Minecraft product.")}</b>{" "}
          {t("Not approved by or associated with Mojang or Microsoft. Minecraft is a trademark of Mojang Synergies AB.")}
        </p>
        <p>
          {t("CraftDock does not include Minecraft, Java, server software, plugins or mods. When you create a server, CraftDock downloads the files you choose from their official sources, and you are responsible for accepting the Minecraft EULA.")}{" "}
          <button className="linkbtn" onClick={() => openLink(EULA_URL)}>
            {t("Minecraft EULA")} <Icon name="external" size={12} />
          </button>
        </p>
        <p>
          {t("Paper, Purpur, Fabric, Forge, NeoForge, Modrinth, Hangar, Eclipse Temurin and all other names are trademarks of their respective owners.")}
        </p>
      </div>
    </>
  );
}
