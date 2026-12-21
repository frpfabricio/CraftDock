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

const MODDED_TYPES = new Set(["fabric", "forge", "neoforge", "quilt"]);

export const isModded = (id?: string | null): boolean => MODDED_TYPES.has(id || "paper");

const TYPE_LABELS: Record<string, string> = {
  paper: "Paper",
  purpur: "Purpur",
  fabric: "Fabric",
  forge: "Forge",
  neoforge: "NeoForge",
  quilt: "Quilt",
  vanilla: "Vanilla",
};

const INSTALLER_TYPES = new Set(["fabric", "forge", "neoforge", "quilt"]);

export const typeLabel = (id?: string | null): string => TYPE_LABELS[id || "paper"] || "Paper";

export const DEFAULT_SERVER_TYPES: ServerTypeInfo[] = Object.keys(TYPE_LABELS).map((id) => ({
  id,
  label: TYPE_LABELS[id],
  modded: isModded(id),
  installer: INSTALLER_TYPES.has(id),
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
  ram_alert_mb?: number;
  safe_mode_active?: boolean;
}

export interface JavaMajorInfo {
  path: string;
  installed: boolean;
  version: string | null;
}

export interface JavaInfo {
  system_path: string;
  system_version: string | null;
  managed_path: string;
  managed_version: string | null;
  managed_installed: boolean;
  managed_majors?: Record<string, JavaMajorInfo>;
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

export interface AppConfig {
  java_path: string;
  jvm_flags: string;
  default_ram: number;
  language: string;
  notifications: boolean;
  close_to_tray: boolean;
  discord_presence: boolean;
  /** False when this build has no Discord application ID, so the toggle cannot do anything. */
  discord_presence_available: boolean;
  theme?: "system" | "light" | "dark";
  ui_scale?: number;
}

export interface TrashItem {
  id: string;
  kind: "server" | "world" | "backup";
  server: string;
  name: string;
  is_dir: boolean;
  size: number;
  deleted_at: number;
  date: string;
  expires_at: number;
}

export interface BackupTestResult {
  ok: boolean;
  worlds: number;
  world_names: string[];
  msg: string;
}

export interface ServerIcon {
  exists: boolean;
  data_url: string | null;
}

export interface HealthIssue {
  severity: "error" | "warning";
  kind: string;
  file: string;
  message: string;
}

export interface ModHealth {
  ok: boolean;
  errors: number;
  warnings: number;
  checked: number;
  disabled: number;
  invalid: string[];
  issues: HealthIssue[];
  folder: string;
  modded: boolean;
}

export interface Diagnosis {
  available: boolean;
  kind?: string;
  title?: string;
  summary?: string;
  advice?: string;
  details?: string[];
  culprit?: string;
  exit_code?: number;
  ready?: boolean;
  mc_version?: string;
  server_type?: string;
  required_java?: number;
  log_found?: boolean;
  report_file?: string | null;
  has_report?: boolean;
}

export interface UpdateCheck {
  server_type: string;
  label: string;
  mc_version: string;
  current: string | null;
  latest: string;
  installed: boolean;
  update_available: boolean;
  up_to_date: boolean;
  note: string;
}

export interface UpdateInstallResult {
  ok: boolean;
  msg: string;
  backup: string;
}

export interface MrpackResult {
  ok: boolean;
  file: string;
  path: string;
  name: string;
  modrinth: number;
  overrides: number;
  total: number;
  warning?: string;
  loader_missing?: boolean;
}

export interface PlayerStat {
  uuid: string;
  name: string;
  online: boolean;
  play_time_ticks: number;
  play_time_secs: number;
  play_time_hours: number;
  deaths: number;
  mob_kills: number;
  player_kills: number;
  last_seen: number | null;
}

export interface PlayerStats {
  available: boolean;
  world: string;
  players: PlayerStat[];
  total_play_time_secs: number;
}

export interface DashboardServer {
  name: string;
  status: ServerStatus;
  mc_version: string;
  server_type: string;
  label: string;
  ram: number;
  port: number;
  has_icon: boolean;
  eula?: boolean;
  has_jar?: boolean;
  auto_backup_mins?: number;
  worlds_count?: number;
  stats: ServerStats;
  last_backup: BackupEntry | null;
  backups_count: number;
  diagnosis: { available: boolean; kind?: string; title?: string };
  auto_restart_crash: boolean;
  scheduled: boolean;
}

export interface ActivityItem {
  id?: string;
  ts: number;
  kind: string;
  server: string;
  detail: string;
}

export interface DashboardInfo {
  servers: DashboardServer[];
  totals: {
    servers: number;
    running: number;
    players_online: number;
    ram_mb: number;
    backups: number;
  };
  generated_at: number;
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
  pinned?: boolean;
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
  pinned?: boolean;
}

export type ReleaseChannel = "release" | "beta" | "alpha";

export interface PluginVersion {
  id: string;
  version: string;
  name: string;
  type: ReleaseChannel;
  channel?: string;
  date: string;
  downloads: number;
  filename: string;
}

export interface DependencyPreview {
  project_id: string;
  version_id: string;
  version: string;
  title: string;
  installed: boolean;
  installed_version: string;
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

export interface WorldDetails extends WorldEntry {
  total_size: number;
  difficulty: string;
  hardcore: boolean;
  gamerules: Record<string, string>;
  has_nether: boolean;
  has_end: boolean;
  nether_size: number;
  end_size: number;
  readable: boolean;
}

export interface PackItem {
  name: string;
  enabled: boolean;
  size: number;
  modified: number;
  sha1?: string;
}

export interface ResourcePackConfig {
  url: string;
  sha1: string;
  prompt: string;
  require: boolean;
}

export interface PacksInfo {
  world: string;
  datapacks: PackItem[];
  resourcepacks: PackItem[];
  datapacks_folder: string;
  resourcepacks_folder: string;
  resourcepack_config: ResourcePackConfig;
}

export interface HistorySample {
  t: number;
  cpu: number;
  mem_mb: number;
  players: number;
}

export interface HistoryInfo {
  range: "day" | "week";
  now: number;
  samples: HistorySample[];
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
