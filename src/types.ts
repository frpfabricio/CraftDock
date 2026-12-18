export type ServerStatus = "stopped" | "starting" | "ready";

export interface ServerListEntry {
  name: string;
  mc_version: string;
  server_type: string;
  status: ServerStatus;
}

export interface ServerTypeInfo {
  id: string;
  label: string;
  modded: boolean;
  installer: boolean;
}

const MODDED_TYPES = new Set(["fabric", "forge", "neoforge"]);

export const isModded = (id?: string | null): boolean => MODDED_TYPES.has(id || "paper");

const TYPE_LABELS: Record<string, string> = {
  paper: "Paper",
  purpur: "Purpur",
  fabric: "Fabric",
  forge: "Forge",
  neoforge: "NeoForge",
};

export const typeLabel = (id?: string | null): string => TYPE_LABELS[id || "paper"] || "Paper";

export const DEFAULT_SERVER_TYPES: ServerTypeInfo[] = Object.keys(TYPE_LABELS).map((id) => ({
  id,
  label: TYPE_LABELS[id],
  modded: isModded(id),
  installer: isModded(id),
}));

export interface ImportInspect {
  ok: boolean;
  path: string;
  folder: string;
  name: string;
  server_type: string;
  type_label: string;
  mc_version: string;
  has_meta: boolean;
  files: number;
  size: number;
}

export interface ExportResult {
  ok: boolean;
  path: string;
  dir: string;
  size: number;
  skipped: number;
}

export interface ServerMeta {
  name: string;
  mc_version: string;
  server_type: string;
  ram: number;
  port: number;
  online_mode: boolean;
  eula: boolean;
  status: ServerStatus;
  has_jar: boolean;
  folder: string;
  backups_folder: string;
  uptime: number;
  plugins?: Record<string, unknown>;
  orphan_pid?: number | null;
  port_in_use?: boolean;
  auto_backup_mins?: number;
  auto_backup_keep?: number;
  auto_restart_mins?: number;
  auto_restart_time?: string;
  auto_stop_time?: string;
  warn_mins?: number;
  auto_restart_crash?: boolean;
  java_path?: string;
  jvm_flags?: string | null;
}

export interface JavaInfo {
  system_path: string;
  system_version: string | null;
  managed_path: string;
  managed_version: string | null;
  managed_installed: boolean;
  effective_path: string;
  effective_version: string | null;
  custom: string;
  jvm_flags: string;
  default_ram: number;
  system_ram_mb: number;
  aikar_flags: string;
  free: number;
  total: number;
}

export interface JavaCheck {
  valid: boolean;
  path: string;
  version: string | null;
  error?: string | null;
}

export interface JavaDetectResult {
  found: boolean;
  path: string;
  version: string | null;
}

export interface ServerStats {
  running: boolean;
  pid?: number;
  cpu?: number | null;
  mem?: number;
  mem_max?: number;
  tps?: [number, number, number] | null;
  mspt?: number | null;
  uptime?: number;
  players?: number;
}

export interface InstalledPlugin {
  file: string;
  enabled: boolean;
  size: number;
  title: string;
  version: string;
  source: string;
  id: string;
  icon: string;
  author: string;
  url: string;
}

export interface SearchResult {
  source: "modrinth" | "hangar";
  id: string;
  title: string;
  description: string;
  icon: string;
  downloads: number;
  follows: number;
  updated: string;
  author: string;
  tags?: string[];
}

export interface UpdateInfo {
  latest?: string;
  update?: boolean;
  error?: string;
}

export interface FileEntry {
  name: string;
  dir: boolean;
  size: number;
  items: number;
  modified: number;
  text: boolean;
}

export interface WorldEntry {
  name: string;
  size: number;
  modified: number;
}

export interface BackupEntry {
  file: string;
  size: number;
  date: string;
  auto?: boolean;
}

export interface SearchFileResult {
  name: string;
  path: string;
  dir: boolean;
  size: number;
  modified: number;
}

export interface PlayerHistoryEntry {
  name: string;
  uuid: string;
  last_seen: number;
  date: string;
}

export type LogLevel = "info" | "warn" | "error";

export interface LogLine {
  t: string;
  l: LogLevel;
}

export interface BannedPlayer {
  name: string;
  reason: string;
  date: string;
}

export interface PlayersInfo {
  running: boolean;
  ready: boolean;
  online: string[];
  banned: BannedPlayer[];
  ops?: { name: string; level: number }[];
  ip_banned?: { ip: string; reason: string; date: string }[];
}

export interface ShareInfo {
  port: number;
  ips: string[];
  online_mode: boolean;
}
