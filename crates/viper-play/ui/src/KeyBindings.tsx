import { useEffect, useMemo, useState } from "react";
import type { InstalledModItem } from "./App";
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

const AUTO_ASSIGN_KEYS = ["F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"] as const;

/** The Default Mod's optional actions; `label()` is read at render so a language switch shows at once. */
const TRAINER_OPTIONAL_ACTIONS: { action: string; label: () => string }[] = [
  { action: "spawn_vehicle", label: () => t("keys.action.spawnVehicle") },
  { action: "give_weapons", label: () => t("keys.action.giveWeapons") },
  { action: "clear_wanted", label: () => t("keys.action.clearWanted") },
  { action: "never_wanted", label: () => t("keys.action.neverWanted") },
  { action: "invincible", label: () => t("keys.action.invincible") },
  { action: "spawn_companion", label: () => t("keys.action.spawnCompanion") },
  { action: "spawn_prop", label: () => t("keys.action.spawnProp") },
  { action: "teleport_waypoint", label: () => t("keys.action.teleportWaypoint") },
  { action: "inspect", label: () => t("keys.action.inspect") },
  { action: "look", label: () => t("keys.action.look") },
];

// Intl.ListFormat isn't in this project's TS lib yet; every WebView we run on has it.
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
    let rawVal = line.slice(eq + 1).trim();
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
function keyboardEventToChord(e: KeyboardEvent): string | null {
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
  if (action === "menu" || action === "mp_menu") return t("keys.tag.modMenu");
  return action
    .split("_")
    .filter(Boolean)
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
    .join(" ");
}

export interface BindingEntry {
  modName: string;
  modDisplayName: string;
  enabled: boolean;
  action: string;
  actionLabel: string;
  chords: string[];
  rawBinding: string;
  isMenu: boolean;
  isDefaultTrainer: boolean;
}

export interface KeyBindingsProps {
  installedMods: InstalledModItem[];
  onSetKeybind: (modName: string, action: string, binding: string) => void;
  onResetKeybind: (modName: string, action: string) => void;
  onAutoAssign: () => void;
}

export function KeyBindings({
  installedMods,
  onSetKeybind,
  onResetKeybind,
  onAutoAssign,
}: KeyBindingsProps) {
  // Which `(modName, action)` is currently listening for a keypress
  const [capturing, setCapturing] = useState<{ modName: string; action: string } | null>(null);
  // A catalog key, translated at render.
  const [captureError, setCaptureError] = useState<string | null>(null);
  const lang = getLanguage();
  const [showTrainerOptional, setShowTrainerOptional] = useState(false);
  const [selectedKeyFilter, setSelectedKeyFilter] = useState<string | null>(null);

  const { menuEntries, otherEntries, keyUsage, conflicts } = useMemo(() => {
    const menus: BindingEntry[] = [];
    const others: BindingEntry[] = [];
    const usage = new Map<string, BindingEntry[]>();

    const recordUsage = (entry: BindingEntry) => {
      if (!entry.enabled) return;
      for (const chord of entry.chords) {
        const k = chord.toLowerCase();
        const list = usage.get(k) ?? [];
        list.push(entry);
        usage.set(k, list);
      }
    };

    const sortedMods = [...installedMods].sort((a, b) => {
      if (isDefaultTrainer(a.name) !== isDefaultTrainer(b.name)) {
        return isDefaultTrainer(a.name) ? -1 : 1;
      }
      if (a.enabled !== b.enabled) return a.enabled ? -1 : 1;
      return a.displayName.localeCompare(b.displayName);
    });

    for (const mod of sortedMods) {
      const keys = parseKeysSection(mod.configText || "");
      const trainer = isDefaultTrainer(mod.name);
      const multiplayer = isMultiplayerMod(mod.name);
      const utility = isUtilityModWithoutMenu(mod.name);
      const menuAction = multiplayer ? "mp_menu" : "menu";

      if (!utility || keys[menuAction] !== undefined || keys.menu !== undefined) {
        const rawMenu =
          keys[menuAction] !== undefined
            ? keys[menuAction]
            : keys.menu !== undefined
              ? keys.menu
              : trainer
                ? "F4, M"
                : multiplayer
                  ? "F5"
                  : "none";
        const chords = parseBindingChords(rawMenu);
        const menuEntry: BindingEntry = {
          modName: mod.name,
          modDisplayName: mod.displayName,
          enabled: mod.enabled,
          action: menuAction,
          actionLabel: trainer ? t("keys.tag.trainerMenu") : t("keys.tag.modMenu"),
          chords,
          rawBinding: chords.length > 0 ? chords.join(", ") : "none",
          isMenu: true,
          isDefaultTrainer: trainer,
        };
        menus.push(menuEntry);
        recordUsage(menuEntry);
      }

      if (trainer) {
        for (const opt of TRAINER_OPTIONAL_ACTIONS) {
          const raw = keys[opt.action] ?? "none";
          const chords = parseBindingChords(raw);
          const entry: BindingEntry = {
            modName: mod.name,
            modDisplayName: mod.displayName,
            enabled: mod.enabled,
            action: opt.action,
            actionLabel: opt.label(),
            chords,
            rawBinding: chords.length > 0 ? chords.join(", ") : "none",
            isMenu: false,
            isDefaultTrainer: true,
          };
          others.push(entry);
          recordUsage(entry);
        }
      }

      for (const [action, rawVal] of Object.entries(keys)) {
        if (action === menuAction || (multiplayer && action === "menu")) continue;
        if (trainer && TRAINER_OPTIONAL_ACTIONS.some((o) => o.action === action)) continue;
        const chords = parseBindingChords(rawVal);
        const entry: BindingEntry = {
          modName: mod.name,
          modDisplayName: mod.displayName,
          enabled: mod.enabled,
          action,
          actionLabel: prettifyAction(action),
          chords,
          rawBinding: chords.length > 0 ? chords.join(", ") : "none",
          isMenu: false,
          isDefaultTrainer: trainer,
        };
        others.push(entry);
        recordUsage(entry);
      }
    }

    const conflictList: { chord: string; entries: BindingEntry[] }[] = [];
    for (const [, list] of usage.entries()) {
      if (list.length > 1) {
        const displayChord =
          list[0].chords.find((c) => usage.get(c.toLowerCase()) === list) ?? list[0].chords[0];
        conflictList.push({ chord: displayChord, entries: list });
      }
    }

    return {
      menuEntries: menus,
      otherEntries: others,
      keyUsage: usage,
      conflicts: conflictList,
    };
    // `lang` re-runs this on a language switch so the action labels follow.
  }, [installedMods, lang]);

  // Listen for keypress while capturing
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
      if (chord.toUpperCase() === "F1") {
        setCaptureError("keys.capture.f1Reserved");
        return;
      }
      setCaptureError(null);
      onSetKeybind(capturing.modName, capturing.action, chord);
      setCapturing(null);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [capturing, onSetKeybind]);

  // Build ordered key tiles: F1-F12, M, plus any extra custom chords in use
  const keyTiles = useMemo(() => {
    const base: string[] = [...F_KEYS, "M"];
    const baseSet = new Set(base.map((k) => k.toLowerCase()));
    const extra: string[] = [];
    for (const [lower, entries] of keyUsage.entries()) {
      if (!baseSet.has(lower) && entries.length > 0) {
        const display =
          entries[0].chords.find((c) => c.toLowerCase() === lower) ?? lower.toUpperCase();
        extra.push(display);
      }
    }
    extra.sort((a, b) => a.localeCompare(b));
    return [...base, ...extra];
  }, [keyUsage]);

  const customOtherEntries = otherEntries.filter(
    (e) => !e.isDefaultTrainer || e.chords.length > 0
  );
  const unboundTrainerOptional = otherEntries.filter(
    (e) => e.isDefaultTrainer && e.chords.length === 0
  );

  const hasConflictFor = (entry: BindingEntry): boolean => {
    if (!entry.enabled) return false;
    return entry.chords.some((c) => (keyUsage.get(c.toLowerCase())?.length ?? 0) > 1);
  };

  const matchesFilter = (entry: BindingEntry): boolean => {
    if (!selectedKeyFilter) return true;
    const target = selectedKeyFilter.toLowerCase();
    return entry.chords.some((c) => c.toLowerCase() === target);
  };

  const renderRow = (entry: BindingEntry) => {
    const isCapturing =
      capturing?.modName === entry.modName && capturing?.action === entry.action;
    const conflict = hasConflictFor(entry);
    const dimmed = selectedKeyFilter && !matchesFilter(entry);

    return (
      <div
        key={`${entry.modName}:${entry.action}`}
        className={`kb-row ${conflict ? "kb-row-conflict" : ""} ${!entry.enabled ? "kb-row-disabled" : ""} ${dimmed ? "kb-row-dimmed" : ""}`}
      >
        <div className="kb-row-info">
          <div className="kb-row-title">
            <strong>{entry.modDisplayName}</strong>
            <span className={`kb-tag ${entry.isMenu ? "kb-tag-menu" : "kb-tag-action"}`}>
              {entry.isMenu ? t("keys.tag.modMenu") : entry.actionLabel}
            </span>
            {!entry.enabled && <span className="kb-tag kb-tag-off">{t("keys.tag.disabled")}</span>}
            {conflict && <span className="kb-tag kb-tag-conflict">{t("keys.tag.conflict")}</span>}
          </div>
          <div className="kb-row-sub">
            <code>
              mods/{entry.modName}.toml → [keys] {entry.action}
            </code>
          </div>
        </div>

        <div className="kb-row-controls">
          <button
            type="button"
            className={`kb-bind-btn ${isCapturing ? "listening" : ""} ${entry.chords.length === 0 ? "unbound" : ""}`}
            onClick={() => {
              setCaptureError(null);
              setCapturing(isCapturing ? null : { modName: entry.modName, action: entry.action });
            }}
            title={t("keys.bind.title")}
          >
            {isCapturing ? (
              <span className="kb-listening-label">{t("keys.bind.listening")}</span>
            ) : entry.chords.length > 0 ? (
              <span className="kb-chords">
                {entry.chords.map((c) => (
                  <kbd key={c} className="kb-cap">
                    {c}
                  </kbd>
                ))}
              </span>
            ) : (
              <span className="kb-unbound-label">{t("keys.bind.unbound")}</span>
            )}
          </button>

          <select
            className="kb-quick-select"
            aria-label={t("keys.quick.ariaLabel", { mod: entry.modDisplayName, action: entry.actionLabel })}
            value=""
            onChange={(e) => {
              if (!e.target.value) return;
              onSetKeybind(entry.modName, entry.action, e.target.value);
            }}
          >
            <option value="">{t("keys.quick.pick")}</option>
            {entry.isDefaultTrainer && entry.isMenu && (
              <option value="F4, M">{t("keys.quick.optionDefault", { keys: "F4, M" })}</option>
            )}
            <option value="F2">F2</option>
            <option value="F3">F3</option>
            <option value="F4">F4</option>
            {AUTO_ASSIGN_KEYS.map((k) => {
              const owners = keyUsage.get(k.toLowerCase()) ?? [];
              return (
                <option key={k} value={k}>
                  {owners.length > 0
                    ? t("keys.quick.optionUsed", { key: k, owners: joinList(owners.map((o) => o.modDisplayName), "unit") })
                    : t("keys.quick.optionFree", { key: k })}
                </option>
              );
            })}
            <option value="M">M</option>
            <option value="Home">Home</option>
            <option value="Insert">Insert</option>
          </select>

          <button
            type="button"
            className="btn-ghost btn-xs"
            disabled={entry.chords.length === 0}
            onClick={() => onSetKeybind(entry.modName, entry.action, "none")}
            title={t("keys.row.unbindTitle")}
          >
            {t("keys.row.unbind")}
          </button>

          <button
            type="button"
            className="btn-ghost btn-xs"
            onClick={() => onResetKeybind(entry.modName, entry.action)}
            title={
              entry.isDefaultTrainer && entry.isMenu
                ? t("keys.row.resetToKeys", { keys: "F4, M" })
                : entry.isMenu
                  ? t("keys.row.resetToFree", { range: "F5–F12" })
                  : t("keys.row.resetToUnbound")
            }
          >
            {t("keys.row.reset")}
          </button>
        </div>
      </div>
    );
  };

  return (
    <div className="view keybinds-view">
      <div className="view-head">
        <div>
          <h2>{t("keys.title")}</h2>
          <p className="view-sub">
            {tx("keys.subtitle", { trainerKeys: <strong>F4 / M</strong>, menuRange: <strong>F5–F12</strong> })}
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
          <button type="button" className="btn-ghost btn-sm" onClick={onAutoAssign}>
            {t("keys.autoAssign")}
          </button>
        </div>
      </div>

      {captureError && (
        <div className="kb-banner kb-banner-warn">
          <span>{t(captureError)}</span>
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
                    owners: joinList(c.entries.map((e) => t("keys.conflict.owner", { mod: e.modDisplayName, action: e.actionLabel }))),
                  }),
                )
                .join(" · "),
            })}
          </div>
        </div>
      )}

      <section className="kb-section">
        <div className="kb-section-head">
          <h3>{t("keys.map.title")}</h3>
          <span className="kb-section-hint">{t("keys.map.hint")}</span>
        </div>
        <div className="kb-map-grid">
          {keyTiles.map((keyLabel) => {
            const isF1 = keyLabel === "F1";
            const owners = isF1 ? [] : keyUsage.get(keyLabel.toLowerCase()) ?? [];
            const isConflict = owners.length > 1;
            const isSelected = selectedKeyFilter?.toLowerCase() === keyLabel.toLowerCase();
            return (
              <button
                key={keyLabel}
                type="button"
                className={`kb-tile ${isF1 ? "kb-tile-reserved" : ""} ${owners.length > 0 ? "kb-tile-used" : "kb-tile-free"} ${isConflict ? "kb-tile-conflict" : ""} ${isSelected ? "kb-tile-selected" : ""}`}
                onClick={() =>
                  !isF1 && setSelectedKeyFilter(isSelected ? null : keyLabel)
                }
                disabled={isF1}
                title={
                  isF1
                    ? t("keys.map.f1Title")
                    : owners.length > 0
                      ? owners.map((o) => t("keys.map.ownerLine", { mod: o.modDisplayName, action: o.actionLabel })).join("\n")
                      : t("keys.map.freeTitle", { key: keyLabel })
                }
              >
                <span className="kb-tile-key">{keyLabel}</span>
                <span className="kb-tile-desc">
                  {isF1 ? (
                    t("keys.map.f1Desc")
                  ) : owners.length === 0 ? (
                    t("keys.map.available")
                  ) : owners.length === 1 ? (
                    <>
                      <strong>{owners[0].modDisplayName}</strong>
                      <span>{owners[0].actionLabel}</span>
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

      <section className="kb-section">
        <div className="kb-section-head">
          <h3>{t("keys.menus.title")}</h3>
          <span className="kb-section-hint">{tx("keys.menus.hint", { action: <code>menu</code> })}</span>
        </div>
        {menuEntries.length === 0 ? (
          <div className="kb-empty">{t("keys.menus.empty")}</div>
        ) : (
          <div className="kb-list">{menuEntries.map(renderRow)}</div>
        )}
      </section>

      {(customOtherEntries.length > 0 || unboundTrainerOptional.length > 0) && (
        <section className="kb-section">
          <div className="kb-section-head">
            <h3>{t("keys.optional.title")}</h3>
            <span className="kb-section-hint">{t("keys.optional.hint", { range: "F5–F12" })}</span>
          </div>
          {customOtherEntries.length > 0 && (
            <div className="kb-list">{customOtherEntries.map(renderRow)}</div>
          )}
          {unboundTrainerOptional.length > 0 && (
            <div className="kb-optional-wrap">
              <button
                type="button"
                className="btn-ghost btn-sm kb-optional-toggle"
                onClick={() => setShowTrainerOptional((v) => !v)}
              >
                {showTrainerOptional
                  ? tn("keys.optional.hide", unboundTrainerOptional.length)
                  : tn("keys.optional.show", unboundTrainerOptional.length)}
              </button>
              {showTrainerOptional && (
                <div className="kb-list">{unboundTrainerOptional.map(renderRow)}</div>
              )}
            </div>
          )}
        </section>
      )}
    </div>
  );
}
