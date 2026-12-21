import { useMemo, useState } from "react";
import { Icon, type IconName } from "./icons";
import { useI18n } from "./i18n";
import { activityText } from "./notices";
import type { ActivityItem } from "./types";
import { Modal, useAsk } from "./ui";
import { timeAgo } from "./utils";

type Filter = "all" | "notices" | "activity";

function iconFor(kind: string): { icon: IconName; tone: string } {
  if (kind === "notice") return { icon: "alert", tone: "warn" };
  if (kind.startsWith("backup")) return { icon: "download", tone: "accent" };
  if (kind.startsWith("content")) return { icon: "box", tone: "accent" };
  if (kind === "server_started" || kind === "server_started_safe" || kind === "server_restarted")
    return { icon: "play", tone: "good" };
  if (kind === "server_stopped") return { icon: "stop", tone: "muted" };
  if (kind === "server_deleted") return { icon: "trash", tone: "danger" };
  if (kind === "server_created") return { icon: "plus", tone: "good" };
  if (kind === "server_duplicated") return { icon: "copy", tone: "accent" };
  if (kind === "server_downloaded" || kind === "version_changed")
    return { icon: "download", tone: "accent" };
  if (kind === "trash_restored") return { icon: "refresh", tone: "good" };
  return { icon: "clock", tone: "muted" };
}

export function ActivityCenter({
  items,
  onClose,
  onOpenServer,
  onClear,
}: {
  items: ActivityItem[];
  onClose: () => void;
  onOpenServer: (name: string) => void;
  onClear: () => Promise<void>;
}) {
  const { t } = useI18n();
  const ask = useAsk();
  const [filter, setFilter] = useState<Filter>("all");
  const [clearing, setClearing] = useState(false);

  const filtered = useMemo(() => {
    if (filter === "notices") return items.filter((i) => i.kind === "notice");
    if (filter === "activity") return items.filter((i) => i.kind !== "notice");
    return items;
  }, [items, filter]);

  const notices = items.filter((i) => i.kind === "notice").length;

  const clear = async () => {
    if (
      !(await ask(
        t("Clear the whole notifications and activity history? This cannot be undone."),
        { danger: true, okText: t("Clear history") },
      ))
    )
      return;
    setClearing(true);
    try {
      await onClear();
    } catch {
      /* the parent shows the error toast */
    } finally {
      setClearing(false);
    }
  };

  return (
    <Modal className="activity-modal" onClose={onClose}>
      <div className="mh activity-head">
        <span className="mh-badge">
          <Icon name="bell" size={20} />
        </span>
        <div style={{ flex: 1, minWidth: 0 }}>
          <h3>{t("Notifications and activity")}</h3>
          <p className="muted small" style={{ margin: "2px 0 0" }}>
            {t("Notices from CraftDock and a simple timeline of what happened on your servers.")}
          </p>
        </div>
        <button className="icon-btn" title={t("Close")} onClick={onClose}>
          <Icon name="x" size={20} />
        </button>
      </div>

      <div className="activity-toolbar">
        <div className="seg activity-tabs">
          <button type="button" className={filter === "all" ? "on" : ""} onClick={() => setFilter("all")}>
            {t("All")} <span className="count">{items.length}</span>
          </button>
          <button
            type="button"
            className={filter === "notices" ? "on" : ""}
            onClick={() => setFilter("notices")}
          >
            {t("Notices")} <span className="count">{notices}</span>
          </button>
          <button
            type="button"
            className={filter === "activity" ? "on" : ""}
            onClick={() => setFilter("activity")}
          >
            {t("Activity")} <span className="count">{items.length - notices}</span>
          </button>
        </div>
      </div>

      <div className="activity-body">
        {filtered.length ? (
          <div className="activity-list">
            {filtered.map((item, idx) => {
              const meta = iconFor(item.kind);
              return (
                <div className={"act-item" + (item.kind === "notice" ? " is-notice" : "")} key={item.id || idx}>
                  <span className={"act-ico " + meta.tone}>
                    <Icon name={meta.icon} size={16} />
                  </span>
                  <div className="act-main">
                    <span className="act-text">{activityText(item, t)}</span>
                    <span className="act-meta small muted">
                      <span>{timeAgo(new Date(item.ts * 1000).toISOString())}</span>
                      {item.server ? (
                        <>
                          <span className="sep">·</span>
                          <button
                            type="button"
                            className="linkbtn act-server"
                            onClick={() => {
                              onClose();
                              onOpenServer(item.server);
                            }}
                          >
                            {item.server}
                          </button>
                        </>
                      ) : null}
                    </span>
                  </div>
                </div>
              );
            })}
          </div>
        ) : (
          <div className="activity-empty">
            <span className="empty-icon">
              <Icon name="bell" size={26} />
            </span>
            <b>
              {filter === "notices"
                ? t("No notices yet.")
                : filter === "activity"
                  ? t("No activity yet.")
                  : t("Nothing here yet.")}
            </b>
            <span className="muted small">
              {t("When you create a server, make a backup or install content, it shows up here.")}
            </span>
          </div>
        )}
      </div>

      <div className="mfoot activity-foot">
        <span className="muted small">
          {items.length ? t("Showing the last {n} entries.", { n: items.length }) : ""}
        </span>
        <span className="grow" />
        <button type="button" disabled={!items.length || clearing} onClick={clear}>
          <Icon name="trash" size={15} />
          {t("Clear history")}
        </button>
        <button type="button" className="primary" onClick={onClose}>
          {t("Close")}
        </button>
      </div>
    </Modal>
  );
}
