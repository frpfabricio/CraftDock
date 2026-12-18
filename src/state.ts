import type { LogLevel, LogLine, UpdateInfo } from "./types";

export interface PanelState {
  cview: "installed" | "browse";
  content: {
    q: string;
    sort: "name" | "name-desc" | "upd";
    src: "all" | "modrinth" | "hangar" | "manual";
    sel: Set<string>;
    upd: Record<string, UpdateInfo>;
    updAt: number;
    checking?: boolean;
  };
  browse: {
    src: "modrinth" | "hangar";
    q: string;
    sort: string;
    limit: number;
    page: number;
  };
  files: { path: string; q: string };
  logs: {
    lines: LogLine[];
    next: number;
    lvl: "all" | LogLevel;
    q: string;
    expanded: boolean;
    file: string;
    fileLines: LogLine[];
    carry: LogLevel;
    hist: string[];
  };
}

export function freshPanelState(): PanelState {
  return {
    cview: "installed",
    content: { q: "", sort: "name", src: "all", sel: new Set(), upd: {}, updAt: 0 },
    browse: { src: "modrinth", q: "", sort: "relevance", limit: 20, page: 0 },
    files: { path: "", q: "" },
    logs: {
      lines: [],
      next: 0,
      lvl: "all",
      q: "",
      expanded: false,
      file: "live",
      fileLines: [],
      carry: "info",
      hist: [],
    },
  };
}
