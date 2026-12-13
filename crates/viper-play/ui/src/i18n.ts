// The launcher's translations.
//
// Catalogs: `crates/viper-play/i18n/<code>/<namespace>.json`, flat keys prefixed with the namespace
// file's name ("play.button" lives in play.json), English (`en`) the source. A value is a string
// with `{name}` placeholders, or for a plural an object with one string per CLDR category
// (`{"one": "{count} mod", "other": "{count} mods"}`), picked with Intl.PluralRules.
// A key missing in a language falls back to English, then to the key itself. The language list
// (`i18n/languages.json`) is the same as `viper_rt::lang::LANGUAGES` (a Rust test checks it).
//
// The Rust side holds the setting (`language` in the launcher's state; "auto" or a code) and the
// language it detected from Windows; it writes the resolved code to `[viper] language` in the
// game's viper.toml so the in-game menus follow.

import { Fragment, createElement, type ReactNode } from "react";

export type Language = {
  code: string;
  english: string;
  native: string;
  rtl: boolean;
  /** VIper's in-game menu font can draw it (otherwise the game shows English). */
  inGame: boolean;
};

type Msg = string | Record<string, string>;
type Catalog = Record<string, Msg>;

let languageFiles: Record<string, Language[]> = {};
try {
  languageFiles = import.meta.glob("../../i18n/languages.json", { eager: true, import: "default" }) as Record<
    string,
    Language[]
  >;
} catch {
  // Non-Vite test runners (e.g. bun test) don't transform import.meta.glob.
}
export const LANGUAGES: Language[] = Object.values(languageFiles)[0] ?? [];

export type GameLanguage = { code: string; native: string; viper: string | null };
let gameLanguageFiles: Record<string, GameLanguage[]> = {};
try {
  gameLanguageFiles = import.meta.glob("../../i18n/game_languages.json", { eager: true, import: "default" }) as Record<
    string,
    GameLanguage[]
  >;
} catch {
  // Non-Vite test runners (e.g. bun test) don't transform import.meta.glob.
}
/** The game's own languages (`[viper] game_language`), with the VIper language each matches. */
export const GAME_LANGUAGES: GameLanguage[] = Object.values(gameLanguageFiles)[0] ?? [];

/** The game language for VIper language `code`, if the game has one. */
export function gameLanguageFor(code: string | null | undefined): GameLanguage | undefined {
  return GAME_LANGUAGES.find((g) => g.viper && g.viper === code);
}

let catalogFiles: Record<string, Catalog> = {};
try {
  catalogFiles = import.meta.glob("../../i18n/*/*.json", { eager: true, import: "default" }) as Record<
    string,
    Catalog
  >;
} catch {
  // Non-Vite test runners (e.g. bun test) don't transform import.meta.glob.
}

const CATALOGS: Record<string, Catalog> = {};
for (const [path, cat] of Object.entries(catalogFiles)) {
  const m = /i18n\/([^/]+)\/[^/]+\.json$/.exec(path);
  if (!m) continue;
  Object.assign((CATALOGS[m[1]] ??= {}), cat);
}

let current = "en";
let plural = new Intl.PluralRules("en");
const listeners = new Set<() => void>();

export function byCode(code: string | null | undefined): Language | undefined {
  if (!code) return undefined;
  const c = code.toLowerCase();
  return LANGUAGES.find((l) => l.code.toLowerCase() === c);
}

/** The supported language for a locale tag (`pt-PT`, `zh-Hant-HK`, `iw`, `en_US`), like `viper_rt::lang::match_locale`. */
export function matchLocale(locale: string | null | undefined): Language | undefined {
  const tag = (locale || "").trim().split(/[.@]/)[0].replace(/_/g, "-");
  if (!tag) return undefined;
  const exact = byCode(tag);
  if (exact) return exact;
  const [primary, ...rest] = tag.split("-");
  const p = primary.toLowerCase();
  const has = (s: string) => rest.some((r) => r.toLowerCase() === s.toLowerCase());
  if (p === "zh") {
    const traditional = has("Hant") || ((has("TW") || has("HK") || has("MO")) && !has("Hans"));
    return byCode(traditional ? "zh-TW" : "zh-CN");
  }
  if (p === "pt") return byCode("pt-BR");
  const alias: Record<string, string> = { iw: "he", in: "id", no: "nb", nn: "nb" };
  return byCode(alias[p] ?? p);
}

/** The browser's preferred supported language (the web preview, or a WebView without a Windows answer). */
export function detectBrowserLanguage(): string {
  const prefs = typeof navigator !== "undefined" ? [...(navigator.languages ?? []), navigator.language] : [];
  for (const p of prefs) {
    const l = matchLocale(p);
    if (l) return l.code;
  }
  return "en";
}

/** The language to show: the player's choice, or with "auto" the detected one. */
export function resolveLanguage(choice: string | null | undefined, detected: string | null | undefined): string {
  if (choice && choice !== "auto") {
    const l = matchLocale(choice);
    if (l) return l.code;
  }
  return matchLocale(detected)?.code ?? detectBrowserLanguage();
}

export function getLanguage(): string {
  return current;
}

export function currentLanguage(): Language {
  return byCode(current) ?? LANGUAGES[0];
}

/** Switches the language (and the page's `lang`/`dir`). */
export function setLanguage(code: string) {
  const l = matchLocale(code) ?? LANGUAGES[0];
  if (!l || l.code === current) {
    applyDocument();
    return;
  }
  current = l.code;
  plural = new Intl.PluralRules(current);
  applyDocument();
  listeners.forEach((f) => f());
}

function applyDocument() {
  if (typeof document === "undefined") return;
  const l = currentLanguage();
  document.documentElement.lang = l?.code ?? "en";
  document.documentElement.dir = l?.rtl ? "rtl" : "ltr";
}

export function onLanguageChange(f: () => void): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

function raw(key: string): Msg | undefined {
  return CATALOGS[current]?.[key] ?? CATALOGS.en?.[key];
}

function fill(text: string, vars?: Record<string, string | number>): string {
  if (!vars) return text;
  return text.replace(/\{(\w+)\}/g, (m, name) => (name in vars ? String(vars[name]) : m));
}

function pick(msg: Msg, count: number): string {
  if (typeof msg === "string") return msg;
  return msg[plural.select(count)] ?? msg.other ?? Object.values(msg)[0] ?? "";
}

/** The text for `key` with `{name}` placeholders filled from `vars`. */
export function t(key: string, vars?: Record<string, string | number>): string {
  const msg = raw(key);
  if (msg === undefined) return key;
  if (typeof msg !== "string") {
    const n = typeof vars?.count === "number" ? vars.count : Number(vars?.count ?? 0);
    return fill(pick(msg, n), vars);
  }
  return fill(msg, vars);
}

/** The plural text for `count` (`{count}` filled in, with `vars`). */
export function tn(key: string, count: number, vars?: Record<string, string | number>): string {
  const msg = raw(key);
  if (msg === undefined) return key;
  const shown = typeof vars?.count === "string" ? vars.count : count.toLocaleString(current);
  return fill(typeof msg === "string" ? msg : pick(msg, count), { ...vars, count: shown });
}

/** Like `t`, but placeholders may be React nodes (links, <strong>, <code>): returns a fragment. */
export function tx(key: string, vars: Record<string, ReactNode>, count?: number): ReactNode {
  const msg = raw(key);
  if (msg === undefined) return key;
  const text = typeof msg === "string" ? msg : pick(msg, count ?? 0);
  const parts: ReactNode[] = [];
  let last = 0;
  const re = /\{(\w+)\}/g;
  let m: RegExpExecArray | null;
  let i = 0;
  while ((m = re.exec(text))) {
    if (m.index > last) parts.push(text.slice(last, m.index));
    const name = m[1];
    const v = name === "count" && count !== undefined && !(name in vars) ? count.toLocaleString(current) : vars[name];
    parts.push(v === undefined ? m[0] : createElement(Fragment, { key: `p${i++}` }, v));
    last = m.index + m[0].length;
  }
  if (last < text.length) parts.push(text.slice(last));
  return createElement(Fragment, null, ...parts);
}

/** Whether the catalog for the current language has `key` (for text that may come from elsewhere). */
export function has(key: string): boolean {
  return raw(key) !== undefined;
}

applyDocument();
