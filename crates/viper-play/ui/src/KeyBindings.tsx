import { useEffect, useMemo, useState } from "react";
import type { InstalledModItem, KeyRemapRule, ModButtonSpec } from "./App";
import { getLanguage, t, tn, tx } from "./i18n";

const F_KEYS = [
  "F1",
  "F2",
  "F3",
  "F4",
  "F5",
  "F6",
  "F7",
  "F8",
  "F9",
  "F10",
  "F11",
  "F12",
] as const;

const SHOW_KEY_MAP_STORAGE_KEY = "viper.keybinds.showKeyMap";

/** The Default Mod's optional actions (fallback when an older trainer DLL lacks `VIPER_BUTTONS`). */
const TRAINER_OPTIONAL_ACTIONS: { action: string; label: () => string }[] = [
  { action: "spawn_vehicle", label: () => t("keys.action.spawnVehicle") },
  { action: "fix_vehicle", label: () => "Fix Vehicle" },
  { action: "give_weapons", label: () => t("keys.action.giveWeapons") },
  { action: "clear_wanted", label: () => t("keys.action.clearWanted") },
  { action: "never_wanted", label: () => t("keys.action.neverWanted") },
  { action: "invincible", label: () => t("keys.action.invincible") },
  { action: "spawn_companion", label: () => t("keys.action.spawnCompanion") },
  { action: "spawn_prop", label: () => t("keys.action.spawnProp") },
  { action: "teleport_waypoint", label: () => t("keys.action.teleportWaypoint") },
  { action: "max_all_stats", label: () => "Max All Stats" },
  { action: "inspect", label: () => t("keys.action.inspect") },
  { action: "look", label: () => t("keys.action.look") },
];

function joinList(items: string[], type: "conjunction" | "unit" = "conjunction"): string {
  const LF = (Intl as unknown as { ListFormat?: new (l: string, o: object) => { format(v: string[]): string } }).ListFormat;
  return LF ? new LF(getLanguage(), { style: "short", type }).format(items) : items.join(", ");
}

export function isDefaultTrainer(stem: string): boolean {
  return stem.toLowerCase() === "viper_trainer";
}

export function isMultiplayerMod(stem: string): boolean {
  return stem.toLowerCase() === "viper_multiplayer";
}

export function isUtilityModWithoutMenu(stem: string): boolean {
  const lower = stem.toLowerCase();
  return lower === "viper_kbm" || lower === "viper_hotload";
}

/** Parses `[keys]` entries (and flat `keys.<name> = ...`) from a VIper TOML string. */
export function parseKeysSection(toml: string): Record<string, string> {
  const out: Record<string, string> = {};
  let section = "";
  for (const rawLine of toml.split(/\r?\n/)) {
    const line = rawLine.trim().replace(/^\uFEFF/, "");
    if (!line || line.startsWith("#")) continue;
    if (line.startsWith("[") && !line.startsWith("[[")) {
      const end = line.indexOf("]");
      if (end > 0) {
        section = line.slice(1, end).trim().toLowerCase();
      }
      continue;
    }
    const eq = line.indexOf("=");
    if (eq <= 0) continue;
    const rawKey = line.slice(0, eq).trim().toLowerCase();
    const rawVal = line.slice(eq + 1).trim();
    let val = "";
    if (rawVal.startsWith('"')) {
      const m = rawVal.match(/^"((?:\\.|[^"\\])*)"/);
      val = m ? m[1].replace(/\\"/g, '"').replace(/\\\\/g, "\\") : rawVal.slice(1);
    } else if (rawVal.startsWith("'")) {
      const end = rawVal.indexOf("'", 1);
      val = end > 0 ? rawVal.slice(1, end) : rawVal.slice(1);
    } else {
      const hash = rawVal.indexOf("#");
      val = (hash >= 0 ? rawVal.slice(0, hash) : rawVal).trim();
    }
    if (section === "keys") {
      out[rawKey] = val;
    } else if (!section && rawKey.startsWith("keys.")) {
      out[rawKey.slice(5)] = val;
    }
  }
  return out;
}

/** Splits a binding string like `"F4, M"` or `"none"` into normalized chord tokens. */
export function parseBindingChords(raw: string | undefined): string[] {
  if (!raw) return [];
  const trimmed = raw.trim();
  if (!trimmed || trimmed.toLowerCase() === "none" || trimmed.toLowerCase() === "unbound") {
    return [];
  }
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of trimmed.split(",")) {
    const norm = normalizeChord(part);
    if (!norm) continue;
    const key = norm.toLowerCase();
    if (!seen.has(key)) {
      seen.add(key);
      out.push(norm);
    }
  }
  return out;
}

function normalizeChord(raw: string): string {
  const parts = raw
    .split("+")
    .map((p) => p.trim())
    .filter(Boolean);
  if (parts.length === 0) return "";
  let ctrl = false;
  let shift = false;
  let alt = false;
  let main = "";
  for (const p of parts) {
    const l = p.toLowerCase();
    if (l === "ctrl" || l === "control") ctrl = true;
    else if (l === "shift") shift = true;
    else if (l === "alt") alt = true;
    else main = normalizeKeyName(p);
  }
  if (!main) {
    if (ctrl && !shift && !alt) return "Ctrl";
    if (shift && !ctrl && !alt) return "Shift";
    if (alt && !ctrl && !shift) return "Alt";
    return "";
  }
  const mods: string[] = [];
  if (ctrl) mods.push("Ctrl");
  if (shift) mods.push("Shift");
  if (alt) mods.push("Alt");
  mods.push(main);
  return mods.join("+");
}

function normalizeKeyName(raw: string): string {
  const s = raw.trim();
  const l = s.toLowerCase();
  if (/^f([1-9]|1[0-2])$/.test(l)) return s.toUpperCase();
  if (/^[a-z0-9]$/.test(l)) return s.toUpperCase();
  const map: Record<string, string> = {
    esc: "Escape",
    escape: "Escape",
    return: "Enter",
    enter: "Enter",
    space: "Space",
    tab: "Tab",
    backspace: "Backspace",
    ins: "Insert",
    insert: "Insert",
    del: "Delete",
    delete: "Delete",
    home: "Home",
    end: "End",
    pgup: "PageUp",
    pageup: "PageUp",
    pgdn: "PageDown",
    pagedown: "PageDown",
    up: "Up",
    down: "Down",
    left: "Left",
    right: "Right",
    pause: "Pause",
    capslock: "CapsLock",
    semicolon: "Semicolon",
    equal: "Equal",
    equals: "Equal",
    comma: "Comma",
    minus: "Minus",
    period: "Period",
    slash: "Slash",
    "/": "Slash",
    backquote: "Backquote",
    grave: "Backquote",
    tilde: "Backquote",
    bracketleft: "BracketLeft",
    lbracket: "BracketLeft",
    backslash: "Backslash",
    bracketright: "BracketRight",
    rbracket: "BracketRight",
    quote: "Quote",
    apostrophe: "Quote",
    numpadadd: "NumpadAdd",
    numpadplus: "NumpadAdd",
    numpadsubtract: "NumpadSubtract",
    numpadminus: "NumpadSubtract",
    numpadmultiply: "NumpadMultiply",
    numpadstar: "NumpadMultiply",
    numpaddivide: "NumpadDivide",
    numpadslash: "NumpadDivide",
    numpaddecimal: "NumpadDecimal",
    numpaddot: "NumpadDecimal",
  };
  if (map[l]) return map[l];
  const num = l.match(/^(?:num|numpad)([0-9])$/);
  if (num) return `Numpad${num[1]}`;
  return s;
}

/** Converts a browser `KeyboardEvent` into a VIper chord string, or `null` if modifier-only/unsupported. */
export function keyboardEventToChord(e: KeyboardEvent): string | null {
  if (e.key === "Control" || e.key === "Shift" || e.key === "Alt" || e.key === "Meta") {
    return null;
  }
  let keyName: string | null = null;
  const code = e.code || "";
  if (/^F([1-9]|1[0-2])$/.test(e.key)) {
    keyName = e.key.toUpperCase();
  } else if (/^Key([A-Z])$/.test(code)) {
    keyName = code.slice(3);
  } else if (/^Digit([0-9])$/.test(code)) {
    keyName = code.slice(5);
  } else if (/^Numpad([0-9])$/.test(code)) {
    keyName = code;
  } else {
    const codeMap: Record<string, string> = {
      NumpadAdd: "NumpadAdd",
      NumpadSubtract: "NumpadSubtract",
      NumpadMultiply: "NumpadMultiply",
      NumpadDivide: "NumpadDivide",
      NumpadDecimal: "NumpadDecimal",
      Space: "Space",
      Enter: "Enter",
      Tab: "Tab",
      Backspace: "Backspace",
      Insert: "Insert",
      Delete: "Delete",
      Home: "Home",
      End: "End",
      PageUp: "PageUp",
      PageDown: "PageDown",
      ArrowUp: "Up",
      ArrowDown: "Down",
      ArrowLeft: "Left",
      ArrowRight: "Right",
      Pause: "Pause",
      CapsLock: "CapsLock",
      Semicolon: "Semicolon",
      Equal: "Equal",
      Comma: "Comma",
      Minus: "Minus",
      Period: "Period",
      Slash: "Slash",
      Backquote: "Backquote",
      BracketLeft: "BracketLeft",
      Backslash: "Backslash",
      BracketRight: "BracketRight",
      Quote: "Quote",
    };
    keyName = codeMap[code] ?? null;
  }
  if (!keyName) return null;
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.shiftKey) parts.push("Shift");
  if (e.altKey) parts.push("Alt");
  parts.push(keyName);
  return parts.join("+");
}

function prettifyAction(action: string): string {
  const known = TRAINER_OPTIONAL_ACTIONS.find((a) => a.action === action);
  if (known) return known.label();
  if (action === "menu" || action === "mp_menu") return "Primary Button";
  return action
    .split("_")
    .filter(Boolean)
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
    .join(" ");
}

/** Returns all bindable buttons for a VIper mod (from `VIPER_BUTTONS` PE export, or inferred fallback). */
function buttonsForMod(mod: InstalledModItem): ModButtonSpec[] {
  if ((mod.framework || "viper").toLowerCase() === "vise") {
    return [];
  }
  if (mod.buttons && mod.buttons.length > 0) {
    return [...mod.buttons].sort((a, b) => (a.primary === b.primary ? 0 : a.primary ? -1 : 1));
  }
  const out: ModButtonSpec[] = [];
  const trainer = isDefaultTrainer(mod.name);
  const multiplayer = isMultiplayerMod(mod.name);
  const utility = isUtilityModWithoutMenu(mod.name);
  const menuAction = multiplayer ? "mp_menu" : "menu";
  if (!utility) {
    out.push({
      id: menuAction,
      name: trainer ? "Open Trainer Menu" : "Primary Button",
      description: trainer ? "Open or close the VIper Trainer menu" : "Open this mod's main menu",
      defaults: trainer ? ["F4", "M"] : multiplayer ? ["F5"] : [],
      primary: true,
    });
  }
  if (trainer) {
    for (const opt of TRAINER_OPTIONAL_ACTIONS) {
      out.push({
        id: opt.action,
        name: opt.label(),
        description: null,
        defaults: [],
        primary: false,
      });
    }
  }
  const existing = parseKeysSection(mod.configText || "");
  for (const id of Object.keys(existing)) {
    if (!out.some((b) => b.id.toLowerCase() === id.toLowerCase())) {
      out.push({
        id,
        name: prettifyAction(id),
        description: null,
        defaults: [],
        primary: id === "menu",
      });
    }
  }
  return out;
}

export interface BindingCardItem {
  kind: "overlay" | "button" | "remap";
  keyId: string;
  chords: string[];
  modName: string;
  modDisplayName: string;
  enabled: boolean;
  /** Button id (e.g. `"menu"`, `"nitro_boost"`) for native buttons. */
  action?: string;
  /** Button display name shown on the right. */
  buttonName: string;
  description?: string | null;
  primary?: boolean;
  isDefaultTrainer?: boolean;
  /** Emulated key for remap cards. */
  emulate?: string;
  remapId?: string;
  framework: string;
}

export interface KeyBindingsProps {
  installedMods: InstalledModItem[];
  keyRemaps: KeyRemapRule[];
  overlayHotkey: string;
  reservedKeys: string[];
  onSetOverlayHotkey: (binding: string) => void;
  onToggleReservedKey: (key: string) => void;
  onResetReservedKeys: () => void;
  onSetKeyCapturing?: (active: boolean) => void;
  onSetKeybind: (modName: string, action: string, binding: string) => void;
  onResetKeybind: (modName: string, action: string) => void;
  onAutoAssign: () => void;
  onSaveKeyRemap: (rule: { id?: string; modName: string; trigger: string; emulate: string; label: string }) => void;
  onDeleteKeyRemap: (id: string) => void;
}

export function KeyBindings({
  installedMods,
  keyRemaps,
  overlayHotkey,
  reservedKeys,
  onSetOverlayHotkey,
  onToggleReservedKey,
  onResetReservedKeys,
  onSetKeyCapturing,
  onSetKeybind,
  onResetKeybind,
  onAutoAssign,
  onSaveKeyRemap,
  onDeleteKeyRemap,
}: KeyBindingsProps) {
  const lang = getLanguage();
  // Optional visual key map (F1–F12, M, and custom chords in use), persisted locally
  const [showKeyMap, setShowKeyMap] = useState<boolean>(() => {
    try {
      return window.localStorage.getItem(SHOW_KEY_MAP_STORAGE_KEY) === "1";
    } catch {
      return false;
    }
  });
  const [selectedKeyFilter, setSelectedKeyFilter] = useState<string | null>(null);
  // Live rebind capture on an existing card
  const [capturing, setCapturing] = useState<
    | { kind: "overlay" }
    | { kind: "reserve" }
    | { kind: "button"; modName: string; action: string }
    | { kind: "remap-trigger"; rule: KeyRemapRule }
    | null
  >(null);
  const [captureError, setCaptureError] = useState<string | null>(null);

  const reservedSet = useMemo(
    () => new Set(reservedKeys.map((k) => k.toLowerCase())),
    [reservedKeys],
  );
  const isDefaultReserved =
    reservedKeys.length === 1 && reservedKeys[0].toLowerCase() === "f1";

  // "+ New Key Binding" modal state
  const [modalOpen, setModalOpen] = useState(false);
  const [modalKind, setModalKind] = useState<"button" | "remap">("button");
  const [draftMod, setDraftMod] = useState("");
  const [draftButtonId, setDraftButtonId] = useState("");
  const [draftTrigger, setDraftTrigger] = useState("");
  const [draftEmulate, setDraftEmulate] = useState("");
  const [draftLabel, setDraftLabel] = useState("");
  const [modalListening, setModalListening] = useState<"trigger" | "emulate" | null>(null);

  const viperMods = useMemo(
    () =>
      installedMods
        .filter((m) => (m.framework || "viper").toLowerCase() !== "vise" && !isUtilityModWithoutMenu(m.name))
        .sort((a, b) => a.displayName.localeCompare(b.displayName)),
    [installedMods],
  );

  const allRemappableMods = useMemo(
    () => [...installedMods].sort((a, b) => a.displayName.localeCompare(b.displayName)),
    [installedMods],
  );

  const { cards, keyUsage, conflicts } = useMemo(() => {
    const items: BindingCardItem[] = [];
    const usage = new Map<string, BindingCardItem[]>();

    const record = (item: BindingCardItem) => {
      if (!item.enabled) return;
      for (const c of item.chords) {
        const k = c.toLowerCase();
        const arr = usage.get(k) ?? [];
        arr.push(item);
        usage.set(k, arr);
      }
    };

    // Built-in VIper In-Game Overlay toggle (always listed first; default F10, rebindable or unbound).
    const overlayChords = parseBindingChords(overlayHotkey);
    const overlayItem: BindingCardItem = {
      kind: "overlay",
      keyId: "system:viper_overlay",
      chords: overlayChords,
      modName: "viper_overlay",
      modDisplayName: "VIper Overlay",
      enabled: true,
      buttonName: "Open / Close In-Game Overlay",
      description:
        overlayChords.length === 0
          ? "Primary overlay key unbound · Ctrl+R still opens the in-game VIper overlay"
          : "Opens or closes the in-game VIper overlay (Ctrl+R also remains available as a fallback)",
      framework: "system",
    };
    items.push(overlayItem);
    record(overlayItem);

    const sortedMods = [...installedMods].sort((a, b) => {
      if (isDefaultTrainer(a.name) !== isDefaultTrainer(b.name)) {
        return isDefaultTrainer(a.name) ? -1 : 1;
      }
      if (a.enabled !== b.enabled) return a.enabled ? -1 : 1;
      return a.displayName.localeCompare(b.displayName);
    });

    for (const mod of sortedMods) {
      if ((mod.framework || "viper").toLowerCase() === "vise") continue;
      const keys = parseKeysSection(mod.configText || "");
      const trainer = isDefaultTrainer(mod.name);
      const multiplayer = isMultiplayerMod(mod.name);
      const menuAction = multiplayer ? "mp_menu" : "menu";
      const buttons = buttonsForMod(mod);
      const buttonById = new Map<string, ModButtonSpec>(buttons.map((b) => [b.id.toLowerCase(), b]));

      // Show every primary button (even if currently unbound) + any bound button/action.
      const seenActions = new Set<string>();
      for (const btn of buttons) {
        const id = btn.id.toLowerCase();
        const raw =
          keys[id] !== undefined
            ? keys[id]
            : multiplayer && id === "mp_menu" && keys.menu !== undefined
              ? keys.menu
              : trainer && id === "menu"
                ? "F4, M"
                : multiplayer && id === "mp_menu"
                  ? "F5"
                  : "none";
        const chords = parseBindingChords(raw);
        if (!btn.primary && chords.length === 0) continue;
        seenActions.add(id);
        if (multiplayer && id === menuAction) seenActions.add("menu");
        const item: BindingCardItem = {
          kind: "button",
          keyId: `btn:${mod.name}:${id}`,
          chords,
          modName: mod.name,
          modDisplayName: mod.displayName || mod.name,
          enabled: mod.enabled,
          action: id,
          buttonName: btn.name,
          description: btn.description,
          primary: btn.primary,
          isDefaultTrainer: trainer,
          framework: "viper",
        };
        items.push(item);
        record(item);
      }

      for (const [action, rawVal] of Object.entries(keys)) {
        const id = action.toLowerCase();
        if (seenActions.has(id)) continue;
        const chords = parseBindingChords(rawVal);
        if (chords.length === 0) continue;
        const spec = buttonById.get(id);
        const item: BindingCardItem = {
          kind: "button",
          keyId: `btn:${mod.name}:${id}`,
          chords,
          modName: mod.name,
          modDisplayName: mod.displayName || mod.name,
          enabled: mod.enabled,
          action: id,
          buttonName: spec?.name ?? prettifyAction(id),
          description: spec?.description ?? null,
          primary: spec?.primary ?? id === "menu",
          isDefaultTrainer: trainer,
          framework: "viper",
        };
        items.push(item);
        record(item);
      }
    }

    for (const rule of keyRemaps) {
      const matched = installedMods.find(
        (m) =>
          m.file.toLowerCase() === rule.modName.toLowerCase() ||
          m.name.toLowerCase() === rule.modName.toLowerCase(),
      );
      const chords = parseBindingChords(rule.trigger);
      const item: BindingCardItem = {
        kind: "remap",
        keyId: `remap:${rule.id}`,
        chords,
        modName: rule.modName,
        modDisplayName: matched?.displayName || rule.modName,
        enabled: matched ? matched.enabled : true,
        buttonName: rule.label || `Emulate ${rule.emulate}`,
        description: `Intercepts ${rule.emulate} for ${rule.modName} only; pressing ${rule.trigger} emulates ${rule.emulate}`,
        emulate: rule.emulate,
        remapId: rule.id,
        framework: matched?.framework || (rule.modName.toLowerCase().endsWith(".asi") ? "vise" : "viper"),
      };
      items.push(item);
      record(item);
    }

    const conflictList: { chord: string; entries: BindingCardItem[] }[] = [];
    for (const [, list] of usage.entries()) {
      if (list.length > 1) {
        const displayChord =
          list[0].chords.find((c) => usage.get(c.toLowerCase()) === list) ?? list[0].chords[0];
        conflictList.push({ chord: displayChord, entries: list });
      }
    }

    return { cards: items, keyUsage: usage, conflicts: conflictList };
  }, [installedMods, keyRemaps, overlayHotkey, lang]);

  // Build ordered visual key-map tiles: F1–F12, M, plus any extra custom chords in use or reserved.
  const keyTiles = useMemo(() => {
    const base: string[] = [...F_KEYS, "M"];
    const baseSet = new Set(base.map((k) => k.toLowerCase()));
    const extraMap = new Map<string, string>();
    for (const [lower, entries] of keyUsage.entries()) {
      if (!baseSet.has(lower) && entries.length > 0) {
        const display =
          entries[0].chords.find((c) => c.toLowerCase() === lower) ?? lower.toUpperCase();
        extraMap.set(lower, display);
      }
    }
    for (const rk of reservedKeys) {
      const lower = rk.toLowerCase();
      if (!baseSet.has(lower) && !extraMap.has(lower)) {
        extraMap.set(lower, rk);
      }
    }
    const extra = Array.from(extraMap.values()).sort((a, b) => a.localeCompare(b));
    return [...base, ...extra];
  }, [keyUsage, reservedKeys]);

  const toggleKeyMap = () => {
    setShowKeyMap((prev) => {
      const next = !prev;
      try {
        window.localStorage.setItem(SHOW_KEY_MAP_STORAGE_KEY, next ? "1" : "0");
      } catch {
        // ignore storage errors
      }
      if (!next) setSelectedKeyFilter(null);
      return next;
    });
  };

  // Tell the native overlay host when we are listening for a keypress so pressing the current
  // overlay hotkey (e.g. F10 or Ctrl+R) binds it instead of toggling the overlay closed.
  const isListeningForKey = capturing !== null || (modalOpen && modalListening !== null);
  useEffect(() => {
    onSetKeyCapturing?.(isListeningForKey);
    return () => {
      if (isListeningForKey) onSetKeyCapturing?.(false);
    };
  }, [isListeningForKey, onSetKeyCapturing]);

  // Capture key for inline card rebinding
  useEffect(() => {
    if (!capturing) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setCapturing(null);
        setCaptureError(null);
        return;
      }
      const chord = keyboardEventToChord(e);
      if (!chord) return;
      if (capturing.kind === "reserve") {
        setCaptureError(null);
        if (!reservedSet.has(chord.toLowerCase())) {
          onToggleReservedKey(chord);
        }
        setCapturing(null);
        return;
      }
      if (reservedSet.has(chord.toLowerCase())) {
        if (chord.toUpperCase() === "F1") {
          setCaptureError(`${t("keys.capture.f1Reserved")} — un-reserve F1 above to bind it.`);
        } else {
          setCaptureError(`${chord} is reserved (blocked from binding & auto-assign). Click × on ${chord} above to allow binding it.`);
        }
        return;
      }
      setCaptureError(null);
      if (capturing.kind === "overlay") {
        onSetOverlayHotkey(chord);
      } else if (capturing.kind === "button") {
        onSetKeybind(capturing.modName, capturing.action, chord);
      } else {
        onSaveKeyRemap({
          id: capturing.rule.id,
          modName: capturing.rule.modName,
          trigger: chord,
          emulate: capturing.rule.emulate,
          label: capturing.rule.label,
        });
      }
      setCapturing(null);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [capturing, reservedSet, onToggleReservedKey, onSetOverlayHotkey, onSetKeybind, onSaveKeyRemap]);

  // Capture key inside "+ New Key Binding" modal
  useEffect(() => {
    if (!modalOpen || !modalListening) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setModalListening(null);
        return;
      }
      const chord = keyboardEventToChord(e);
      if (!chord) return;
      if (modalListening === "trigger") {
        if (reservedSet.has(chord.toLowerCase())) {
          if (chord.toUpperCase() === "F1") {
            setCaptureError(`${t("keys.capture.f1Reserved")} — un-reserve F1 above to bind it.`);
          } else {
            setCaptureError(`${chord} is reserved (blocked from binding & auto-assign). Click × on ${chord} above to allow binding it.`);
          }
          return;
        }
        setCaptureError(null);
        setDraftTrigger(chord);
      } else {
        setDraftEmulate(chord);
      }
      setModalListening(null);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [modalOpen, modalListening, reservedSet]);

  const openNewModal = (preferredKind: "button" | "remap" = "button") => {
    setCaptureError(null);
    setModalListening(null);
    setDraftTrigger("");
    setDraftEmulate("");
    setDraftLabel("");
    const kind = preferredKind === "button" && viperMods.length === 0 ? "remap" : preferredKind;
    setModalKind(kind);
    if (kind === "button" && viperMods.length > 0) {
      const m = viperMods[0];
      setDraftMod(m.name);
      const btns = buttonsForMod(m);
      setDraftButtonId(btns[0]?.id ?? "menu");
    } else if (allRemappableMods.length > 0) {
      const viseFirst = allRemappableMods.find((m) => (m.framework || "").toLowerCase() === "vise") ?? allRemappableMods[0];
      setDraftMod(viseFirst.file);
      setDraftButtonId("");
    } else {
      setDraftMod("");
      setDraftButtonId("");
    }
    setModalOpen(true);
  };

  const selectedModForModal = useMemo(
    () => viperMods.find((m) => m.name === draftMod) ?? null,
    [viperMods, draftMod],
  );
  const modalButtons = useMemo(
    () => (selectedModForModal ? buttonsForMod(selectedModForModal) : []),
    [selectedModForModal],
  );
  const selectedButtonSpec = useMemo(
    () => modalButtons.find((b) => b.id === draftButtonId) ?? modalButtons[0] ?? null,
    [modalButtons, draftButtonId],
  );

  const selectedRemapModObj = useMemo(
    () => allRemappableMods.find((m) => m.file === draftMod || m.name === draftMod) ?? null,
    [allRemappableMods, draftMod],
  );

  const submitModal = () => {
    if (modalKind === "button") {
      if (!draftMod || !draftButtonId || !draftTrigger) return;
      onSetKeybind(draftMod, draftButtonId, draftTrigger);
      setModalOpen(false);
    } else {
      if (!draftMod || !draftTrigger || !draftEmulate) return;
      onSaveKeyRemap({
        modName: draftMod,
        trigger: draftTrigger,
        emulate: draftEmulate,
        label: draftLabel.trim(),
      });
      setModalOpen(false);
    }
  };

  return (
    <div className="view keybinds-view">
      <div className="view-header">
        <div>
          <h2>{t("keys.title")}</h2>
          <p className="view-sub">
            Bind keys to any mod&apos;s buttons or emulate key presses for individual mods.
          </p>
        </div>
        <div className="view-actions">
          {selectedKeyFilter && (
            <button
              type="button"
              className="btn-ghost btn-sm"
              onClick={() => setSelectedKeyFilter(null)}
            >
              {t("keys.filter.clear", { key: selectedKeyFilter })}
            </button>
          )}
          <button
            type="button"
            className={`btn-ghost btn-sm kb-map-toggle ${showKeyMap ? "active" : ""}`}
            aria-pressed={showKeyMap}
            onClick={toggleKeyMap}
            title={showKeyMap ? "Hide visual key map" : "Show visual key map"}
          >
            <svg viewBox="0 0 18 18" width="14" height="14" fill="none" aria-hidden="true">
              <rect x="1.75" y="4" width="14.5" height="10" rx="2" stroke="currentColor" strokeWidth="1.5" />
              <path d="M4.5 7.25h1.5M8.25 7.25h1.5M12 7.25h1.5M4.5 10.5h9" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
            </svg>
            <span>{showKeyMap ? "Hide key map" : "Key map"}</span>
          </button>
          <button type="button" className="btn-ghost btn-sm" onClick={onAutoAssign}>
            {t("keys.autoAssign")}
          </button>
          <button type="button" className="btn-play btn-sm" onClick={() => openNewModal("button")}>
            + New Key Binding
          </button>
        </div>
      </div>

      {captureError && (
        <div className="kb-banner kb-banner-warn">
          <span>{captureError}</span>
        </div>
      )}

      {conflicts.length > 0 && (
        <div className="kb-banner kb-banner-conflict">
          <div>
            {tx("keys.conflict.banner", {
              summary: <strong>{tn("keys.conflict.detected", conflicts.length)}</strong>,
              list: conflicts
                .map((c) =>
                  t("keys.conflict.item", {
                    key: c.chord,
                    owners: joinList(
                      c.entries.map((e) => t("keys.conflict.owner", { mod: e.modDisplayName, action: e.buttonName })),
                    ),
                  }),
                )
                .join(" · "),
            })}
          </div>
        </div>
      )}

      <div
        className="kb-reserved-bar"
        title="Reserved keys are blocked from manual binding and auto-assign. F1 is reserved by default for VIctory's overlay — click × to allow binding it, or add any keys you want auto-assign to skip."
      >
        <div className="kb-reserved-label">
          <svg viewBox="0 0 16 16" width="13" height="13" fill="none" aria-hidden="true">
            <rect x="3" y="7" width="10" height="7" rx="1.75" stroke="currentColor" strokeWidth="1.5" />
            <path d="M5.25 7V5.25a2.75 2.75 0 0 1 5.5 0V7" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
          </svg>
          <span>Reserved keys</span>
          <span className="kb-reserved-sub">(skipped by auto-assign)</span>
        </div>
        <div className="kb-reserved-chips">
          {reservedKeys.length === 0 ? (
            <span className="kb-reserved-empty">None — all keys bindable</span>
          ) : (
            reservedKeys.map((rk) => (
              <span
                key={rk}
                className="kb-reserved-chip"
                title={
                  rk.toUpperCase() === "F1"
                    ? "F1 is reserved by default for VIctory's overlay. Click × to allow binding F1."
                    : `${rk} is reserved (blocked from binding & auto-assign). Click × to un-reserve.`
                }
              >
                <kbd>{rk}</kbd>
                <button
                  type="button"
                  className="kb-reserved-chip-x"
                  aria-label={`Un-reserve ${rk}`}
                  onClick={() => {
                    setCaptureError(null);
                    onToggleReservedKey(rk);
                  }}
                >
                  ×
                </button>
              </span>
            ))
          )}
          <button
            type="button"
            className={`btn-ghost btn-xs kb-reserve-add ${capturing?.kind === "reserve" ? "listening" : ""}`}
            onClick={() => {
              setCaptureError(null);
              setCapturing(capturing?.kind === "reserve" ? null : { kind: "reserve" });
            }}
            title="Press any key or chord to reserve it so auto-assign and manual binding skip it"
          >
            {capturing?.kind === "reserve" ? "Press key (Esc)…" : "+ Reserve key"}
          </button>
          {!isDefaultReserved && (
            <button
              type="button"
              className="btn-ghost btn-xs"
              onClick={() => {
                setCaptureError(null);
                onResetReservedKeys();
              }}
              title="Reset reserved keys back to default (F1)"
            >
              Reset
            </button>
          )}
        </div>
      </div>

      {showKeyMap && (
        <section className="kb-section">
          <div className="kb-section-head">
            <h3>{t("keys.map.title")}</h3>
            <span className="kb-section-hint">
              Click a bound key to filter · Click any free or reserved key (or right-click any key) to toggle Reserved.
            </span>
          </div>
          <div className="kb-map-grid">
            {keyTiles.map((keyLabel) => {
              const lower = keyLabel.toLowerCase();
              const isReserved = reservedSet.has(lower);
              const isF1 = lower === "f1";
              const owners = keyUsage.get(lower) ?? [];
              const isConflict = owners.length > 1;
              const isSelected = selectedKeyFilter?.toLowerCase() === lower;
              return (
                <button
                  key={keyLabel}
                  type="button"
                  className={`kb-tile ${isReserved ? "kb-tile-reserved" : ""} ${owners.length > 0 ? "kb-tile-used" : "kb-tile-free"} ${isConflict ? "kb-tile-conflict" : ""} ${isSelected ? "kb-tile-selected" : ""}`}
                  onClick={() => {
                    if (owners.length > 0 && !isReserved) {
                      setSelectedKeyFilter(isSelected ? null : keyLabel);
                    } else {
                      setCaptureError(null);
                      onToggleReservedKey(keyLabel);
                    }
                  }}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    setCaptureError(null);
                    onToggleReservedKey(keyLabel);
                  }}
                  title={
                    isReserved
                      ? isF1
                        ? "F1 is reserved (VIctory overlay) — click to un-reserve and allow binding"
                        : `${keyLabel} is reserved (blocked from auto-assign) — click to un-reserve`
                      : owners.length > 0
                        ? `${owners
                            .map((o) => t("keys.map.ownerLine", { mod: o.modDisplayName, action: o.buttonName }))
                            .join("\n")}\n(Right-click to reserve ${keyLabel})`
                        : `${t("keys.map.freeTitle", { key: keyLabel })} — click to reserve (block from auto-assign)`
                  }
                >
                  <span className="kb-tile-head">
                    <span className="kb-tile-key">{keyLabel}</span>
                    {isReserved && (
                      <svg className="kb-tile-lock" viewBox="0 0 16 16" width="12" height="12" fill="none" aria-hidden="true">
                        <rect x="3" y="7" width="10" height="7" rx="1.75" stroke="currentColor" strokeWidth="1.5" />
                        <path d="M5.25 7V5.25a2.75 2.75 0 0 1 5.5 0V7" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
                      </svg>
                    )}
                  </span>
                  <span className="kb-tile-desc">
                    {isReserved ? (
                      <>
                        <strong>{isF1 ? t("keys.map.f1Desc") : "Reserved"}</strong>
                        <span>Click to un-reserve</span>
                      </>
                    ) : owners.length === 0 ? (
                      t("keys.map.available")
                    ) : owners.length === 1 ? (
                      <>
                        <strong>{owners[0].modDisplayName}</strong>
                        <span>{owners[0].buttonName}</span>
                      </>
                    ) : (
                      <>
                        <strong>{tn("keys.map.conflicts", owners.length)}</strong>
                        <span>{joinList(owners.map((o) => o.modDisplayName), "unit")}</span>
                      </>
                    )}
                  </span>
                </button>
              );
            })}
          </div>
        </section>
      )}

      <div className="kb-card-list">
        {cards.map((item) => {
          const isCapturing =
            (item.kind === "overlay" && capturing?.kind === "overlay") ||
            (item.kind === "button" &&
              capturing?.kind === "button" &&
              capturing.modName === item.modName &&
              capturing.action === item.action) ||
            (item.kind === "remap" &&
              capturing?.kind === "remap-trigger" &&
              capturing.rule.id === item.remapId);
          const hasConflict =
            item.enabled && item.chords.some((c) => (keyUsage.get(c.toLowerCase())?.length ?? 0) > 1);
          const dimmed =
            selectedKeyFilter !== null &&
            !item.chords.some((c) => c.toLowerCase() === selectedKeyFilter.toLowerCase());

          return (
            <article
              key={item.keyId}
              className={`kb-hcard ${item.kind === "overlay" ? "kb-hcard-system" : ""} ${hasConflict ? "kb-hcard-conflict" : ""} ${!item.enabled ? "kb-hcard-disabled" : ""} ${dimmed ? "kb-hcard-dimmed" : ""}`}
            >
              {/* LEFT: Key */}
              <div className="kb-hcard-left">
                <button
                  type="button"
                  className={`kb-key-pill ${isCapturing ? "listening" : ""} ${item.chords.length === 0 ? "unbound" : ""}`}
                  title="Click to press a new key or chord"
                  onClick={() => {
                    setCaptureError(null);
                    if (isCapturing) {
                      setCapturing(null);
                    } else if (item.kind === "overlay") {
                      setCapturing({ kind: "overlay" });
                    } else if (item.kind === "button" && item.action) {
                      setCapturing({ kind: "button", modName: item.modName, action: item.action });
                    } else if (item.kind === "remap" && item.remapId) {
                      const rule = keyRemaps.find((r) => r.id === item.remapId);
                      if (rule) setCapturing({ kind: "remap-trigger", rule });
                    }
                  }}
                >
                  {isCapturing ? (
                    <span className="kb-listening-label">Press key…</span>
                  ) : item.chords.length > 0 ? (
                    <span className="kb-chords">
                      {item.chords.map((c) => (
                        <kbd key={c} className="kb-cap">
                          {c}
                        </kbd>
                      ))}
                    </span>
                  ) : (
                    <span className="kb-unbound-label">Unbound</span>
                  )}
                </button>
              </div>

              {/* RIGHT: Assigned Mod + Button / Emulation */}
              <div className="kb-hcard-right">
                <div className="kb-hcard-title-row">
                  <strong className="kb-hcard-mod">{item.modDisplayName}</strong>
                  <span className="kb-hcard-sep">·</span>
                  <span className="kb-hcard-btn-name">{item.buttonName}</span>
                  {item.kind === "overlay" && <span className="kb-tag kb-tag-system">System</span>}
                  {item.primary && <span className="kb-tag kb-tag-menu">Primary</span>}
                  {item.kind === "remap" && item.emulate && (
                    <span className="kb-tag kb-tag-remap">Emulates {item.emulate}</span>
                  )}
                  {!item.enabled && <span className="kb-tag kb-tag-off">Disabled</span>}
                  {hasConflict && <span className="kb-tag kb-tag-conflict">Conflict</span>}
                </div>
                {item.description && <p className="kb-hcard-desc">{item.description}</p>}
              </div>

              <div className="kb-hcard-actions">
                {item.kind === "overlay" && (
                  <>
                    <button
                      type="button"
                      className="btn-ghost btn-xs"
                      disabled={overlayHotkey.toUpperCase() === "F10"}
                      onClick={() => onSetOverlayHotkey("F10")}
                      title="Reset to default key (F10)"
                    >
                      Reset
                    </button>
                    <button
                      type="button"
                      className="btn-ghost btn-xs"
                      disabled={item.chords.length === 0}
                      onClick={() => onSetOverlayHotkey("none")}
                      title="Unbind primary overlay key (Ctrl+R remains active)"
                    >
                      ×
                    </button>
                  </>
                )}
                {item.kind === "button" && item.action && (
                  <>
                    <button
                      type="button"
                      className="btn-ghost btn-xs"
                      onClick={() => onResetKeybind(item.modName, item.action!)}
                      title="Reset to default key"
                    >
                      Reset
                    </button>
                    <button
                      type="button"
                      className="btn-ghost btn-xs"
                      disabled={item.chords.length === 0}
                      onClick={() => onSetKeybind(item.modName, item.action!, "none")}
                      title="Unbind key"
                    >
                      ×
                    </button>
                  </>
                )}
                {item.kind === "remap" && item.remapId && (
                  <button
                    type="button"
                    className="btn-ghost btn-xs btn-danger"
                    onClick={() => onDeleteKeyRemap(item.remapId!)}
                    title="Remove key remap"
                  >
                    ×
                  </button>
                )}
              </div>
            </article>
          );
        })}

        <button
          type="button"
          className="kb-hcard kb-hcard-add"
          onClick={() => openNewModal("button")}
        >
          <span className="kb-add-plus" aria-hidden="true">+</span>
          <span>New Key Binding</span>
        </button>
      </div>

      {modalOpen && (
        <div className="modal-backdrop" onClick={() => setModalOpen(false)}>
          <div
            className="modal-card kb-new-modal"
            role="dialog"
            aria-label="New Key Binding"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="modal-head">
              <h3>New Key Binding</h3>
              <button type="button" className="btn-ghost btn-xs" onClick={() => setModalOpen(false)}>
                ×
              </button>
            </div>

            <div className="kb-mode-switch" role="tablist">
              <button
                type="button"
                role="tab"
                aria-selected={modalKind === "button"}
                className={`kb-mode-btn ${modalKind === "button" ? "active" : ""}`}
                onClick={() => {
                  setModalKind("button");
                  if (viperMods.length > 0) {
                    const m = viperMods[0];
                    setDraftMod(m.name);
                    setDraftButtonId(buttonsForMod(m)[0]?.id ?? "menu");
                  }
                }}
              >
                Mod Button
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={modalKind === "remap"}
                className={`kb-mode-btn ${modalKind === "remap" ? "active" : ""}`}
                onClick={() => {
                  setModalKind("remap");
                  if (allRemappableMods.length > 0) {
                    const viseFirst =
                      allRemappableMods.find((m) => (m.framework || "").toLowerCase() === "vise") ??
                      allRemappableMods[0];
                    setDraftMod(viseFirst.file);
                  }
                }}
              >
                Key Remap (Emulation)
              </button>
            </div>

            {modalKind === "button" ? (
              <div className="kb-modal-form">
                <label className="kb-field">
                  <span>Mod</span>
                  <select
                    className="form-input"
                    value={draftMod}
                    onChange={(e) => {
                      const name = e.target.value;
                      setDraftMod(name);
                      const m = viperMods.find((x) => x.name === name);
                      if (m) setDraftButtonId(buttonsForMod(m)[0]?.id ?? "menu");
                    }}
                  >
                    {viperMods.map((m) => (
                      <option key={m.name} value={m.name}>
                        {m.displayName || m.name}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="kb-field">
                  <span>Button</span>
                  <select
                    className="form-input"
                    value={draftButtonId}
                    onChange={(e) => setDraftButtonId(e.target.value)}
                  >
                    {modalButtons.map((b) => (
                      <option key={b.id} value={b.id}>
                        {b.name}
                        {b.primary ? " (Primary)" : ""}
                      </option>
                    ))}
                  </select>
                  {selectedButtonSpec?.description && (
                    <small className="kb-field-hint">{selectedButtonSpec.description}</small>
                  )}
                  {selectedButtonSpec && selectedButtonSpec.defaults.length > 0 && (
                    <small className="kb-field-hint">
                      Priority defaults: {selectedButtonSpec.defaults.join(" → ")}
                    </small>
                  )}
                </label>

                <div className="kb-field">
                  <span>Key</span>
                  <button
                    type="button"
                    className={`kb-capture-box ${modalListening === "trigger" ? "listening" : ""}`}
                    onClick={() => setModalListening(modalListening === "trigger" ? null : "trigger")}
                  >
                    {modalListening === "trigger"
                      ? "Press any key or chord (Esc to cancel)…"
                      : draftTrigger || "Click and press key…"}
                  </button>
                </div>
              </div>
            ) : (
              <div className="kb-modal-form">
                <p className="kb-remap-explain">
                  Hides physical presses of the emulated key from the target mod only, and sends that key to the mod whenever you press your trigger key.
                </p>

                <label className="kb-field">
                  <span>Target Mod</span>
                  <select
                    className="form-input"
                    value={draftMod}
                    onChange={(e) => setDraftMod(e.target.value)}
                  >
                    {allRemappableMods.map((m) => (
                      <option key={m.name} value={m.file}>
                        {m.displayName || m.name} ({m.file})
                      </option>
                    ))}
                  </select>
                  {selectedRemapModObj?.viseKind === "luau" && (
                    <small className="kb-field-warn">
                      Note: .luau scripts share vise-luau.asi; per-mod key interception works best on native .asi and .dll mods.
                    </small>
                  )}
                </label>

                <div className="kb-field-row">
                  <div className="kb-field">
                    <span>When I Press (Trigger)</span>
                    <button
                      type="button"
                      className={`kb-capture-box ${modalListening === "trigger" ? "listening" : ""}`}
                      onClick={() => setModalListening(modalListening === "trigger" ? null : "trigger")}
                    >
                      {modalListening === "trigger"
                        ? "Press key…"
                        : draftTrigger || "Click & press…"}
                    </button>
                  </div>
                  <div className="kb-field">
                    <span>Emulate To Mod Only</span>
                    <button
                      type="button"
                      className={`kb-capture-box ${modalListening === "emulate" ? "listening" : ""}`}
                      onClick={() => setModalListening(modalListening === "emulate" ? null : "emulate")}
                    >
                      {modalListening === "emulate"
                        ? "Press key…"
                        : draftEmulate || "Click & press…"}
                    </button>
                  </div>
                </div>

                <label className="kb-field">
                  <span>Label (optional)</span>
                  <input
                    type="text"
                    className="form-input"
                    placeholder="e.g. Open Kerosene Menu"
                    value={draftLabel}
                    onChange={(e) => setDraftLabel(e.target.value)}
                  />
                </label>
              </div>
            )}

            <div className="modal-foot">
              <button type="button" className="btn-ghost btn-sm" onClick={() => setModalOpen(false)}>
                Cancel
              </button>
              <button
                type="button"
                className="btn-play btn-sm"
                disabled={
                  modalKind === "button"
                    ? !draftMod || !draftButtonId || !draftTrigger
                    : !draftMod || !draftTrigger || !draftEmulate
                }
                onClick={submitModal}
              >
                Add Key Binding
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
