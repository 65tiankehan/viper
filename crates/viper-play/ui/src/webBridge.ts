// Browser bridge: runs the launcher UI outside Windows (e.g. on a Mac) against the live
// viper-mods.com, for previewing and for developers managing their mods.
//
// It stands in for the Rust side of `window.ipc`: the marketplace, download counts, My Mods and
// uploads are real; anything that needs the game or the Windows PC (Play, the mods folder,
// shaders, runtimes) only shows a notice. Installs are simulated and remembered in this browser.
// The developer token and the player's account session are kept in this browser's localStorage.
//
// Only loaded by the Vite dev server (`bun run web`); never part of the launcher's built UI.

import { DEMO_STATE, type LauncherState, type StoreModItem } from "./App";

// VITE_VIPER_SITE points it at a local test server (hosting/server.mjs) instead.
const SITE = (import.meta.env.VITE_VIPER_SITE as string | undefined) || "https://viper-mods.com";
const TOKEN_KEY = "viper.devToken";
const ACCOUNT_KEY = "viper.accountSession";
const INSTALLED_KEY = "viper.previewInstalled";
const LANGUAGE_KEY = "viper.language";
const GAME_LANGUAGE_KEY = "viper.gameLanguage";

const store = {
  get(k: string): string | null {
    try {
      return localStorage.getItem(k);
    } catch {
      return null;
    }
  },
  set(k: string, v: string | null) {
    try {
      if (v === null) localStorage.removeItem(k);
      else localStorage.setItem(k, v);
    } catch {
      // private window: nothing is remembered
    }
  },
};

function installedMap(): Record<string, string> {
  try {
    return JSON.parse(store.get(INSTALLED_KEY) || "{}");
  } catch {
    return {};
  }
}

let state: LauncherState = {
  ...DEMO_STATE,
  version: DEMO_STATE.version,
  steps: DEMO_STATE.steps.map((s) => ({ ...s, state: "done" as const })),
  progress: 100,
  status: "Web preview on this computer.\nThe marketplace and My Mods are live; the game itself runs on Windows.",
  updateAvailable: null,
  gameDir: "Web preview",
  storeMods: [],
  installedMods: [],
  devSignedIn: Boolean(store.get(TOKEN_KEY)),
  language: store.get(LANGUAGE_KEY) || "auto",
  gameLanguage: store.get(GAME_LANGUAGE_KEY) || "off",
  detectedLanguage: undefined,
  devAccount: null,
  devError: null,
  devLoading: false,
  devBusy: false,
  devTokenShown: null,
  account: { signedIn: Boolean(store.get(ACCOUNT_KEY)), username: null },
  purchases: { paid: [], owned: [] },
  toast: null,
};

// Files picked through the browser, by the "path" (name) handed to the UI.
const picked = new Map<string, File>();

function push(patch: Partial<LauncherState>) {
  state = { ...state, ...patch };
  (window as unknown as { __VIPER_STATE__: LauncherState }).__VIPER_STATE__ = state;
  if (window.__viperUpdate) {
    window.__viperUpdate(state);
    if (state.toast) state = { ...state, toast: null };
  }
}

const windowsOnly = (what: string) => push({ toast: `${what} runs on the Windows PC. This is the web preview.` });

async function api(method: string, url: string, body?: FormData): Promise<any> {
  const token = store.get(TOKEN_KEY);
  const res = await fetch(url, {
    method,
    headers: token ? { Authorization: `Bearer ${token}` } : {},
    body,
  });
  const json = await res.json().catch(() => ({}));
  if (!res.ok) {
    const msg = json.message || json.error || `HTTP ${res.status}`;
    throw new Error(res.status === 401 ? `unauthorized: ${msg}` : msg);
  }
  return json;
}

async function refreshStore() {
  push({ storeLoading: true });
  try {
    const catalog = await api("GET", `${SITE}/mods.json`);
    const inst = installedMap();
    const mods: StoreModItem[] = (catalog.mods || []).map((m: StoreModItem) => ({
      ...m,
      installed: inst[m.id] ?? null,
      compatible: true,
    }));
    push({ storeMods: mods, storeLoading: false, storeError: null });
  } catch (e) {
    push({ storeLoading: false, storeError: String((e as Error).message || e) });
  }
}

async function refreshDev() {
  if (!store.get(TOKEN_KEY)) return;
  push({ devLoading: true });
  try {
    push({ devAccount: await api("GET", `${SITE}/api/dev/me`), devError: null, devLoading: false });
  } catch (e) {
    push({ devError: String((e as Error).message), devLoading: false });
  }
}

function form(fields: Record<string, string>, files: Record<string, string>): FormData {
  const fd = new FormData();
  for (const [k, v] of Object.entries(fields)) if (v.trim()) fd.set(k, v.trim());
  for (const [k, name] of Object.entries(files)) {
    const f = name ? picked.get(name) : undefined;
    if (f) fd.set(k, f, f.name);
  }
  return fd;
}

function pickFile(target: string) {
  const input = document.createElement("input");
  input.type = "file";
  input.accept =
    target === "suggestion_dll" ? ".dll" : target === "suggestion_ui" ? ".html,.htm" : target.endsWith("thumb") ? "image/*" : "";
  input.onchange = () => {
    const f = input.files?.[0];
    if (!f) return;
    picked.set(f.name, f);
    window.__viperFilePicked?.(target, f.name);
  };
  input.click();
}

// --- Player account & paid mods ----------------------------------------------------------------
// The same viper-mods.com API the launcher's Rust side calls (`account.rs`).

async function accountApi(method: string, path: string, body?: unknown, auth = true): Promise<{ status: number; json: any }> {
  const token = auth ? store.get(ACCOUNT_KEY) : null;
  const headers: Record<string, string> = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const res = await fetch(`${SITE}${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  return { status: res.status, json: await res.json().catch(() => ({})) };
}

const account = (patch: Partial<NonNullable<LauncherState["account"]>>) =>
  push({ account: { signedIn: false, ...state.account, ...patch } });
const purchases = (patch: Partial<NonNullable<LauncherState["purchases"]>>) =>
  push({ purchases: { paid: [], owned: [], ...state.purchases, ...patch } });

function dropSession(toast?: string) {
  store.set(ACCOUNT_KEY, null);
  push({ account: { signedIn: false, username: null }, purchases: { paid: state.purchases?.paid ?? [], owned: [] }, ...(toast ? { toast } : {}) });
}

async function syncAccount() {
  purchases({ loading: true, error: null });
  try {
    const cat = await accountApi("GET", "/api/purchases/catalog", undefined, false);
    if (cat.status !== 200) throw new Error(cat.json.message || cat.json.error || `HTTP ${cat.status}`);
    purchases({ paid: cat.json.mods || [] });
    if (store.get(ACCOUNT_KEY)) {
      const me = await accountApi("GET", "/api/account/me");
      if (me.status === 401 || !me.json.authenticated) {
        dropSession("Your session ended. Sign in again.");
      } else {
        account({ signedIn: true, username: me.json.account?.username ?? null, error: null });
        const mine = await accountApi("GET", "/api/purchases/mine");
        if (mine.status === 401) dropSession("Your session ended. Sign in again.");
        else purchases({ owned: mine.json.owned || [] });
      }
    }
    purchases({ loading: false });
  } catch (e) {
    purchases({ loading: false, error: String((e as Error).message || e) });
  }
}

async function signIn(path: string, body: Record<string, string>) {
  account({ busy: true, error: null });
  try {
    const r = await accountApi("POST", path, { ...body, client: "launcher" }, false);
    if (r.status < 200 || r.status >= 300 || !r.json.token) {
      account({ busy: false, error: r.json.message || r.json.error || `HTTP ${r.status}` });
      return;
    }
    store.set(ACCOUNT_KEY, r.json.token);
    account({ signedIn: true, busy: false, username: r.json.account?.username ?? null, error: null });
    push({ toast: `Signed in as @${r.json.account?.username ?? ""}` });
    await syncAccount();
  } catch (e) {
    account({ busy: false, error: String((e as Error).message || e) });
  }
}

function purchaseLink(url: string, username: string): string {
  const [base, fragment] = url.split("#", 2);
  const sep = !base.includes("?") ? "?" : base.endsWith("?") || base.endsWith("&") ? "" : "&";
  return `${base}${sep}viper_user=${encodeURIComponent(username)}${fragment !== undefined ? `#${fragment}` : ""}`;
}
async function handle(msg: Record<string, any>) {
  switch (msg.type) {
    case "set_game_language":
      store.set(GAME_LANGUAGE_KEY, msg.code === "off" ? null : String(msg.code));
      push({ gameLanguage: String(msg.code || "off") });
      return;
    case "set_language":
      store.set(LANGUAGE_KEY, msg.code === "auto" ? null : String(msg.code));
      push({ language: String(msg.code || "auto") });
      return;
    case "ready":
      push({});
      refreshStore();
      refreshDev();
      syncAccount();
      return;
    case "store_refresh":
      syncAccount();
      return refreshStore();
    case "account_refresh":
    case "purchases_refresh":
      return syncAccount();
    case "account_sign_in":
      return signIn("/api/account/login", { username: String(msg.username || ""), password: String(msg.password || "") });
    case "account_sign_up":
      return signIn("/api/account/signup", {
        username: String(msg.username || ""),
        password: String(msg.password || ""),
        repeatPassword: String(msg.repeat_password || ""),
      });
    case "account_sign_out":
      if (store.get(ACCOUNT_KEY)) accountApi("POST", "/api/account/logout").catch(() => {});
      dropSession("Signed out.");
      return;
    case "buy_mod": {
      const p = state.purchases?.paid.find((x) => x.id === msg.id);
      const user = state.account?.username;
      if (!p) return;
      if (!user) return push({ toast: "Sign in first: the store needs your VIper username." });
      if (!p.purchaseUrl?.startsWith("https://")) return push({ toast: "This mod has no store page yet." });
      window.open(purchaseLink(p.purchaseUrl, user), "_blank", "noopener");
      return;
    }
    case "store_install":
    case "store_remove": {
      const inst = installedMap();
      const m = state.storeMods.find((x) => x.id === msg.id);
      if (msg.type === "store_install" && m) inst[m.id] = m.version;
      else delete inst[msg.id];
      store.set(INSTALLED_KEY, JSON.stringify(inst));
      push({
        storeMods: state.storeMods.map((x) => (x.id === msg.id ? { ...x, installed: inst[x.id] ?? null } : x)),
        toast: `${msg.type === "store_install" ? "Installed" : "Removed"} ${m?.name || msg.id} (preview: nothing is written)`,
      });
      return;
    }
    case "open_url":
      if (/^https?:\/\//i.test(String(msg.url || "").trim())) {
        window.open(msg.url, "_blank", "noopener,noreferrer");
      }
      return;
    case "pick_file":
      return pickFile(msg.target);
    case "dev_refresh":
      return refreshDev();
    case "dev_sign_in": {
      const t = String(msg.token || "").trim();
      if (!/^vpr_[0-9a-f]{64}$/.test(t)) {
        push({ devError: "That is not a VIper developer token (it starts with vpr_)." });
        return;
      }
      store.set(TOKEN_KEY, t);
      push({ devSignedIn: true, devAccount: null, devError: null });
      return refreshDev();
    }
    case "dev_sign_out":
      store.set(TOKEN_KEY, null);
      push({ devSignedIn: false, devAccount: null, devError: null, devTokenShown: null, toast: "Signed out." });
      return;
    case "dev_show_token":
      push({ devTokenShown: msg.show ? store.get(TOKEN_KEY) : null });
      return;
    case "dev_edit":
    case "dev_withdraw":
    case "dev_dismiss_rejected": {
      push({ devBusy: true });
      try {
        if (msg.type === "dev_edit") {
          const fd = form(
            { name: msg.name, description: msg.description, authorName: msg.author_name, source: msg.source ?? "", license: msg.license ?? "" },
            { thumbnail: msg.thumbnail_path }
          );
          // Cleared fields are sent too, so a source or license can be removed.
          fd.set("source", msg.closed_source ? "" : msg.source ?? "");
          fd.set("closedSource", msg.closed_source ? "true" : "false");
          fd.set("license", msg.license ?? "");
          await api("POST", `${SITE}/api/dev/mods/${encodeURIComponent(msg.id)}`, fd);
          push({ toast: `Saved ${msg.name}: live on the marketplace now.` });
        } else if (msg.type === "dev_withdraw") {
          await api("DELETE", `${SITE}/api/dev/suggestions/${encodeURIComponent(msg.id)}`);
          push({ toast: "Upload withdrawn." });
        } else {
          await api("DELETE", `${SITE}/api/dev/rejected/${encodeURIComponent(msg.id)}`);
          push({ toast: "Rejection notice dismissed." });
        }
      } catch (e) {
        push({ devError: String((e as Error).message), toast: String((e as Error).message) });
      }
      push({ devBusy: false });
      refreshDev();
      refreshStore();
      return;
    }
    case "submit_suggestion": {
      push({ suggestionSubmitting: true, suggestionResult: null, suggestionError: null });
      try {
        if (!picked.get(msg.dll_path)) throw new Error("Pick the mod DLL again.");
        const socials: Record<string, string> = {};
        for (const k of ["github", "discord", "x", "website"]) if (msg[`author_${k}`]) socials[k] = msg[`author_${k}`];
        const fd = form(
          {
            name: msg.name,
            version: msg.version,
            description: msg.description,
            authorName: msg.author_name,
            discordUsername: msg.discord_username || "",
            authorSocials: JSON.stringify(socials),
            videoUrl: msg.video_url || "",
            source: msg.closed_source ? "" : msg.source || "",
            closedSource: msg.closed_source ? "true" : "false",
            updatesModId: msg.updates_mod_id || "",
          },
          { dll: msg.dll_path, ui: msg.ui_path, thumbnail: msg.thumbnail_path }
        );
        const res = await api("POST", `${SITE}/suggestions`, fd);
        if (res.devToken) {
          store.set(TOKEN_KEY, res.devToken);
          push({ devSignedIn: true });
        }
        const what = msg.updates_mod_id ? "new version" : "new mod";
        const text = `Uploaded ${msg.name} (${what}). It shows in My Mods and goes live once reviewed.`;
        push({ suggestionSubmitting: false, suggestionResult: text, toast: text });
        refreshDev();
      } catch (e) {
        const err = `Upload failed: ${(e as Error).message}`;
        push({ suggestionSubmitting: false, suggestionError: err, toast: err });
      }
      return;
    }
    case "play":
    case "quick_play":
    case "update_and_play":
    case "no_mods":
      return windowsOnly("The game");
    case "mods_folder":
    case "open_log":
    case "pick_game_exe":
    case "clear_shaders":
    case "browse_victory":
      return windowsOnly("This");
    default:
      return;
  }
}

window.ipc = {
  postMessage(raw: string) {
    let msg: Record<string, any>;
    try {
      msg = JSON.parse(raw);
    } catch {
      return;
    }
    handle(msg).catch((e) => push({ toast: String(e) }));
  },
};
(window as unknown as { __VIPER_STATE__: LauncherState }).__VIPER_STATE__ = state;
