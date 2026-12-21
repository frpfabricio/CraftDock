import type { TKey } from "./i18n";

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
