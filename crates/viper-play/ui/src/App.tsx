import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import viperLogo from "./assets/viper-logo.jpg";
import viperBanner from "./assets/viper-banner.webp";
import { DownloadIcon, MyMods, type DevAccount } from "./MyMods";
import {
  AccountChip,
  AccountDialog,
  BuyButton,
  PriceChip,
  RefreshPurchasesButton,
  ownsMod,
  paidMod,
  type AccountState,
  type PurchasesState,
} from "./Account";
import { KeyBindings, isDefaultTrainer, keyboardEventToChord, parseKeysSection } from "./KeyBindings";
import { Profiles } from "./Profiles";
import { Changelog } from "./Changelog";
import { GameFinder } from "./GameFinder";
import { GAME_LANGUAGES, LANGUAGES, byCode, gameLanguageFor, getLanguage, resolveLanguage, setLanguage, t, tn, tx } from "./i18n";

export type LauncherMode = "desktop" | "overlay";
export type StepState = "todo" | "now" | "waiting" | "done" | "skipped" | "failed";
export type TabId = "play" | "marketplace" | "installed" | "keybinds" | "profiles" | "changelog" | "mymods" | "create" | "upload";

const REPO_URL = "https://gitlab.com/viper-mods-group/viper";
const DISCORD_URL = "https://discord.gg/4hbkVNgXy";
const SITE_URL = "https://viper-mods.com";
const CREATE_MOD_PROMPT = `Read the VIper repo (${REPO_URL}) and mod development skill (.agents/skills/viper-modding/SKILL.md) and build a mod that ...`;

export interface StepItem {
  name: string;
  state: StepState;
}

export interface SwitchOffer {
  prefix: string;
  link: string;
}

export interface AuthorInfo {
  name: string;
  socials?: Record<string, string>;
}

export interface StoreModItem {
  id: string;
  name: string;
  version: string;
  author: AuthorInfo | string;
  authors?: (AuthorInfo | string)[];
  description: string;
  file: string;
  size: number;
  url?: string;
  sha256?: string;
  uiUrl?: string | null;
  thumbnailUrl?: string | null;
  source: string;
  closedSource?: boolean;
  license: string;
  minViperVersion?: string | null;
  /** Mod framework: "viper" (default), "vise" (.asi / .luau / .zip), or "external". */
  framework?: "viper" | "vise" | "external" | string;
  /** Developer download/repository URL for external (non-VIper) catalog entries. */
  externalUrl?: string;
  /** Compatible launchers/runtimes (e.g. `["larp", "vodka", "victory"]`), primarily for external mods. */
  runtimes?: string[];
  downloads?: number;
  tags?: string[];
  installed: string | null;
  compatible: boolean;
  status?: string | null;
  maintenanceNotes?: string | null;
  warning?: string | null;
  /** The id of the mod that replaces this one; such mods are hidden from the marketplace. */
  supersededBy?: string | null;
  /** A newer test build for players who opted into beta versions of this mod. */
  beta?: { version: string } | null;
  /** The beta build stands in for the stable release (version, download are the beta's). */
  onBeta?: boolean;
}

/** A kept earlier build of an installed mod (rollback). */
export interface ModBackup {
  version: string;
  sha256: string;
  /** Milliseconds since 1970. */
  saved: number;
}

/** A kept build of a mod the store merged into this one. */
export interface RetiredBackup {
  file: string;
  name: string;
  version: string;
  sha256: string;
}

export interface ModReplacement {
  id: string;
  name: string;
  version: string;
}

export interface InstalledModItem {
  name: string;
  displayName: string;
  file: string;
  size: number;
  enabled: boolean;
  storeId: string | null;
  storeVersion: string | null;
  latestVersion: string | null;
  hasUpdate: boolean;
  /** Set when the catalog replaced this mod with another one: updating migrates to it. */
  replacedBy?: ModReplacement | null;
  /** Not a VIper mod (a LARP mod, an ASI host): the patcher leaves it out of the game. */
  native?: boolean;
  configText: string;
  customUiHtml: string | null;
  /** The version the player rolled back to: no updates until unpinned or Update is picked. */
  pinned?: string | null;
  /** Earlier builds it can roll back to, newest first. */
  rollback?: ModBackup[];
  /** The player gets beta versions of this mod. */
  betaOptIn?: boolean;
  /** The store's beta version, when one newer than the stable release is listed. */
  betaVersion?: string | null;
  /** Kept builds of mods merged into this one, which can be put back. */
  retired?: RetiredBackup[];
  /** Mod framework: "viper" or "vise". */
  framework?: "viper" | "vise" | string;
  /** VISE mod format: "asi", "luau", or "zip". */
  viseKind?: "asi" | "luau" | "zip" | string | null;
  /** Optional thumbnail URL matched from the catalog. */
  thumbnailUrl?: string | null;
  /** Bindable buttons declared via `viper::buttons!` (`VIPER_BUTTONS` PE export). */
  buttons?: ModButtonSpec[];
}

export interface ModButtonSpec {
  id: string;
  name: string;
  description?: string | null;
  defaults: string[];
  primary: boolean;
}

export interface KeyRemapRule {
  id: string;
  modName: string;
  trigger: string;
  emulate: string;
  label: string;
}

export interface ModProfile {
  id: string;
  name: string;
  updatedAt: number;
  enabledViperMods: string[];
  enabledViseMods: string[];
  modKeys: Record<string, Record<string, string>>;
  keyRemaps: KeyRemapRule[];
}

export interface BundledVisePlugin {
  file: string;
  enabled: boolean;
  present: boolean;
  core: boolean;
}

export interface ExternalViseInfo {
  runtimeName: string;
  dir: string;
  version?: string | null;
  active: boolean;
  pluginsDir: string;
  scriptsDir: string;
}

export interface ViseStatus {
  installed: boolean;
  version?: string | null;
  latestVersion?: string | null;
  updateAvailable: boolean;
  dir: string;
  alwaysLoad: boolean;
  autoUpdate: boolean;
  willBoot: boolean;
  bundledPlugins: BundledVisePlugin[];
  externalActive: ExternalViseInfo[];
  externalDetected: boolean;
}

export interface RuntimeItem {
  id: string;
  name: string;
  kind: "victory" | "custom";
  value: string;
  version?: string | null;
}

export interface VictoryRelease {
  tag: string;
  publishedAt: string;
}

const VICTORY_RELEASE_PREFIX = "victory-release:";

export interface UpdateAvailable {
  version: string;
  notes: string;
}

export type ManagedRuntimeId =
  | "darner"
  | "larp"
  | "larp-amd"
  | "victory-nvidia"
  | "revictory"
  | "victory-xmem"
  | "foxhound";

export interface ManagedRuntimeInfo {
  id: ManagedRuntimeId;
  name: string;
  description: string;
  legacy?: boolean;
  experimental?: boolean;
  installedVersion?: string | null;
  releases: VictoryRelease[];
  supportsShaderTools: boolean;
}

export interface RuntimeRecommendation {
  runtime: ManagedRuntimeId;
  reason: string;
  hint?: string | null;
  confidence: "high" | "fallback";
  detectedGpu?: string | null;
  detectedVendor?: string | null;
  detectedVramGb?: number | null;
  isWineOrProton: boolean;
}

export interface DetectedSaveSource {
  label: string;
  path: string;
  fileCount: number;
  totalBytes: number;
  modifiedEpoch: number;
  isActive: boolean;
}

const MANAGED_RUNTIME_PREFIX = "managed:";
/** One game process VIper ran in (`<VIper folder>\\status\\<pid>.json`, `viper_patch::loader::StatusFile`). */
type RuntimeStatus = {
  pid: number;
  startedAt: number;
  heartbeat: number;
  runtimeExe: string;
  via: string;
  state: string;
  detail: string;
  gameBuildOk: boolean;
  modsLoaded: string[];
  modsRefused: { name: string; why: string }[];
  legacyPaths: string[];
  live: boolean;
  /** The player started this game without viper.exe; the core started the launcher beside it. */
  launcherStarted?: boolean;
  /** The title waits at its start until Play here. */
  held?: boolean;
  /** VISE runtime state reported by viper_core ("builtin" | "external" | "disabled" | "failed"). */
  viseState?: string | null;
};

/** A row of "Your runtimes" (`viper_patch::loader::RuntimeView`). */
type YourRuntime = {
  id: string;
  kind: "victory" | "darner" | "larp" | "clancy" | "proxy" | "vodka";
  name: string;
  route: "mods-folder" | "darner-mods" | "proxy";
  place: string;
  found: boolean;
  enabled: boolean;
  installed: boolean;
  note: string | null;
  last: RuntimeStatus | null;
  /** Where its saves are when the player starts it. */
  saves: string | null;
  savesRoute: "variable" | "your-variable" | "own-folder";
  savesVar: string | null;
  /** LARP packages started through launch.ps1 keep their own saves here; VIper copies them in. */
  savesAlso: string[];
};

/** What the last import brought into VIper's save folder (`saves::ImportReport`). */
type SavesImport = {
  at: number;
  from: { label: string; path: string; slots: number; files: number }[];
  backup: string | null;
  /** Older saves elsewhere with many more versions than the (later) one kept: maybe more progress. */
  conflicts: {
    slot: string;
    keptTitle: string;
    keptTime: number;
    keptVersions: number;
    otherTitle: string;
    otherTime: number;
    otherVersions: number;
    otherLabel: string;
    otherPath: string;
  }[];
};

/** The runtime's name for "Running from ...", from its executable. */
function runtimeName(exe: string): string {
  const l = exe.toLowerCase();
  const names: [string, string][] = [
    ["revictory", "ReVIctory"],
    ["xmem", "VIctory-xmem"],
    ["vodka", "VODKA"],
    ["clancy", "Clancy"],
    ["foxhound", "FoxHound"],
    ["ocean", "Ocean Drive"],
    ["larp-amd", "LARP (AMD)"],
    ["larp", "LARP"],
    ["darner", "Darner"],
    ["leila", "Leila"],
    ["victory", "VIctory"],
  ];
  for (const [needle, name] of names) {
    if (l.includes(needle)) return name;
  }
  return exe.split(/[\\/]/).pop() || exe;
}


export interface PlayerDropItem {
  id: string;
  modId: string;
  name: string;
  description?: string;
  authorName?: string;
  prerelease?: boolean;
  file: string;
  version: string;
  size: number;
  sha256: string;
  notes?: string;
  hasUi?: boolean;
  hasThumbnail?: boolean;
  thumbnailDataUrl?: string | null;
  createdAt?: string;
  expiresAt?: string;
  downloadedAt?: string | null;
}

export interface LiveModInfo {
  file: string;
  generation: number;
  hasUnload: boolean;
  hasReloadConfig: boolean;
  hasEarlyInit: boolean;
  legacyPaths: boolean;
  needsRestart: boolean;
}

export interface ApplyResult {
  ok: boolean;
  loaded: string[];
  reloaded: string[];
  configReloaded: string[];
  unloaded: string[];
  failed: { file: string; error: string }[];
  needsRestart: { file: string; reason: string }[];
  modsCount: number;
  mods: LiveModInfo[];
}

export interface LauncherState {
  version: string;
  steps: StepItem[];
  progress: number;
  status: string;
  /** A big download running now: bytes received, and the total when it is known. */
  download?: { done: number; total: number | null } | null;
  choosing: boolean;
  waitingForGame?: boolean;
  failed: boolean;
  updateAvailable: UpdateAvailable | null;
  selectedRuntime: string | null;
  defaultVictoryVersion?: string | null;
  victoryReleases?: VictoryRelease[];
  managedRuntimes?: ManagedRuntimeInfo[];
  runtimeRecommendation?: RuntimeRecommendation | null;
  runtimes: RuntimeItem[];
  betaEnabled: boolean;
  betaVisible: boolean;
  uploadLogs?: boolean;
  showConsole?: boolean;
  offlineMode?: boolean;
  /** UI language picked in the settings: "auto" or a code (`i18n/languages.json`). */
  language?: string;
  /** The language Windows reports (resolved to a supported one). */
  detectedLanguage?: string;
  /** The game's own language: "off", "auto", "match" or a game code (`[viper] game_language`). */
  gameLanguage?: string;
  performanceMode?: boolean;
  /** Marketplace favorites saved by the launcher (store mod ids). */
  favoriteMods?: string[];
  /** Beta versions for every mod without its own choice. */
  betaModsDefault?: boolean;
  preloadJobs?: number;
  ramGb?: number | null;
  vramGb?: number | null;
  perfRecommended?: boolean;
  perfRecommendedJobs?: number;
  hasSettingsBackup?: boolean;
  customEnvVars?: string;
  customLaunchArgs?: string;
  shareSaves?: boolean;
  yourRuntimes?: YourRuntime[];
  running?: RuntimeStatus | null;
  launchedByViper?: boolean;
  /** The game this launcher shows, which the player started without viper.exe. */
  attachedPid?: number | null;
  savesImport?: SavesImport | null;
  activeSavesPath?: string | null;
  detectedSaves?: DetectedSaveSource[];
  switchOffer: SwitchOffer | null;
  gameDir: string | null;
  /** Why the last path the player gave has no game exe. */
  gameFindError?: string | null;
  /** A path the player gave is being searched for the game. */
  gameFinding?: boolean;
  storeMods: StoreModItem[];
  storeLoading: boolean;
  storeError: string | null;
  storeBusyId: string | null;
  installedMods: InstalledModItem[];
  suggestionSubmitting?: boolean;
  suggestionResult?: string | null;
  suggestionError?: string | null;
  devSignedIn?: boolean;
  devLoading?: boolean;
  devBusy?: boolean;
  devError?: string | null;
  devAccount?: DevAccount | null;
  devTokenShown?: string | null;
  /** The player's viper-mods.com account (the session token stays on the Rust side). */
  account?: AccountState;
  /** Paid store mods and the ones the account owns. */
  purchases?: PurchasesState;
  /** Targeted test/hotfix mod builds sent specifically to this player's account. */
  playerDrops?: PlayerDropItem[];
  playerDropBusyId?: string | null;
  /** Managed VISE runtime status & external-VISE detection (e.g. VODKA). */
  vise?: ViseStatus | null;
  viseBusy?: boolean;
  toast: string | null;
  /** Running as the in-game transparent overlay (`viper.exe --overlay`). */
  overlayMode?: boolean;
  overlayOpen?: boolean;
  overlayConnected?: boolean;
  /** User-configured primary hotkey for the in-game VIper overlay (default `"F10"`, or `"none"`). */
  overlayHotkey?: string;
  /** User-configured reserved keys blocked from manual binding and auto-assign (default `["F1"]`). */
  reservedKeys?: string[];
  pendingChanges?: string[];
  applyingChanges?: boolean;
  applyResult?: ApplyResult | null;
  liveMods?: LiveModInfo[];
  keyRemaps?: KeyRemapRule[];
  profiles?: ModProfile[];
}

declare global {
  interface Window {
    ipc?: { postMessage: (msg: string) => void };
    __viperUpdate?: (state: LauncherState) => void;
    __viperFilePicked?: (target: string, path: string) => void;
    __VIPER_STATE__?: LauncherState;
  }
}

const DEMO_CUSTOM_UI = `<!doctype html>
<html>
<head>
<style>
  body { margin: 0; font-family: "Segoe UI", system-ui, sans-serif; background: transparent; color: #f4f6fb; font-size: 13px; }
  .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
  .box { background: rgba(255,255,255,0.04); border: 1px solid rgba(255,255,255,0.09); border-radius: 10px; padding: 12px; }
  .label { font-size: 11px; text-transform: uppercase; letter-spacing: 0.06em; color: #8c96b3; margin-bottom: 6px; }
  .row { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  select, input[type=text] { background: rgba(10,12,19,0.8); border: 1px solid rgba(255,255,255,0.14); color: #fff; border-radius: 7px; padding: 6px 8px; width: 100%; font-size: 12.5px; }
  button { margin-top: 10px; background: linear-gradient(135deg, #ff3e8a, #ff9a44); color: #fff; border: none; border-radius: 8px; padding: 7px 14px; font-weight: 600; cursor: pointer; }
  .hint { color: #9aa4bf; font-size: 12px; margin-top: 8px; }
</style>
</head>
<body>
  <div class="grid">
    <div class="box">
      <div class="label">Menu Hotkey</div>
      <input type="text" id="hk" value="F4" />
    </div>
    <div class="box">
      <div class="label">Default Spawn Vehicle</div>
      <select id="veh">
        <option value="">Nearest vehicle</option>
        <option value="Banshee">Bravado Banshee</option>
        <option value="Infernus">Pegassi Infernus</option>
        <option value="Comet">Pfister Comet</option>
      </select>
    </div>
  </div>
  <div class="hint">Mods can ship a <code>&lt;mod&gt;.ui.html</code> file to render their own custom settings interface here and save directly to <code>mods/&lt;mod&gt;.toml</code>.</div>
  <button onclick="window.parent.postMessage({type:'viper_mod_save', config:'[keys]\\nmenu = \\"' + document.getElementById('hk').value + '\\"\\n[mod]\\nvehicle = \\"' + document.getElementById('veh').value + '\\"\\n'}, '*')">Apply Trainer Settings</button>
</body>
</html>`;

export const DEMO_STATE: LauncherState = {
  version: "0.2.0",
  steps: [
    { name: "Checking for updates", state: "done" },
    { name: "Finding your game", state: "done" },
    { name: "Adding your mods", state: "todo" },
    { name: "Downloading default emulator", state: "todo" },
    { name: "Preparing shaders (first start only)", state: "todo" },
    { name: "Starting the game", state: "todo" },
  ],
  progress: 40,
  status: "Ready: game_scarlett_master.exe\nController connected. Press Play when ready.",
  choosing: true,
  failed: false,
  updateAvailable: {
    version: "0.2.1",
    notes: "Launcher UI refresh, custom VIctory runtimes, and performance fixes.",
  },
  selectedRuntime: null,
  defaultVictoryVersion: "v2026.11.28.03",
  victoryReleases: [
    { tag: "v2026.11.29.04", publishedAt: "2026-11-29" },
    { tag: "v2026.11.28.03", publishedAt: "2026-11-28" },
  ],
  managedRuntimes: [
    {
      id: "darner",
      name: "Darner",
      description: "Best for NVIDIA RTX GPUs (supersedes VIctory-NVIDIA)",
      legacy: false,
      installedVersion: "v2026.12.01.02",
      releases: [{ tag: "v2026.12.01.02", publishedAt: "2026-12-03" }],
      supportsShaderTools: true,
    },
    {
      id: "larp",
      name: "LARP",
      description: "Community enhanced fork with DLSS, FSR, DualSense & F10 menu",
      legacy: false,
      installedVersion: null,
      releases: [{ tag: "v1.2.3", publishedAt: "2026-12-07" }],
      supportsShaderTools: false,
    },
    {
      id: "larp-amd",
      name: "LARP (AMD)",
      description: "AMD Radeon fork with RX 6000/9000 crash fixes, FSR & XeSS FG",
      legacy: false,
      installedVersion: null,
      releases: [{ tag: "v2026.12.06-amd-4.5.1", publishedAt: "2026-12-06" }],
      supportsShaderTools: false,
    },
    {
      id: "revictory",
      name: "ReVIctory (AMD)",
      description: "Best for AMD Radeon GPUs (native Wave64 & FSR)",
      legacy: false,
      installedVersion: null,
      releases: [{ tag: "v0.2.0", publishedAt: "2026-12-03" }],
      supportsShaderTools: true,
    },
    {
      id: "foxhound",
      name: "FoxHound",
      description: "Alternative runtime with automatic profile.toml adaptation",
      legacy: false,
      experimental: false,
      installedVersion: null,
      releases: [{ tag: "v0.8.3", publishedAt: "2026-12-02" }],
      supportsShaderTools: false,
    },
    {
      id: "victory-xmem",
      name: "VIctory-xmem",
      description: "Experimental AMD unified-memory build (best on Linux + RADV)",
      legacy: false,
      experimental: true,
      installedVersion: null,
      releases: [{ tag: "v0.1.0-exp", publishedAt: "2026-12-01" }],
      supportsShaderTools: true,
    },
    {
      id: "victory-nvidia",
      name: "VIctory-NVIDIA (Legacy)",
      description: "Legacy NVIDIA runtime (superseded by Darner)",
      legacy: true,
      installedVersion: "v2026.12.01.01-test",
      releases: [{ tag: "v2026.12.01.01-test", publishedAt: "2026-12-01" }],
      supportsShaderTools: true,
    },
  ],
  runtimeRecommendation: {
    runtime: "darner",
    reason: "NVIDIA GeForce RTX 4070 detected — Darner supersedes VIctory-NVIDIA with RTX & DLSS tuning",
    hint: null,
    confidence: "high",
    detectedGpu: "NVIDIA GeForce RTX 4070",
    detectedVendor: "NVIDIA",
    detectedVramGb: 12,
    isWineOrProton: false,
  },
  runtimes: [],
  betaEnabled: false,
  betaVisible: true,
  uploadLogs: false,
  showConsole: false,
  offlineMode: false,
  performanceMode: false,
  preloadJobs: 0,
  ramGb: 16,
  vramGb: 8,
  perfRecommended: true,
  perfRecommendedJobs: 2,
  hasSettingsBackup: false,
  customEnvVars: "",
  customLaunchArgs: "",
  shareSaves: true,
  activeSavesPath: "%LOCALAPPDATA%\\victory\\data",
  detectedSaves: [
    {
      label: "VIctory / Shared",
      path: "%LOCALAPPDATA%\\victory\\data",
      fileCount: 4,
      totalBytes: 262144,
      modifiedEpoch: 1796600000,
      isActive: true,
    },
    {
      label: "Darner",
      path: "%LOCALAPPDATA%\\darner\\data",
      fileCount: 2,
      totalBytes: 131072,
      modifiedEpoch: 1796510000,
      isActive: false,
    },
  ],
  switchOffer: null,
  gameDir: null,
  storeLoading: false,
  storeError: null,
  storeBusyId: null,
  toast: null,
  storeMods: [
    {
      id: "default-mod",
      name: "Default Mod",
      version: "0.2.0",
      author: {
        name: "VIper",
        socials: {
          github: "https://gitlab.com/viper-mods-group/viper",
          discord: "https://discord.gg/4hbkVNgXy",
        },
      },
      description: "In-game F4 trainer menu: spawn vehicles, weapons, teleport, weather, time, and World toggles.",
      file: "viper_trainer.dll",
      size: 365568,
      thumbnailUrl: viperLogo,
      source: "https://gitlab.com/viper-mods-group/viper/-/tree/main/mods/examples/trainer",
      license: "GPL-3.0-or-later",
      tags: ["gameplay", "qol", "trainer"],
      installed: "0.2.0",
      compatible: true,
    },
    {
      id: "everyone-is-mandy",
      name: "Everyone Is Mandy",
      version: "0.1.0",
      author: {
        name: "MandyWave",
        socials: { discord: "https://discord.gg/4hbkVNgXy" },
      },
      description: "Turns every pedestrian in the world into Mandy.",
      file: "viper_everyone_is_mandy.dll",
      size: 327680,
      thumbnailUrl: "https://viper-mods.com/thumbnails/everyone-is-mandy.jpg",
      source: "https://gitlab.com/viper-mods-group/viper",
      license: "GPL-3.0-or-later",
      tags: ["appearance", "fun"],
      installed: null,
      compatible: true,
    },
    {
      id: "spotify-fm",
      name: "Spotify FM",
      version: "0.1.0",
      author: {
        name: "deidarazika",
        socials: { discord: "https://discord.gg/4hbkVNgXy" },
      },
      description: "Stream your Spotify playlists directly through the in-game car radio wheel.",
      file: "viper_spotify_radio.dll",
      size: 279040,
      thumbnailUrl: "https://viper-mods.com/thumbnails/spotify-fm.jpeg",
      source: "https://gitlab.com/viper-mods-group/viper/-/tree/main/mods/examples/spotify-radio",
      license: "GPL-3.0-or-later",
      tags: ["audio", "qol"],
      installed: null,
      compatible: true,
    },
    {
      id: "first-person-toggle",
      name: "First Person Toggle",
      version: "0.1.0",
      author: {
        name: "ViceDrift99",
        socials: { discord: "https://discord.gg/4hbkVNgXy" },
      },
      description: "Switch seamlessly between third-person and true first-person camera on foot and in vehicles.",
      file: "viper_first_person_toggle.dll",
      size: 285184,
      thumbnailUrl: "https://viper-mods.com/thumbnails/first-person-toggle.jpeg",
      source: "https://gitlab.com/viper-mods-group/viper/-/tree/main/mods/examples/first-person-toggle",
      license: "GPL-3.0-or-later",
      tags: ["camera", "gameplay"],
      installed: null,
      compatible: true,
    },
    {
      id: "criminal-profile-selector",
      name: "Criminal Profile Selector",
      version: "0.1.0",
      author: {
        name: "NeonHeist",
        socials: { discord: "https://discord.gg/4hbkVNgXy" },
      },
      description: "Choose and customize your criminal reputation profile and behavior presets.",
      file: "viper_criminal_profile_selector.dll",
      size: 287232,
      thumbnailUrl: "https://viper-mods.com/thumbnails/criminal-profile-selector.jpeg",
      source: "https://gitlab.com/viper-mods-group/viper/-/tree/main/mods/examples/criminal-profile-selector",
      license: "GPL-3.0-or-later",
      tags: ["crime", "gameplay"],
      installed: null,
      compatible: true,
    },
    {
      id: "unlimited-weapons",
      name: "Unlimited Weapons",
      version: "0.1.0",
      author: {
        name: "AmmoBandit",
        socials: { discord: "https://discord.gg/4hbkVNgXy" },
      },
      description: "Carry every weapon in the wheel with unlimited ammo and instant loadout switching.",
      file: "viper_unlimited_weapons.dll",
      size: 300544,
      thumbnailUrl: "https://viper-mods.com/thumbnails/unlimited-weapons.jpeg",
      source: "https://gitlab.com/viper-mods-group/viper/-/tree/main/mods/examples/unlimited-weapons",
      license: "GPL-3.0-or-later",
      tags: ["gameplay", "weapons"],
      installed: null,
      compatible: true,
    },
    {
      id: "unlock-map",
      name: "Unlock Map",
      version: "0.1.0",
      author: {
        name: "LeonidaScout",
        socials: { discord: "https://discord.gg/4hbkVNgXy" },
      },
      description: "Reveal and unlock the entire State of Leonida map with all regions and landmarks visible.",
      file: "viper_unlock_map.dll",
      size: 304128,
      thumbnailUrl: "https://viper-mods.com/thumbnails/unlock-map.jpeg",
      source: "https://gitlab.com/viper-mods-group/viper/-/tree/main/mods/examples/unlock-map",
      license: "GPL-3.0-or-later",
      tags: ["qol", "map"],
      installed: null,
      compatible: true,
    },
    {
      id: "model-replacement",
      name: "Model Replacement (GLB / VRM)",
      version: "0.2.3",
      author: { name: "VIper Community" },
      description: "Replace your character or NPCs with other game characters or custom .glb / .vrm 3D models.",
      file: "viper_model_replacement.dll",
      size: 1097728,
      source: "",
      license: "",
      tags: ["appearance"],
      installed: null,
      compatible: true,
    },
    {
      id: "character-swap",
      name: "Character Swap",
      version: "0.2.11",
      author: { name: "PixelViper" },
      description: "Replace any character model everywhere in the game (now part of Model Replacement).",
      file: "viper_character_swap.dll",
      size: 399872,
      source: "https://github.com/viper-community/viper/tree/main/mods/examples/character-swap",
      license: "LGPL-2.1-or-later",
      tags: ["appearance"],
      installed: "0.1.0",
      compatible: true,
      supersededBy: "model-replacement",
    },
  ],
  installedMods: [
    {
      name: "viper_trainer",
      displayName: "Default Mod",
      file: "viper_trainer.dll",
      size: 365568,
      enabled: true,
      storeId: "default-mod",
      storeVersion: "0.2.0",
      latestVersion: "0.2.0",
      hasUpdate: false,
      configText: "[keys]\nmenu = \"F4, M\"\n\n[mod]\nammo = 250\n",
      customUiHtml: DEMO_CUSTOM_UI,
    },
    {
      name: "viper_character_swap",
      displayName: "Character Swap",
      file: "viper_character_swap.dll",
      size: 327680,
      enabled: true,
      storeId: "character-swap",
      storeVersion: "0.1.0",
      latestVersion: "0.2.3",
      hasUpdate: true,
      replacedBy: { id: "model-replacement", name: "Model Replacement (GLB / VRM)", version: "0.2.3" },
      configText: "[keys]\nmenu = \"F5\"\n\n[mod]\nenabled = false\nfrom = \"*-jason\"\nto = \"mandy\"\nmodel_outfit = \"default\"\n",
      customUiHtml: null,
    },
  ],
};

export function send(payload: Record<string, unknown>) {
  window.ipc?.postMessage(JSON.stringify(payload));
}

export type CreatorFilter = "all" | "official" | "community";
export type MarketplaceStatusFilter = "all" | "favorites" | "installed" | "updates" | "not_installed";
export type MarketplaceSort = "default" | "favorites" | "name" | "installed";

const FAVORITE_MODS_STORAGE_KEY = "viper_favorite_mods";

function loadFavoriteMods(): Set<string> {
  try {
    if (typeof window === "undefined" || !window.localStorage) return new Set();
    const raw = window.localStorage.getItem(FAVORITE_MODS_STORAGE_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((v): v is string => typeof v === "string" && v.trim().length > 0));
  } catch {
    return new Set();
  }
}

function saveFavoriteMods(ids: Set<string>) {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    window.localStorage.setItem(FAVORITE_MODS_STORAGE_KEY, JSON.stringify(Array.from(ids)));
  } catch {
    // Ignore storage quota / privacy mode errors.
  }
}

function normalizeModTags(tags?: string[]): string[] {
  if (!Array.isArray(tags) || tags.length === 0) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of tags) {
    if (typeof raw !== "string") continue;
    const key = raw.trim().toLowerCase();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    out.push(key);
  }
  return out;
}

const TAG_DISPLAY_OVERRIDES: Record<string, string> = {
  qol: "QoL",
  vr: "VR",
  ui: "UI",
  hud: "HUD",
  fps: "FPS",
  ai: "AI",
  npc: "NPC",
  npcs: "NPCs",
  coop: "Co-op",
  "co-op": "Co-op",
  pvp: "PvP",
  rp: "RP",
  sdk: "SDK",
};

function formatTagLabel(tag: string): string {
  const key = tag.trim().toLowerCase();
  if (TAG_DISPLAY_OVERRIDES[key]) return TAG_DISPLAY_OVERRIDES[key];
  return key
    .split(/[-_\s]+/)
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ");
}

/** SemVer precedence of `a` against `b` (-1, 0, 1), or null when either isn't SemVer. */
export function semverCompare(a: string, b: string): number | null {
  const re = /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/;
  const ma = re.exec(a.trim());
  const mb = re.exec(b.trim());
  if (!ma || !mb) return null;
  for (let i = 1; i <= 3; i++) {
    const d = Number(ma[i]) - Number(mb[i]);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  const pa = ma[4];
  const pb = mb[4];
  if (!pa && !pb) return 0;
  if (!pa) return 1; // a release is newer than its pre-releases
  if (!pb) return -1;
  const xa = pa.split(".");
  const xb = pb.split(".");
  for (let i = 0; i < Math.max(xa.length, xb.length); i++) {
    if (xa[i] === undefined) return -1;
    if (xb[i] === undefined) return 1;
    const na = /^\d+$/.test(xa[i]);
    const nb = /^\d+$/.test(xb[i]);
    if (na && nb) {
      const d = Number(xa[i]) - Number(xb[i]);
      if (d !== 0) return d < 0 ? -1 : 1;
    } else if (na !== nb) {
      return na ? -1 : 1;
    } else if (xa[i] !== xb[i]) {
      return xa[i] < xb[i] ? -1 : 1;
    }
  }
  return 0;
}

/**
 * Whether the catalog's `version` is an update for an installed copy at `installed`: strictly newer
 * when both are SemVer (a copy ahead of the store, like a launcher's bundled build, is never offered
 * a "downgrade update"); any difference for a label that isn't SemVer ("outdated").
 */
export function wantsUpdate(installed: string, version: string): boolean {
  const c = semverCompare(version, installed);
  return c === null ? installed !== version : c > 0;
}

function isModUpdateAvailable(m: Pick<StoreModItem, "installed" | "version" | "compatible">): boolean {
  return Boolean(m.installed && m.compatible && wantsUpdate(m.installed, m.version));
}

/**
 * Old names and ids of catalog mods merged into another one, keyed by the id that absorbed them, so
 * searching for a retired mod's name finds the mod that carries it now.
 */
function retiredNamesBySuccessor(catalog: StoreModItem[]): Map<string, string[]> {
  const out = new Map<string, string[]>();
  for (const m of catalog) {
    const to = m.supersededBy?.trim();
    if (!to || to === m.id) continue;
    const list = out.get(to) ?? [];
    list.push(m.name, m.id);
    out.set(to, list);
  }
  return out;
}

/** Whether any of `fields` contains the lower-cased query `q`. */
function anyFieldMatches(q: string, fields: (string | null | undefined)[]): boolean {
  return fields.some((f) => Boolean(f) && (f as string).toLowerCase().includes(q));
}

const RUNTIME_LABELS: Record<string, string> = {
  larp: "LARP",
  "larp-amd": "LARP (AMD)",
  vodka: "VODKA",
  victory: "VIctory",
  "victory-xmem": "VIctory",
  revictory: "ReVIctory",
  darner: "Darner",
  clancy: "Clancy",
  foxhound: "FoxHound",
  leila: "Leila",
  vise: "VISE",
  standalone: "Standalone",
  all: "All Runtimes",
  any: "All Runtimes",
};

/**
 * Returns deduplicated launcher/runtime compatibility badges for a store mod, reading `m.runtimes`
 * first and falling back to known runtime identifiers in `m.tags` when `m.runtimes` is omitted.
 */
function normalizeModRuntimes(m: Pick<StoreModItem, "runtimes" | "tags">): { id: string; label: string }[] {
  const seen = new Set<string>();
  const out: { id: string; label: string }[] = [];
  const push = (raw: string, allowUnknown: boolean) => {
    const trimmed = raw.trim();
    if (!trimmed) return;
    const key = trimmed.toLowerCase();
    const known = RUNTIME_LABELS[key];
    if (!known && !allowUnknown) return;
    const label = known ?? trimmed;
    const dedupKey = label.toLowerCase();
    if (seen.has(dedupKey)) return;
    seen.add(dedupKey);
    out.push({ id: key, label });
  };
  if (Array.isArray(m.runtimes) && m.runtimes.length > 0) {
    for (const r of m.runtimes) push(String(r), true);
  } else if (Array.isArray(m.tags)) {
    for (const tag of m.tags) {
      const k = String(tag).trim().toLowerCase();
      if (k !== "vise" && k !== "all" && k !== "any") {
        push(String(tag), false);
      }
    }
  }
  return out;
}

/** The searchable text of a store mod: name, id, author, description, tags, runtimes and retired names. */
function storeModSearchFields(m: StoreModItem, retired: Map<string, string[]>): string[] {
  const tags = normalizeModTags(m.tags);
  const runtimes = normalizeModRuntimes(m);
  return [
    m.name,
    m.id,
    normalizeAuthors(m).name,
    m.description,
    ...tags,
    ...tags.map(formatTagLabel),
    ...runtimes.map((r) => r.label),
    ...(retired.get(m.id) ?? []),
  ];
}

export type ModStatusKind = "installed" | "update" | "disabled" | "pinned" | "beta" | "replaced" | "skipped" | "maintenance" | "upcoming";

export interface ModStatus {
  kind: ModStatusKind;
  label: string;
  title: string;
}

const MOD_STATUS_ICON: Record<ModStatusKind, string> = {
  installed: "✓",
  update: "↑",
  disabled: "–",
  pinned: "⏷",
  beta: "β",
  replaced: "⇄",
  skipped: "!",
  maintenance: "⚠",
  upcoming: "◷",
};

/**
 * The status pills of a mod in the mods folder, most important first. `hasUpdate` overrides the
 * installed copy's own flag (the marketplace works it out from the catalog version).
 */
function installedModStatuses(m: InstalledModItem, hasUpdate = m.hasUpdate): ModStatus[] {
  if (m.native) return [{ kind: "skipped", label: t("app.status.skipped"), title: t("app.status.skipped.title") }];
  const out: ModStatus[] = [];
  if (m.replacedBy) {
    out.push({ kind: "replaced", label: t("app.status.replaced"), title: t("app.status.replaced.title", { mod: m.replacedBy.name }) });
  } else if (hasUpdate) {
    out.push({
      kind: "update",
      label: t("app.status.update"),
      title: m.latestVersion ? t("app.status.update.titleVersion", { version: m.latestVersion }) : t("app.status.update.title"),
    });
  } else if (m.pinned) {
    out.push({ kind: "pinned", label: t("app.status.pinned", { version: m.pinned }), title: t("app.status.pinned.title") });
  } else if (m.enabled) {
    out.push({
      kind: "installed",
      label: t("app.status.installed"),
      title: m.storeVersion ? t("app.status.installed.titleVersion", { version: m.storeVersion }) : t("app.status.installed.title"),
    });
  }
  if (!m.enabled) out.push({ kind: "disabled", label: t("app.status.disabled"), title: t("app.status.disabled.title") });
  if (m.betaOptIn) out.push({ kind: "beta", label: t("app.status.beta"), title: t("app.status.beta.title") });
  return out;
}

export function ModStatusPills({ statuses }: { statuses: ModStatus[] }) {
  return (
    <>
      {statuses.map((s) => (
        <span key={s.kind} className={`mod-status-pill status-${s.kind}`} title={s.title}>
          <span className="mod-status-icon" aria-hidden="true">
            {MOD_STATUS_ICON[s.kind]}
          </span>
          {s.label}
        </span>
      ))}
    </>
  );
}

/** Shown on a DLL in the mods folder that isn't a VIper mod (see viper-patch `native`). */
function nativeNote(): string {
  return t("app.installed.nativeNote", { folder: "Larp\\mods" });
}

/** The public repo where mods are developed and pull requests go. */
const GITHUB_REPO_URL = "https://github.com/viper-community/viper";
const GITLAB_REPO_RE = /^https?:\/\/(?:www\.)?gitlab\.com\/viper-mods-group\/viper(?=$|[/?#])/i;

/**
 * Where to read a mod's source and send pull requests: its `source` when that is on GitHub, the
 * same path on the GitHub mirror for the old GitLab repo, otherwise the VIper repo itself.
 */
export function modGithubUrl(source: string | null | undefined): string {
  const src = (source || "").trim();
  if (/^https:\/\/(?:www\.)?github\.com\//i.test(src)) return src;
  if (GITLAB_REPO_RE.test(src)) {
    const rest = src
      .replace(GITLAB_REPO_RE, "")
      .replace(/\.git$/i, "")
      .replace(/^\/-\//, "/");
    return GITHUB_REPO_URL + rest;
  }
  return GITHUB_REPO_URL;
}

function GithubIcon({ size = 16 }: { size?: number }) {
  return (
    <svg viewBox="0 0 16 16" width={size} height={size} fill="currentColor" aria-hidden="true">
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />
    </svg>
  );
}

/** The "Source & PRs on GitHub" button for a mod. */
function GithubContributeButton({
  source,
  variant = "full",
  modName,
}: {
  source: string | null | undefined;
  variant?: "full" | "compact";
  modName?: string;
}) {
  const url = modGithubUrl(source);
  const label = modName ? t("app.github.openSourceOf", { mod: modName }) : t("app.github.openSource");
  return (
    <button
      type="button"
      className={`github-contribute ${variant === "compact" ? "github-contribute-compact" : ""}`}
      title={url}
      aria-label={label}
      onClick={(e) => {
        e.stopPropagation();
        send({ type: "open_url", url });
      }}
    >
      <GithubIcon size={variant === "compact" ? 13 : 18} />
      {variant === "compact" ? (
        <span>{t("app.github.sourceShort")}</span>
      ) : (
        <span className="github-contribute-text">
          <strong>{t("app.github.sourceTitle")}</strong>
          <small>{t("app.github.sourceHint")}</small>
        </span>
      )}
      {variant === "full" && <span className="github-contribute-arrow" aria-hidden="true">↗</span>}
    </button>
  );
}

const OFFICIAL_VIPER_AUTHORS = new Set([
  "viper",
  "viper team",
  "viper community",
  "official viper",
  "viper official",
]);

function normalizeAuthor(author: AuthorInfo | string): { name: string; socials: [string, string][] } {
  if (typeof author === "string") {
    return { name: author, socials: [] };
  }
  const socials = Object.entries(author.socials ?? {}).filter(
    ([, url]) => typeof url === "string" && url.trim().length > 0
  );
  return { name: author.name || t("app.common.unknown"), socials };
}

function normalizeAuthors(mod: Pick<StoreModItem, "author" | "authors">): { name: string; socials: [string, string][] } {
  const list = Array.isArray(mod.authors) && mod.authors.length > 0 ? mod.authors : [mod.author];
  const parsed = list.map(normalizeAuthor);
  const name = parsed.map((a) => a.name).filter(Boolean).join(", ") || t("app.common.unknown");
  const multi = parsed.length > 1;
  const seen = new Set<string>();
  const socials: [string, string][] = [];
  for (const a of parsed) {
    for (const [key, url] of a.socials) {
      if (seen.has(url)) continue;
      seen.add(url);
      const base = formatSocialLabel(key);
      socials.push([multi ? `${a.name} · ${base}` : base, url]);
    }
  }
  return { name, socials };
}

export function isOfficialViperMod(mod: Pick<StoreModItem, "author">): boolean {
  const normalized = normalizeAuthor(mod.author).name.trim().toLowerCase().replace(/\s+/g, " ");
  return OFFICIAL_VIPER_AUTHORS.has(normalized);
}

function formatSocialLabel(key: string): string {
  const map: Record<string, string> = {
    github: "GitHub",
    discord: "Discord",
    x: "X",
    twitter: "X",
    youtube: "YouTube",
    twitch: "Twitch",
    website: t("app.social.website"),
  };
  return map[key.toLowerCase()] ?? key;
}

function formatSize(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.max(1, Math.ceil(bytes / 1024))} KB`;
}

function isComingSoon(m: StoreModItem): boolean {
  return /-soon$/i.test(m.version || "") || (m.license || "").trim().toLowerCase() === "coming soon";
}

/**
 * True when a mod requires a newer VIper release (`minViperVersion`) that has not been published
 * yet (newer than both the running launcher and any offered update), so we show a clear disabled
 * "Coming in VIper vX.Y.Z" badge instead of sending the player to a non-existent update.
 */
function isUpcomingViperRequirement(
  m: Pick<StoreModItem, "compatible" | "minViperVersion">,
  latestKnownVersion: string,
): boolean {
  if (m.compatible || !m.minViperVersion) return false;
  const cmp = semverCompare(m.minViperVersion, latestKnownVersion);
  return cmp !== null && cmp > 0;
}

function isMaintenanceRequired(m: StoreModItem): boolean {
  return (m.status || "").trim().toLowerCase() === "maintenance_required";
}

interface ParsedEntry {
  section: string;
  key: string;
  value: string;
  kind: "bool" | "string";
}

/// The value of a `key = value` line the way VIper's config reader (viper-rt config.rs) reads it:
/// `"..."` with `\" \\ \n \t` escapes, `'...'` literal, or a bare value; a trailing `# comment`
/// is dropped in every case.
export function parseTomlValue(v: string): string {
  v = v.trim();
  if (v.startsWith('"')) {
    let out = "";
    for (let i = 1; i < v.length; i++) {
      const c = v[i];
      if (c === '"') return out;
      if (c === "\\") {
        const n = v[++i] ?? "";
        out += n === "n" ? "\n" : n === "t" ? "\t" : n;
        continue;
      }
      out += c;
    }
    return out;
  }
  if (v.startsWith("'")) {
    const end = v.indexOf("'", 1);
    return end < 0 ? v.slice(1) : v.slice(1, end);
  }
  const hash = v.indexOf("#");
  return (hash < 0 ? v : v.slice(0, hash)).trim();
}

export function parseSimpleToml(text: string): ParsedEntry[] {
  const out: ParsedEntry[] = [];
  let section = "mod";
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    if (line.startsWith("[")) {
      const close = line.indexOf("]");
      if (close > 0) section = line.slice(1, close).trim();
      continue;
    }
    const eq = line.indexOf("=");
    if (eq <= 0) continue;
    const key = line.slice(0, eq).trim();
    const rawVal = line.slice(eq + 1).trim();
    const val = parseTomlValue(rawVal);
    const quoted = rawVal.startsWith('"') || rawVal.startsWith("'");
    if (!quoted && (val === "true" || val === "false")) {
      out.push({ section, key, value: val, kind: "bool" });
    } else {
      out.push({ section, key, value: val, kind: "string" });
    }
  }
  return out;
}

function serializeSimpleToml(entries: ParsedEntry[]): string {
  const bySection = new Map<string, ParsedEntry[]>();
  for (const e of entries) {
    const list = bySection.get(e.section) ?? [];
    list.push(e);
    bySection.set(e.section, list);
  }
  const lines: string[] = [];
  for (const [sec, items] of bySection) {
    lines.push(`[${sec}]`);
    for (const it of items) {
      if (it.kind === "bool" || /^-?\d+(\.\d+)?$/.test(it.value)) {
        lines.push(`${it.key} = ${it.value}`);
      } else {
        const escaped = it.value.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
        lines.push(`${it.key} = "${escaped}"`);
      }
    }
    lines.push("");
  }
  return lines.join("\n");
}

function mb(bytes: number): string {
  return (bytes / (1024 * 1024)).toFixed(bytes >= 100 * 1024 * 1024 ? 0 : 1);
}

/** Progress of a big download (a runtime, a mod): a bar and "received / total MB". */
function DownloadBar({ done, total }: { done: number; total: number | null }) {
  const pct = total ? Math.min(100, Math.floor((done * 100) / total)) : null;
  return (
    <div className="download-progress" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct ?? undefined}>
      <div className={`download-progress-track${pct === null ? " indeterminate" : ""}`}>
        <div className="download-progress-fill" style={pct === null ? undefined : { width: `${pct}%` }} />
      </div>
      <span className="download-progress-text">
        {total ? `${mb(done)} / ${mb(total)} MB · ${pct}%` : `${mb(done)} MB`}
      </span>
    </div>
  );
}

/// 1234 -> "1.2k", 15300 -> "15k".
export function formatCount(n: number | undefined): string {
  const v = Number(n) || 0;
  if (v >= 1e6) return (v / 1e6).toFixed(v >= 1e7 ? 0 : 1).replace(/\.0$/, "") + "M";
  if (v >= 1e3) return (v / 1e3).toFixed(v >= 1e4 ? 0 : 1).replace(/\.0$/, "") + "k";
  return String(v);
}

export function modMonogram(name: string): string {
  const words = name.trim().split(/[\s_-]+/).filter(Boolean);
  if (words.length >= 2) return (words[0][0] + words[1][0]).toUpperCase();
  return name.slice(0, 2).toUpperCase() || "VM";
}

function injectViperModApi(html: string, modName: string): string {
  const safeName = JSON.stringify(modName).replace(/</g, "\\u003c");
  const shim = `<script>(function(){
  if (window.viperMod) return;
  let currentConfig = null;
  const listeners = [];
  const waiters = [];
  const rpcWaiters = {};
  let rpcSeq = 1;
  function callRpc(kind, payload) {
    return new Promise(function(resolve, reject) {
      const reqId = "rpc_" + (rpcSeq++) + "_" + Date.now();
      rpcWaiters[reqId] = { resolve: resolve, reject: reject };
      window.parent.postMessage({ type: "viper_mod_rpc", kind: kind, reqId: reqId, payload: payload || {} }, "*");
    });
  }
  function b64ToBytes(b64) {
    const bin = atob(b64 || "");
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }
  function parseValue(v) {
    if (v.startsWith('"')) {
      let out = "";
      for (let i = 1; i < v.length; i++) {
        const c = v[i];
        if (c === '"') return out;
        if (c === "\\\\") {
          const n = v[++i] || "";
          out += n === "n" ? "\\n" : n === "t" ? "\\t" : n;
          continue;
        }
        out += c;
      }
      return out;
    }
    if (v.startsWith("'")) {
      const end = v.indexOf("'", 1);
      return end < 0 ? v.slice(1) : v.slice(1, end);
    }
    const hash = v.indexOf("#");
    return (hash < 0 ? v : v.slice(0, hash)).trim();
  }
  function parseToml(text) {
    const out = {};
    let sec = "mod";
    for (const raw of String(text || "").split(/\\r?\\n/)) {
      const line = raw.trim();
      if (!line || line.startsWith("#")) continue;
      if (line.startsWith("[") && line.endsWith("]")) {
        sec = line.slice(1, -1).trim();
        if (!out[sec]) out[sec] = {};
        continue;
      }
      const eq = line.indexOf("=");
      if (eq <= 0) continue;
      const k = line.slice(0, eq).trim();
      const rv = line.slice(eq + 1).trim();
      if (!out[sec]) out[sec] = {};
      const quoted = rv.startsWith('"') || rv.startsWith("'");
      const v = parseValue(rv);
      if (!quoted && (v === "true" || v === "false")) {
        out[sec][k] = v === "true";
      } else if (!quoted && /^-?\\d+(\\.\\d+)?$/.test(v)) {
        out[sec][k] = Number(v);
      } else {
        out[sec][k] = v;
      }
    }
    return out;
  }
  function serializeToml(obj) {
    const lines = [];
    for (const [sec, entries] of Object.entries(obj || {})) {
      if (!entries || typeof entries !== "object") continue;
      const keys = Object.keys(entries).filter((k) => entries[k] !== undefined && entries[k] !== null);
      if (keys.length === 0) continue;
      lines.push("[" + sec + "]");
      for (const k of keys) {
        const val = entries[k];
        if (typeof val === "boolean" || typeof val === "number") {
          lines.push(k + " = " + String(val));
        } else {
          const esc = String(val).replace(/\\\\/g, "\\\\\\\\").replace(/"/g, '\\\\"');
          lines.push(k + ' = "' + esc + '"');
        }
      }
      lines.push("");
    }
    return lines.join("\\n");
  }
  window.addEventListener("message", function(e) {
    if (e.data && e.data.type === "viper_mod_reply" && e.data.reqId && rpcWaiters[e.data.reqId]) {
      const w = rpcWaiters[e.data.reqId];
      delete rpcWaiters[e.data.reqId];
      if (e.data.ok) w.resolve(e.data.payload);
      else w.reject(new Error(String(e.data.payload || "RPC failed")));
      return;
    }
    if (e.data && e.data.type === "viper_mod_config" && typeof e.data.config === "string") {
      currentConfig = e.data.config;
      const parsed = parseToml(currentConfig);
      while (waiters.length) {
        const resolve = waiters.shift();
        try { resolve(currentConfig); } catch (_) {}
      }
      for (const fn of listeners) {
        try { fn(currentConfig, parsed); } catch (_) {}
      }
    }
  });
  window.viperMod = {
    name: ${safeName},
    getConfig: function() {
      if (currentConfig !== null) return Promise.resolve(currentConfig);
      return new Promise(function(resolve) {
        waiters.push(resolve);
        window.parent.postMessage({ type: "viper_mod_get_config" }, "*");
      });
    },
    getParsed: function() {
      return window.viperMod.getConfig().then(parseToml);
    },
    save: function(tomlString) {
      currentConfig = String(tomlString || "");
      window.parent.postMessage({ type: "viper_mod_save", config: currentConfig }, "*");
    },
    saveParsed: function(obj) {
      window.viperMod.save(serializeToml(obj));
    },
    onConfig: function(fn) {
      if (typeof fn !== "function") return;
      listeners.push(fn);
      if (currentConfig !== null) {
        try { fn(currentConfig, parseToml(currentConfig)); } catch (_) {}
      } else {
        window.parent.postMessage({ type: "viper_mod_get_config" }, "*");
      }
    },
    listFiles: function(subdir) {
      return callRpc("list_files", { subdir: String(subdir || "") });
    },
    readFile: function(relPath) {
      return callRpc("read_file", { path: String(relPath || "") }).then(b64ToBytes);
    },
    importFile: function(subdir) {
      return callRpc("import_file", { subdir: String(subdir || "") });
    }
  };
})();</script>`;
  if (/<head[^>]*>/i.test(html)) {
    return html.replace(/<head[^>]*>/i, (m) => `${m}\n${shim}`);
  }
  return `${shim}\n${html}`;
}

function StepIcon({ state }: { state: StepState }) {
  if (state === "done") {
    return (
      <span className="step-icon done" aria-label={t("app.step.done")}>
        <svg viewBox="0 0 16 16" width="12" height="12" fill="none">
          <path d="M3.2 8.4L6.4 11.6L12.8 4.8" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </span>
    );
  }
  if (state === "now") {
    return (
      <span className="step-icon now" aria-label={t("app.step.now")}>
        <span className="pulse-dot" />
      </span>
    );
  }
  if (state === "waiting") {
    return (
      <span className="step-icon waiting" aria-label={t("app.step.waiting")}>
        <span className="waiting-dot" />
      </span>
    );
  }
  if (state === "failed") {
    return (
      <span className="step-icon failed" aria-label={t("app.step.failed")}>
        <svg viewBox="0 0 16 16" width="11" height="11" fill="none">
          <path d="M4 4L12 12M12 4L4 12" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" />
        </svg>
      </span>
    );
  }
  if (state === "skipped") {
    return (
      <span className="step-icon skipped" aria-label={t("app.step.skipped")}>
        <span className="skip-dash" />
      </span>
    );
  }
  return <span className="step-icon todo" aria-label={t("app.step.todo")} />;
}

function baseFileName(filePath: string): string {
  const parts = filePath.split(/[\\/]/);
  return parts[parts.length - 1] || filePath;
}

interface FilePickerFieldProps {
  label: string;
  target: string;
  accept: string;
  emptyLabel: string;
  hint: string;
  value: string;
  isNative: boolean;
  onChange: (value: string) => void;
}

/// Discord usernames: trimmed, no leading "@", lowercased unless it is a legacy `name#1234`.
export function normalizeDiscordUsername(raw: string): string {
  let v = raw.trim().replace(/^@+/, "");
  if (!v.includes("#")) v = v.toLowerCase();
  return v;
}

/// Why a Discord username is not acceptable, or null when it is. Mirrors the server check.
export function discordUsernameError(raw: string): string | null {
  const v = normalizeDiscordUsername(raw);
  if (!v) return t("app.upload.discord.required");
  if (/^(?!.*\.\.)[a-z0-9_.]{2,32}$/.test(v) || /^[^@#:`]{2,32}#\d{4}$/.test(v)) return null;
  return t("app.upload.discord.invalid");
}

/** The hint under a mod's GitHub source field, in the current language. */
export function githubSourceHint(): string {
  return t("app.upload.source.hint");
}


/// Why a mod's GitHub source link is not acceptable, or null when it is. Mirrors the server check:
/// https only, host exactly github.com, at least an owner and a repo.
export function githubSourceError(raw: string): string | null {
  const s = raw.trim();
  if (!s) return t("app.upload.source.required");
  let u: URL | null = null;
  try {
    u = new URL(s);
  } catch {
    u = null;
  }
  if (!u || s.length > 300 || /\s/.test(s) || !/^https:\/\/github\.com\//i.test(s) || u.host !== "github.com" || u.username || u.password) {
    return t("app.upload.source.invalid", { example: "https://github.com/owner/repo" });
  }
  const [owner, repo] = u.pathname.split("/").filter(Boolean);
  if (!owner || !repo || !/^[A-Za-z0-9][A-Za-z0-9-]{0,38}$/.test(owner) || !/^[A-Za-z0-9._-]{1,100}$/.test(repo) || repo === "." || repo === "..") {
    return t("app.upload.source.needsRepo", { example: "https://github.com/owner/repo" });
  }
  return null;
}

/// The GitHub profile URL of a source link's owner (https://github.com/owner), or null when the
/// link has no valid owner yet. Used to fill the Author GitHub field from the source repo.
export function githubOwnerUrl(raw: string): string | null {
  let u: URL;
  try {
    u = new URL(raw.trim());
  } catch {
    return null;
  }
  if (u.protocol !== "https:" || u.host !== "github.com") return null;
  const [owner] = u.pathname.split("/").filter(Boolean);
  return owner && /^[A-Za-z0-9][A-Za-z0-9-]{0,38}$/.test(owner) ? `https://github.com/${owner}` : null;
}

export function FilePickerField({
  label,
  target,
  accept,
  emptyLabel,
  hint,
  value,
  isNative,
  onChange,
}: FilePickerFieldProps) {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const triggerPick = () => {
    if (isNative) {
      send({ type: "pick_file", target });
    } else {
      inputRef.current?.click();
    }
  };

  return (
    <div className="modal-field">
      <label>{label}</label>
      {!isNative && (
        <input
          ref={inputRef}
          type="file"
          accept={accept}
          style={{ display: "none" }}
          onChange={(e) => {
            const file = e.target.files?.[0];
            if (file) onChange(file.name);
            e.target.value = "";
          }}
        />
      )}
      <div
        className={`file-picker ${value ? "has-file" : ""}`}
        role="button"
        tabIndex={0}
        title={value || emptyLabel}
        onClick={triggerPick}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            triggerPick();
          }
        }}
      >
        <span className="file-picker-icon" aria-hidden="true">
          <svg viewBox="0 0 16 16" width="16" height="16" fill="none">
            <path
              d="M8 10.5V3M8 3L5.2 5.8M8 3L10.8 5.8M3 11.5V12.5C3 13 3.4 13.5 4 13.5H12C12.6 13.5 13 13 13 12.5V11.5"
              stroke="currentColor"
              strokeWidth="1.5"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </span>
        <div className="file-picker-text">
          <span className="file-picker-name">
            {value ? baseFileName(value) : emptyLabel}
          </span>
          <span className="file-picker-sub">{value ? t("app.filePicker.replace") : hint}</span>
        </div>
        <div className="file-picker-actions" onClick={(e) => e.stopPropagation()}>
          <button type="button" className="btn-ghost btn-xs" onClick={triggerPick}>
            {value ? t("app.filePicker.change") : t("app.filePicker.browse")}
          </button>
          {value && (
            <button
              type="button"
              className="file-picker-clear"
              aria-label={t("app.filePicker.clear", { field: label })}
              onClick={() => onChange("")}
            >
              ×
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** The settings' language picker: Auto (the detected language) or one in its own name. */
function LanguagePicker({ choice, detected, onChange }: { choice: string; detected?: string; onChange: (code: string) => void }) {
  const auto = byCode(resolveLanguage("auto", detected));
  const picked = byCode(resolveLanguage(choice, detected));
  return (
    <label className="language-picker" title={t("core.language.title")}>
      <span className="language-picker-label">{t("core.language.label")}</span>
      <select value={choice === "auto" || !byCode(choice) ? "auto" : byCode(choice)!.code} onChange={(e) => onChange(e.target.value)}>
        <option value="auto">{t("core.language.auto", { language: auto?.native ?? "English" })}</option>
        {LANGUAGES.map((l) => (
          <option key={l.code} value={l.code} lang={l.code} dir={l.rtl ? "rtl" : "ltr"}>
            {l.native}
            {l.inGame ? "" : ` (${t("core.language.inGameEnglish")})`}
          </option>
        ))}
      </select>
      {picked && !picked.inGame && (
        <span className="language-picker-note">{t("core.language.inGameNote", { language: picked.native })}</span>
      )}
    </label>
  );
}

/** The game's own language (`[viper] game_language`): Off, Auto, Match VIper language, or one of the game's. */
function GameLanguagePicker({
  choice,
  detected,
  viperLanguage,
  onChange,
}: {
  choice: string;
  detected?: string;
  viperLanguage: string;
  onChange: (code: string) => void;
}) {
  const detectedCode = resolveLanguage("auto", detected);
  const autoGame = gameLanguageFor(detectedCode);
  const matchGame = gameLanguageFor(viperLanguage);
  const known = ["off", "auto", "match", ...GAME_LANGUAGES.map((g) => g.code)];
  const value = known.includes(choice) ? choice : "off";
  return (
    <label className="language-picker" title={t("core.gameLanguage.title")}>
      <span className="language-picker-label">{t("core.gameLanguage.label")}</span>
      <select value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="off">{t("core.gameLanguage.off")}</option>
        <option value="auto">
          {autoGame
            ? t("core.gameLanguage.auto", { language: autoGame.native })
            : t("core.gameLanguage.autoNone", { language: byCode(detectedCode)?.native ?? detectedCode })}
        </option>
        {(matchGame || value === "match") && (
          <option value="match">
            {t("core.gameLanguage.match", { language: (matchGame ?? gameLanguageFor("en"))!.native })}
          </option>
        )}
        {GAME_LANGUAGES.map((g) => (
          <option key={g.code} value={g.code} lang={g.code}>
            {g.native}
          </option>
        ))}
      </select>
      {value !== "off" && <span className="language-picker-note">{t("core.gameLanguage.note")}</span>}
    </label>
  );
}

export default function App() {
  const isNative = typeof window !== "undefined" && Boolean(window.ipc);
  const [state, setState] = useState<LauncherState>(() => window.__VIPER_STATE__ ?? DEMO_STATE);
  // The language for this render (the catalogs are read through `t` below).
  setLanguage(resolveLanguage(state.language, state.detectedLanguage));
  const [tab, setTab] = useState<TabId>("play");
  const [changelogFocus, setChangelogFocus] = useState<string | null>(null);
  const [drawerOpen, setDrawerOpen] = useState(true);
  const [search, setSearch] = useState("");
  const [installedSearch, setInstalledSearch] = useState("");
  // The search bar gets its backdrop only once it is pinned to the top while scrolling.
  const searchSentinelRef = useRef<HTMLDivElement | null>(null);
  const [searchStuck, setSearchStuck] = useState(false);
  useEffect(() => {
    const sentinel = searchSentinelRef.current;
    if (!sentinel || typeof IntersectionObserver === "undefined") {
      setSearchStuck(false);
      return;
    }
    const root = sentinel.closest(".content");
    const observer = new IntersectionObserver(
      ([entry]) => setSearchStuck(!entry.isIntersecting),
      // The bar sticks at top: -24px, so treat the sentinel as visible 24px above the edge.
      { root, rootMargin: "24px 0px 0px 0px", threshold: 0 },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [tab]);
  const [creatorFilter, setCreatorFilter] = useState<CreatorFilter>("all");
  const [statusFilter, setStatusFilter] = useState<MarketplaceStatusFilter>("all");
  const [selectedTag, setSelectedTag] = useState<string | null>(null);
  const [sortBy, setSortBy] = useState<MarketplaceSort>("default");
  const [frameworkFilter, setFrameworkFilter] = useState<"all" | "viper" | "vise" | "external">("all");
  const [favoriteMods, setFavoriteMods] = useState<Set<string>>(() => loadFavoriteMods());
  const toggleFavoriteMod = (id: string) => {
    setFavoriteMods((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      saveFavoriteMods(next);
      // The launcher keeps them (its page is about:blank, where localStorage throws).
      send({ type: "set_favorite_mods", ids: Array.from(next) });
      return next;
    });
  };
  const hostFavorites = state.favoriteMods;
  useEffect(() => {
    if (Array.isArray(hostFavorites)) setFavoriteMods(new Set(hostFavorites));
  }, [hostFavorites ? hostFavorites.join("\u0000") : null]);
  const clearMarketplaceFilters = () => {
    setSearch("");
    setCreatorFilter("all");
    setFrameworkFilter("all");
    setStatusFilter("all");
    setSelectedTag(null);
  };
  const [inspectStoreId, setInspectStoreId] = useState<string | null>(null);
  const [externalPromptMod, setExternalPromptMod] = useState<StoreModItem | null>(null);
  const [accountOpen, setAccountOpen] = useState(false);
  const openAccount = useCallback(() => setAccountOpen(true), []);
  const closeAccount = useCallback(() => setAccountOpen(false), []);
  useEffect(() => {
    if (!externalPromptMod) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setExternalPromptMod(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [externalPromptMod]);
  // The mod details scroll inside the dialog: focus its body on open so the wheel, arrows,
  // Page Up/Down and Space scroll it straight away, and Escape closes it.
  const inspectBodyRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!inspectStoreId) return;
    inspectBodyRef.current?.scrollTo({ top: 0 });
    inspectBodyRef.current?.focus({ preventScroll: true });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !externalPromptMod) setInspectStoreId(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inspectStoreId, externalPromptMod]);
  const [selectedMod, setSelectedMod] = useState<string | null>(null);
  const [rawMode, setRawMode] = useState(false);
  const [draftConfig, setDraftConfig] = useState("");
  const [draftEntries, setDraftEntries] = useState<ParsedEntry[]>([]);
  const [savedNotice, setSavedNotice] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [addModal, setAddModal] = useState<null | "victory" | "custom">(null);
  const [runtimeModalOpen, setRuntimeModalOpen] = useState(false);
  const [rtName, setRtName] = useState("");
  const [rtValue, setRtValue] = useState("");
  useEffect(() => {
    if (!runtimeModalOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setRuntimeModalOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [runtimeModalOpen]);
  const [sugName, setSugName] = useState("");
  const [sugVersion, setSugVersion] = useState("0.1.0");
  const [sugDesc, setSugDesc] = useState("");
  const [sugAuthor, setSugAuthor] = useState("");
  // Private: only moderators (and the developer in My Mods) see it. Required on every upload.
  const [sugDiscordUser, setSugDiscordUser] = useState("");
  const [sugGithub, setSugGithub] = useState("");
  const [sugVideo, setSugVideo] = useState("");
  const [sugSource, setSugSource] = useState("");
  const [sugClosedSource, setSugClosedSource] = useState(false);
  const [sugFramework, setSugFramework] = useState<"viper" | "vise">("viper");
  const [sugDll, setSugDll] = useState("");
  const [sugUi, setSugUi] = useState("");
  const [sugThumb, setSugThumb] = useState("");
  // My Mods: "Upload New Version" of this live mod (null: a new mod).
  const [sugUpdatesId, setSugUpdatesId] = useState<string | null>(null);
  const [devThumb, setDevThumb] = useState("");
  useEffect(() => {
    if (state.suggestionResult) setSugUpdatesId(null);
  }, [state.suggestionResult]);
  const [updating, setUpdating] = useState(false);
  const [highlightGameDir, setHighlightGameDir] = useState(false);
  const gameDirBtnRef = useRef<HTMLButtonElement | null>(null);
  const highlightTimerRef = useRef<number | null>(null);
  const iframeRef = useRef<HTMLIFrameElement | null>(null);

  const requireGameDir = () => {
    setInspectStoreId(null);
    if (!state.overlayMode) {
      setTab("play");
    }
    setHighlightGameDir(false);
    window.requestAnimationFrame(() => {
      setHighlightGameDir(true);
      gameDirBtnRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
      gameDirBtnRef.current?.focus();
    });
    if (highlightTimerRef.current) {
      window.clearTimeout(highlightTimerRef.current);
    }
    highlightTimerRef.current = window.setTimeout(() => {
      setHighlightGameDir(false);
    }, 1900);
  };

  const copyText = (key: string, text: string) => {
    navigator.clipboard?.writeText(text).catch(() => {});
    setCopiedKey(key);
    setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 2000);
  };

  const [customEnvDraft, setCustomEnvDraft] = useState(state.customEnvVars ?? "");
  const [customArgsDraft, setCustomArgsDraft] = useState(state.customLaunchArgs ?? "");

  useEffect(() => {
    setCustomEnvDraft(state.customEnvVars ?? "");
  }, [state.customEnvVars]);

  useEffect(() => {
    setCustomArgsDraft(state.customLaunchArgs ?? "");
  }, [state.customLaunchArgs]);

  const TOAST_DURATION_MS = 4500;
  const [activeToast, setActiveToast] = useState<{ id: number; text: string } | null>(null);
  const [toastPaused, setToastPaused] = useState(false);
  const toastSeqRef = useRef(0);
  const toastTimerRef = useRef<number | null>(null);
  const toastRemainingRef = useRef(TOAST_DURATION_MS);
  const toastStartedAtRef = useRef(0);

  const dismissToast = () => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
      toastTimerRef.current = null;
    }
    setToastPaused(false);
    setActiveToast(null);
  };

  const triggerToast = (text: string) => {
    const trimmed = text.trim();
    if (!trimmed) return;
    toastRemainingRef.current = TOAST_DURATION_MS;
    setToastPaused(false);
    setActiveToast({ id: ++toastSeqRef.current, text: trimmed });
  };

  useEffect(() => {
    if (!activeToast) {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
        toastTimerRef.current = null;
      }
      return;
    }
    if (toastPaused) {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
        toastTimerRef.current = null;
      }
      return;
    }
    toastStartedAtRef.current = Date.now();
    toastTimerRef.current = window.setTimeout(() => {
      toastTimerRef.current = null;
      setActiveToast(null);
    }, Math.max(0, toastRemainingRef.current));
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
        toastTimerRef.current = null;
      }
    };
  }, [activeToast, toastPaused]);

  useEffect(() => {
    if (!state.toast) return;
    triggerToast(state.toast);
    setState((prev) => (prev.toast ? { ...prev, toast: null } : prev));
  }, [state.toast]);

  useEffect(() => {
    window.__viperUpdate = (next: LauncherState) => {
      if (next.toast) {
        triggerToast(next.toast);
      }
      setState({ ...next, toast: null });
    };
    window.__viperFilePicked = (target: string, path: string) => {
      if (target === "suggestion_dll" || target === "suggestion_vise") setSugDll(path);
      else if (target === "suggestion_ui") setSugUi(path);
      else if (target === "suggestion_thumb") setSugThumb(path);
      else if (target === "dev_thumb") setDevThumb(path);
      else if (target === "victory_exe") setRtValue(path);
    };
    send({ type: "ready" });
    return () => {
      delete window.__viperUpdate;
      delete window.__viperFilePicked;
    };
  }, []);

  // Structured UI layout / modal / JS-error diagnostics reported to launcher.log (and uploaded on
  // anomalies for Beta Testers so we can verify every UI fix across real player DPIs/resolutions).
  const sentUiDiagRef = useRef<Set<string>>(new Set());
  const sendUiDiag = useCallback((event: string, detail: string, anomaly = false) => {
    const key = `${event}|${anomaly ? "1" : "0"}|${detail}`;
    if (sentUiDiagRef.current.has(key)) return;
    if (sentUiDiagRef.current.size >= 64) sentUiDiagRef.current.clear();
    sentUiDiagRef.current.add(key);
    send({ type: "ui_diag", event, detail, anomaly });
  }, []);

  useEffect(() => {
    const onError = (e: ErrorEvent) => {
      const msg = `${e.message || "error"}@${e.lineno || 0}:${e.colno || 0}`.slice(0, 300);
      sendUiDiag("js_error", msg, true);
    };
    const onRejection = (e: PromiseRejectionEvent) => {
      const reason = String(e.reason ?? "unknown").slice(0, 300);
      sendUiDiag("js_rejection", reason, true);
    };
    window.addEventListener("error", onError);
    window.addEventListener("unhandledrejection", onRejection);
    return () => {
      window.removeEventListener("error", onError);
      window.removeEventListener("unhandledrejection", onRejection);
    };
  }, [sendUiDiag]);

  useEffect(() => {
    let rafId = 0;
    let timerId: number | null = null;
    const measureLayout = () => {
      const vw = Math.round(window.innerWidth);
      const vh = Math.round(window.innerHeight);
      const dpr = Number((window.devicePixelRatio || 1).toFixed(2));
      const drawer = document.querySelector(".drawer") as HTMLElement | null;
      const drawerSH = drawer ? Math.round(drawer.scrollHeight) : 0;
      const drawerCH = drawer ? Math.round(drawer.clientHeight) : 0;
      const drawerOverflow = Boolean(drawer && drawerSH > drawerCH + 2);
      const footer = document.querySelector(".drawer-footer") as HTMLElement | null;
      const betaToggle = document.querySelector(".drawer-footer .beta-toggle") as HTMLElement | null;
      const footerRect = (betaToggle || footer)?.getBoundingClientRect();
      const betaBottom = footerRect ? Math.round(footerRect.bottom) : 0;
      const betaClipped = Boolean(footerRect && footerRect.height > 0 && betaBottom > vh + 2);
      const playAgainBtn = state.failed
        ? document.querySelector(".cta-row .btn-play, .problem-actions .btn-primary, .cta-row .btn-primary")
        : null;
      const playAgainPresent = !state.failed || Boolean(playAgainBtn);
      const anomaly = betaClipped || !playAgainPresent;
      sendUiDiag(
        "layout",
        `vp=${vw}x${vh}@${dpr} mode=${state.overlayMode ? "overlay" : "desktop"} failed=${state.failed ? 1 : 0} tab=${tab} drawer=${drawerSH}/${drawerCH} overflow=${drawerOverflow ? 1 : 0} betaBottom=${betaBottom}/${vh} betaClipped=${betaClipped ? 1 : 0} playAgain=${playAgainPresent ? 1 : 0}`,
        anomaly,
      );
    };
    const schedule = () => {
      if (timerId !== null) window.clearTimeout(timerId);
      timerId = window.setTimeout(() => {
        rafId = window.requestAnimationFrame(measureLayout);
      }, 180);
    };
    schedule();
    window.addEventListener("resize", schedule);
    return () => {
      window.removeEventListener("resize", schedule);
      if (timerId !== null) window.clearTimeout(timerId);
      if (rafId) window.cancelAnimationFrame(rafId);
    };
  }, [sendUiDiag, state.failed, state.overlayMode, tab]);

  useEffect(() => {
    const activeModal = runtimeModalOpen
      ? "choose_runtime"
      : addModal
        ? `add_runtime_${addModal}`
        : externalPromptMod
          ? "external_mod"
          : inspectStoreId
            ? "store_detail"
            : accountOpen
              ? "account"
              : null;
    if (!activeModal) return;
    const rafId = window.requestAnimationFrame(() => {
      const backdrop = document.querySelector(".modal-backdrop") as HTMLElement | null;
      const card = (backdrop?.firstElementChild as HTMLElement | null) ?? backdrop;
      if (!card) return;
      const r = card.getBoundingClientRect();
      const vw = Math.round(window.innerWidth);
      const vh = Math.round(window.innerHeight);
      const offscreen = r.left < -2 || r.top < -2 || r.right > vw + 2 || r.bottom > vh + 2;
      const drawer = document.querySelector(".drawer") as HTMLElement | null;
      const cx = Math.min(Math.max(Math.round(r.left + r.width / 2), 1), Math.max(vw - 1, 1));
      const cy = Math.min(Math.max(Math.round(r.top + r.height / 2), 1), Math.max(vh - 1, 1));
      const hitCenter = document.elementFromPoint(cx, cy);
      const lx = Math.min(Math.max(Math.round(r.left + Math.min(24, r.width / 4)), 1), Math.max(vw - 1, 1));
      const hitLeft = document.elementFromPoint(lx, cy);
      const occludedBySidebar = Boolean(
        drawer && ((hitCenter && drawer.contains(hitCenter)) || (hitLeft && drawer.contains(hitLeft))),
      );
      const anomaly = offscreen || occludedBySidebar;
      sendUiDiag(
        "modal_open",
        `name=${activeModal} rect=${Math.round(r.left)},${Math.round(r.top)},${Math.round(r.width)}x${Math.round(r.height)} vp=${vw}x${vh} offscreen=${offscreen ? 1 : 0} occludedBySidebar=${occludedBySidebar ? 1 : 0}`,
        anomaly,
      );
    });
    return () => window.cancelAnimationFrame(rafId);
  }, [sendUiDiag, runtimeModalOpen, addModal, inspectStoreId, externalPromptMod, accountOpen]);

  // Transparent viewport background + Escape close + prevent Chromium Ctrl+R reload in overlay mode.
  const [overlayKeyCapturing, setOverlayKeyCapturing] = useState(false);
  const overlayInitializedTabRef = useRef(false);
  const overlayShellRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const isOv = Boolean(state.overlayMode);
    document.documentElement.classList.toggle("viper-overlay-mode", isOv);
    if (isOv && !overlayInitializedTabRef.current) {
      overlayInitializedTabRef.current = true;
      setTab("installed");
    }
    if (!isOv) return;
    const configuredOverlayKey = (state.overlayHotkey ?? "F10").trim();
    const onKeyDown = (e: KeyboardEvent) => {
      if (overlayKeyCapturing) return;
      const keyLower = e.key.toLowerCase();
      // Suppress browser reload / menubar activation on Ctrl+R, Cmd+R, and the configured
      // overlay hotkey (the native host toggles the overlay at 16 ms so both loading screens and
      // in-game work without races).
      const pressedChord = keyboardEventToChord(e);
      const matchesPrimary =
        configuredOverlayKey !== "" &&
        configuredOverlayKey.toLowerCase() !== "none" &&
        pressedChord !== null &&
        pressedChord.toLowerCase() === configuredOverlayKey.toLowerCase();
      if (matchesPrimary || ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && keyLower === "r")) {
        e.preventDefault();
        e.stopPropagation();
        return;
      }
      if (e.key === "Escape") {
        const tag = (e.target as HTMLElement | null)?.tagName;
        if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
        if (addModal || accountOpen || runtimeModalOpen) return;
        e.preventDefault();
        send({ type: "close_overlay" });
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [state.overlayMode, state.overlayHotkey, overlayKeyCapturing, addModal, accountOpen, runtimeModalOpen]);

  // Report the modal card's exact device-pixel rect so the native DWM blur backdrop window sits
  // strictly behind the rounded modal card (identical to mp-ui's PanelHost.tsx).
  useEffect(() => {
    const el = overlayShellRef.current;
    if (!state.overlayMode || !state.overlayOpen || !el) return;
    const report = () => {
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) return;
      const k = window.devicePixelRatio || 1;
      send({
        type: "overlay_rect",
        x: Math.round(r.left * k),
        y: Math.round(r.top * k),
        w: Math.round(r.width * k),
        h: Math.round(r.height * k),
        radius: Math.round(10 * k),
      });
    };
    report();
    const ro = new ResizeObserver(report);
    ro.observe(el);
    const t = window.setTimeout(report, 300);
    window.addEventListener("resize", report);
    return () => {
      ro.disconnect();
      window.clearTimeout(t);
      window.removeEventListener("resize", report);
    };
  }, [state.overlayMode, state.overlayOpen]);

  // Currently open mod settings page on the Mod Settings tab (null = show poster grid).
  const activeMod = useMemo(() => {
    if (!selectedMod) return null;
    return state.installedMods.find((m) => m.name === selectedMod) ?? null;
  }, [state.installedMods, selectedMod]);

  useEffect(() => {
    if (activeMod) {
      setDraftConfig(activeMod.configText);
      setDraftEntries(parseSimpleToml(activeMod.configText));
      setRawMode(false);
      setSavedNotice(null);
    }
  }, [activeMod?.name, activeMod?.configText]);

  // Push updated config to an already-loaded custom UI iframe whenever it changes.
  useEffect(() => {
    if (!activeMod?.customUiHtml) return;
    iframeRef.current?.contentWindow?.postMessage(
      { type: "viper_mod_config", name: activeMod.name, config: activeMod.configText },
      "*"
    );
  }, [activeMod?.name, activeMod?.configText, activeMod?.customUiHtml]);

  // Listen for postMessage from sandboxed mod custom UI iframes.
  useEffect(() => {
    const win = window as unknown as {
      __viperModReply?: (reqId: string, ok: boolean, payload: unknown) => void;
    };
    win.__viperModReply = (reqId: string, ok: boolean, payload: unknown) => {
      iframeRef.current?.contentWindow?.postMessage(
        { type: "viper_mod_reply", reqId, ok, payload },
        "*"
      );
    };
    const onMessage = (e: MessageEvent) => {
      if (!activeMod) return;
      const data = e.data;
      if (!data || typeof data !== "object") return;
      if (data.type === "viper_mod_save" && typeof data.config === "string") {
        handleSaveModConfig(activeMod.name, data.config);
      } else if (data.type === "viper_mod_get_config") {
        iframeRef.current?.contentWindow?.postMessage(
          { type: "viper_mod_config", name: activeMod.name, config: activeMod.configText },
          "*"
        );
      } else if (data.type === "viper_mod_rpc" && typeof data.reqId === "string") {
        const p = data.payload || {};
        if (data.kind === "list_files") {
          send({ type: "mod_list_files", req_id: data.reqId, subdir: String(p.subdir || "") });
        } else if (data.kind === "read_file") {
          send({ type: "mod_read_file", req_id: data.reqId, path: String(p.path || "") });
        } else if (data.kind === "import_file") {
          send({ type: "mod_import_file", req_id: data.reqId, subdir: String(p.subdir || "") });
        }
      }
    };
    window.addEventListener("message", onMessage);
    return () => {
      window.removeEventListener("message", onMessage);
      delete win.__viperModReply;
    };
  }, [activeMod]);

  const handleOpenTab = (next: TabId, focusVersion: string | null = null) => {
    setTab(next);
    setChangelogFocus(next === "changelog" ? focusVersion : null);
    if (next === "marketplace" && isNative && state.storeMods.length === 0 && !state.storeLoading) {
      send({ type: "store_refresh" });
    } else if (next === "marketplace" && !state.purchases?.loading) {
      // Bought something in the browser meanwhile: Owned shows without pressing Refresh purchases.
      send({ type: "purchases_refresh" });
    }
    if (next === "mymods" && isNative && state.devSignedIn) {
      send({ type: "dev_refresh" });
    }
    if (next === "installed" || next === "keybinds") {
      if (next === "installed") setSelectedMod(null);
      if (isNative) {
        send({ type: "mods_refresh" });
        if (state.storeMods.length === 0 && !state.storeLoading) {
          send({ type: "store_refresh" });
        }
      }
    }
  };

  const handlePlay = () => {
    if (isNative) {
      send({ type: "play" });
    } else {
      setState((s) => ({
        ...s,
        choosing: false,
        waitingForGame: true,
        progress: 20,
        status: t("app.demo.status.exeNotFound"),
        steps: s.steps.map((st, i) => ({
          ...st,
          state: i === 0 ? "done" : i === 1 ? "waiting" : "todo",
        })),
      }));
    }
  };

  const handleQuickPlay = () => {
    if (isNative) {
      send({ type: "quick_play" });
    } else {
      setState((s) => ({
        ...s,
        choosing: false,
        status: t("app.demo.status.quickPlay"),
        toast: t("app.toast.quickPlay"),
      }));
    }
  };

  const handleClearShaders = () => {
    if (isNative) {
      send({ type: "clear_shaders" });
    } else {
      setState((s) => ({
        ...s,
        toast: t("app.toast.shadersCleared"),
      }));
    }
  };

  const handleBakeShaders = () => {
    if (isNative) {
      send({ type: "bake_shaders" });
    } else {
      setState((s) => ({
        ...s,
        toast: t("app.toast.shaderBakerOpened"),
      }));
    }
  };

  const handlePickGameExe = () => {
    if (isNative) {
      send({ type: "pick_game_exe" });
    } else {
      setState((s) => ({
        ...s,
        gameDir: "C:\\Games\\GTA6",
        waitingForGame: false,
        progress: s.waitingForGame ? 100 : s.progress,
        status: s.waitingForGame ? t("app.demo.status.starting") : t("app.demo.status.ready", { exe: "game_scarlett_master.exe" }),
        steps: s.waitingForGame
          ? s.steps.map((st, i) => ({ ...st, state: i < 5 ? "done" : "now" }))
          : s.steps,
        toast: t("app.toast.gameSelected", { exe: "game_scarlett_master.exe" }),
      }));
    }
  };

  useEffect(() => {
    if (state.failed || state.choosing) {
      setUpdating(false);
    }
  }, [state.failed, state.choosing]);

  const handleUpdateAndPlay = () => {
    setUpdating(true);
    if (isNative) {
      send({ type: "update_and_play" });
    } else {
      setState((s) => ({
        ...s,
        choosing: false,
        progress: 25,
        status: t("app.demo.status.downloading", { version: s.updateAvailable?.version ?? "" }),
        steps: s.steps.map((st, i) => ({ ...st, state: i === 0 ? "now" : "todo" })),
      }));
    }
  };

  const handleUpdateOnly = () => {
    setUpdating(true);
    if (isNative) {
      send({ type: "update_only" });
    } else {
      setState((s) => ({
        ...s,
        choosing: false,
        progress: 25,
        status: s.updateAvailable?.version
          ? t("app.demo.status.updatingOnly", { version: s.updateAvailable.version })
          : t("app.demo.status.updatingOnlyLatest"),
        steps: s.steps.map((st, i) => ({ ...st, state: i === 0 ? "now" : "todo" })),
      }));
    }
  };

  const handleNoMods = () => {
    if (isNative) {
      send({ type: "no_mods" });
    } else {
      setState((s) => ({
        ...s,
        choosing: false,
        progress: 100,
        status: t("app.demo.status.noMods"),
        steps: s.steps.map((st, i) => ({
          ...st,
          state: i === 2 ? "skipped" : i < 4 ? "done" : "now",
        })),
      }));
    }
  };

  const handleToggleBeta = () => {
    const next = !state.betaEnabled;
    setState((s) => ({ ...s, betaEnabled: next }));
    if (isNative) {
      send({ type: "toggle_beta", enabled: next });
    }
  };

  const handleToggleUploadLogs = () => {
    const next = !Boolean(state.uploadLogs);
    setState((s) => ({ ...s, uploadLogs: next }));
    if (isNative) {
      send({ type: "toggle_upload_logs", enabled: next });
    }
  };

  const handleToggleConsole = () => {
    const next = !Boolean(state.showConsole);
    setState((s) => ({ ...s, showConsole: next }));
    if (isNative) {
      send({ type: "toggle_console", enabled: next });
    }
  };

  const handleSetLanguage = (code: string) => {
    setState((s) => ({ ...s, language: code }));
    send({ type: "set_language", code });
  };

  const handleSetGameLanguage = (code: string) => {
    setState((s) => ({ ...s, gameLanguage: code }));
    send({ type: "set_game_language", code });
  };

  const handleToggleOffline = () => {
    const next = !Boolean(state.offlineMode);
    setState((s) => ({ ...s, offlineMode: next }));
    if (isNative) {
      send({ type: "toggle_offline", enabled: next });
    }
  };

  const handleTogglePerformance = () => {
    const next = !Boolean(state.performanceMode);
    setState((s) => ({
      ...s,
      performanceMode: next,
      hasSettingsBackup: next ? true : s.hasSettingsBackup,
      toast: next ? t("app.toast.performanceOn") : t("app.toast.performanceOff"),
    }));
    if (isNative) {
      send({ type: "toggle_performance", enabled: next });
    }
  };

  const handlePreloadJobsChange = (jobs: number) => {
    setState((s) => ({
      ...s,
      preloadJobs: jobs,
      toast: jobs === 0 ? t("app.toast.preloadAuto") : tn("app.toast.preloadCapped", jobs),
    }));
    if (isNative) {
      send({ type: "set_preload_jobs", jobs });
    }
  };

  const handleRestoreSettings = () => {
    setState((s) => ({
      ...s,
      performanceMode: false,
      preloadJobs: 0,
      hasSettingsBackup: false,
      toast: t("app.toast.settingsRestored"),
    }));
    if (isNative) {
      send({ type: "restore_settings" });
    }
  };

  const customRuntimeDirty =
    customEnvDraft !== (state.customEnvVars ?? "") ||
    customArgsDraft !== (state.customLaunchArgs ?? "");
  const hasCustomRuntimeSettings =
    Boolean((state.customEnvVars ?? "").trim()) ||
    Boolean((state.customLaunchArgs ?? "").trim());

  const handleSaveCustomRuntime = () => {
    setState((s) => ({
      ...s,
      customEnvVars: customEnvDraft,
      customLaunchArgs: customArgsDraft,
      toast:
        !customEnvDraft.trim() && !customArgsDraft.trim()
          ? t("app.toast.customRuntimeCleared")
          : t("app.toast.customRuntimeSaved"),
    }));
    if (isNative) {
      send({
        type: "set_custom_runtime",
        env_vars: customEnvDraft,
        launch_args: customArgsDraft,
      });
    }
  };

  const handleClearCustomRuntime = () => {
    setCustomEnvDraft("");
    setCustomArgsDraft("");
    setState((s) => ({
      ...s,
      customEnvVars: "",
      customLaunchArgs: "",
      toast: t("app.toast.customRuntimeCleared"),
    }));
    if (isNative) {
      send({ type: "set_custom_runtime", env_vars: "", launch_args: "" });
    }
  };

  const yourRuntimes = state.yourRuntimes ?? [];
  const running = state.running ?? null;
  const handleToggleRuntime = (id: string, enabled: boolean) => {
    setState((s) => ({
      ...s,
      yourRuntimes: (s.yourRuntimes ?? []).map((r) => (r.id === id ? { ...r, enabled } : r)),
    }));
    if (isNative) {
      send({ type: "set_runtime_enabled", id, enabled });
    }
  };
  const handleFindRuntime = () => {
    if (isNative) {
      send({ type: "find_runtime_folder" });
    }
  };
  const lastStartText = (st: RuntimeStatus | null) => {
    if (!st) return t("app.runtimes.lastNone");
    const when = new Date(st.startedAt * 1000).toLocaleString();
    if (st.state === "unsupported") return t("app.runtimes.lastUnsupported", { when });
    if (st.state === "running") return t("app.runtimes.lastOk", { when, count: st.modsLoaded.length });
    return t("app.runtimes.lastFailed", { when, detail: st.detail || st.state });
  };

  const shareSavesEnabled = state.shareSaves ?? true;
  const detectedSaves = state.detectedSaves ?? [];

  const handleToggleShareSaves = () => {
    const next = !shareSavesEnabled;
    setState((s) => ({
      ...s,
      shareSaves: next,
      toast: next ? t("app.toast.shareSavesOn") : t("app.toast.shareSavesOff"),
    }));
    if (isNative) {
      send({ type: "set_share_saves", enabled: next });
    }
  };

  const handleOpenSavesFolder = () => {
    if (isNative) {
      send({ type: "open_saves_folder" });
    } else {
      setState((s) => ({
        ...s,
        toast: t("app.toast.activeSaveFolder", { path: s.activeSavesPath ?? t("app.common.unknown") }),
      }));
    }
  };

  const handleScanSaves = () => {
    if (isNative) {
      send({ type: "scan_saves" });
    }
    setState((s) => ({ ...s, toast: t("app.toast.savesScanned") }));
  };

  const handleImportSaves = (sourcePath: string) => {
    if (isNative) {
      send({ type: "import_saves", source_path: sourcePath });
    } else {
      setState((s) => ({
        ...s,
        toast: t("app.toast.demoImportSaves", { path: sourcePath }),
      }));
    }
  };

  const handleBrowseImportSaves = () => {
    if (isNative) {
      send({ type: "browse_import_saves" });
    } else {
      setState((s) => ({
        ...s,
        toast: t("app.toast.demoFolderPicker"),
      }));
    }
  };

  const formatSaveSize = (bytes: number) => {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  };

  const formatSaveTime = (epoch: number) => {
    if (!epoch) return t("app.saves.noFiles");
    try {
      return new Date(epoch * 1000).toLocaleString();
    } catch {
      return "";
    }
  };

  const managedList: ManagedRuntimeInfo[] =
    state.managedRuntimes && state.managedRuntimes.length > 0
      ? state.managedRuntimes
      : [
          {
            id: "darner",
            name: "Darner",
            description: t("app.runtime.desc.darner"),
            legacy: false,
            installedVersion: null,
            releases: [],
            supportsShaderTools: true,
          },
          {
            id: "larp",
            name: "LARP",
            description: t("app.runtime.desc.larp"),
            legacy: false,
            installedVersion: null,
            releases: [],
            supportsShaderTools: false,
          },
          {
            id: "larp-amd",
            name: "LARP (AMD)",
            description: t("app.runtime.desc.larpAmd"),
            legacy: false,
            installedVersion: null,
            releases: [],
            supportsShaderTools: false,
          },
          {
            id: "revictory",
            name: "ReVIctory (AMD)",
            description: t("app.runtime.desc.revictory"),
            legacy: false,
            installedVersion: null,
            releases: [],
            supportsShaderTools: true,
          },
          {
            id: "foxhound",
            name: "FoxHound",
            description: t("app.runtime.desc.foxhound"),
            legacy: false,
            installedVersion: null,
            releases: [],
            supportsShaderTools: false,
          },
          {
            id: "victory-nvidia",
            name: t("app.runtime.victoryNvidiaLegacy", { name: "VIctory-NVIDIA" }),
            description: t("app.runtime.desc.victoryNvidia"),
            legacy: true,
            installedVersion: state.defaultVictoryVersion ?? null,
            releases: state.victoryReleases ?? [],
            supportsShaderTools: true,
          },
        ];
  const runtimeRec = state.runtimeRecommendation ?? null;
  const recRuntimeId: ManagedRuntimeId = runtimeRec?.runtime ?? "darner";
  const recRuntimeInfo = managedList.find((m) => m.id === recRuntimeId) ?? managedList[0];

  let isAutoRuntime = !state.selectedRuntime || state.selectedRuntime === "auto";
  let activeManagedId: ManagedRuntimeId | null = isAutoRuntime ? recRuntimeId : null;
  let pinnedRuntimeTag: string | null = null;
  let selectedCustomRuntime: RuntimeItem | null = null;

  if (state.selectedRuntime && state.selectedRuntime.startsWith(MANAGED_RUNTIME_PREFIX)) {
    const rest = state.selectedRuntime.slice(MANAGED_RUNTIME_PREFIX.length);
    const colon = rest.indexOf(":");
    const slug = (colon >= 0 ? rest.slice(0, colon) : rest) as ManagedRuntimeId;
    if (managedList.some((m) => m.id === slug)) {
      activeManagedId = slug;
      pinnedRuntimeTag = colon >= 0 ? rest.slice(colon + 1) : null;
    } else {
      isAutoRuntime = true;
      activeManagedId = recRuntimeId;
    }
  } else if (state.selectedRuntime && state.selectedRuntime.startsWith(VICTORY_RELEASE_PREFIX)) {
    activeManagedId = "victory-nvidia";
    pinnedRuntimeTag = state.selectedRuntime.slice(VICTORY_RELEASE_PREFIX.length);
  } else if (state.selectedRuntime) {
    selectedCustomRuntime = state.runtimes.find((rt) => rt.id === state.selectedRuntime) ?? null;
    if (!selectedCustomRuntime) {
      isAutoRuntime = true;
      activeManagedId = recRuntimeId;
    }
  }

  const activeManagedRuntime = activeManagedId
    ? managedList.find((m) => m.id === activeManagedId) ?? null
    : null;
  const activeRuntimeReleases: VictoryRelease[] = [...(activeManagedRuntime?.releases ?? [])];
  if (pinnedRuntimeTag && !activeRuntimeReleases.some((r) => r.tag === pinnedRuntimeTag)) {
    activeRuntimeReleases.unshift({ tag: pinnedRuntimeTag, publishedAt: "" });
  }
  if (
    activeManagedRuntime?.installedVersion &&
    activeManagedRuntime.installedVersion.startsWith("v") &&
    !activeRuntimeReleases.some((r) => r.tag === activeManagedRuntime.installedVersion)
  ) {
    activeRuntimeReleases.push({ tag: activeManagedRuntime.installedVersion, publishedAt: "" });
  }
  const activeLatestTag =
    activeRuntimeReleases[0]?.tag ?? activeManagedRuntime?.installedVersion ?? null;
  const activeRuntimeTitle = isAutoRuntime
    ? t("app.runtime.autoTitle", { runtime: recRuntimeInfo.name })
    : activeManagedRuntime
      ? activeManagedRuntime.name
      : selectedCustomRuntime
        ? selectedCustomRuntime.name
        : recRuntimeInfo.name;
  const activeRuntimeBadge = pinnedRuntimeTag
    ? pinnedRuntimeTag
    : selectedCustomRuntime
      ? selectedCustomRuntime.kind === "victory"
        ? selectedCustomRuntime.version ?? t("app.runtime.badge.custom")
        : t("app.runtime.badge.command")
      : activeLatestTag ?? t("app.runtime.badge.latest");
  const activeRuntimeTone = isAutoRuntime
    ? "auto"
    : activeManagedId ?? "custom";

  const handleRuntimeChange = (value: string) => {
    if (value === "__add_victory__") {
      setRtName("");
      setRtValue("");
      setAddModal("victory");
      return;
    }
    if (value === "__add_custom__") {
      setRtName("");
      setRtValue("");
      setAddModal("custom");
      return;
    }
    const id = value === "__builtin__" || value === "__auto__" || value === "auto" ? null : value;
    setState((s) => ({ ...s, selectedRuntime: id }));
    if (isNative) {
      send({ type: "select_runtime", id });
    }
  };

  const handleSubmitRuntime = () => {
    if (!addModal) return;
    const name = rtName.trim();
    const value = rtValue.trim();
    if (!name || !value) return;
    const kind = addModal;
    if (isNative) {
      send({ type: "add_runtime", kind, name, value });
    } else {
      const id = `${kind}-${Date.now()}`;
      setState((s) => ({
        ...s,
        runtimes: [...s.runtimes, { id, name, kind, value }],
        selectedRuntime: id,
        toast: t("app.toast.runtimeAdded", { name }),
      }));
    }
    setAddModal(null);
  };

  const handleRemoveRuntime = (rt: RuntimeItem) => {
    if (isNative) {
      send({ type: "remove_runtime", id: rt.id });
    } else {
      setState((s) => ({
        ...s,
        runtimes: s.runtimes.filter((r) => r.id !== rt.id),
        selectedRuntime: s.selectedRuntime === rt.id ? null : s.selectedRuntime,
        toast: t("app.toast.removed", { name: rt.name }),
      }));
    }
  };

  const isExternalMod = (m: Pick<StoreModItem, "framework">) =>
    (m.framework || "viper").trim().toLowerCase() === "external";

  const externalModUrl = (m: Pick<StoreModItem, "externalUrl" | "source">): string => {
    const raw = String(m.externalUrl || m.source || "").trim();
    return /^https?:\/\/[^\s"'<>]+$/i.test(raw) ? raw : "";
  };

  const formatExternalLinkLabel = (url: string): string => {
    try {
      const u = new URL(url);
      const host = u.hostname.replace(/^www\./i, "");
      const parts = u.pathname.split("/").filter(Boolean);
      if (host.toLowerCase() === "github.com" && parts.length >= 2) {
        return `GitHub · ${parts[0]}/${parts[1]}`;
      }
      if (parts.length >= 1) {
        return `${host}/${parts.slice(0, 2).join("/")}`;
      }
      return host;
    } catch {
      return "Developer Link";
    }
  };

  const handleStoreInstall = (id: string) => {
    const mod = state.storeMods.find((x) => x.id === id);
    if (mod && isExternalMod(mod)) {
      setExternalPromptMod(mod);
      return;
    }
    if (!state.gameDir) {
      requireGameDir();
      return;
    }
    if (isNative) {
      send({ type: "store_install", id });
    } else {
      setState((s) => ({
        ...s,
        storeMods: s.storeMods.map((m) => (m.id === id ? { ...m, installed: m.version } : m)),
        toast: t("app.toast.installed", { name: id }),
      }));
    }
  };

  const handleStoreRemove = (id: string) => {
    if (!state.gameDir) {
      requireGameDir();
      return;
    }
    if (isNative) {
      send({ type: "store_remove", id });
    } else {
      setState((s) => ({
        ...s,
        storeMods: s.storeMods.map((m) => (m.id === id ? { ...m, installed: null } : m)),
        toast: t("app.toast.removed", { name: id }),
      }));
    }
  };

  /** Replaces an installed superseded mod with its successor (settings and on/off state carry over). */
  const handleStoreMigrate = (id: string) => {
    if (!state.gameDir) {
      requireGameDir();
      return;
    }
    if (isNative) {
      send({ type: "store_migrate", id });
    } else {
      setState((s) => {
        const old = s.installedMods.find((m) => m.storeId === id);
        const next = old?.replacedBy;
        if (!old || !next) return s;
        const successor = s.storeMods.find((m) => m.id === next.id);
        const already = s.installedMods.some((m) => m.storeId === next.id);
        const migrated: InstalledModItem[] = already
          ? []
          : [
              {
                ...old,
                name: (successor?.file || next.id).replace(/\.dll$/i, ""),
                displayName: next.name,
                file: successor?.file || `${next.id}.dll`,
                storeId: next.id,
                storeVersion: next.version,
                latestVersion: next.version,
                hasUpdate: false,
                replacedBy: null,
                customUiHtml: null,
              },
            ];
        return {
          ...s,
          installedMods: [...s.installedMods.filter((m) => m !== old), ...migrated],
          storeMods: s.storeMods.map((m) =>
            m.id === id ? { ...m, installed: null } : m.id === next.id ? { ...m, installed: m.version } : m
          ),
          toast: t("app.toast.replaced", { old: old.displayName, mod: next.name, version: next.version }),
        };
      });
    }
  };

  const handleOpenModsFolder = () => {
    if (!state.gameDir) {
      requireGameDir();
      return;
    }
    send({ type: "mods_folder" });
  };

  const handleUpgradeAll = () => {
    if (!state.gameDir) {
      requireGameDir();
      return;
    }
    send({ type: "store_upgrade_all" });
  };

  const handleToggleMod = (name: string, enabled: boolean) => {
    if (isNative) {
      send({ type: "mod_toggle", name, enabled });
    } else {
      setState((s) => ({
        ...s,
        installedMods: s.installedMods.map((m) => (m.name === name ? { ...m, enabled } : m)),
      }));
    }
  };

  /** Puts back a kept build of `file` (checked against its SHA-256) and pins it. */
  const handleRollback = (file: string, sha256: string) => {
    if (isNative) send({ type: "mod_rollback", file, sha256 });
    else setState((s) => ({ ...s, toast: t("app.toast.demoRollback") }));
  };

  const handleUnpin = (file: string) => {
    if (isNative) send({ type: "mod_unpin", file });
    else
      setState((s) => ({
        ...s,
        installedMods: s.installedMods.map((m) => (m.file === file ? { ...m, pinned: null } : m)),
      }));
  };

  const handleSetBeta = (id: string, enabled: boolean) => {
    if (isNative) send({ type: "store_set_beta", id, enabled });
    else
      setState((s) => ({
        ...s,
        installedMods: s.installedMods.map((m) => (m.storeId === id ? { ...m, betaOptIn: enabled } : m)),
      }));
  };

  const handleSetBetaDefault = (enabled: boolean) => {
    if (isNative) send({ type: "store_set_beta_default", enabled });
    else setState((s) => ({ ...s, betaModsDefault: enabled }));
  };

  const handleUninstallMod = (name: string) => {
    if (isNative) {
      send({ type: "mod_uninstall", name });
    } else {
      setState((s) => {
        const target = s.installedMods.find((m) => m.name === name);
        return {
          ...s,
          installedMods: s.installedMods.filter((m) => m.name !== name),
          storeMods: s.storeMods.map((sm) =>
            target && sm.file === target.file ? { ...sm, installed: null } : sm
          ),
          toast: t("app.toast.uninstalled", { name: target?.displayName ?? name }),
        };
      });
    }
  };

  const sugUpdatesMod = sugUpdatesId ? state.devAccount?.mods.find((m) => m.id === sugUpdatesId) ?? null : null;
  // New mods need a thumbnail; a new version may keep the live one (if the mod has one).
  const sugThumbRequired = !sugUpdatesMod?.thumbnailUrl;
  const sugDiscordError = discordUsernameError(sugDiscordUser);
  const sugSourceError = sugClosedSource ? null : githubSourceError(sugSource);
  const sugMissing: string[] = [
    !sugName.trim() && t("app.upload.missing.name"),
    !sugDesc.trim() && t("app.upload.missing.description"),
    !sugAuthor.trim() && t("app.upload.missing.author"),
    sugDiscordError && t("app.upload.missing.discord"),
    sugSourceError && t("app.upload.missing.source"),
    !sugDll.trim() && t("app.upload.missing.dll"),
    sugThumbRequired && !sugThumb.trim() && t("app.upload.missing.thumbnail"),
  ].filter((x): x is string => Boolean(x));

  const handleSubmitSuggestion = () => {
    if (sugMissing.length) return;
    if (isNative) {
      send({
        type: "submit_suggestion",
        name: sugName.trim(),
        version: sugVersion.trim() || "0.1.0",
        description: sugDesc.trim(),
        author_name: sugAuthor.trim(),
        discord_username: normalizeDiscordUsername(sugDiscordUser),
        author_github: sugGithub.trim(),
        video_url: sugVideo.trim(),
        source: sugClosedSource ? "" : sugSource.trim(),
        closed_source: sugClosedSource,
        framework: sugFramework,
        dll_path: sugDll.trim(),
        ui_path: sugUi.trim(),
        thumbnail_path: sugThumb.trim(),
        updates_mod_id: sugUpdatesId || "",
      });
    } else {
      setState((s) => ({
        ...s,
        suggestionResult: t("app.upload.demoSubmitted", { mod: sugName.trim() }),
        suggestionError: null,
        toast: t("app.toast.demoSubmitted", { mod: sugName.trim() }),
      }));
    }
  };

  const handleSaveModConfig = (name: string, configText: string) => {
    if (isNative) {
      send({ type: "mod_save_config", name, config: configText });
    } else {
      setState((s) => ({
        ...s,
        installedMods: s.installedMods.map((m) => (m.name === name ? { ...m, configText } : m)),
      }));
    }
    setSavedNotice(t("app.settings.savedTo", { file: `mods/${name}.toml` }));
    setTimeout(() => setSavedNotice(null), 2500);
  };

  const updateKeyInToml = (toml: string, action: string, binding: string): string => {
    const lines = toml.split(/\r?\n/);
    let inKeys = false;
    let foundKeysSection = false;
    let replaced = false;
    const out: string[] = [];
    for (const line of lines) {
      const trimmed = line.trim();
      if (trimmed.startsWith("[") && !trimmed.startsWith("[[")) {
        if (inKeys && !replaced) {
          out.push(`${action} = "${binding}"`);
          replaced = true;
        }
        inKeys = trimmed.toLowerCase() === "[keys]";
        if (inKeys) foundKeysSection = true;
        out.push(line);
        continue;
      }
      if (inKeys) {
        const eq = trimmed.indexOf("=");
        if (eq > 0 && trimmed.slice(0, eq).trim().toLowerCase() === action.toLowerCase()) {
          out.push(`${action} = "${binding}"`);
          replaced = true;
          continue;
        }
      }
      out.push(line);
    }
    if (inKeys && !replaced) {
      out.push(`${action} = "${binding}"`);
      replaced = true;
    }
    if (!foundKeysSection) {
      if (out.length > 0 && out[out.length - 1].trim() !== "") out.push("");
      out.push("[keys]", `${action} = "${binding}"`);
    }
    return out.join("\n").trimEnd() + "\n";
  };

  const handleSetKeybind = (name: string, action: string, binding: string) => {
    if (isNative) {
      send({ type: "mod_set_keybind", name, action, binding });
    } else {
      setState((s) => ({
        ...s,
        installedMods: s.installedMods.map((m) =>
          m.name === name ? { ...m, configText: updateKeyInToml(m.configText || "", action, binding) } : m
        ),
        toast:
          binding === "none"
            ? t("app.toast.keyUnbound", { mod: name, action })
            : t("app.toast.keyBound", { mod: name, action, key: binding }),
      }));
    }
  };

  const handleResetKeybind = (name: string, action: string) => {
    if (isNative) {
      send({ type: "mod_reset_keybind", name, action });
    } else {
      const fallback = action === "menu" ? (isDefaultTrainer(name) ? "F4, M" : "F5") : "none";
      handleSetKeybind(name, action, fallback);
    }
  };

  const handleSetOverlayHotkey = useCallback((binding: string) => {
    if (isNative) {
      send({ type: "set_overlay_hotkey", binding });
    } else {
      const norm = !binding || binding.toLowerCase() === "none" ? "none" : binding;
      setState((s) => ({
        ...s,
        overlayHotkey: norm,
        toast:
          norm === "none"
            ? "VIper Overlay primary hotkey unbound (Ctrl+R still opens it)"
            : `VIper Overlay bound to ${norm}`,
      }));
    }
  }, [isNative]);

  const handleSetKeyCapturing = useCallback((active: boolean) => {
    setOverlayKeyCapturing(active);
    if (isNative) {
      send({ type: "set_key_capturing", active });
    }
  }, [isNative]);

  const handleToggleReservedKey = useCallback((key: string) => {
    if (isNative) {
      send({ type: "toggle_reserved_key", key });
    } else {
      setState((s) => {
        const cur = s.reservedKeys ?? ["F1"];
        const exists = cur.some((k) => k.toLowerCase() === key.toLowerCase());
        const next = exists
          ? cur.filter((k) => k.toLowerCase() !== key.toLowerCase())
          : [...cur, key];
        return {
          ...s,
          reservedKeys: next,
          toast: exists
            ? `Un-reserved ${key} (now bindable)`
            : `Reserved ${key} (blocked from binding & auto-assign)`,
        };
      });
    }
  }, [isNative]);

  const handleResetReservedKeys = useCallback(() => {
    if (isNative) {
      send({ type: "reset_reserved_keys" });
    } else {
      setState((s) => ({
        ...s,
        reservedKeys: ["F1"],
        toast: "Reserved keys reset to default (F1)",
      }));
    }
  }, [isNative]);

  const handleAutoAssignKeybinds = () => {
    if (isNative) {
      send({ type: "auto_assign_keybinds" });
    } else {
      setState((s) => {
        const used = new Set<string>((s.reservedKeys ?? ["F1"]).map((k) => k.toLowerCase()));
        for (const m of s.installedMods) {
          if (!m.enabled || m.native) continue;
          const keys = parseKeysSection(m.configText || "");
          for (const v of Object.values(keys)) {
            for (const p of v.split(",")) used.add(p.trim().toLowerCase());
          }
          if (isDefaultTrainer(m.name) && keys.menu === undefined) {
            used.add("f4");
            used.add("m");
          }
        }
        const candidates = ["F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
        const updated = s.installedMods.map((m) => {
          if (!m.enabled || m.native || isDefaultTrainer(m.name)) return m;
          const keys = parseKeysSection(m.configText || "");
          if (keys.menu !== undefined) return m;
          const free = candidates.find((k) => !used.has(k.toLowerCase()));
          if (!free) return m;
          used.add(free.toLowerCase());
          return { ...m, configText: updateKeyInToml(m.configText || "", "menu", free) };
        });
        return { ...s, installedMods: updated, toast: t("app.toast.autoAssigned", { keys: "F5–F12" }) };
      });
    }
  };

  const handleSaveKeyRemap = (rule: { id?: string; modName: string; trigger: string; emulate: string; label: string }) => {
    if (isNative) {
      send({
        type: "key_remap_save",
        id: rule.id ?? null,
        mod_name: rule.modName,
        trigger: rule.trigger,
        emulate: rule.emulate,
        label: rule.label,
      });
    } else {
      setState((s) => {
        const list = [...(s.keyRemaps ?? [])];
        const id = rule.id || `remap-${Date.now()}`;
        const next: KeyRemapRule = { id, modName: rule.modName, trigger: rule.trigger, emulate: rule.emulate, label: rule.label };
        const idx = list.findIndex((r) => r.id === id);
        if (idx >= 0) list[idx] = next;
        else list.push(next);
        return { ...s, keyRemaps: list, toast: `Remapped ${rule.trigger} -> ${rule.emulate} for ${rule.modName}` };
      });
    }
  };

  const handleDeleteKeyRemap = (id: string) => {
    if (isNative) {
      send({ type: "key_remap_delete", id });
    } else {
      setState((s) => ({
        ...s,
        keyRemaps: (s.keyRemaps ?? []).filter((r) => r.id !== id),
        toast: "Removed key remap.",
      }));
    }
  };

  const handleCreateProfile = (name: string) => {
    if (isNative) {
      send({ type: "profile_create", name });
    } else {
      setState((s) => {
        const modKeys: Record<string, Record<string, string>> = {};
        for (const m of s.installedMods) {
          const parsed = parseKeysSection(m.configText || "");
          if (Object.keys(parsed).length > 0) modKeys[m.name] = parsed;
        }
        const created: ModProfile = {
          id: `profile-${Date.now()}`,
          name,
          updatedAt: Date.now(),
          enabledViperMods: s.installedMods.filter((m) => m.enabled && (m.framework || "viper") !== "vise").map((m) => m.name),
          enabledViseMods: s.installedMods.filter((m) => m.enabled && m.framework === "vise").map((m) => m.file),
          modKeys,
          keyRemaps: [...(s.keyRemaps ?? [])],
        };
        return { ...s, profiles: [...(s.profiles ?? []), created], toast: `Saved profile "${name}".` };
      });
    }
  };

  const handleSaveProfile = (id: string) => {
    if (isNative) {
      send({ type: "profile_save", id });
    } else {
      setState((s) => ({
        ...s,
        profiles: (s.profiles ?? []).map((p) =>
          p.id === id
            ? {
                ...p,
                updatedAt: Date.now(),
                enabledViperMods: s.installedMods.filter((m) => m.enabled && (m.framework || "viper") !== "vise").map((m) => m.name),
                enabledViseMods: s.installedMods.filter((m) => m.enabled && m.framework === "vise").map((m) => m.file),
                keyRemaps: [...(s.keyRemaps ?? [])],
              }
            : p,
        ),
        toast: "Updated profile.",
      }));
    }
  };

  const handleLoadProfile = (id: string) => {
    if (isNative) {
      send({ type: "profile_load", id });
    } else {
      setState((s) => {
        const p = (s.profiles ?? []).find((x) => x.id === id);
        if (!p) return s;
        const onSet = new Set([...p.enabledViperMods, ...p.enabledViseMods].map((x) => x.toLowerCase()));
        return {
          ...s,
          installedMods: s.installedMods.map((m) => ({
            ...m,
            enabled: onSet.has(m.name.toLowerCase()) || onSet.has(m.file.toLowerCase()),
          })),
          keyRemaps: [...(p.keyRemaps ?? [])],
          toast: `Loaded profile "${p.name}".`,
        };
      });
    }
  };

  const handleDeleteProfile = (id: string) => {
    if (isNative) {
      send({ type: "profile_delete", id });
    } else {
      setState((s) => ({
        ...s,
        profiles: (s.profiles ?? []).filter((p) => p.id !== id),
        toast: "Deleted profile.",
      }));
    }
  };

  // Mods replaced by another catalog entry are not offered any more (installed ones migrate).
  const visibleStoreMods = useMemo(
    () =>
      state.storeMods.filter(
        (m) => !(m.supersededBy && state.storeMods.some((x) => x.id === m.supersededBy && x.id !== m.id))
      ),
    [state.storeMods]
  );

  const retiredNames = useMemo(() => retiredNamesBySuccessor(state.storeMods), [state.storeMods]);

  const searchMatchedStore = useMemo(() => {
    const q = search.trim().toLowerCase();
    // Base order: most downloaded first (the server sends them in that order too).
    const sorted = visibleStoreMods
      .map((m, i) => ({ m, i }))
      .sort((a, b) => (b.m.downloads || 0) - (a.m.downloads || 0) || a.i - b.i)
      .map(({ m }) => m);
    if (!q) return sorted;
    return sorted.filter((m) => anyFieldMatches(q, storeModSearchFields(m, retiredNames)));
  }, [visibleStoreMods, search, retiredNames]);

  // The mods folder with each mod's catalog entry, filtered by the Mod Settings search box.
  const installedRows = useMemo(
    () =>
      state.installedMods.map((m) => ({
        m,
        store: state.storeMods.find((s) => (m.storeId && s.id === m.storeId) || s.file === m.file),
      })),
    [state.installedMods, state.storeMods]
  );
  const filteredInstalled = useMemo(() => {
    const q = installedSearch.trim().toLowerCase();
    if (!q) return installedRows;
    return installedRows.filter(({ m, store }) =>
      anyFieldMatches(q, [
        m.displayName,
        m.name,
        m.file,
        m.storeId,
        ...(m.retired ?? []).map((r) => r.name),
        ...(store ? storeModSearchFields(store, retiredNames) : []),
      ])
    );
  }, [installedRows, installedSearch, retiredNames]);

  const creatorCounts = useMemo(() => {
    let official = 0;
    let community = 0;
    for (const m of searchMatchedStore) {
      if (isOfficialViperMod(m)) official++;
      else community++;
    }
    return { all: searchMatchedStore.length, official, community };
  }, [searchMatchedStore]);

  const creatorMatchedStore = useMemo(() => {
    const byCreator =
      creatorFilter === "all"
        ? searchMatchedStore
        : creatorFilter === "official"
          ? searchMatchedStore.filter(isOfficialViperMod)
          : searchMatchedStore.filter((m) => !isOfficialViperMod(m));
    if (frameworkFilter === "all") return byCreator;
    return byCreator.filter((m) => {
      const fw = (m.framework || "viper").trim().toLowerCase();
      if (frameworkFilter === "vise") return fw === "vise";
      if (frameworkFilter === "external") return fw === "external";
      return fw !== "vise" && fw !== "external";
    });
  }, [searchMatchedStore, creatorFilter, frameworkFilter]);

  const frameworkCounts = useMemo(() => {
    let viper = 0;
    let vise = 0;
    let external = 0;
    for (const m of searchMatchedStore) {
      const fw = (m.framework || "viper").trim().toLowerCase();
      if (fw === "vise") vise++;
      else if (fw === "external") external++;
      else viper++;
    }
    return { all: searchMatchedStore.length, viper, vise, external };
  }, [searchMatchedStore]);

  const statusCounts = useMemo(() => {
    let favorites = 0;
    let installed = 0;
    let updates = 0;
    let not_installed = 0;
    for (const m of creatorMatchedStore) {
      if (favoriteMods.has(m.id)) favorites++;
      if (m.installed) {
        installed++;
        if (isModUpdateAvailable(m)) updates++;
      } else {
        not_installed++;
      }
    }
    return {
      all: creatorMatchedStore.length,
      favorites,
      installed,
      updates,
      not_installed,
    };
  }, [creatorMatchedStore, favoriteMods]);

  const statusMatchedStore = useMemo(() => {
    if (statusFilter === "all") return creatorMatchedStore;
    if (statusFilter === "favorites") return creatorMatchedStore.filter((m) => favoriteMods.has(m.id));
    if (statusFilter === "installed") return creatorMatchedStore.filter((m) => Boolean(m.installed));
    if (statusFilter === "updates") return creatorMatchedStore.filter(isModUpdateAvailable);
    return creatorMatchedStore.filter((m) => !m.installed);
  }, [creatorMatchedStore, statusFilter, favoriteMods]);

  const availableTags = useMemo(() => {
    const catalogFreq = new Map<string, number>();
    for (const m of visibleStoreMods) {
      for (const t of normalizeModTags(m.tags)) {
        catalogFreq.set(t, (catalogFreq.get(t) || 0) + 1);
      }
    }
    const filteredFreq = new Map<string, number>();
    for (const m of statusMatchedStore) {
      for (const t of normalizeModTags(m.tags)) {
        filteredFreq.set(t, (filteredFreq.get(t) || 0) + 1);
      }
    }
    return Array.from(catalogFreq.entries())
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .map(([tag, total]) => ({
        tag,
        label: formatTagLabel(tag),
        count: filteredFreq.get(tag) || 0,
        total,
      }));
  }, [visibleStoreMods, statusMatchedStore]);

  const latestKnownLauncherVersion = useMemo(() => {
    const avail = state.updateAvailable?.version;
    if (avail && (semverCompare(avail, state.version) ?? 0) > 0) return avail;
    return state.version;
  }, [state.version, state.updateAvailable?.version]);

  const filteredStore = useMemo(() => {
    const tagMatched = selectedTag
      ? statusMatchedStore.filter((m) => normalizeModTags(m.tags).includes(selectedTag))
      : statusMatchedStore;

    if (sortBy === "default") {
      // Keep installable mods ahead of upcoming (unreleased minViperVersion) entries when browsing all mods.
      if (frameworkFilter === "all") {
        return tagMatched
          .map((m, i) => ({ m, i, upcoming: isUpcomingViperRequirement(m, latestKnownLauncherVersion) ? 1 : 0 }))
          .sort((a, b) => a.upcoming - b.upcoming || a.i - b.i)
          .map(({ m }) => m);
      }
      return tagMatched;
    }

    return tagMatched
      .map((m, i) => ({ m, i }))
      .sort((a, b) => {
        if (sortBy === "favorites") {
          const fa = favoriteMods.has(a.m.id) ? 0 : 1;
          const fb = favoriteMods.has(b.m.id) ? 0 : 1;
          if (fa !== fb) return fa - fb;
          return (b.m.downloads || 0) - (a.m.downloads || 0) || a.i - b.i;
        }
        if (sortBy === "name") {
          return a.m.name.localeCompare(b.m.name, undefined, { sensitivity: "base" }) || a.i - b.i;
        }
        // "installed": updates first, then installed, then not installed
        const rank = (m: StoreModItem) => (isModUpdateAvailable(m) ? 0 : m.installed ? 1 : 2);
        const ra = rank(a.m);
        const rb = rank(b.m);
        if (ra !== rb) return ra - rb;
        return (b.m.downloads || 0) - (a.m.downloads || 0) || a.i - b.i;
      })
      .map(({ m }) => m);
  }, [statusMatchedStore, selectedTag, sortBy, favoriteMods, frameworkFilter, latestKnownLauncherVersion]);

  const hasActiveMarketplaceFilters = Boolean(
    search.trim() || creatorFilter !== "all" || statusFilter !== "all" || selectedTag !== null
  );

  // A game started elsewhere: the launcher's own start-up text (find the game, press Play to start
  // it) doesn't apply; the hero says what Play does for that game.
  const statusLines = (state.attachedPid ? "" : state.status)
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);

  const hasUpgrades =
    visibleStoreMods.some((m) => isModUpdateAvailable(m)) ||
    state.installedMods.some((m) => Boolean(m.replacedBy));

  const isOverlay = Boolean(
    state.overlayMode || (window as unknown as { __VIPER_OVERLAY__?: boolean }).__VIPER_OVERLAY__,
  );
  const launcherMode: LauncherMode = isOverlay ? "overlay" : "desktop";
  const effectiveTab: TabId = launcherMode === "overlay" && tab === "play" ? "installed" : tab;
  const pendingChanges = state.pendingChanges ?? [];
  const applyingChanges = Boolean(state.applyingChanges);
  const applyResult = state.applyResult ?? null;
  const liveUserModsCount = (state.liveMods ?? []).filter(
    (m) => m.file.toLowerCase() !== "viper_hotload.dll",
  ).length;

  const handleApplyChanges = () => {
    if (applyingChanges) return;
    send({ type: "apply_changes" });
  };

  const handleCloseOverlay = () => {
    send({ type: "close_overlay" });
  };

  if (isOverlay && !state.overlayOpen) {
    return null;
  }

  return (
    <div
      className={`app ${isOverlay ? "is-overlay" : ""}`}
      onMouseDown={
        isOverlay
          ? (e) => {
              if (e.target === e.currentTarget) handleCloseOverlay();
            }
          : undefined
      }
    >
      <div ref={isOverlay ? overlayShellRef : undefined} className={isOverlay ? "overlay-shell" : "desktop-shell"}>
      <div className="bg-glow bg-glow-1" />
      <div className="bg-glow bg-glow-2" />
      {/* Timed toast anchored near top center so it never covers footer / Apply Changes actions. */}
      {activeToast && (
        <div
          key={activeToast.id}
          className={`toast ${toastPaused ? "is-paused" : ""}`}
          role="status"
          aria-live="polite"
          onMouseEnter={() => {
            const elapsed = Date.now() - toastStartedAtRef.current;
            toastRemainingRef.current = Math.max(0, toastRemainingRef.current - elapsed);
            setToastPaused(true);
          }}
          onMouseLeave={() => {
            setToastPaused(false);
          }}
        >
          <span
            className="toast-progress"
            style={{ animationDuration: `${TOAST_DURATION_MS}ms` }}
            aria-hidden="true"
          />
          <span className="toast-message">{activeToast.text}</span>
          <button
            type="button"
            className="toast-close"
            onClick={dismissToast}
            aria-label="Dismiss notification"
          >
            ×
          </button>
        </div>
      )}

      {/* Left Navigation Drawer */}
      <aside className={`drawer ${drawerOpen ? "open" : "collapsed"}`}>
        {drawerOpen ? (
          <div className="drawer-banner-wrap">
            <button
              type="button"
              className="drawer-banner-btn"
              onClick={() => send({ type: "open_url", url: SITE_URL })}
              title={t("app.drawer.openSite", { url: SITE_URL })}
            >
              <img className="drawer-banner-img" src={viperBanner} alt="VIper Mods" />
            </button>
            <div className="drawer-banner-meta">
              <div className="drawer-version-group">
                <span className="version-pill">v{state.version}</span>
                <button
                  type="button"
                  className={`whats-new-link ${effectiveTab === "changelog" ? "active" : ""}`}
                  title={t("app.drawer.viewChangelog")}
                  onClick={() => handleOpenTab("changelog")}
                >
                  What&apos;s new?
                </button>
              </div>
              <button
                type="button"
                className="drawer-toggle"
                title={t("app.drawer.collapse")}
                onClick={() => setDrawerOpen(false)}
              >
                <svg viewBox="0 0 16 16" width="15" height="15" fill="none">
                  <path
                    d="M10 3.5L5.5 8L10 12.5"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                </svg>
              </button>
            </div>
          </div>
        ) : (
          <div className="drawer-top">
            <button
              type="button"
              className="brand brand-compact-btn"
              onClick={() => send({ type: "open_url", url: SITE_URL })}
              title={t("app.drawer.openSite", { url: SITE_URL })}
            >
              <img className="logo-mark" src={viperLogo} alt="VIper" />
            </button>
            <button
              type="button"
              className="drawer-toggle"
              title={t("app.drawer.expand")}
              onClick={() => setDrawerOpen(true)}
            >
              <svg viewBox="0 0 16 16" width="15" height="15" fill="none">
                <path
                  d="M6 3.5L10.5 8L6 12.5"
                  stroke="currentColor"
                  strokeWidth="1.6"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            </button>
          </div>
        )}

        {((state.choosing && state.updateAvailable) || updating) && (
          <button
            type="button"
            className={`drawer-update-btn ${drawerOpen ? "" : "compact"} ${updating ? "updating" : ""}`}
            disabled={updating}
            onClick={handleUpdateOnly}
            title={
              updating
                ? t("app.update.updatingViper")
                : t("app.update.updateViperTo", { version: state.updateAvailable?.version ?? "" })
            }
          >
            {updating ? (
              <span className="btn-spinner" aria-hidden="true" />
            ) : (
              <svg viewBox="0 0 16 16" width="14" height="14" fill="none" aria-hidden="true">
                <path
                  d="M8 2.5V10.5M8 10.5L4.8 7.3M8 10.5L11.2 7.3M3 13H13"
                  stroke="currentColor"
                  strokeWidth="1.8"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            )}
            {drawerOpen && (
              <span>
                {updating
                  ? t("app.update.updating")
                  : t("app.update.updateTo", { version: state.updateAvailable?.version ?? "" })}
              </span>
            )}
          </button>
        )}

        <nav className="drawer-nav">
          {launcherMode === "desktop" && (
            <button
              type="button"
              className={`nav-item ${effectiveTab === "play" ? "active" : ""}`}
              onClick={() => handleOpenTab("play")}
            >
              <svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor">
                <path d="M4.2 2.8L13 8L4.2 13.2V2.8Z" />
              </svg>
              {drawerOpen && <span>{t("app.nav.launcher")}</span>}
            </button>
          )}

          <button
            type="button"
            className={`nav-item ${effectiveTab === "installed" ? "active" : ""}`}
            onClick={() => handleOpenTab("installed")}
          >
            <svg viewBox="0 0 16 16" width="16" height="16" fill="none">
              <rect x="2" y="2.5" width="5" height="5" rx="1.2" stroke="currentColor" strokeWidth="1.4" />
              <rect x="9" y="2.5" width="5" height="5" rx="1.2" stroke="currentColor" strokeWidth="1.4" />
              <rect x="2" y="9" width="5" height="5" rx="1.2" stroke="currentColor" strokeWidth="1.4" />
              <rect x="9" y="9" width="5" height="5" rx="1.2" stroke="currentColor" strokeWidth="1.4" />
            </svg>
            {drawerOpen && (
              <>
                <span className="nav-label">Mods</span>
                <span className="nav-badge">{state.installedMods.filter((m) => !m.native).length}</span>
              </>
            )}
          </button>

          <button
            type="button"
            className={`nav-item ${effectiveTab === "keybinds" ? "active" : ""}`}
            onClick={() => handleOpenTab("keybinds")}
          >
            <svg viewBox="0 0 16 16" width="16" height="16" fill="none">
              <rect
                x="1.5"
                y="3.5"
                width="13"
                height="9"
                rx="2"
                stroke="currentColor"
                strokeWidth="1.4"
              />
              <path
                d="M4 6.5H5.2M7.4 6.5H8.6M10.8 6.5H12M4 9.5H5.2M6.8 9.5H9.2M10.8 9.5H12"
                stroke="currentColor"
                strokeWidth="1.4"
                strokeLinecap="round"
              />
            </svg>
            {drawerOpen && <span className="nav-label">{t("app.nav.keybinds")}</span>}
          </button>

          <button
            type="button"
            className={`nav-item ${effectiveTab === "profiles" ? "active" : ""}`}
            onClick={() => handleOpenTab("profiles")}
          >
            <svg viewBox="0 0 16 16" width="16" height="16" fill="none">
              <path
                d="M3 3.5C3 2.7 3.7 2 4.5 2H11.5C12.3 2 13 2.7 13 3.5V14L8 11.2L3 14V3.5Z"
                stroke="currentColor"
                strokeWidth="1.4"
                strokeLinejoin="round"
              />
            </svg>
            {drawerOpen && (
              <>
                <span className="nav-label">Profiles</span>
                {(state.profiles?.length ?? 0) > 0 && (
                  <span className="nav-badge">{state.profiles!.length}</span>
                )}
              </>
            )}
          </button>

          <button
            type="button"
            className={`nav-item ${effectiveTab === "marketplace" ? "active" : ""}`}
            onClick={() => handleOpenTab("marketplace")}
          >
            <svg viewBox="0 0 16 16" width="16" height="16" fill="none">
              <path
                d="M8 2.5V10.5M8 10.5L4.8 7.3M8 10.5L11.2 7.3M2.5 11.5V12.5C2.5 13.1 2.9 13.5 3.5 13.5H12.5C13.1 13.5 13.5 13.1 13.5 12.5V11.5"
                stroke="currentColor"
                strokeWidth="1.5"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
            {drawerOpen && (
              <>
                <span className="nav-label">Install Mods</span>
                {visibleStoreMods.length > 0 && (
                  <span className="nav-badge">{visibleStoreMods.length}</span>
                )}
              </>
            )}
          </button>

          {drawerOpen && <div className="nav-section-label">{t("app.nav.creators")}</div>}

          <button
            type="button"
            className={`nav-item ${effectiveTab === "upload" ? "active" : ""}`}
            onClick={() => handleOpenTab("upload")}
          >
            <svg viewBox="0 0 16 16" width="16" height="16" fill="none">
              <path
                d="M8 11V3M8 3L4.8 6.2M8 3L11.2 6.2M2.5 11.5V12.5C2.5 13.1 2.9 13.5 3.5 13.5H12.5C13.1 13.5 13.5 13.1 13.5 12.5V11.5"
                stroke="currentColor"
                strokeWidth="1.4"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
            {drawerOpen && <span className="nav-label">{t("app.nav.uploadMod")}</span>}
          </button>

          <button
            type="button"
            className={`nav-item ${effectiveTab === "mymods" ? "active" : ""}`}
            onClick={() => handleOpenTab("mymods")}
          >
            <svg viewBox="0 0 16 16" width="16" height="16" fill="none">
              <path
                d="M2.5 4.5C2.5 3.7 3.2 3 4 3H6.5L8 4.5H12C12.8 4.5 13.5 5.2 13.5 6V11.5C13.5 12.3 12.8 13 12 13H4C3.2 13 2.5 12.3 2.5 11.5V4.5Z"
                stroke="currentColor"
                strokeWidth="1.4"
                strokeLinejoin="round"
              />
              <path d="M8 7V10.5M6.5 9L8 10.5L9.5 9" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            {drawerOpen && <span className="nav-label">{t("app.nav.myMods")}</span>}
          </button>

          <button
            type="button"
            className={`nav-item ${effectiveTab === "create" ? "active" : ""}`}
            onClick={() => handleOpenTab("create")}
          >
            <svg viewBox="0 0 16 16" width="16" height="16" fill="none">
              <path
                d="M5.5 4.5L2 8L5.5 11.5M10.5 4.5L14 8L10.5 11.5M9 3L7 13"
                stroke="currentColor"
                strokeWidth="1.4"
                strokeLinecap="round"
                strokeLinejoin="round"
              />
            </svg>
            {drawerOpen && <span className="nav-label">Create New Mod</span>}
          </button>
        </nav>

        {drawerOpen && (
          <div className="drawer-footer">
            <div className="drawer-account">
              <AccountChip account={state.account} onSignIn={openAccount} />
            </div>

            {state.betaVisible && (
              <label className="beta-toggle">
                <input
                  type="checkbox"
                  checked={state.betaEnabled}
                  onChange={handleToggleBeta}
                />
                <span className="toggle-track">
                  <span className="toggle-thumb" />
                </span>
                <span className="toggle-text" title={t("app.drawer.beta.title")}>{t("app.drawer.beta")}</span>
              </label>
            )}

            <label
              className="beta-toggle"
              title={t("app.drawer.uploadLogs.title")}
            >
              <input
                type="checkbox"
                checked={Boolean(state.uploadLogs)}
                onChange={handleToggleUploadLogs}
              />
              <span className="toggle-track">
                <span className="toggle-thumb" />
              </span>
              <span className="toggle-text">{t("app.drawer.uploadLogs")}</span>
            </label>

            <label
              className="beta-toggle"
              title={t("app.drawer.console.title")}
            >
              <input
                type="checkbox"
                checked={Boolean(state.showConsole)}
                onChange={handleToggleConsole}
              />
              <span className="toggle-track">
                <span className="toggle-thumb" />
              </span>
              <span className="toggle-text">{t("app.drawer.console")}</span>
            </label>

            <label
              className="beta-toggle"
              title={t("app.drawer.offline.title")}
            >
              <input
                type="checkbox"
                checked={Boolean(state.offlineMode)}
                onChange={handleToggleOffline}
              />
              <span className="toggle-track">
                <span className="toggle-thumb" />
              </span>
              <span className="toggle-text">{t("app.drawer.offline")}</span>
            </label>

            <LanguagePicker
              choice={state.language ?? "auto"}
              detected={state.detectedLanguage}
              onChange={handleSetLanguage}
            />

            <GameLanguagePicker
              choice={state.gameLanguage ?? "off"}
              detected={state.detectedLanguage}
              viperLanguage={resolveLanguage(state.language, state.detectedLanguage)}
              onChange={handleSetGameLanguage}
            />

            {state.switchOffer && (state.choosing || state.failed) && (
              <button
                type="button"
                className="switch-link"
                onClick={() => send({ type: "switch" })}
              >
                {state.switchOffer.prefix}{" "}
                <span className="switch-accent">{state.switchOffer.link}</span>
              </button>
            )}

            <div className="drawer-credits" title={t("app.drawer.credits.title")}>
              {tx("app.drawer.credits", { runtime: <span className="credit-runtime">{activeRuntimeTitle}</span> })}
            </div>
          </div>
        )}
      </aside>

      {/* Main Content Area */}
      <div className="main-column">
      <main className="content">

        {(state.vise?.externalDetected || state.running?.viseState === "external") && (
          <div className="external-vise-banner" role="alert">
            <svg className="external-vise-icon" viewBox="0 0 24 24" width="20" height="20" fill="none" aria-hidden="true">
              <path
                d="M12 3.2L21.6 19.8C22 20.5 21.5 21.3 20.7 21.3H3.3C2.5 21.3 2 20.5 2.4 19.8L12 3.2Z"
                fill="rgba(250, 204, 21, 0.16)"
                stroke="#facc15"
                strokeWidth="2"
                strokeLinejoin="round"
              />
              <path d="M12 9.4V14.2" stroke="#facc15" strokeWidth="2.2" strokeLinecap="round" />
              <circle cx="12" cy="17.6" r="1.2" fill="#facc15" />
            </svg>
            <div className="external-vise-text">
              <strong>External VISE detected — built-in VISE disabled.</strong>
              <span>
                {state.vise?.externalActive && state.vise.externalActive.length > 0
                  ? `Active in ${state.vise.externalActive.map((e) => `${e.runtimeName}${e.version ? ` (v${e.version})` : ""}`).join(", ")}. VIper yields at runtime, mirrors your VIper-installed VISE mods there, and keeps it updated.`
                  : "An external VISE proxy is active in this runtime. VIper yields at runtime to avoid double-hooking."}
              </span>
            </div>
          </div>
        )}
        {(state.playerDrops?.length ?? 0) > 0 && (
          <section className="player-drops-banner" aria-label="Private builds sent to you">
            <div className="player-drops-head">
              <strong>
                Private build{state.playerDrops!.length > 1 ? "s" : ""} sent to you
                {state.account?.username ? ` (@${state.account.username})` : ""}
              </strong>
              <span>Session-locked to your account. Previous version is automatically backed up for 1-click rollback in Installed Mods.</span>
            </div>
            <div className="player-drops-list">
              {state.playerDrops!.map((d) => {
                const busy = state.playerDropBusyId === d.id;
                const installedMatch = state.installedMods.find(
                  (im) =>
                    (im.storeId === d.modId || im.file.toLowerCase() === d.file.toLowerCase()) &&
                    im.storeVersion === d.version,
                );
                return (
                  <div key={d.id} className="player-drop-row">
                    <div className="player-drop-info">
                      <div className="player-drop-title">
                        <span>{d.name || d.modId}</span>
                        <span className="player-drop-badge">v{d.version}</span>
                        {d.prerelease && <span className="player-drop-prerelease-pill">Private Pre-Release</span>}
                        {installedMatch && <span className="player-drop-installed">Installed ✓</span>}
                      </div>
                      {d.description && <div className="player-drop-notes">{d.description}</div>}
                      {d.notes && <div className="player-drop-notes">{d.notes}</div>}
                    </div>
                    <div className="player-drop-actions">
                      <button
                        type="button"
                        className="btn-primary btn-sm"
                        disabled={busy || Boolean(state.playerDropBusyId)}
                        onClick={() => send({ type: "install_player_drop", id: d.id })}
                      >
                        {busy ? "Installing…" : installedMatch ? "Reinstall" : d.prerelease ? "Install Pre-Release" : "Install Test Build"}
                      </button>
                      <button
                        type="button"
                        className="btn-ghost btn-sm"
                        disabled={busy || Boolean(state.playerDropBusyId)}
                        onClick={() => send({ type: "dismiss_player_drop", id: d.id })}
                      >
                        Dismiss
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          </section>
        )}
        {runtimeModalOpen && createPortal(
          <div className="modal-backdrop" onClick={() => setRuntimeModalOpen(false)}>
            <div className="runtime-modal" onClick={(e) => e.stopPropagation()}>
              <div className="runtime-modal-head">
                <div>
                  <h3>{t("app.runtime.modal.title")}</h3>
                  <p className="runtime-modal-sub">{t("app.runtime.modal.sub")}</p>
                </div>
                <div className="runtime-modal-head-right">
                  {runtimeRec?.detectedGpu && (
                    <span className="runtime-gpu-pill" title={runtimeRec.reason}>
                      <span className="runtime-gpu-dot" />
                      {runtimeRec.detectedGpu}
                      {runtimeRec.detectedVramGb ? ` · ${t("app.runtime.vram", { gb: runtimeRec.detectedVramGb })}` : ""}
                      {runtimeRec.isWineOrProton ? " · Proton" : ""}
                    </span>
                  )}
                  <button
                    type="button"
                    className="runtime-modal-close"
                    aria-label={t("app.runtime.modal.close")}
                    onClick={() => setRuntimeModalOpen(false)}
                  >
                    ×
                  </button>
                </div>
              </div>

              {/* Auto-Detect Hero Card */}
              <button
                type="button"
                className={`runtime-auto-card ${isAutoRuntime ? "selected" : ""}`}
                onClick={() => handleRuntimeChange("__auto__")}
              >
                <div className="runtime-card-icon tone-auto" aria-hidden="true">
                  <svg viewBox="0 0 20 20" width="18" height="18" fill="none">
                    <path
                      d="M10 2.5L11.9 7.4L17 9.2L11.9 11L10 16L8.1 11L3 9.2L8.1 7.4L10 2.5Z"
                      stroke="currentColor"
                      strokeWidth="1.6"
                      strokeLinejoin="round"
                    />
                  </svg>
                </div>
                <div className="runtime-auto-copy">
                  <div className="runtime-card-title-row">
                    <span className="runtime-card-title">{t("app.runtime.auto")}</span>
                    <span className="runtime-pill pill-auto">{t("app.runtime.recommended")}</span>
                    <span className="runtime-pill pill-muted"><span className="dir-arrow">→</span> {recRuntimeInfo.name}</span>
                  </div>
                  <div className="runtime-card-desc">
                    {runtimeRec?.reason ?? t("app.runtime.auto.desc")}
                  </div>
                </div>
                <span className="runtime-check" aria-hidden="true">
                  {isAutoRuntime ? "✓" : ""}
                </span>
              </button>

              {/* Managed Runtimes Grid */}
              <div className="runtime-section-label">{t("app.runtime.managed")}</div>
              <div className="runtime-grid">
                {managedList.map((rt) => {
                  const selected = !isAutoRuntime && activeManagedId === rt.id;
                  const isRec = rt.id === recRuntimeId;
                  const latest = rt.releases[0]?.tag ?? rt.installedVersion ?? null;
                  return (
                    <button
                      key={rt.id}
                      type="button"
                      className={`runtime-card tone-${rt.id} ${selected ? "selected" : ""}`}
                      onClick={() => handleRuntimeChange(`${MANAGED_RUNTIME_PREFIX}${rt.id}`)}
                    >
                      <div className="runtime-card-top">
                        <div className={`runtime-card-icon tone-${rt.id}`} aria-hidden="true">
                          {rt.id === "darner" || rt.id === "victory-nvidia" ? (
                            <svg viewBox="0 0 20 20" width="18" height="18" fill="none">
                              <path
                                d="M4 13.5L10 4L16 13.5H4Z"
                                stroke="currentColor"
                                strokeWidth="1.6"
                                strokeLinejoin="round"
                              />
                              <circle cx="10" cy="11" r="1.4" fill="currentColor" />
                            </svg>
                          ) : rt.id === "revictory" || rt.id === "larp-amd" ? (
                            <svg viewBox="0 0 20 20" width="18" height="18" fill="none">
                              <rect
                                x="3.5"
                                y="3.5"
                                width="13"
                                height="13"
                                rx="3"
                                stroke="currentColor"
                                strokeWidth="1.6"
                              />
                              <path
                                d="M7 13L13 7M8 7H13V12"
                                stroke="currentColor"
                                strokeWidth="1.6"
                                strokeLinecap="round"
                                strokeLinejoin="round"
                              />
                            </svg>
                          ) : rt.id === "larp" ? (
                            <svg viewBox="0 0 20 20" width="18" height="18" fill="none">
                              <path
                                d="M10 3.5L16 7V13L10 16.5L4 13V7L10 3.5Z"
                                stroke="currentColor"
                                strokeWidth="1.6"
                                strokeLinejoin="round"
                              />
                              <circle cx="10" cy="10" r="2" fill="currentColor" />
                            </svg>
                          ) : (
                            <svg viewBox="0 0 20 20" width="18" height="18" fill="none">
                              <path
                                d="M4 6.5L7.5 3.5L10 6L12.5 3.5L16 6.5V12.5L10 16.5L4 12.5V6.5Z"
                                stroke="currentColor"
                                strokeWidth="1.6"
                                strokeLinejoin="round"
                              />
                            </svg>
                          )}
                        </div>
                        <div className="runtime-card-head-copy">
                          <div className="runtime-card-title-row">
                            <span className="runtime-card-title">{rt.name}</span>
                            {(rt.id === "darner" ||
                              rt.id === "larp" ||
                              rt.id === "victory-nvidia" ||
                              rt.id === "foxhound") && (
                              <span className="runtime-pill pill-nvidia">NVIDIA</span>
                            )}
                            {(rt.id === "larp" ||
                              rt.id === "larp-amd" ||
                              rt.id === "revictory" ||
                              rt.id === "victory-xmem" ||
                              rt.id === "foxhound") && (
                              <span className="runtime-pill pill-amd">AMD</span>
                            )}
                            {isRec && <span className="runtime-pill pill-rec">{t("app.runtime.bestForGpu")}</span>}
                            {rt.experimental && (
                              <span className="runtime-pill pill-exp">{t("app.runtime.experimental")}</span>
                            )}
                            {rt.legacy && <span className="runtime-pill pill-legacy">{t("app.runtime.legacy")}</span>}
                            {rt.installedVersion ? (
                              <span className="runtime-pill pill-installed">
                                {rt.installedVersion}
                              </span>
                            ) : latest ? (
                              <span className="runtime-pill pill-muted">{latest}</span>
                            ) : null}
                          </div>
                          <div className="runtime-card-desc">{rt.description}</div>
                        </div>
                        <span className="runtime-check" aria-hidden="true">
                          {selected ? "✓" : ""}
                        </span>
                      </div>
                    </button>
                  );
                })}
              </div>

              {/* Version Pills for Active Managed Runtime */}
              {activeManagedRuntime && activeRuntimeReleases.length > 0 && (
                <div className="runtime-versions-block">
                  <div className="runtime-section-label">
                    {t("app.runtime.versionOf", { runtime: activeManagedRuntime.name })}
                  </div>
                  <div className="runtime-version-pills">
                    <button
                      type="button"
                      className={`runtime-ver-pill ${!pinnedRuntimeTag ? "active" : ""}`}
                      onClick={() =>
                        handleRuntimeChange(
                          isAutoRuntime
                            ? "__auto__"
                            : `${MANAGED_RUNTIME_PREFIX}${activeManagedRuntime.id}`,
                        )
                      }
                    >
                      {activeLatestTag ? t("app.runtime.latestTag", { tag: activeLatestTag }) : t("app.runtime.latest")}
                    </button>
                    {activeRuntimeReleases.slice(0, 12).map((rel) => {
                      const isPinned = pinnedRuntimeTag === rel.tag;
                      const isInstalled = activeManagedRuntime.installedVersion === rel.tag;
                      return (
                        <button
                          key={rel.tag}
                          type="button"
                          className={`runtime-ver-pill ${isPinned ? "active" : ""}`}
                          title={rel.publishedAt ? t("app.runtime.released", { date: rel.publishedAt }) : rel.tag}
                          onClick={() =>
                            handleRuntimeChange(
                              `${MANAGED_RUNTIME_PREFIX}${activeManagedRuntime.id}:${rel.tag}`,
                            )
                          }
                        >
                          <span>{rel.tag}</span>
                          {isInstalled && <span className="runtime-ver-dot" title={t("app.status.installed")} />}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              {/* Linux + AMD VIctory-xmem hint */}
              {runtimeRec?.hint && (
                <div className="runtime-xmem-callout">{runtimeRec.hint}</div>
              )}

              {/* Custom Runtimes */}
              <div className="runtime-custom-section">
                <div className="runtime-section-head">
                  <span className="runtime-section-label">{t("app.runtime.custom")}</span>
                  <div className="runtime-custom-actions">
                    <button
                      type="button"
                      className="btn-ghost btn-xs"
                      onClick={() => {
                        setRuntimeModalOpen(false);
                        handleRuntimeChange("__add_victory__");
                      }}
                    >
                      {t("app.runtime.addVictory")}
                    </button>
                    <button
                      type="button"
                      className="btn-ghost btn-xs"
                      onClick={() => {
                        setRuntimeModalOpen(false);
                        handleRuntimeChange("__add_custom__");
                      }}
                    >
                      {t("app.runtime.addCommand")}
                    </button>
                  </div>
                </div>
                {state.runtimes.length > 0 && (
                  <div className="runtime-custom-list">
                    {state.runtimes.map((rt) => {
                      const selected = selectedCustomRuntime?.id === rt.id;
                      return (
                        <div key={rt.id} className="runtime-custom-row">
                          <button
                            type="button"
                            className={`runtime-custom-item ${selected ? "selected" : ""}`}
                            title={rt.value}
                            onClick={() => handleRuntimeChange(rt.id)}
                          >
                            <div className="runtime-custom-info">
                              <span className="runtime-custom-name">{rt.name}</span>
                              <span className="runtime-custom-path">{rt.value}</span>
                            </div>
                            {rt.version && (
                              <span className="runtime-pill pill-muted">{rt.version}</span>
                            )}
                            <span className="runtime-check" aria-hidden="true">
                              {selected ? "✓" : ""}
                            </span>
                          </button>
                          <button
                            type="button"
                            className="runtime-custom-delete"
                            title={t("app.common.removeName", { name: rt.name })}
                            aria-label={t("app.common.removeName", { name: rt.name })}
                            onClick={() => handleRemoveRuntime(rt)}
                          >
                            ×
                          </button>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            </div>
          </div>,
          document.body,
        )}

        {addModal && createPortal(
          <div className="modal-backdrop" onClick={() => setAddModal(null)}>
            <div className="modal-card" onClick={(e) => e.stopPropagation()}>
              <h3>{addModal === "victory" ? t("app.runtime.add.victoryTitle") : t("app.runtime.add.commandTitle")}</h3>
              <div className="modal-field">
                <label htmlFor="rt-name">{t("app.runtime.add.name")}</label>
                <input
                  id="rt-name"
                  className="modal-input"
                  type="text"
                  placeholder={
                    addModal === "victory"
                      ? t("app.common.example", { example: "VIctory Nightly" })
                      : t("app.runtime.add.commandNamePlaceholder")
                  }
                  value={rtName}
                  onChange={(e) => setRtName(e.target.value)}
                  autoFocus
                />
              </div>
              <div className="modal-field">
                <label htmlFor="rt-val">
                  {addModal === "victory" ? t("app.runtime.add.victoryPath") : t("app.runtime.add.command")}
                </label>
                <div className="modal-input-row">
                  <input
                    id="rt-val"
                    className="modal-input mono"
                    type="text"
                    placeholder={
                      addModal === "victory"
                        ? "C:\\Path\\To\\victory.exe"
                        : 'my-runner.exe --run "{exe}"'
                    }
                    value={rtValue}
                    onChange={(e) => setRtValue(e.target.value)}
                  />
                  {addModal === "victory" && isNative && (
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() => send({ type: "browse_victory" })}
                    >
                      {t("app.filePicker.browse")}
                    </button>
                  )}
                </div>
                <span className="modal-hint">
                  {addModal === "victory"
                    ? t("app.runtime.add.victoryHint", { command: "<path> run <patched.exe> --execute" })
                    : t("app.runtime.add.commandHint", { token: "{exe}" })}
                </span>
              </div>
              <div className="modal-actions">
                <button type="button" className="btn-ghost" onClick={() => setAddModal(null)}>
                  {t("app.common.cancel")}
                </button>
                <button
                  type="button"
                  className="btn-play btn-sm"
                  disabled={!rtName.trim() || !rtValue.trim()}
                  onClick={handleSubmitRuntime}
                >
                  {t("app.runtime.add.save")}
                </button>
              </div>
            </div>
          </div>,
          document.body,
        )}
        {accountOpen && createPortal(<AccountDialog account={state.account} onClose={closeAccount} />, document.body)}

        {/* PLAY / LAUNCHER TAB */}
        {launcherMode === "desktop" && effectiveTab === "play" && (
          <div className="view play-view">
            {state.launchedByViper && <div className="needs-game-notice own-launcher-notice">{t("app.launch.ownLauncher")}</div>}
            <section className="hero-banner">
              <div className="hero-left">
                <img className="hero-logo" src={viperLogo} alt={t("app.hero.logoAlt")} />
                <div className="hero-copy">
                  <div className="hero-eyebrow">
                    <span>{t("app.hero.eyebrow")}</span>
                    {state.updateAvailable && (
                      <span className="update-pill">{t("app.hero.updatePill", { version: state.updateAvailable.version })}</span>
                    )}
                    {state.betaEnabled && <span className="beta-pill">{t("app.hero.betaPill")}</span>}
                  </div>
                  <h2>
                    {state.updateAvailable
                      ? t("app.hero.updateReady", { version: state.updateAvailable.version })
                      : t("app.hero.ready")}
                  </h2>
                  <p className={state.updateAvailable?.notes ? "hero-notes" : undefined}>
                    {state.updateAvailable?.notes
                      ? state.updateAvailable.notes
                      : tn("app.hero.activeModsLoader", state.installedMods.filter((m) => m.enabled && !m.native).length, { keys: "F4", altKey: "M" })}
                  </p>
                  {running && running.live && (
                    <div className="running-from">
                      {running.gameBuildOk
                        ? tn("app.running.from", running.modsLoaded.length, { runtime: runtimeName(running.runtimeExe) })
                        : t("app.running.unsupported", { runtime: runtimeName(running.runtimeExe) })}
                    </div>
                  )}
                  {state.attachedPid ? (
                    <div className="running-from attach-line">
                      {running && running.live && running.pid === state.attachedPid && running.held
                        ? t("app.attach.held")
                        : t("app.attach.running")}
                    </div>
                  ) : null}
                  {state.updateAvailable && (
                    <button
                      type="button"
                      className="hero-changelog-link"
                      onClick={() => handleOpenTab("changelog", state.updateAvailable?.version ?? null)}
                    >
                      {t("app.hero.fullChangelog")}
                    </button>
                  )}
                </div>
              </div>
              <div className="hero-cta">
                {state.failed ? (
                  <div className="cta-row">
                    <button
                      type="button"
                      className="btn-play btn-play-lg"
                      onClick={() => send({ type: "play_again" })}
                    >
                      <svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor">
                        <path d="M4 2.5L13.5 8L4 13.5V2.5Z" />
                      </svg>
                      <span>Play Again</span>
                    </button>
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() => send({ type: "open_log" })}
                    >
                      {t("app.play.openLog")}
                    </button>
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() => send({ type: "close" })}
                    >
                      {t("app.common.close")}
                    </button>
                  </div>
                ) : updating ? (
                  <div className="cta-row">
                    <button
                      type="button"
                      className="btn-play btn-play-lg"
                      disabled
                    >
                      <span className="btn-spinner btn-spinner-light" aria-hidden="true" />
                      <span>{t("app.update.updating")}</span>
                    </button>
                  </div>
                ) : state.waitingForGame && !state.attachedPid ? (
                  <GameFinder
                    isNative={isNative}
                    finding={state.gameFinding}
                    error={state.gameFindError}
                    onPickExe={handlePickGameExe}
                  />
                ) : state.choosing && state.updateAvailable ? (
                  <div className="cta-stack">
                    <button
                      type="button"
                      className="btn-play btn-update-play"
                      onClick={handleUpdateAndPlay}
                    >
                      <svg viewBox="0 0 16 16" width="17" height="17" fill="none">
                        <path
                          d="M8 2.5V10.5M8 10.5L4.8 7.3M8 10.5L11.2 7.3M3 13H13"
                          stroke="currentColor"
                          strokeWidth="1.9"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                        />
                      </svg>
                      <span>{t("app.play.updateAndPlay")}</span>
                    </button>
                    <div className="cta-sub-row">
                      <button
                        type="button"
                        className="btn-secondary btn-play-sm"
                        onClick={handlePlay}
                      >
                        <svg viewBox="0 0 16 16" width="12" height="12" fill="currentColor">
                          <path d="M4 2.5L13.5 8L4 13.5V2.5Z" />
                        </svg>
                        <span>{t("app.play.button")}</span>
                      </button>
                      <button
                        type="button"
                        className="btn-secondary"
                        title={t("app.play.quickPlay.title")}
                        onClick={handleQuickPlay}
                      >
                        {t("app.play.quickPlay")}
                      </button>
                      <button
                        type="button"
                        className="btn-ghost"
                        onClick={handleNoMods}
                      >
                        {t("app.play.withoutMods")}
                      </button>
                      <button
                        type="button"
                        className="btn-ghost"
                        title={t("app.play.bakeShaders.title")}
                        onClick={handleBakeShaders}
                      >
                        {t("app.play.bakeShaders")}
                      </button>
                      <button
                        type="button"
                        className="btn-ghost"
                        title={t("app.play.clearShaders.title")}
                        onClick={handleClearShaders}
                      >
                        {t("app.play.clearShaders")}
                      </button>
                    </div>
                  </div>
                ) : (
                  <div className="cta-stack">
                  <div className="cta-row">
                    <button
                      type="button"
                      className="btn-play btn-play-lg"
                      disabled={!state.choosing}
                      onClick={handlePlay}
                    >
                      <svg viewBox="0 0 16 16" width="16" height="16" fill="currentColor">
                        <path d="M4 2.5L13.5 8L4 13.5V2.5Z" />
                      </svg>
                      <span>{state.choosing ? t("app.play.button") : t("app.play.launching")}</span>
                    </button>
                    {state.choosing && !state.attachedPid && (
                      <>
                        <button
                          type="button"
                          className="btn-secondary"
                          title={t("app.play.quickPlay.title")}
                          onClick={handleQuickPlay}
                        >
                          {t("app.play.quickPlay")}
                        </button>
                        <button
                          type="button"
                          className="btn-secondary"
                          onClick={handleNoMods}
                        >
                          {t("app.play.withoutMods")}
                        </button>
                        <button
                          type="button"
                          className="btn-ghost"
                          title={t("app.play.bakeShaders.title")}
                          onClick={handleBakeShaders}
                        >
                          {t("app.play.bakeShaders")}
                        </button>
                        <button
                          type="button"
                          className="btn-ghost"
                          title={t("app.play.clearShaders.title")}
                          onClick={handleClearShaders}
                        >
                          {t("app.play.clearShaders")}
                        </button>
                      </>
                    )}
                  </div>
                  {state.choosing && !state.gameDir && !state.attachedPid && (
                    <GameFinder
                      compact
                      isNative={isNative}
                      finding={state.gameFinding}
                      error={state.gameFindError}
                      onPickExe={handlePickGameExe}
                    />
                  )}
                  </div>
                )}
              </div>
            </section>

            {!state.gameDir &&
              !state.attachedPid &&
              !(!state.failed && !updating && (state.waitingForGame || (state.choosing && !state.updateAvailable))) && (
              <button
                ref={gameDirBtnRef}
                type="button"
                className={`drawer-gamedir-note launcher-gamedir-btn ${highlightGameDir ? "highlight" : ""}`}
                onClick={handlePickGameExe}
                title={t("app.gameDir.select")}
              >
                <svg viewBox="0 0 16 16" width="16" height="16" fill="none" aria-hidden="true">
                  <path
                    d="M2.5 4.5C2.5 3.7 3.2 3 4 3H6.5L8 4.6H12C12.8 4.6 13.5 5.3 13.5 6.1V11.5C13.5 12.3 12.8 13 12 13H4C3.2 13 2.5 12.3 2.5 11.5V4.5Z"
                    stroke="currentColor"
                    strokeWidth="1.5"
                    strokeLinejoin="round"
                  />
                </svg>
                <span className="drawer-gamedir-text">
                  <strong>{t("app.gameDir.title")}</strong>
                  <span>{t("app.gameDir.hint")}</span>
                </span>
              </button>
            )}

            {!state.attachedPid && (
              <section className="card launcher-runtime-card">
                <div className="launcher-runtime-head">
                  <div>
                    <span className="victory-label">{t("app.runtime.label")}</span>
                    <span className="victory-version" style={{ marginLeft: 8 }}>{activeRuntimeBadge}</span>
                  </div>
                  <button
                    type="button"
                    className={`runtime-trigger launcher-runtime-trigger tone-${activeRuntimeTone}`}
                    onClick={() => setRuntimeModalOpen(true)}
                    title={runtimeRec?.reason ?? t("app.runtime.chooseTitle")}
                  >
                    <span className={`runtime-trigger-dot tone-${activeRuntimeTone}`} aria-hidden="true" />
                    <span className="runtime-trigger-body">
                      <span className="runtime-trigger-name">{activeRuntimeTitle}</span>
                      <span className="runtime-trigger-sub">
                        {runtimeRec?.detectedGpu
                          ? runtimeRec.detectedVramGb
                            ? t("app.runtime.gpuWithVram", { gpu: runtimeRec.detectedGpu, gb: runtimeRec.detectedVramGb })
                            : runtimeRec.detectedGpu
                          : t("app.runtime.clickToChoose")}
                      </span>
                    </span>
                    <svg
                      className="runtime-trigger-chevron"
                      viewBox="0 0 16 16"
                      width="14"
                      height="14"
                      fill="none"
                      aria-hidden="true"
                    >
                      <path
                        d="M6 3.5L10.5 8L6 12.5"
                        stroke="currentColor"
                        strokeWidth="1.7"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      />
                    </svg>
                  </button>
                </div>
                {runtimeRec?.hint && (
                  <div className="runtime-detect-hint">{runtimeRec.hint}</div>
                )}
              </section>
            )}

            <div className="play-grid">
              {/* A game started elsewhere: no launch steps here (nothing is found, patched or started). */}
              {state.steps.length > 0 && !state.attachedPid && (
                <section className="card steps-card">
                  <div className="card-head">
                    <h3>{t("app.play.pipeline")}</h3>
                    <span className="progress-pct">{state.progress}%</span>
                  </div>
                  <div className="steps-list">
                    {state.steps.map((step, idx) => (
                      <div key={idx} className={`step-row ${step.state}`}>
                        <StepIcon state={step.state} />
                        <span className="step-name">{step.name}</span>
                        {step.state === "now" && <span className="step-tag">{t("app.play.stepRunning")}</span>}
                        {step.state === "waiting" && (
                          <button
                            type="button"
                            className="btn-choose-exe btn-choose-exe-sm"
                            onClick={handlePickGameExe}
                          >
                            <svg viewBox="0 0 16 16" width="13" height="13" fill="none" aria-hidden="true">
                              <path
                                d="M4 2.5H9.5L12.5 5.5V13.5H4V2.5ZM9.2 2.5V5.8H12.5"
                                stroke="currentColor"
                                strokeWidth="1.6"
                                strokeLinecap="round"
                                strokeLinejoin="round"
                              />
                            </svg>
                            <span>{t("app.play.chooseExe")}</span>
                          </button>
                        )}
                        {step.state === "skipped" && <span className="step-tag muted">{t("app.step.skipped")}</span>}
                      </div>
                    ))}
                  </div>
                  <div className="progress-track">
                    <div
                      className={`progress-fill ${state.failed ? "failed" : ""}`}
                      style={{ width: `${Math.max(0, Math.min(100, state.progress))}%` }}
                    />
                  </div>
                </section>
              )}

              <section className={`card status-card ${state.failed ? "error" : ""}`}>
                <div className="card-head">
                  <h3>{state.failed ? t("app.play.launchFailed") : state.choosing ? t("app.play.ready") : t("app.play.status")}</h3>
                  <button
                    type="button"
                    className={`btn-ghost ${!state.gameDir ? "btn-needs-game" : ""}`}
                    aria-disabled={!state.gameDir}
                    title={!state.gameDir ? t("app.gameDir.needed") : undefined}
                    onClick={handleOpenModsFolder}
                  >
                    {t("app.play.modsFolder")}
                  </button>
                </div>
                <div className="status-body">
                  {statusLines.length > 0 ? (
                    statusLines.map((line, i) => (
                      <p key={i} className={i === 0 ? "status-primary" : "status-secondary"}>
                        {line}
                      </p>
                    ))
                  ) : state.attachedPid ? null : (
                    <p className="status-secondary">{t("app.play.preparing")}</p>
                  )}
                  {state.download && <DownloadBar done={state.download.done} total={state.download.total} />}
                </div>
                <div className="quick-links">
                  <button
                    type="button"
                    className="quick-card"
                    onClick={() => handleOpenTab("marketplace")}
                  >
                    <strong>{t("app.play.quick.marketplace")}</strong>
                    <span>{t("app.play.quick.marketplace.sub")}</span>
                  </button>
                  <button
                    type="button"
                    className="quick-card"
                    onClick={() => handleOpenTab("installed")}
                  >
                    <strong>{t("app.nav.modSettings")}</strong>
                    <span>{t("app.play.quick.settings.sub")}</span>
                  </button>
                </div>
              </section>
            </div>

            <section className="card" style={{ marginTop: 14 }}>
              <div className="card-head" style={{ flexWrap: "wrap", gap: 8 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <h3>{t("app.perf.title")}</h3>
                  {(state.ramGb != null || state.vramGb != null) && (
                    <span className="step-tag muted">
                      {[
                        state.ramGb != null ? t("app.perf.ram", { gb: state.ramGb }) : null,
                        state.vramGb != null ? t("app.perf.vram", { gb: state.vramGb }) : null,
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                      {state.perfRecommended ? ` · ${t("app.runtime.recommended")}` : ""}
                    </span>
                  )}
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <label
                    className="beta-toggle"
                    style={{ margin: 0, padding: "4px 10px" }}
                    title={t("app.perf.toggle.title")}
                  >
                    <input
                      type="checkbox"
                      checked={Boolean(state.performanceMode)}
                      onChange={handleTogglePerformance}
                    />
                    <span className="toggle-track">
                      <span className="toggle-thumb" />
                    </span>
                    <span className="toggle-text">
                      {state.performanceMode ? t("app.perf.enabled") : t("app.perf.enable")}
                    </span>
                  </label>
                  {(state.performanceMode || (state.preloadJobs ?? 0) > 0 || state.hasSettingsBackup) && (
                    <button
                      type="button"
                      className="btn-ghost"
                      title={t("app.perf.restore.title", { file: "victory-settings.txt" })}
                      onClick={handleRestoreSettings}
                    >
                      {t("app.perf.restore")}
                    </button>
                  )}
                </div>
              </div>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                  marginTop: 8,
                }}
              >
                <div style={{ fontSize: 12, opacity: 0.82, lineHeight: 1.5, maxWidth: 520 }}>
                  <div>
                    {tx("app.perf.help.seriesS", { label: <strong>{t("app.perf.help.seriesS.label")}</strong> })}{" "}
                    {tx("app.perf.help.fpsCap", { label: <strong>{t("app.perf.help.fpsCap.label")}</strong> })}
                  </div>
                  <div>
                    {tx("app.perf.help.workers", { label: <strong>{t("app.perf.help.workers.label")}</strong> })}{" "}
                    {tx("app.perf.help.tip", { console: <strong>{t("app.drawer.console")}</strong> })}
                  </div>
                </div>
                <label style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 12 }}>
                  <span style={{ opacity: 0.85 }}>{t("app.perf.help.workers.label")}</span>
                  <select
                    className="runtime-select"
                    style={{ width: "auto", minWidth: 112 }}
                    value={state.preloadJobs ?? 0}
                    onChange={(e) => handlePreloadJobsChange(Number(e.target.value))}
                  >
                    <option value={0}>
                      {state.performanceMode
                        ? t("app.perf.workers.autoCount", { count: state.perfRecommendedJobs ?? 2 })
                        : t("app.perf.workers.auto")}
                    </option>
                    <option value={2}>{t("app.perf.workers.lowest", { count: 2 })}</option>
                    <option value={4}>{t("app.perf.workers.balanced", { count: 4 })}</option>
                    <option value={6}>6</option>
                    <option value={8}>8</option>
                  </select>
                </label>
              </div>
            </section>

            <section className="card" style={{ marginTop: 14 }}>
              <div className="card-head" style={{ flexWrap: "wrap", gap: 8 }}>
                <h3>{t("app.runtimes.title")}</h3>
                <button type="button" className="btn-secondary" onClick={handleFindRuntime}>
                  {t("app.runtimes.find")}
                </button>
              </div>
              <div style={{ fontSize: 12, opacity: 0.78, lineHeight: 1.5, marginTop: 6 }}>{t("app.runtimes.desc")}</div>
              <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 10 }}>
                {yourRuntimes.length === 0 && <div style={{ fontSize: 12, opacity: 0.7 }}>{t("app.runtimes.none")}</div>}
                {yourRuntimes.map((r) => (
                  <div key={r.id} className="your-runtime-row">
                    <div className="your-runtime-head">
                      <div className="your-runtime-meta">
                        <label className="beta-toggle" style={{ margin: 0, padding: "2px 4px 2px 0" }}>
                          <input type="checkbox" checked={r.enabled} onChange={() => handleToggleRuntime(r.id, !r.enabled)} />
                          <span className="toggle-track">
                            <span className="toggle-thumb" />
                          </span>
                          <span className="toggle-text">{r.name}</span>
                        </label>
                        <span className={`step-tag ${r.installed ? "done" : "muted"}`}>
                          {r.route === "proxy" ? t("app.runtimes.viaProxy") : r.route === "darner-mods" ? t("app.runtimes.viaDarnerMods") : t("app.runtimes.viaModsFolder")}
                        </span>
                        <span className="your-runtime-status" title={r.place}>
                          {!r.found
                            ? t("app.runtimes.notFound")
                            : r.note === "other-xinput"
                              ? t("app.runtimes.otherXinput")
                              : r.note === "find-folder"
                                ? t("app.runtimes.findFolderFor", { runtime: r.name })
                                : lastStartText(r.last)}
                        </span>
                      </div>
                      {(!r.found || r.note === "find-folder") && (
                        <button
                          type="button"
                          className="btn-secondary your-runtime-find-btn"
                          title={t("app.runtimes.findFolderFor", { runtime: r.name })}
                          onClick={handleFindRuntime}
                        >
                          {t("app.runtimes.findFolderFor", { runtime: r.name })}
                        </button>
                      )}
                    </div>
                    <div className="runtime-saves" style={{ fontSize: 11.5, opacity: 0.75, wordBreak: "break-all" }}>
                      {r.savesRoute === "variable" && r.saves
                        ? t("app.runtimes.saves", { path: r.saves })
                        : r.savesRoute === "your-variable" && r.saves
                          ? t("app.runtimes.savesYourVar", { path: r.saves, variable: r.savesVar ?? "" })
                          : r.saves
                            ? t("app.runtimes.savesOwn", { path: r.saves })
                            : t("app.runtimes.savesOwnLauncher")}
                      {r.savesAlso.map((p) => (
                        <div key={p}>{t("app.runtimes.savesAlso", { path: p })}</div>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            </section>

            <section className="card" style={{ marginTop: 14 }}>
              <div className="card-head" style={{ flexWrap: "wrap", gap: 8 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <h3>{t("app.saves.title")}</h3>
                  <span className={`step-tag ${shareSavesEnabled ? "done" : "muted"}`}>
                    {shareSavesEnabled ? t("app.saves.unified") : t("app.saves.perRuntime")}
                  </span>
                </div>
                <label
                  className="beta-toggle"
                  style={{ margin: 0, padding: "4px 10px" }}
                  title={t("app.saves.share.title", { runtimes: "Darner, LARP, VIctory, ReVIctory, FoxHound" })}
                >
                  <input
                    type="checkbox"
                    checked={shareSavesEnabled}
                    onChange={handleToggleShareSaves}
                  />
                  <span className="toggle-track">
                    <span className="toggle-thumb" />
                  </span>
                  <span className="toggle-text">{t("app.saves.share")}</span>
                </label>
              </div>
              <div style={{ fontSize: 12, opacity: 0.78, lineHeight: 1.5, marginTop: 6 }}>
                {t("app.saves.share.desc", { runtimes: "Darner, LARP, VIctory, ReVIctory, FoxHound" })}
              </div>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  flexWrap: "wrap",
                  marginTop: 10,
                  padding: "8px 10px",
                  borderRadius: 8,
                  background: "rgba(255,255,255,0.03)",
                  border: "1px solid rgba(255,255,255,0.08)",
                }}
              >
                <div style={{ minWidth: 0, flex: "1 1 260px" }}>
                  <div style={{ fontSize: 11, opacity: 0.65, marginBottom: 2 }}>
                    {t("app.saves.activeFolder")}
                  </div>
                  <div
                    style={{
                      fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                      fontSize: 12,
                      wordBreak: "break-all",
                    }}
                  >
                    {state.activeSavesPath ?? t("app.saves.notAvailable")}
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={handleOpenSavesFolder}
                  >
                    {t("app.saves.openFolder")}
                  </button>
                  <button
                    type="button"
                    className="btn-ghost"
                    onClick={handleScanSaves}
                  >
                    {t("app.saves.scan")}
                  </button>
                  <button
                    type="button"
                    className="btn-ghost"
                    onClick={handleBrowseImportSaves}
                  >
                    {t("app.saves.importFromFolder")}
                  </button>
                </div>
              </div>
              {state.savesImport && (state.savesImport.conflicts ?? []).length > 0 && (
                <div className="saves-conflicts" style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 10, fontSize: 12 }}>
                  {state.savesImport.conflicts.map((c) => (
                    <div key={c.slot + c.otherPath} className="needs-game-notice" style={{ display: "flex", gap: 10, alignItems: "center", flexWrap: "wrap" }}>
                      <span style={{ flex: "1 1 320px", wordBreak: "break-word" }} title={c.otherPath}>
                        {t("app.saves.conflict", {
                          kept: c.keptTitle,
                          keptTime: new Date(c.keptTime * 1000).toLocaleString(),
                          keptVersions: c.keptVersions,
                          from: c.otherLabel,
                          other: c.otherTitle,
                          otherTime: new Date(c.otherTime * 1000).toLocaleString(),
                          otherVersions: c.otherVersions,
                        })}
                      </span>
                      <button type="button" className="btn-secondary" onClick={() => handleImportSaves(c.otherPath)}>
                        {t("app.saves.useThat")}
                      </button>
                    </div>
                  ))}
                </div>
              )}
              {state.savesImport && state.savesImport.from.length > 0 && (
                <div className="saves-imported" style={{ display: "flex", flexDirection: "column", gap: 4, marginTop: 10, fontSize: 11.5 }}>
                  <div style={{ opacity: 0.7 }}>
                    {t("app.saves.importedAt", { time: new Date(state.savesImport.at * 1000).toLocaleString() })}
                  </div>
                  {state.savesImport.from.map((f) => (
                    <div key={f.path} style={{ wordBreak: "break-all" }} title={f.path}>
                      {tn("app.saves.importedFrom", f.slots, { from: f.label, path: f.path })}
                    </div>
                  ))}
                </div>
              )}
              {detectedSaves.length > 0 && (
                <div style={{ display: "flex", flexDirection: "column", gap: 6, marginTop: 10 }}>
                  <div style={{ fontSize: 11.5, opacity: 0.7 }}>
                    {tn("app.saves.detected", detectedSaves.length)}
                  </div>
                  {detectedSaves.map((src) => (
                    <div
                      key={src.path}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 10,
                        flexWrap: "wrap",
                        padding: "8px 10px",
                        borderRadius: 8,
                        background: src.isActive
                          ? "rgba(80, 200, 120, 0.07)"
                          : "rgba(255,255,255,0.025)",
                        border: src.isActive
                          ? "1px solid rgba(80, 200, 120, 0.25)"
                          : "1px solid rgba(255,255,255,0.07)",
                      }}
                    >
                      <div style={{ minWidth: 0, flex: "1 1 260px" }}>
                        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                          <strong style={{ fontSize: 12.5 }}>{src.label}</strong>
                          {src.isActive && <span className="step-tag done">{t("app.common.active")}</span>}
                          <span style={{ fontSize: 11.5, opacity: 0.7 }}>
                            {tn("app.saves.fileCount", src.fileCount)}
                            {src.fileCount > 0 ? ` · ${formatSaveSize(src.totalBytes)}` : ""}
                            {src.modifiedEpoch > 0 ? ` · ${formatSaveTime(src.modifiedEpoch)}` : ""}
                          </span>
                        </div>
                        <div
                          style={{
                            fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                            fontSize: 11.5,
                            opacity: 0.72,
                            wordBreak: "break-all",
                            marginTop: 2,
                          }}
                        >
                          {src.path}
                        </div>
                      </div>
                      {!src.isActive && (
                        <button
                          type="button"
                          className="btn-secondary"
                          title={t("app.saves.import.title")}
                          onClick={() => handleImportSaves(src.path)}
                        >
                          {t("app.saves.import")}
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              )}
            </section>

            <section className="card" style={{ marginTop: 14 }}>
              <div className="card-head" style={{ flexWrap: "wrap", gap: 8 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
                  <h3>{t("app.customRuntime.title")}</h3>
                  <span className={`step-tag ${hasCustomRuntimeSettings ? "done" : "muted"}`}>
                    {hasCustomRuntimeSettings ? t("app.common.active") : t("app.common.optional")}
                  </span>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  {(hasCustomRuntimeSettings || customEnvDraft.trim() || customArgsDraft.trim()) && (
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={handleClearCustomRuntime}
                    >
                      Clear
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn-secondary"
                    disabled={!customRuntimeDirty}
                    onClick={handleSaveCustomRuntime}
                  >
                    {t("app.common.save")}
                  </button>
                </div>
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 10, marginTop: 10 }}>
                <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12 }}>
                  <span style={{ opacity: 0.85 }}>
                    {t("app.customRuntime.flags")}{" "}
                    <span style={{ opacity: 0.6 }}>{t("app.customRuntime.flags.hint")}</span>
                  </span>
                  <input
                    type="text"
                    className="modal-input"
                    style={{ fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace", fontSize: 12 }}
                    placeholder={t("app.common.example", { example: "--fps 60 --console series-s" })}
                    value={customArgsDraft}
                    onChange={(e) => setCustomArgsDraft(e.target.value)}
                  />
                </label>
                <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12 }}>
                  <span style={{ opacity: 0.85 }}>
                    {t("app.customRuntime.env")}{" "}
                    <span style={{ opacity: 0.6 }}>{t("app.customRuntime.env.hint", { format: "KEY=VALUE", comment: "#" })}</span>
                  </span>
                  <textarea
                    className="modal-input"
                    rows={3}
                    style={{
                      fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                      fontSize: 12,
                      resize: "vertical",
                      lineHeight: 1.45,
                    }}
                    placeholder={`# ${t("app.customRuntime.env.placeholder")}\nVICTORY_LOG=info\nDARNER_ALLOW_MODDED=1\nLARP_FRAME_RATE=60`}
                    value={customEnvDraft}
                    onChange={(e) => setCustomEnvDraft(e.target.value)}
                  />
                </label>
                <div style={{ fontSize: 11.5, opacity: 0.72 }}>
                  {tx("app.customRuntime.note", {
                    vars: (
                      <>
                        <code>VICTORY_*</code> / <code>DARNER_*</code> / <code>LARP_*</code>
                      </>
                    ),
                  })}
                </div>
              </div>
            </section>
          </div>
        )}

        {/* MOD MARKETPLACE TAB */}
        {effectiveTab === "marketplace" && (
          <div className="view marketplace-view">
            <div className="view-header">
              <div>
                <h2>Install Mods</h2>
                <p className="view-sub">{t("app.marketplace.sub")}</p>
              </div>
              <div className="view-actions">
                {hasUpgrades && (
                  <button
                    type="button"
                    className={`btn-secondary ${!state.gameDir ? "btn-needs-game" : ""}`}
                    aria-disabled={!state.gameDir}
                    title={!state.gameDir ? t("app.gameDir.needed") : undefined}
                    onClick={handleUpgradeAll}
                  >
                    {t("app.marketplace.updateAll")}
                  </button>
                )}
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => send({ type: "store_refresh" })}
                >
                  {state.storeLoading ? t("app.common.refreshing") : t("app.common.refresh")}
                </button>
              </div>
            </div>

            <div ref={searchSentinelRef} className="marketplace-search-sentinel" aria-hidden="true" />
            <div className={`marketplace-search-bar install-mods-controls${searchStuck ? " is-stuck" : ""}`}>
              <div className="marketplace-search-wrap install-mods-search">
                <svg className="search-icon" viewBox="0 0 16 16" width="16" height="16" fill="none">
                  <circle cx="7.2" cy="7.2" r="4.8" stroke="currentColor" strokeWidth="1.6" />
                  <path d="M10.9 10.9L14 14" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                </svg>
                <input
                  type="text"
                  className="marketplace-search-input"
                  placeholder={t("app.marketplace.search.placeholder")}
                  value={search}
                  onChange={(e) => setSearch(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape" && search) {
                      e.preventDefault();
                      e.stopPropagation();
                      setSearch("");
                    }
                  }}
                />
                {search && (
                  <button
                    type="button"
                    className="search-clear"
                    aria-label={t("app.common.clearSearch")}
                    onClick={() => setSearch("")}
                  >
                    ×
                  </button>
                )}
              </div>

              <div className="install-mods-categories" role="tablist" aria-label={t("app.marketplace.tagFilter")}>
                <button
                  type="button"
                  role="tab"
                  aria-selected={selectedTag === null && frameworkFilter === "all"}
                  className={`marketplace-tag-pill ${selectedTag === null && frameworkFilter === "all" ? "active" : ""}`}
                  onClick={() => {
                    setSelectedTag(null);
                    setFrameworkFilter("all");
                    setStatusFilter("all");
                    setCreatorFilter("all");
                  }}
                >
                  All
                </button>
                {availableTags.map((tg) => (
                  <button
                    key={tg.tag}
                    type="button"
                    role="tab"
                    aria-selected={selectedTag === tg.tag}
                    className={`marketplace-tag-pill ${selectedTag === tg.tag ? "active" : ""}`}
                    onClick={() => setSelectedTag(selectedTag === tg.tag ? null : tg.tag)}
                  >
                    {tg.label}
                  </button>
                ))}
                {frameworkCounts.vise > 0 && (
                  <button
                    type="button"
                    role="tab"
                    aria-selected={frameworkFilter === "vise"}
                    className={`marketplace-tag-pill ${frameworkFilter === "vise" ? "active" : ""}`}
                    onClick={() => setFrameworkFilter(frameworkFilter === "vise" ? "all" : "vise")}
                  >
                    VISE
                  </button>
                )}
                {frameworkCounts.external > 0 && (
                  <button
                    type="button"
                    role="tab"
                    aria-selected={frameworkFilter === "external"}
                    className={`marketplace-tag-pill ${frameworkFilter === "external" ? "active" : ""}`}
                    onClick={() => setFrameworkFilter(frameworkFilter === "external" ? "all" : "external")}
                  >
                    External
                  </button>
                )}
              </div>
            </div>

            {state.storeError && (
              <div className="card status-card error">
                <p className="status-primary">{t("app.marketplace.loadError")}</p>
                <p className="status-secondary">{state.storeError}</p>
              </div>
            )}

            {(state.playerDrops?.filter((d) => d.prerelease).length ?? 0) > 0 && (
              <section className="private-prereleases-section" aria-label="Private Pre-Release Access">
                <div className="private-prereleases-head">
                  <h3>
                    Private Pre-Release Access
                    <span className="player-drop-prerelease-pill">Invite Only</span>
                  </h3>
                  <span>
                    Visible only to allowlisted testers
                    {state.account?.username ? ` (@${state.account.username})` : ""} — not listed in the public marketplace.
                  </span>
                </div>
                <div className="mod-grid">
                  {state.playerDrops!
                    .filter((d) => d.prerelease)
                    .map((d) => {
                      const busy = state.playerDropBusyId === d.id;
                      const installedMatch = state.installedMods.find(
                        (im) =>
                          (im.storeId === d.modId || im.file.toLowerCase() === d.file.toLowerCase()) &&
                          im.storeVersion === d.version,
                      );
                      return (
                        <article key={d.id} className="mod-poster-card private-prerelease-card">
                          <div className="mod-poster-media">
                            {d.thumbnailDataUrl ? (
                              <img src={d.thumbnailDataUrl} alt={d.name || d.modId} loading="lazy" />
                            ) : (
                              <div className="mod-thumb-fallback">
                                <span className="mod-thumb-monogram">{modMonogram(d.name || d.modId)}</span>
                                <span className="mod-thumb-label">{d.modId}</span>
                              </div>
                            )}
                            <div className="private-prerelease-chip-slot">
                              <span className="player-drop-prerelease-pill">Private Pre-Release</span>
                            </div>
                            <div className="mod-poster-scrim" />
                          </div>
                          <div className="mod-poster-footer">
                            <div className="mod-poster-title-wrap">
                              <h3>{d.name || d.modId}</h3>
                              <div className="mod-poster-author-row">
                                <span className="mod-poster-author">
                                  by {d.authorName || "VIper"} · v{d.version}
                                </span>
                                {installedMatch && <span className="player-drop-installed">Installed ✓</span>}
                              </div>
                              {(d.description || d.notes) && (
                                <p className="player-drop-notes" style={{ margin: "4px 0 0" }}>
                                  {d.description || d.notes}
                                </p>
                              )}
                            </div>
                            <div className="player-drop-actions" style={{ marginTop: 8 }}>
                              <button
                                type="button"
                                className="btn-primary btn-sm"
                                disabled={busy || Boolean(state.playerDropBusyId)}
                                onClick={() => send({ type: "install_player_drop", id: d.id })}
                              >
                                {busy ? "Installing…" : installedMatch ? "Reinstall" : "Install Pre-Release"}
                              </button>
                            </div>
                          </div>
                        </article>
                      );
                    })}
                </div>
              </section>
            )}

            {state.storeLoading && state.storeMods.length === 0 ? (
              <div className="empty-state">{t("app.marketplace.loading")}</div>
            ) : filteredStore.length === 0 ? (
              <div className="empty-state marketplace-empty-state">
                <p>
                  {statusFilter === "favorites" && favoriteMods.size === 0
                    ? t("app.marketplace.empty.favorites", { star: "☆" })
                    : statusFilter === "updates" && statusCounts.updates === 0 && !search.trim() && !selectedTag
                      ? t("app.marketplace.empty.upToDate")
                      : hasActiveMarketplaceFilters
                        ? t("app.marketplace.empty.filtered")
                        : t("app.marketplace.empty.none")}
                </p>
                {hasActiveMarketplaceFilters && (
                  <button
                    type="button"
                    className="btn-secondary btn-sm"
                    onClick={clearMarketplaceFilters}
                  >
                    {t("app.marketplace.clearFilters")}
                  </button>
                )}
              </div>
            ) : (
              <div className="mod-grid">
                {filteredStore.map((m) => {
                  const busy = state.storeBusyId === m.id;
                  const needsUpdate = Boolean(m.installed && wantsUpdate(m.installed, m.version));
                  const author = normalizeAuthors(m);
                  const isFav = favoriteMods.has(m.id);
                  const paid = paidMod(state.purchases, m.id);
                  const local = m.installed
                    ? state.installedMods.find((x) => x.storeId === m.id || x.file === m.file)
                    : undefined;
                  const statuses: ModStatus[] = [];
                  const upcomingReq = isUpcomingViperRequirement(m, latestKnownLauncherVersion);
                  if (upcomingReq) {
                    statuses.push({
                      kind: "upcoming",
                      label: `Coming in v${m.minViperVersion}`,
                      title: `Requires VIper v${m.minViperVersion} (upcoming release — not yet available to download)`,
                    });
                  }
                  if (isMaintenanceRequired(m)) {
                    statuses.push({ kind: "maintenance", label: t("app.status.maintenance"), title: t("app.status.maintenance.title") });
                  }
                  if (local) {
                    statuses.push(...installedModStatuses(local, needsUpdate && !local.pinned));
                  } else if (m.installed) {
                    statuses.push(
                      needsUpdate
                        ? { kind: "update", label: t("app.status.update"), title: t("app.status.update.titleVersion", { version: m.version }) }
                        : { kind: "installed", label: t("app.status.installed"), title: t("app.status.installedVersion", { version: m.installed }) }
                    );
                  }
                  return (
                    <article
                      key={m.id}
                      className={`mod-poster-card${upcomingReq ? " upcoming" : ""}`}
                      onClick={() => setInspectStoreId(m.id)}
                    >
                      <div className="mod-poster-media">
                        {m.thumbnailUrl ? (
                          <img
                            src={m.thumbnailUrl}
                            alt={t("app.marketplace.thumbnailAlt", { mod: m.name })}
                            loading="lazy"
                            onError={(e) => {
                              e.currentTarget.style.display = "none";
                              const fallback = e.currentTarget.nextElementSibling as HTMLElement | null;
                              if (fallback) fallback.style.display = "flex";
                            }}
                          />
                        ) : null}
                        <div
                          className="mod-thumb-fallback"
                          style={m.thumbnailUrl ? { display: "none" } : undefined}
                        >
                          <span className="mod-thumb-monogram">{modMonogram(m.name)}</span>
                          <span className="mod-thumb-label">{m.id}</span>
                        </div>
                        <div className="mod-poster-top">
                          {m.installed ? (
                            <span className="installed-tag-pill">INSTALLED</span>
                          ) : (
                            <ModStatusPills statuses={statuses} />
                          )}
                        </div>
                        {paid && (
                          <div className="price-chip-slot">
                            <PriceChip paid={paid} owned={ownsMod(state.purchases, m.id)} />
                          </div>
                        )}
                        {!(isExternalMod(m) && !(m.downloads || 0)) && (
                          <span
                            className="dl-badge"
                            title={tn("app.marketplace.downloads", m.downloads || 0)}
                          >
                            <DownloadIcon />
                            {formatCount(m.downloads)}
                          </span>
                        )}
                        <div className="mod-poster-scrim" />
                      </div>
                      <div className="mod-poster-footer">
                        <div className="mod-poster-title-wrap">
                          <h3>{m.name}</h3>
                          <div className="mod-poster-author-row">
                            <span className="mod-poster-author">{t("app.marketplace.byAuthor", { author: author.name })}</span>
                            {isOfficialViperMod(m) && (
                              <span className="official-badge" title={t("app.marketplace.official.title")}>
                                {t("app.marketplace.official")}
                              </span>
                            )}
                            {(m.framework || "viper").toLowerCase() === "vise" && (
                              <span className="vise-framework-badge" title="VISE mod (managed automatically by VIper)">
                                VISE
                              </span>
                            )}
                            {isExternalMod(m) && (
                              <span className="external-framework-badge" title="External mod (install directly from developer)">
                                External
                              </span>
                            )}
                          </div>
                          {(() => {
                            const runtimes = normalizeModRuntimes(m);
                            if (runtimes.length === 0) return null;
                            const visible = runtimes.slice(0, 4);
                            const extra = runtimes.length - visible.length;
                            return (
                              <div className="mod-poster-runtimes" aria-label="Compatible launchers">
                                {visible.map((rt) => (
                                  <span
                                    key={rt.id}
                                    className="runtime-compat-pill"
                                    title={`Compatible with ${rt.label}`}
                                  >
                                    {rt.label}
                                  </span>
                                ))}
                                {extra > 0 && (
                                  <span
                                    className="runtime-compat-pill runtime-compat-more"
                                    title={runtimes.map((r) => r.label).join(", ")}
                                  >
                                    +{extra}
                                  </span>
                                )}
                              </div>
                            );
                          })()}
                        </div>
                        <GithubContributeButton source={m.source} variant="compact" modName={m.name} />
                      </div>
                    </article>
                  );
                })}
              </div>
            )}

            {inspectStoreId && (() => {
              const m = state.storeMods.find((x) => x.id === inspectStoreId);
              if (!m) return null;
              const busy = state.storeBusyId === m.id;
              const comingSoon = isComingSoon(m);
              const upcomingReq = isUpcomingViperRequirement(m, latestKnownLauncherVersion);
              const maintenance = isMaintenanceRequired(m);
              const external = isExternalMod(m);
              const needsUpdate = Boolean(m.installed && wantsUpdate(m.installed, m.version));
              const author = normalizeAuthors(m);
              const isFav = favoriteMods.has(m.id);
              const modTags = normalizeModTags(m.tags);
              const paid = paidMod(state.purchases, m.id);
              const owned = ownsMod(state.purchases, m.id);
              return (
                <div className="modal-backdrop" onClick={() => setInspectStoreId(null)}>
                  <div
                    className="modal-card mod-inspect-modal"
                    role="dialog"
                    aria-label={m.name}
                    onClick={(e) => e.stopPropagation()}
                  >
                    <div className="mod-inspect-body" ref={inspectBodyRef} tabIndex={-1}>
                    <div className="mod-inspect-banner">
                      {m.thumbnailUrl ? (
                        <img src={m.thumbnailUrl} alt={m.name} />
                      ) : (
                        <div className="mod-thumb-fallback">
                          <span className="mod-thumb-monogram">{modMonogram(m.name)}</span>
                        </div>
                      )}
                    </div>
                    <div className="mod-inspect-head">
                      <div>
                        <h3>{m.name}</h3>
                        <div className="mod-meta">
                          <span>{t("app.marketplace.byAuthor", { author: author.name })}</span>
                          {isOfficialViperMod(m) && (
                            <span className="official-badge" title={t("app.marketplace.official.title")}>
                              {t("app.marketplace.official")}
                            </span>
                          )}
                          {(m.framework || "viper").toLowerCase() === "vise" && (
                            <span className="vise-framework-badge" title="VISE mod (managed automatically by VIper)">
                              VISE
                            </span>
                          )}
                          {external && (
                            <span className="external-framework-badge" title="External mod (install directly from developer)">
                              External
                            </span>
                          )}
                          {paid && <PriceChip paid={paid} owned={owned} />}
                          <span>·</span>
                          <span>v{m.version}</span>
                          {!external && (
                            <>
                              <span>·</span>
                              <span>{tn("app.marketplace.downloads", m.downloads || 0)}</span>
                              <span>·</span>
                              <span>{formatSize(m.size)}</span>
                            </>
                          )}
                          {m.license && (
                            <>
                              <span>·</span>
                              <span>{m.license}</span>
                            </>
                          )}
                        </div>
                      </div>
                    </div>
                    {(() => {
                      const runtimes = normalizeModRuntimes(m);
                      if (runtimes.length === 0) return null;
                      return (
                        <div className="mod-inspect-runtimes">
                          <span className="mod-inspect-runtimes-label">Compatible with</span>
                          <div className="mod-inspect-runtimes-list">
                            {runtimes.map((rt) => (
                              <span
                                key={rt.id}
                                className="runtime-compat-pill"
                                title={`Compatible with ${rt.label}`}
                              >
                                {rt.label}
                              </span>
                            ))}
                          </div>
                        </div>
                      );
                    })()}
                    {modTags.length > 0 && (
                      <div className="mod-inspect-tags">
                        {modTags.map((tag) => (
                          <button
                            key={tag}
                            type="button"
                            className="marketplace-tag-pill"
                            title={t("app.marketplace.filterByTag", { tag: formatTagLabel(tag) })}
                            onClick={() => {
                              setSelectedTag(tag);
                              setInspectStoreId(null);
                            }}
                          >
                            {formatTagLabel(tag)}
                          </button>
                        ))}
                      </div>
                    )}
                    <p className="guide-text">{m.description}</p>
                    <GithubContributeButton source={m.source} modName={m.name} />
                    {maintenance && (
                      <div
                        className="needs-game-notice"
                        style={{
                          background: "rgba(217, 119, 6, 0.14)",
                          borderColor: "rgba(217, 119, 6, 0.45)",
                          color: "#fbbf24",
                        }}
                      >
                        {tx("app.marketplace.maintenance.notice", {
                          label: <strong>{t("app.marketplace.maintenance.label")}</strong>,
                          notes: m.maintenanceNotes || t("app.marketplace.maintenance.default"),
                        })}
                      </div>
                    )}
                    {author.socials.length > 0 && (
                      <div className="author-socials">
                        {author.socials.map(([label, url]) => (
                          <button
                            key={url}
                            type="button"
                            className="social-chip"
                            title={url}
                            onClick={() => send({ type: "open_url", url })}
                          >
                            {label}
                          </button>
                        ))}
                      </div>
                    )}
                    {upcomingReq && (
                      <div className="upcoming-version-notice">
                        Coming soon in VIper v{m.minViperVersion} — this mod requires an upcoming VIper release that isn&apos;t available to download yet.
                      </div>
                    )}
                    {!comingSoon && !upcomingReq && !maintenance && !external && !state.gameDir && (
                      <div className="needs-game-notice">
                        {t("app.gameDir.needed")}
                      </div>
                    )}
                    {paid && !owned && (
                      <p className="modal-hint">
                        {state.account?.signedIn ? t("app.purchases.afterBuying") : t("app.purchases.signInFirst")}
                      </p>
                    )}
                    {state.purchases?.error && paid && <p className="modal-hint">{state.purchases.error}</p>}
                    </div>
                    <div className="modal-actions">
                      <button
                        type="button"
                        className="btn-ghost"
                        onClick={() => setInspectStoreId(null)}
                      >
                        {t("app.common.close")}
                      </button>
                      {paid && !owned && state.account?.signedIn && <RefreshPurchasesButton purchases={state.purchases} />}
                      {comingSoon ? (
                        <button
                          type="button"
                          className="btn-ghost"
                          disabled
                        >
                          {t("app.marketplace.comingSoon")}
                        </button>
                      ) : maintenance && !m.installed ? (
                        <button
                          type="button"
                          className="btn-ghost"
                          disabled
                        >
                          {t("app.marketplace.maintenanceRequired")}
                        </button>
                      ) : external ? (
                        <button
                          type="button"
                          className="btn-play btn-sm"
                          onClick={() => setExternalPromptMod(m)}
                        >
                          {t("app.marketplace.install")}
                        </button>
                      ) : upcomingReq ? (
                        <button
                          type="button"
                          className="btn-ghost"
                          disabled
                          title={`Requires VIper v${m.minViperVersion} (upcoming release — not yet available to download)`}
                        >
                          Coming in VIper v{m.minViperVersion}
                        </button>
                      ) : !m.compatible ? (
                        <button
                          type="button"
                          className="btn-play btn-sm"
                          onClick={() => {
                            setInspectStoreId(null);
                            setTab("play");
                            setState((s) => ({
                              ...s,
                              toast: m.minViperVersion
                                ? t("app.toast.updateViperFirstVersion", { version: m.minViperVersion, mod: m.name })
                                : t("app.toast.updateViperFirst", { mod: m.name }),
                            }));
                          }}
                        >
                          {m.minViperVersion
                            ? t("app.marketplace.updateViperVersion", { version: m.minViperVersion })
                            : t("app.marketplace.updateViperFirst")}
                        </button>
                      ) : paid && !owned && !m.installed ? (
                        <BuyButton id={m.id} paid={paid} account={state.account} onSignIn={openAccount} />
                      ) : m.installed ? (
                        <>
                          {needsUpdate && (
                            <button
                              type="button"
                              className={`btn-play btn-sm ${!state.gameDir ? "btn-needs-game" : ""}`}
                              disabled={busy}
                              aria-disabled={!state.gameDir}
                              onClick={() => handleStoreInstall(m.id)}
                            >
                              {busy ? t("app.update.updating") : t("app.update.updateTo", { version: m.version })}
                            </button>
                          )}
                          <button
                            type="button"
                            className={`btn-ghost btn-danger ${!state.gameDir ? "btn-needs-game" : ""}`}
                            disabled={busy}
                            aria-disabled={!state.gameDir}
                            onClick={() => handleStoreRemove(m.id)}
                          >
                            {busy ? "..." : t("app.common.remove")}
                          </button>
                        </>
                      ) : (
                        <button
                          type="button"
                          className={`btn-play btn-sm ${!state.gameDir ? "btn-needs-game" : ""}`}
                          disabled={busy}
                          aria-disabled={!state.gameDir}
                          onClick={() => handleStoreInstall(m.id)}
                        >
                          {busy ? t("app.marketplace.installing") : t("app.marketplace.install")}
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              );
            })()}

            {externalPromptMod && (() => {
              const devUrl = externalModUrl(externalPromptMod);
              const devLabel = devUrl ? formatExternalLinkLabel(devUrl) : "Developer Link";
              return (
                <div className="modal-backdrop external-install-backdrop" onClick={() => setExternalPromptMod(null)}>
                  <div
                    className="modal-card external-install-modal"
                    role="dialog"
                    aria-modal="true"
                    aria-label={externalPromptMod.name}
                    onClick={(e) => e.stopPropagation()}
                  >
                    <div className="external-install-head">
                      <h3>{externalPromptMod.name}</h3>
                      <span className="external-framework-badge">External</span>
                    </div>
                    <p className="external-install-msg">
                      This mod doesn&apos;t support VIper yet. Install it directly from developer
                    </p>
                    {(() => {
                      const runtimes = normalizeModRuntimes(externalPromptMod);
                      if (runtimes.length === 0) return null;
                      return (
                        <div className="mod-inspect-runtimes external-install-runtimes">
                          <span className="mod-inspect-runtimes-label">Compatible with</span>
                          <div className="mod-inspect-runtimes-list">
                            {runtimes.map((rt) => (
                              <span
                                key={rt.id}
                                className="runtime-compat-pill"
                                title={`Compatible with ${rt.label}`}
                              >
                                {rt.label}
                              </span>
                            ))}
                          </div>
                        </div>
                      );
                    })()}
                    {devUrl && <div className="external-install-url">{devUrl}</div>}
                    <div className="modal-actions">
                      <button
                        type="button"
                        className="btn-ghost"
                        onClick={() => setExternalPromptMod(null)}
                      >
                        {t("app.common.close")}
                      </button>
                      {devUrl && (
                        <button
                          type="button"
                          className="btn-play btn-sm"
                          onClick={() => {
                            if (isNative) {
                              send({ type: "open_url", url: devUrl });
                            } else {
                              window.open(devUrl, "_blank", "noopener,noreferrer");
                            }
                          }}
                        >
                          Open {devLabel}
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              );
            })()}
          </div>
        )}

        {/* KEY BINDINGS TAB */}
        {effectiveTab === "keybinds" && (
          <KeyBindings
            installedMods={state.installedMods.filter((m) => !m.native)}
            keyRemaps={state.keyRemaps ?? []}
            overlayHotkey={state.overlayHotkey ?? "F10"}
            reservedKeys={state.reservedKeys ?? ["F1"]}
            onSetOverlayHotkey={handleSetOverlayHotkey}
            onToggleReservedKey={handleToggleReservedKey}
            onResetReservedKeys={handleResetReservedKeys}
            onSetKeyCapturing={handleSetKeyCapturing}
            onSetKeybind={handleSetKeybind}
            onResetKeybind={handleResetKeybind}
            onAutoAssign={handleAutoAssignKeybinds}
            onSaveKeyRemap={handleSaveKeyRemap}
            onDeleteKeyRemap={handleDeleteKeyRemap}
          />
        )}

        {/* PROFILES TAB */}
        {effectiveTab === "profiles" && (
          <Profiles
            profiles={state.profiles ?? []}
            enabledModCount={state.installedMods.filter((m) => m.enabled && !m.native).length}
            onCreateProfile={handleCreateProfile}
            onSaveProfile={handleSaveProfile}
            onLoadProfile={handleLoadProfile}
            onDeleteProfile={handleDeleteProfile}
          />
        )}

        {/* CHANGELOG TAB */}
        {effectiveTab === "changelog" && (
          <Changelog currentVersion={state.version} focusVersion={changelogFocus} />
        )}

        {/* MODS TAB */}
        {effectiveTab === "installed" && (
          <div className="view installed-view">
            {activeMod ? (
              <>
                <div className="view-header">
                  <div style={{ display: "flex", alignItems: "center", gap: "12px" }}>
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() => setSelectedMod(null)}
                    >
                      {t("app.common.back")}
                    </button>
                    <div>
                      <h2>{activeMod.displayName || activeMod.name}</h2>
                      <p className="view-sub">
                        {activeMod.file} ·{" "}
                        {activeMod.native
                          ? t("app.installed.skippedNative")
                          : activeMod.enabled
                            ? t("app.installed.enabled")
                            : t("app.status.disabled")}
                        {activeMod.storeVersion ? ` · v${activeMod.storeVersion}` : ""}
                        {activeMod.replacedBy
                          ? ` · ${t("app.status.replaced.title", { mod: activeMod.replacedBy.name })}`
                          : activeMod.hasUpdate && activeMod.latestVersion
                            ? ` ${t("app.installed.versionAvailable", { version: activeMod.latestVersion })}`
                            : ""}
                      </p>
                    </div>
                  </div>
                  <div className="view-actions">
                    {!activeMod.native && (
                    <label
                      className="mini-toggle"
                      title={activeMod.enabled ? t("app.installed.disableMod") : t("app.installed.enableMod")}
                    >
                      <input
                        type="checkbox"
                        checked={activeMod.enabled}
                        onChange={(e) => handleToggleMod(activeMod.name, e.target.checked)}
                      />
                      <span className="toggle-track">
                        <span className="toggle-thumb" />
                      </span>
                    </label>
                    )}
                    {activeMod.replacedBy && activeMod.storeId ? (
                      <button
                        type="button"
                        className="btn-play btn-sm"
                        disabled={state.storeBusyId === activeMod.storeId}
                        title={t("app.installed.migrate.title", {
                          mod: activeMod.replacedBy.name,
                          old: activeMod.displayName || activeMod.name,
                        })}
                        onClick={() => handleStoreMigrate(activeMod.storeId!)}
                      >
                        {state.storeBusyId === activeMod.storeId
                          ? t("app.installed.migrating")
                          : t("app.installed.migrate", { mod: activeMod.replacedBy.name })}
                      </button>
                    ) : (activeMod.hasUpdate ||
                        (activeMod.pinned &&
                          activeMod.latestVersion &&
                          activeMod.latestVersion !== activeMod.storeVersion)) &&
                      activeMod.storeId && (
                      <button
                        type="button"
                        className={activeMod.pinned ? "btn-ghost btn-sm" : "btn-play btn-sm"}
                        title={activeMod.pinned ? t("app.installed.unpinUpdate.title") : undefined}
                        disabled={state.storeBusyId === activeMod.storeId}
                        onClick={() => handleStoreInstall(activeMod.storeId!)}
                      >
                        {state.storeBusyId === activeMod.storeId
                          ? t("app.update.updating")
                          : t("app.update.updateTo", { version: activeMod.latestVersion ?? "" })}
                      </button>
                    )}
                    {!activeMod.customUiHtml && (
                      <button
                        type="button"
                        className="btn-ghost"
                        onClick={() => setRawMode((r) => !r)}
                      >
                        {rawMode ? t("app.installed.formView") : t("app.installed.rawToml")}
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn-ghost btn-danger"
                      onClick={() => {
                        handleUninstallMod(activeMod.name);
                        setSelectedMod(null);
                      }}
                    >
                      {t("app.installed.uninstall")}
                    </button>
                  </div>
                </div>

                {savedNotice && <div className="saved-banner">{savedNotice}</div>}

                {activeMod.replacedBy && (
                  <div className="mod-replaced-notice">
                    <div>
                      <strong>{t("app.status.replaced.title", { mod: activeMod.replacedBy.name })}</strong>
                      <span>
                        {t("app.installed.replaced.desc", {
                          mod: activeMod.replacedBy.name,
                          version: activeMod.replacedBy.version,
                        })}
                      </span>
                    </div>
                  </div>
                )}

                {!activeMod.native &&
                  (activeMod.pinned ||
                    (activeMod.rollback?.length ?? 0) > 0 ||
                    (activeMod.retired?.length ?? 0) > 0 ||
                    activeMod.storeId) && (
                    <div className="mod-versions">
                      {activeMod.pinned && (
                        <div className="mod-versions-row mod-versions-pinned">
                          <span>
                            {tx("app.installed.pinned.desc", {
                              pinned: <strong>{t("app.installed.pinnedTo", { version: activeMod.pinned })}</strong>,
                            })}
                          </span>
                          <button type="button" className="btn-ghost btn-sm" onClick={() => handleUnpin(activeMod.file)}>
                            {t("app.installed.unpin")}
                          </button>
                        </div>
                      )}
                      {(activeMod.rollback ?? []).map((b) => (
                        <div className="mod-versions-row" key={b.sha256}>
                          <span>
                            {t("app.installed.previousBuild", { version: b.version })}
                            {b.saved ? ` · ${t("app.installed.kept", { date: new Date(b.saved).toLocaleDateString() })}` : ""}
                          </span>
                          <button
                            type="button"
                            className="btn-ghost btn-sm"
                            disabled={state.storeBusyId === activeMod.file}
                            title={t("app.installed.rollback.title")}
                            onClick={() => handleRollback(activeMod.file, b.sha256)}
                          >
                            {t("app.installed.rollback", { version: b.version })}
                          </button>
                        </div>
                      ))}
                      {(activeMod.retired ?? []).map((b) => (
                        <div className="mod-versions-row" key={b.sha256}>
                          <span>
                            {t("app.installed.retired", { mod: b.name, version: b.version })}
                          </span>
                          <button
                            type="button"
                            className="btn-ghost btn-sm"
                            disabled={state.storeBusyId === b.file}
                            title={t("app.installed.putBack.title", { mod: b.name, current: activeMod.displayName || activeMod.name })}
                            onClick={() => handleRollback(b.file, b.sha256)}
                          >
                            {t("app.installed.putBack", { mod: b.name, version: b.version })}
                          </button>
                        </div>
                      ))}
                      {activeMod.storeId && (
                        <label className="mod-versions-row mod-versions-beta">
                          <span>
                            {t("app.installed.beta")}
                            <small>
                              {" · "}
                              {activeMod.betaVersion
                                ? t("app.installed.beta.available", { version: activeMod.betaVersion })
                                : t("app.installed.beta.none")}
                            </small>
                          </span>
                          <span className="mini-toggle">
                            <input
                              type="checkbox"
                              checked={Boolean(activeMod.betaOptIn)}
                              onChange={(e) => handleSetBeta(activeMod.storeId!, e.target.checked)}
                            />
                            <span className="toggle-track">
                              <span className="toggle-thumb" />
                            </span>
                          </span>
                        </label>
                      )}
                    </div>
                  )}

                <GithubContributeButton
                  source={
                    state.storeMods.find(
                      (s) => (activeMod.storeId && s.id === activeMod.storeId) || s.file === activeMod.file
                    )?.source
                  }
                  modName={activeMod.displayName || activeMod.name}
                />

                <section className="card mod-detail" style={{ flex: 1 }}>
                  <div className="mod-interface-host">
                    {activeMod.customUiHtml ? (
                      <iframe
                        key={activeMod.name}
                        ref={iframeRef}
                        className="mod-iframe"
                        title={t("app.installed.iframeTitle", { mod: activeMod.name })}
                        sandbox="allow-scripts"
                        srcDoc={injectViperModApi(activeMod.customUiHtml, activeMod.name)}
                        onLoad={() => {
                          iframeRef.current?.contentWindow?.postMessage(
                            { type: "viper_mod_config", name: activeMod.name, config: activeMod.configText },
                            "*"
                          );
                        }}
                      />
                    ) : rawMode || draftEntries.length === 0 ? (
                      <div className="raw-editor">
                        <textarea
                          value={draftConfig}
                          placeholder={`# ${t("app.installed.rawPlaceholder", { file: "mods/<name>.toml" })}`}
                          onChange={(e) => setDraftConfig(e.target.value)}
                        />
                        <div className="editor-foot">
                          <span className="hint-text">
                            {tx("app.installed.uiTip", { file: <code>mods/{activeMod.name}.ui.html</code> })}
                          </span>
                          <button
                            type="button"
                            className="btn-play btn-sm"
                            onClick={() => handleSaveModConfig(activeMod.name, draftConfig)}
                          >
                            {t("app.installed.saveSettings")}
                          </button>
                        </div>
                      </div>
                    ) : (
                      <div className="form-editor">
                        <div className="form-rows">
                          {draftEntries.map((entry, idx) => (
                            <div key={`${entry.section}.${entry.key}`} className="form-row">
                              <div className="form-label">
                                <span className="form-section">[{entry.section}]</span>
                                <strong>{entry.key}</strong>
                              </div>
                              {entry.kind === "bool" ? (
                                <label className="mini-toggle">
                                  <input
                                    type="checkbox"
                                    checked={entry.value === "true"}
                                    onChange={(e) => {
                                      const next = draftEntries.map((it, i) =>
                                        i === idx ? { ...it, value: e.target.checked ? "true" : "false" } : it
                                      );
                                      setDraftEntries(next);
                                      setDraftConfig(serializeSimpleToml(next));
                                    }}
                                  />
                                  <span className="toggle-track">
                                    <span className="toggle-thumb" />
                                  </span>
                                </label>
                              ) : (
                                <input
                                  type="text"
                                  className="form-input"
                                  value={entry.value}
                                  onChange={(e) => {
                                    const next = draftEntries.map((it, i) =>
                                      i === idx ? { ...it, value: e.target.value } : it
                                    );
                                    setDraftEntries(next);
                                    setDraftConfig(serializeSimpleToml(next));
                                  }}
                                />
                              )}
                            </div>
                          ))}
                        </div>
                        <div className="editor-foot">
                          <span className="hint-text">
                            {tx("app.installed.savedHint", { file: <code>mods/{activeMod.name}.toml</code> })}
                          </span>
                          <button
                            type="button"
                            className="btn-play btn-sm"
                            onClick={() => handleSaveModConfig(activeMod.name, serializeSimpleToml(draftEntries))}
                          >
                            {t("app.installed.saveSettings")}
                          </button>
                        </div>
                      </div>
                    )}
                  </div>
                </section>
              </>
            ) : (
              <>
                <div className="view-header">
                  <div>
                    <h2>Mods</h2>
                    <p className="view-sub">{t("app.installed.sub")}</p>
                  </div>
                  <div className="view-actions">
                    {state.gameDir && (
                      <label
                        className="mini-toggle mod-beta-default"
                        title={t("app.installed.betaDefault.title")}
                      >
                        <input
                          type="checkbox"
                          checked={Boolean(state.betaModsDefault)}
                          onChange={(e) => handleSetBetaDefault(e.target.checked)}
                        />
                        <span className="toggle-track">
                          <span className="toggle-thumb" />
                        </span>
                        <span className="toggle-text">{t("app.installed.betaDefault")}</span>
                      </label>
                    )}
                    {state.installedMods.some((m) => m.hasUpdate) && (
                      <button
                        type="button"
                        className={`btn-play btn-sm ${!state.gameDir ? "btn-needs-game" : ""}`}
                        aria-disabled={!state.gameDir}
                        onClick={handleUpgradeAll}
                      >
                        {t("app.marketplace.updateAll")}
                      </button>
                    )}
                    <button
                      type="button"
                      className={`btn-ghost ${!state.gameDir ? "btn-needs-game" : ""}`}
                      aria-disabled={!state.gameDir}
                      title={!state.gameDir ? t("app.gameDir.needed") : undefined}
                      onClick={handleOpenModsFolder}
                    >
                      {t("app.installed.openModsFolder")}
                    </button>
                    <button
                      type="button"
                      className="btn-ghost"
                      onClick={() => send({ type: "mods_refresh" })}
                    >
                      {t("app.common.refresh")}
                    </button>
                  </div>
                </div>

                {state.installedMods.length === 0 ? (
                  <div className="empty-state">
                    {tx("app.installed.empty", { dll: <code>.dll</code>, folder: <code>mods/</code> })}
                  </div>
                ) : (
                  <>
                  <div className="marketplace-controls-top installed-search-row">
                    <div className="marketplace-search-wrap">
                      <svg className="search-icon" viewBox="0 0 16 16" width="16" height="16" fill="none" aria-hidden="true">
                        <circle cx="7.2" cy="7.2" r="4.8" stroke="currentColor" strokeWidth="1.6" />
                        <path d="M10.9 10.9L14 14" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                      </svg>
                      <input
                        type="text"
                        className="marketplace-search-input"
                        placeholder={t("app.installed.search.placeholder")}
                        aria-label={t("app.installed.search.label")}
                        value={installedSearch}
                        onChange={(e) => setInstalledSearch(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Escape" && installedSearch) {
                            e.preventDefault();
                            e.stopPropagation();
                            setInstalledSearch("");
                          }
                        }}
                      />
                      {installedSearch && (
                        <button
                          type="button"
                          className="search-clear"
                          aria-label={t("app.common.clearSearch")}
                          onClick={() => setInstalledSearch("")}
                        >
                          ×
                        </button>
                      )}
                    </div>
                    {installedSearch.trim() && (
                      <span className="installed-search-count" aria-live="polite">
                        {t("app.installed.search.count", { shown: filteredInstalled.length, count: installedRows.length })}
                      </span>
                    )}
                  </div>
                  {filteredInstalled.length === 0 ? (
                    <div className="empty-state">
                      {t("app.installed.search.none", { query: installedSearch.trim() })}{" "}
                      <button type="button" className="btn-ghost btn-sm" onClick={() => setInstalledSearch("")}>
                        {t("app.common.clearSearch")}
                      </button>
                    </div>
                  ) : (
                  <div className="mod-hcard-grid">
                    {filteredInstalled.map(({ m, store: storeMatch }) => {
                      const title = m.displayName || storeMatch?.name || m.name;
                      const thumbUrl = m.thumbnailUrl || storeMatch?.thumbnailUrl;
                      const versionLabel = m.storeVersion ? `v${m.storeVersion}` : "Local";
                      return (
                        <article
                          key={m.name}
                          className={`mod-hcard ${!m.enabled ? "disabled" : ""}`}
                        >
                          <div className="mod-hcard-media" onClick={() => setSelectedMod(m.name)}>
                            {thumbUrl ? (
                              <img
                                src={thumbUrl}
                                alt={t("app.marketplace.thumbnailAlt", { mod: title })}
                                loading="lazy"
                                onError={(e) => {
                                  e.currentTarget.style.display = "none";
                                  const fallback = e.currentTarget.nextElementSibling as HTMLElement | null;
                                  if (fallback) fallback.style.display = "flex";
                                }}
                              />
                            ) : null}
                            <div
                              className="mod-thumb-fallback"
                              style={thumbUrl ? { display: "none" } : undefined}
                            >
                              <span className="mod-thumb-monogram">{modMonogram(title)}</span>
                              <span className="mod-thumb-label">{m.name}</span>
                            </div>
                            {(m.framework || "viper").toLowerCase() === "vise" && (
                              <span className="mod-hcard-framework-tag">
                                VISE{m.viseKind ? ` · .${m.viseKind}` : ""}
                              </span>
                            )}
                            {m.hasUpdate && <span className="mod-hcard-update-tag">Update</span>}
                          </div>

                          <div className="mod-hcard-body">
                            <div className="mod-hcard-head">
                              <h3 className="mod-hcard-title" title={title}>{title}</h3>
                              <span className="mod-hcard-version">{versionLabel}</span>
                              {m.native && <span className="mod-native-note">{nativeNote()}</span>}
                            </div>

                            <div className="mod-hcard-actions">
                              {!m.native && (
                                <label
                                  className="mini-toggle"
                                  title={m.enabled ? t("app.installed.disableMod") : t("app.installed.enableMod")}
                                >
                                  <input
                                    type="checkbox"
                                    checked={m.enabled}
                                    onChange={(e) => handleToggleMod(m.name, e.target.checked)}
                                  />
                                  <span className="toggle-track">
                                    <span className="toggle-thumb" />
                                  </span>
                                </label>
                              )}
                              <div className="mod-hcard-btns">
                                <button
                                  type="button"
                                  className="btn-ghost btn-xs mod-hcard-icon-btn"
                                  title="Settings"
                                  aria-label={`Settings for ${title}`}
                                  onClick={() => setSelectedMod(m.name)}
                                >
                                  <svg viewBox="0 0 16 16" width="14" height="14" fill="none" aria-hidden="true">
                                    <circle cx="8" cy="8" r="2.2" stroke="currentColor" strokeWidth="1.4" />
                                    <path
                                      d="M6.7 2.2L6.3 3.6C5.9 3.7 5.5 3.9 5.1 4.2L3.8 3.6L2.6 5.6L3.7 6.6C3.6 7.1 3.6 7.5 3.6 8C3.6 8.5 3.6 8.9 3.7 9.4L2.6 10.4L3.8 12.4L5.1 11.8C5.5 12.1 5.9 12.3 6.3 12.4L6.7 13.8H9.3L9.7 12.4C10.1 12.3 10.5 12.1 10.9 11.8L12.2 12.4L13.4 10.4L12.3 9.4C12.4 8.9 12.4 8.5 12.4 8C12.4 7.5 12.4 7.1 12.3 6.6L13.4 5.6L12.2 3.6L10.9 4.2C10.5 3.9 10.1 3.7 9.7 3.6L9.3 2.2H6.7Z"
                                      stroke="currentColor"
                                      strokeWidth="1.35"
                                      strokeLinejoin="round"
                                    />
                                  </svg>
                                  <span>Settings</span>
                                </button>
                                <button
                                  type="button"
                                  className="btn-ghost btn-xs btn-danger mod-hcard-icon-btn"
                                  title={t("app.installed.uninstall")}
                                  aria-label={`Uninstall ${title}`}
                                  onClick={() => handleUninstallMod(m.name)}
                                >
                                  <svg viewBox="0 0 16 16" width="14" height="14" fill="none" aria-hidden="true">
                                    <path
                                      d="M3 4.5H13M6 4.5V3C6 2.6 6.3 2.3 6.7 2.3H9.3C9.7 2.3 10 2.6 10 3V4.5M4.5 4.5L5.2 12.8C5.2 13.3 5.6 13.7 6.1 13.7H9.9C10.4 13.7 10.8 13.3 10.8 12.8L11.5 4.5"
                                      stroke="currentColor"
                                      strokeWidth="1.35"
                                      strokeLinecap="round"
                                      strokeLinejoin="round"
                                    />
                                  </svg>
                                </button>
                              </div>
                            </div>
                          </div>
                        </article>
                      );
                    })}
                  </div>
                  )}
                  </>
                )}
              </>
            )}
          </div>
        )}

        {/* CREATE MOD TAB */}
        {effectiveTab === "create" && (
          <div className="view guide-view">
            <div className="view-header">
              <div>
                <h2>{t("app.create.title")}</h2>
                <p className="view-sub">{t("app.create.sub", { agents: "Claude Code, Cursor, Codex" })}</p>
              </div>
            </div>

            <section className="card guide-card">
              <div className="prompt-box">
                <p className="prompt-text">{CREATE_MOD_PROMPT}</p>
                <div className="prompt-actions">
                  <button
                    type="button"
                    className="btn-play btn-sm"
                    onClick={() => copyText("prompt", CREATE_MOD_PROMPT)}
                  >
                    {copiedKey === "prompt" ? t("app.common.copied") : t("app.create.copyPrompt")}
                  </button>
                  <button
                    type="button"
                    className="btn-ghost"
                    onClick={() => send({ type: "open_url", url: REPO_URL })}
                  >
                    {t("app.create.openRepo")}
                  </button>
                </div>
              </div>
            </section>
          </div>
        )}

        {/* MY MODS TAB (developer account) */}
        {effectiveTab === "mymods" && (
          <MyMods
            isNative={isNative}
            signedIn={Boolean(state.devSignedIn)}
            loading={Boolean(state.devLoading)}
            busy={Boolean(state.devBusy)}
            error={state.devError ?? null}
            account={state.devAccount ?? null}
            tokenShown={state.devTokenShown ?? null}
            thumbPath={devThumb}
            setThumbPath={setDevThumb}
            copyText={copyText}
            copiedKey={copiedKey}
            onUploadNew={() => {
              setSugUpdatesId(null);
              setSugClosedSource(false);
              setTab("upload");
            }}
            onUploadVersion={(m) => {
              const author = normalizeAuthor(m.author);
              const parts = m.version.split(".").map((x) => parseInt(x, 10));
              const next =
                parts.length === 3 && parts.every((x) => Number.isFinite(x))
                  ? `${parts[0]}.${parts[1]}.${parts[2] + 1}`
                  : m.version;
              setSugUpdatesId(m.id);
              setSugName(m.name);
              setSugVersion(next);
              setSugDesc(m.description);
              setSugAuthor(author.name);
              const devMod = state.devAccount?.mods.find((x) => x.id === m.id);
              setSugDiscordUser(devMod?.discordUsername || "");
              setSugSource(m.source || "");
              setSugClosedSource(Boolean(m.closedSource));
              setSugDll("");
              setSugUi("");
              setSugThumb("");
              setTab("upload");
            }}
          />
        )}

        {/* UPLOAD MOD (SUGGESTION) TAB */}
        {effectiveTab === "upload" && (
          <div className="view guide-view">
            <div className="view-header">
              <div>
                <h2>{t("app.upload.title")}</h2>
                <p className="view-sub">
                  {tx("app.upload.sub", { tag: <strong>Suggestion</strong> })}
                </p>
              </div>
            </div>

            <section className="card upload-form-card">
              {sugUpdatesId && (
                <div className="saved-banner dev-update-banner">
                  <span>
                    {tx("app.upload.newVersionOf", {
                      mod: <strong>{state.devAccount?.mods.find((m) => m.id === sugUpdatesId)?.name || sugUpdatesId}</strong>,
                    })}
                  </span>
                  <button type="button" className="btn-ghost btn-sm" onClick={() => setSugUpdatesId(null)}>
                    {t("app.upload.asNewMod")}
                  </button>
                </div>
              )}
              {state.suggestionResult && (
                <div className="saved-banner">{state.suggestionResult}</div>
              )}
              {state.suggestionError && (
                <div className="card status-card error">
                  <p className="status-primary">{state.suggestionError}</p>
                </div>
              )}

              <div className="upload-grid">
                <div className="modal-field">
                  <label htmlFor="sug-name">{t("app.upload.field.name")}</label>
                  <input
                    id="sug-name"
                    className="modal-input"
                    type="text"
                    placeholder={t("app.common.example", { example: "Spotify FM" })}
                    value={sugName}
                    onChange={(e) => setSugName(e.target.value)}
                  />
                </div>
                <div className="modal-field">
                  <label htmlFor="sug-ver">{t("app.upload.field.version")}</label>
                  <input
                    id="sug-ver"
                    className="modal-input mono"
                    type="text"
                    placeholder="0.1.0"
                    value={sugVersion}
                    onChange={(e) => setSugVersion(e.target.value)}
                  />
                </div>
                <div className="modal-field full">
                  <label htmlFor="sug-desc">{t("app.upload.field.description")}</label>
                  <input
                    id="sug-desc"
                    className="modal-input"
                    type="text"
                    placeholder={t("app.upload.field.description.placeholder")}
                    value={sugDesc}
                    onChange={(e) => setSugDesc(e.target.value)}
                  />
                </div>
                <div className="modal-field">
                  <label htmlFor="sug-author">{t("app.upload.field.author")}</label>
                  <input
                    id="sug-author"
                    className="modal-input"
                    type="text"
                    placeholder={t("app.upload.field.author.placeholder")}
                    value={sugAuthor}
                    onChange={(e) => setSugAuthor(e.target.value)}
                  />
                </div>
                <div className="modal-field">
                  <label htmlFor="sug-discord-user">{t("app.upload.field.discord")}</label>
                  <input
                    id="sug-discord-user"
                    className="modal-input"
                    type="text"
                    placeholder={t("app.common.example", { example: "your_name" })}
                    autoComplete="off"
                    spellCheck={false}
                    aria-invalid={Boolean(sugDiscordUser.trim() && sugDiscordError)}
                    value={sugDiscordUser}
                    onChange={(e) => setSugDiscordUser(e.target.value)}
                  />
                  {sugDiscordUser.trim() && sugDiscordError ? (
                    <span className="field-error">{sugDiscordError}</span>
                  ) : (
                    <span className="field-hint">
                      {sugUpdatesId && !sugUpdatesMod?.discordUsername
                        ? t("app.upload.field.discord.requiredUpdate")
                        : t("app.upload.field.discord.hint")}
                    </span>
                  )}
                </div>
                <div className="modal-field full">
                  <label>Mod Framework *</label>
                  <div className="source-mode-toggle" role="radiogroup" aria-label="Mod Framework">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={sugFramework === "viper"}
                      className={`source-mode-btn ${sugFramework === "viper" ? "active" : ""}`}
                      onClick={() => setSugFramework("viper")}
                    >
                      VIper (.dll)
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={sugFramework === "vise"}
                      className={`source-mode-btn ${sugFramework === "vise" ? "active" : ""}`}
                      onClick={() => setSugFramework("vise")}
                    >
                      VISE (.asi / .luau / .zip)
                    </button>
                  </div>
                  <span className="field-hint">
                    {sugFramework === "vise"
                      ? "VISE mods are managed and auto-loaded by VIper's built-in VISE runtime (or mirrored into external VISE such as VODKA)."
                      : "Standard no_std VIper Rust/C++ mod DLL exporting VIPER_LINK."}
                  </span>
                </div>
                <FilePickerField
                  label={sugFramework === "vise" ? "VISE Mod File (.asi, .luau, or .zip) *" : t("app.upload.field.dll")}
                  target={sugFramework === "vise" ? "suggestion_vise" : "suggestion_dll"}
                  accept={sugFramework === "vise" ? ".asi,.luau,.zip" : ".dll"}
                  emptyLabel={sugFramework === "vise" ? "Choose .asi, .luau, or .zip file…" : t("app.upload.field.dll.empty")}
                  hint={sugFramework === "vise" ? "Single .asi plugin, .luau script, or .zip bundle (plugins/, scripts/, mods/stream/)." : t("app.upload.field.dll.hint")}
                  value={sugDll}
                  isNative={isNative}
                  onChange={setSugDll}
                />
                <FilePickerField
                  label={t("app.upload.field.ui")}
                  target="suggestion_ui"
                  accept=".html,.htm"
                  emptyLabel={t("app.upload.field.ui.empty")}
                  hint={t("app.upload.field.ui.hint")}
                  value={sugUi}
                  isNative={isNative}
                  onChange={setSugUi}
                />
                <FilePickerField
                  label={sugThumbRequired ? t("app.upload.field.thumb") : t("app.upload.field.thumb.optional")}
                  target="suggestion_thumb"
                  accept="image/png,image/jpeg,image/webp,.png,.jpg,.jpeg,.webp"
                  emptyLabel={sugThumbRequired ? t("app.upload.field.thumb.empty") : t("app.upload.field.thumb.keep")}
                  hint={t("app.upload.field.thumb.hint")}
                  value={sugThumb}
                  isNative={isNative}
                  onChange={setSugThumb}
                />
                <div className="modal-field full">
                  <label>Source Availability *</label>
                  <div className="source-mode-toggle" role="radiogroup" aria-label="Source Availability">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={!sugClosedSource}
                      className={`source-mode-btn ${!sugClosedSource ? "active" : ""}`}
                      onClick={() => setSugClosedSource(false)}
                    >
                      Open Source
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={sugClosedSource}
                      className={`source-mode-btn ${sugClosedSource ? "active" : ""}`}
                      onClick={() => setSugClosedSource(true)}
                    >
                      Closed Source
                    </button>
                  </div>
                  {sugClosedSource && (
                    <div className="closed-source-notice" role="status">
                      Other developers won&apos;t be able to improve this mod if it&apos;s closed source.
                    </div>
                  )}
                </div>
                {!sugClosedSource && (
                  <div className="modal-field">
                    <label htmlFor="sug-source">{t("app.upload.field.source")}</label>
                    <input
                      id="sug-source"
                      className="modal-input"
                      type="url"
                      required
                      placeholder="https://github.com/owner/repo"
                      autoComplete="off"
                      spellCheck={false}
                      aria-invalid={Boolean(sugSource.trim() && sugSourceError)}
                      value={sugSource}
                      onChange={(e) => {
                        const v = e.target.value;
                        setSugSource(v);
                        const owner = githubOwnerUrl(v);
                        if (owner) setSugGithub(owner);
                      }}
                    />
                    {sugSource.trim() && sugSourceError ? (
                      <span className="field-error">{sugSourceError}</span>
                    ) : (
                      <span className="field-hint">{githubSourceHint()}</span>
                    )}
                  </div>
                )}
                <div className="modal-field">
                  <label htmlFor="sug-gh">{t("app.upload.field.github")}</label>
                  <input
                    id="sug-gh"
                    className="modal-input"
                    type="text"
                    placeholder={t("app.upload.field.github.placeholder")}
                    value={sugGithub}
                    onChange={(e) => setSugGithub(e.target.value)}
                  />
                  <span className="field-hint">{t("app.upload.field.github.hint")}</span>
                </div>
              </div>

              <details className="upload-optional">
                <summary>{t("app.common.optional")}</summary>
                <div className="upload-grid">
                  <div className="modal-field full">
                    <label htmlFor="sug-video">{t("app.upload.field.video")}</label>
                    <input
                      id="sug-video"
                      className="modal-input"
                      type="text"
                      placeholder={t("app.upload.field.video.placeholder", { example: "https://youtube.com/..." })}
                      value={sugVideo}
                      onChange={(e) => setSugVideo(e.target.value)}
                    />
                  </div>
                </div>
              </details>

              <div className="editor-foot">
                <span className="hint-text">
                  {sugMissing.length
                    ? t("app.upload.stillNeeded", { fields: new (Intl as any).ListFormat(getLanguage(), { type: "conjunction" }).format(sugMissing) })
                    : tx("app.upload.footer", { tag: <code>Suggestion</code> })}
                </span>
                <button
                  type="button"
                  className="btn-play btn-sm"
                  disabled={Boolean(state.suggestionSubmitting) || sugMissing.length > 0}
                  onClick={handleSubmitSuggestion}
                >
                  {state.suggestionSubmitting ? t("app.upload.uploading") : t("app.upload.submit")}
                </button>
              </div>
            </section>
          </div>
        )}
      </main>
      {launcherMode === "overlay" && (
        <footer
          className={`overlay-bottom-bar ${pendingChanges.length > 0 ? "has-pending" : ""}`}
          aria-label="VIper in-game status and hot reload"
        >
          <div className="overlay-bottom-row">
            <div className="overlay-bottom-left">
              <div className="overlay-bottom-status">
                <span className={`overlay-status-dot ${state.overlayConnected ? "ok" : "wait"}`} />
                <span className="overlay-status-title">VIper In-Game</span>
                <span className="overlay-status-meta">
                  {state.overlayConnected
                    ? `${liveUserModsCount} live mod${liveUserModsCount === 1 ? "" : "s"}`
                    : "Connecting to game…"}
                </span>
                {(() => {
                  const hk = (state.overlayHotkey ?? "F10").trim();
                  const showPrimary =
                    hk !== "" && hk.toLowerCase() !== "none" && hk.toLowerCase() !== "ctrl+r";
                  const pill = showPrimary ? `${hk} / Ctrl+R · Esc` : "Ctrl+R · Esc";
                  const tip = showPrimary
                    ? `Close VIper overlay and return to the game (${hk}, Ctrl+R, or Esc)`
                    : "Close VIper overlay and return to the game (Ctrl+R or Esc)";
                  return (
                    <>
                      <span className="overlay-shortcut-pill">{pill}</span>
                      <button
                        type="button"
                        className="overlay-resume-btn"
                        onClick={handleCloseOverlay}
                        title={tip}
                      >
                        Resume
                        <span aria-hidden="true">×</span>
                      </button>
                    </>
                  );
                })()}
              </div>
              {pendingChanges.length > 0 && (
                <div className="overlay-bottom-pending">
                  {pendingChanges.length} pending: {pendingChanges.slice(-3).join(" · ")}
                </div>
              )}
            </div>

            <div className="overlay-bottom-right">
              <button
                type="button"
                className={`hotreload-apply-btn ${pendingChanges.length > 0 ? "primary" : ""}`}
                disabled={applyingChanges || !state.overlayConnected}
                onClick={handleApplyChanges}
              >
                {applyingChanges ? (
                  <>
                    <span className="btn-spinner" aria-hidden="true" />
                    Applying…
                  </>
                ) : pendingChanges.length > 0 ? (
                  `Apply Changes (${pendingChanges.length})`
                ) : (
                  "Apply Changes"
                )}
              </button>
              <span className="overlay-hotreload-warn" role="note">
                ⚠ The game might crash if some mods don&apos;t support hot reloading.
              </span>
            </div>
          </div>

          {applyResult && (
            <div className={`hotreload-report ${applyResult.ok ? "ok" : "err"}`}>
              <div className="hotreload-report-summary">
                {applyResult.loaded.length > 0 && (
                  <span className="hr-chip ok">+{applyResult.loaded.length} loaded</span>
                )}
                {applyResult.reloaded.length > 0 && (
                  <span className="hr-chip ok">↻ {applyResult.reloaded.length} reloaded</span>
                )}
                {applyResult.configReloaded.length > 0 && (
                  <span className="hr-chip ok">⚙ {applyResult.configReloaded.length} config updated</span>
                )}
                {applyResult.unloaded.length > 0 && (
                  <span className="hr-chip">−{applyResult.unloaded.length} unloaded</span>
                )}
                {applyResult.failed.length > 0 && (
                  <span className="hr-chip err">✕ {applyResult.failed.length} failed</span>
                )}
              </div>
              {applyResult.needsRestart.length > 0 && (
                <div className="hotreload-notes">
                  {applyResult.needsRestart.map((n, idx) => (
                    <div key={idx} className="hotreload-note warn">
                      <strong>{n.file}:</strong> {n.reason}
                    </div>
                  ))}
                </div>
              )}
              {applyResult.failed.length > 0 && (
                <div className="hotreload-notes">
                  {applyResult.failed.map((f, idx) => (
                    <div key={idx} className="hotreload-note err">
                      <strong>{f.file}:</strong> {f.error}
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </footer>
      )}
      </div>
      </div>
    </div>
  );
}
