import type { TKey } from "./i18n";
import type { ActivityItem } from "./types";

type Translate = (key: TKey, vars?: Record<string, string | number>) => string;

/**
 * Translates the background notices sent by the Rust backend into the UI language.
 * Unknown notices are shown as-is so nothing is ever hidden.
 */
export function localizeNotice(raw: string, t: Translate): string {
  const lowDisk = raw.match(
    /^Low disk space for server "(.+?)": only (\d+) MB free\. Backups and changes may fail\. Free some space on this drive\.$/,
  );
  if (lowDisk) {
    return t(
      'Low disk space for server "{name}": only {mb} MB free. Backups and changes may fail. Free some space on this drive.',
      { name: lowDisk[1], mb: lowDisk[2] },
    );
  }

  const backupCreated = raw.match(/^Automatic backup of "(.+?)" created: (.*)$/);
  if (backupCreated) {
    return t('Automatic backup of "{name}" created: {file}', {
      name: backupCreated[1],
      file: backupCreated[2],
    });
  }

  const backupFailed = raw.match(/^Automatic backup of "(.+?)" failed: (.*)$/);
  if (backupFailed) {
    return t('Automatic backup of "{name}" failed: {error}', {
      name: backupFailed[1],
      error: backupFailed[2],
    });
  }

  const safeModeCrash = raw.match(
    /^Server "(.+?)" stopped unexpectedly in safe mode \((.+)\)\. Plugins\/mods were restored; automatic crash restart was skipped\.$/,
  );
  if (safeModeCrash) {
    return t(
      'Server "{name}" stopped unexpectedly in safe mode ({code}). Plugins/mods were restored; automatic crash restart was skipped.',
      { name: safeModeCrash[1], code: safeModeCrash[2] },
    );
  }

  const safeModeRestoreFailed = raw.match(
    /^Could not restore plugins\/mods after safe mode on "(.+?)": (.*)$/,
  );
  if (safeModeRestoreFailed) {
    return t('Could not restore plugins/mods after safe mode on "{name}": {error}', {
      name: safeModeRestoreFailed[1],
      error: safeModeRestoreFailed[2],
    });
  }

  const ramAlert = raw.match(
    /^Server "(.+?)" is using (\d+) MB of RAM, above the alert limit of (\d+) MB\.$/,
  );
  if (ramAlert) {
    return t('Server "{name}" is using {used} MB of RAM, above the alert limit of {limit} MB.', {
      name: ramAlert[1],
      used: ramAlert[2],
      limit: ramAlert[3],
    });
  }

  return raw;
}

/**
 * Turns an activity timeline entry into a friendly sentence in the UI language.
 * Notices reuse the same translations as the background toast notices.
 */
export function activityText(item: ActivityItem, t: Translate): string {
  const name = item.server || "?";
  const detail = item.detail || "";
  switch (item.kind) {
    case "notice":
      return localizeNotice(item.detail, t);
    case "server_created":
      return detail
        ? t('Server "{name}" created (Minecraft {version}).', { name, version: detail })
        : t('Server "{name}" created.', { name });
    case "server_deleted":
      return t('Server "{name}" deleted (moved to Trash).', { name });
    case "server_duplicated":
      return t('Server "{name}" duplicated from "{source}".', { name, source: detail });
    case "server_started":
      return t('Server "{name}" started.', { name });
    case "server_started_safe":
      return t('Server "{name}" started in safe mode.', { name });
    case "server_stopped":
      return t('Server "{name}" stopped.', { name });
    case "server_restarted":
      return t('Server "{name}" restarted.', { name });
    case "server_downloaded":
      return detail
        ? t('Server file downloaded for "{name}": {detail}', { name, detail })
        : t('Server files downloaded for "{name}".', { name });
    case "version_changed":
      return t('Server "{name}" changed to Minecraft {version}.', { name, version: detail });
    case "backup_created":
      return t('Backup created for "{name}": {file}', { name, file: detail });
    case "backup_auto":
      return t('Automatic backup created for "{name}": {file}', { name, file: detail });
    case "backup_restored":
      return t('Backup restored on "{name}": {file}', { name, file: detail });
    case "content_installed":
      return t('Content installed on "{name}": {title}', { name, title: detail });
    case "content_updated":
      return t('{count} content updates installed on "{name}".', { name, count: detail });
    case "content_removed":
      return t('Content removed from "{name}": {file}', { name, file: detail });
    case "trash_restored":
      return item.server
        ? t('"{item}" restored from Trash on "{name}".', { item: detail, name })
        : t('"{item}" restored from Trash.', { item: detail });
    default:
      return detail || item.kind;
  }
}
