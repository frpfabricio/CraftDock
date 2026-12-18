import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { api } from "./api";
import { core } from "./locales/core";
import { settings } from "./locales/settings";
import { content } from "./locales/content";
import { tabs } from "./locales/tabs";
import { setI18n, setLocale } from "./utils";

export type Lang = "en" | "pt-BR";

const PT: Record<string, string> = { ...core, ...settings, ...content, ...tabs };
export type TKey = keyof typeof core | keyof typeof settings | keyof typeof content | keyof typeof tabs;

type TVars = Record<string, string | number>;
type TFn = (key: TKey, vars?: TVars) => string;

function interpolate(s: string, vars?: TVars): string {
  if (!vars) return s;
  return s.replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m));
}

function translate(lang: Lang, key: string, vars?: TVars): string {
  const raw = lang === "pt-BR" ? (PT[key] ?? key) : key;
  return interpolate(raw, vars);
}

export const EN_T: TFn = (key) => key;

const LS_KEY = "craftdock.lang";

function storedLang(): Lang {
  try {
    return localStorage.getItem(LS_KEY) === "pt-BR" ? "pt-BR" : "en";
  } catch {
    return "en";
  }
}

interface I18nValue {
  lang: Lang;
  t: TFn;
  setLang: (lang: Lang) => Promise<void>;
}

const I18nCtx = createContext<I18nValue>({ lang: "en", t: EN_T, setLang: async () => {} });

export function useI18n(): I18nValue {
  return useContext(I18nCtx);
}

export function LangProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>(storedLang);

  const t = useCallback<TFn>((key, vars) => translate(lang, key, vars), [lang]);

  useEffect(() => {
    setI18n(t);
    setLocale(lang);
  }, [t, lang]);

  useEffect(() => {
    document.documentElement.lang = lang;
    document.title = lang === "pt-BR" ? "CraftDock — Gerenciador local de servidores Minecraft" : "CraftDock";
  }, [lang]);

  // The backend config is the source of truth; localStorage is only a fast first paint.
  useEffect(() => {
    let alive = true;
    api
      .get<{ language?: string }>("config")
      .then((r) => {
        if (!alive) return;
        const l: Lang = r.language === "pt-BR" ? "pt-BR" : "en";
        setLangState(l);
        try {
          localStorage.setItem(LS_KEY, l);
        } catch {
          /* ignore */
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const setLang = useCallback(async (l: Lang) => {
    const r = await api.put<{ ok?: boolean; language?: string }>("config", { language: l });
    const actual: Lang = r?.language === "pt-BR" ? "pt-BR" : l;
    setLangState(actual);
    try {
      localStorage.setItem(LS_KEY, actual);
    } catch {
      /* ignore */
    }
  }, []);

  const value = useMemo(() => ({ lang, t, setLang }), [lang, t, setLang]);
  return <I18nCtx.Provider value={value}>{children}</I18nCtx.Provider>;
}
