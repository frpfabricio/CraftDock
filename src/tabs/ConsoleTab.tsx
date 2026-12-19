import { useEffect, useReducer, useRef, useState } from "react";
import { writeText as clipboardWrite } from "@tauri-apps/plugin-clipboard-manager";
import { api } from "../api";
import { Icon } from "../icons";
import { useI18n } from "../i18n";
import type { PanelState } from "../state";
import type { LogLine, ServerMeta } from "../types";
import { useRun, useToast } from "../ui";
import { enc } from "../utils";

function pushLog(st: PanelState["logs"], arr: string[], target: LogLine[]) {
  for (const line of arr) {
    const m = line.match(/^\[[^\]]*[\s/]([A-Z]+)\]:/);
    if (m) {
      const L = m[1];
      st.carry = L === "WARN" || L === "WARNING" ? "warn" : L === "ERROR" || L === "FATAL" ? "error" : "info";
    }
    target.push({ t: line, l: st.carry });
  }
  if (target.length > 6000) target.splice(0, target.length - 5000);
}

const COMMANDS = [
  "advancement",
  "attribute",
  "ban",
  "ban-ip",
  "banlist",
  "bossbar",
  "clear",
  "data",
  "datapack",
  "deop",
  "difficulty",
  "effect",
  "enchant",
  "execute",
  "experience",
  "fill",
  "function",
  "gamemode",
  "gamerule",
  "give",
  "help",
  "kick",
  "kill",
  "list",
  "locate",
  "loot",
  "me",
  "msg",
  "op",
  "pardon",
  "pardon-ip",
  "particle",
  "plugins",
  "playsound",
  "recipe",
  "reload",
  "save-all",
  "save-off",
  "save-on",
  "say",
  "schedule",
  "scoreboard",
  "seed",
  "setblock",
  "setworldspawn",
  "spawnpoint",
  "spectate",
  "spreadplayers",
  "stop",
  "summon",
  "tag",
  "team",
  "tell",
  "tellraw",
  "time",
  "title",
  "tps",
  "tp",
  "trigger",
  "version",
  "weather",
  "whitelist",
  "worldborder",
  "xp",
];

const ARG_SUGGEST: Record<string, string[]> = {
  whitelist: ["add", "remove", "list", "on", "off"],
  gamemode: ["survival", "creative", "adventure", "spectator"],
  difficulty: ["peaceful", "easy", "normal", "hard"],
  weather: ["clear", "rain", "thunder"],
  time: ["set", "add", "query"],
  gamerule: ["keepInventory", "doDaylightCycle", "doWeatherCycle", "doFireTick", "mobGriefing", "naturalRegeneration"],
  save: [],
};

const PLAYER_CMDS = new Set([
  "op",
  "deop",
  "kick",
  "ban",
  "pardon",
  "ban-ip",
  "pardon-ip",
  "msg",
  "tell",
  "tp",
  "give",
  "clear",
  "kill",
  "gamemode",
  "experience",
  "xp",
  "effect",
  "enchant",
  "spectate",
  "tag",
  "trigger",
  "playsound",
  "whitelist",
]);

export function ConsoleTab({
  cur,
  meta,
  S,
}: {
  cur: string;
  meta: ServerMeta;
  S: { current: PanelState };
}) {
  const toast = useToast();
  const { run } = useRun();
  const { t } = useI18n();
  const st = S.current.logs;
  const running = meta.status !== "stopped";
  const U = (p: string) => `servers/${enc(cur)}/${p}`;

  const [, bump] = useReducer((x: number) => x + 1, 0);
  const [cmd, setCmd] = useState("");
  const [fileList, setFileList] = useState<string[]>([]);
  const viewRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);
  const aliveRef = useRef(true);
  const playersRef = useRef<string[]>([]);
  const histIdx = useRef<number | null>(null);
  const draftRef = useRef("");

  const loadFiles = async () => {
    try {
      const r = await api.get<{ files: string[] }>(U("logs/files"));
      if (aliveRef.current) setFileList(r.files || []);
    } catch {
      /* ignore */
    }
  };

  useEffect(() => {
    aliveRef.current = true;
    let cancelled = false;
    let timer = 0;
    let tick = 0;

    loadFiles();

    const poll = async () => {
      if (cancelled) return;
      if (!document.hidden) {
        try {
          const r = await api.get<{ lines: string[]; next: number }>(U("log"), { since: st.next });
          if (cancelled) return;
          if (r.next < st.next) {
            // server restarted: start a fresh console
            st.lines = [];
            st.next = 0;
            st.carry = "info";
            if (st.file === "live") bump();
          } else {
            st.next = r.next;
            if (r.lines && r.lines.length) {
              pushLog(st, r.lines, st.lines);
              if (st.file === "live") bump();
            }
          }
        } catch {
          /* ignore polling errors like the original */
        }
        // Online player names for command autocomplete (every ~5 seconds).
        if (tick++ % 5 === 0) {
          try {
            const p = await api.get<{ online?: string[] }>(U("players"));
            if (!cancelled) playersRef.current = p.online || [];
          } catch {
            /* ignore */
          }
        }
      }
      if (!cancelled) timer = window.setTimeout(poll, document.hidden ? 4000 : 1000);
    };
    poll();

    return () => {
      cancelled = true;
      aliveRef.current = false;
      window.clearTimeout(timer);
    };
  }, []);

  const src = st.file === "live" ? st.lines : st.fileLines;
  const ql = st.q.toLowerCase();
  const shown = src
    .filter((x) => (st.lvl === "all" || x.l === st.lvl) && (!ql || x.t.toLowerCase().includes(ql)))
    .slice(-2500);

  useEffect(() => {
    const v = viewRef.current;
    if (v && stickRef.current) v.scrollTop = v.scrollHeight;
  });

  const onFileChange = async (picked: string) => {
    st.file = picked;
    stickRef.current = true;
    if (picked !== "live") {
      try {
        const r = await api.get<{ lines: string[] }>(U("logs/read"), { file: picked });
        if (!aliveRef.current || st.file !== picked) return;
        st.fileLines = [];
        st.carry = "info";
        pushLog(st, r.lines || [], st.fileLines);
      } catch (e: any) {
        if (aliveRef.current) toast(e.message, true);
      }
    }
    bump();
  };

  const send = async () => {
    const c = cmd.trim();
    if (!c) return;
    if (st.hist[st.hist.length - 1] !== c) {
      st.hist.push(c);
      if (st.hist.length > 100) st.hist.splice(0, st.hist.length - 100);
    }
    histIdx.current = null;
    draftRef.current = "";
    setCmd("");
    stickRef.current = true;
    await run(() => api.post(U("command"), { cmd: c }));
  };

  /* ---------- history + Tab autocomplete ---------- */

  const complete = () => {
    const raw = cmd;
    const slash = raw.trimStart().startsWith("/") ? "/" : "";
    const body = raw.trim().replace(/^\//, "");
    const trailing = /\s$/.test(body);
    const parts = body.split(/\s+/).filter(Boolean);
    let out = "";
    if (!parts.length || (parts.length === 1 && !trailing)) {
      const prefix = (parts[0] || "").toLowerCase();
      const cands = COMMANDS.filter((c) => c.startsWith(prefix) && c !== prefix);
      if (!cands.length) return;
      out = cands[0] + " ";
    } else {
      const head = parts[0].toLowerCase();
      const argPrefix = trailing ? "" : parts[parts.length - 1].toLowerCase();
      const base = trailing ? parts : parts.slice(0, -1);
      let pool: string[] = [];
      if (head === "whitelist") {
        const argIndex = trailing ? parts.length : parts.length - 1;
        if (argIndex <= 1) pool = ARG_SUGGEST.whitelist;
        else pool = playersRef.current;
      } else if (ARG_SUGGEST[head]) {
        const argIndex = trailing ? parts.length : parts.length - 1;
        if (argIndex <= 1) pool = ARG_SUGGEST[head];
        if ((head === "gamemode" || head === "difficulty") && argIndex >= 2) {
          pool = playersRef.current;
        }
        if (head === "gamerule" && argIndex >= 2) pool = ["true", "false"];
      } else if (PLAYER_CMDS.has(head)) {
        pool = playersRef.current;
      }
      const cands = pool.filter(
        (c) => c.toLowerCase().startsWith(argPrefix) && c.toLowerCase() !== argPrefix,
      );
      if (!cands.length) return;
      out = [...base, cands[0]].join(" ") + " ";
    }
    setCmd(out ? slash + out : "");
    histIdx.current = null;
  };

  const onCmdKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Tab") {
      e.preventDefault();
      complete();
      return;
    }
    if (e.key === "ArrowUp") {
      if (!st.hist.length) return;
      e.preventDefault();
      if (histIdx.current === null) {
        draftRef.current = cmd;
        histIdx.current = st.hist.length - 1;
      } else if (histIdx.current > 0) {
        histIdx.current -= 1;
      }
      setCmd(st.hist[histIdx.current]);
      return;
    }
    if (e.key === "ArrowDown") {
      if (histIdx.current === null) return;
      e.preventDefault();
      if (histIdx.current < st.hist.length - 1) {
        histIdx.current += 1;
        setCmd(st.hist[histIdx.current]);
      } else {
        histIdx.current = null;
        setCmd(draftRef.current);
      }
    }
  };

  /* ---------- clear / copy / save ---------- */

  const clearShown = () => {
    if (st.file === "live") {
      st.lines = [];
    } else {
      st.fileLines = [];
    }
    bump();
  };

  const copyShown = async () => {
    if (!shown.length) {
      toast(t("There is nothing to copy."), true);
      return;
    }
    try {
      await clipboardWrite(shown.map((x) => x.t).join("\n"));
      toast(t("Copied {n} line(s) to the clipboard.", { n: shown.length }));
    } catch (e: any) {
      toast(e?.message || t("Could not copy to the clipboard."), true);
    }
  };

  const saveLog = async () => {
    const text = shown.map((x) => x.t).join("\n");
    if (!text) {
      toast(t("There is nothing to save."), true);
      return;
    }
    const r = await run(
      () => api.post<{ file: string }>(U("logs/save"), { text }),
      (res) => t("Console saved as logs/{file}", { file: res.file }),
    );
    if (r) await loadFiles();
  };

  const levels: [PanelState["logs"]["lvl"], string][] = [
    ["all", t("All")],
    ["error", t("Errors")],
    ["warn", t("Warnings")],
    ["info", t("Info")],
  ];

  return (
    <>
      <div className="row">
        <input
          className="grow"
          placeholder={t("Search the console")}
          value={st.q}
          onChange={(e) => {
            st.q = e.target.value;
            stickRef.current = true;
            bump();
          }}
        />
        <select value={st.file} onChange={(e) => onFileChange(e.target.value)}>
          <option value="live">{t("Live console")}</option>
          {fileList.map((f) => (
            <option key={f} value={f}>
              {f}
            </option>
          ))}
        </select>
        <button title={t("Copy the lines shown below")} onClick={copyShown}>
          <Icon name="copy" size={16} />
          {t("Copy")}
        </button>
        <button title={t("Save the lines shown below as a log file")} onClick={saveLog}>
          <Icon name="download" size={16} />
          {t("Save log")}
        </button>
        <button title={t("Clear the lines shown below (the server console is not affected)")} onClick={clearShown}>
          <Icon name="trash" size={16} />
          {t("Clear")}
        </button>
        <button
          title={t(st.expanded ? "Collapse" : "Expand")}
          onClick={() => {
            st.expanded = !st.expanded;
            bump();
          }}
        >
          <Icon name="expand" size={16} />
          {t(st.expanded ? "Collapse" : "Expand")}
        </button>
      </div>
      <div className="logfilters" style={{ margin: "10px 0" }}>
        <div className="chips">
          {levels.map(([k, l]) => (
            <div
              key={k}
              className={"chipb" + (st.lvl === k ? " on" : "")}
              onClick={() => {
                st.lvl = k;
                stickRef.current = true;
                bump();
              }}
            >
              {l}
            </div>
          ))}
        </div>
      </div>
      <div
        className={"logview" + (st.expanded ? " big" : "")}
        ref={viewRef}
        onScroll={(e) => {
          const v = e.currentTarget;
          stickRef.current = v.scrollTop + v.clientHeight >= v.scrollHeight - 40;
        }}
      >
        {shown.map((x, i) => (
          <div key={i} className={"ln " + x.l}>
            {x.t}
          </div>
        ))}
      </div>
      {st.file === "live" && (
        <div className="row" style={{ marginTop: 8 }}>
          <input
            className="grow"
            placeholder={t("Command (e.g. op YourName) — ↑ history, Tab to complete")}
            value={cmd}
            onChange={(e) => {
              setCmd(e.target.value);
              histIdx.current = null;
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") send();
              else onCmdKey(e);
            }}
          />
          <button disabled={!running} onClick={send}>
            {t("Send")}
          </button>
        </div>
      )}
    </>
  );
}
