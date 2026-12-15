//! Key binding management and automatic `F5`–`F12` menu-key assignment for installed mods.
//!
//! Each mod's bindings live in `mods/<stem>.toml` under `[keys]` (embedded by `viper-patch` when
//! linking). The Default Mod (`viper_trainer`) defaults to `F4, M` for its menu and leaves all
//! optional quick actions unbound so `F5`–`F12` stay available for other mods' standardized
//! `"menu"` button (`Mod::mod_menu`).

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use viper_rt::config::{Config, SECTION_KEYS};
use viper_rt::keys::{format_bindings, parse_bindings, Chord, Key};

/// Metadata for a bindable button declared by a VIper mod via `viper::buttons!` (`VIPER_BUTTONS`
/// PE export). Read statically from the DLL so the launcher can show button names/descriptions and
/// resolve priority-ordered defaults before the game starts.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModButtonSpec {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub defaults: Vec<String>,
    #[serde(default)]
    pub primary: bool,
}

/// One per-mod keypress interception & emulation rule persisted in `%LOCALAPPDATA%\VIper\key_remaps.toml`
/// and enforced live inside the game by `viper_core.dll`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KeyRemapRule {
    pub id: String,
    /// Target mod filename or stem (e.g. `"Kerosene.asi"` or `"viper_trainer.dll"`).
    pub mod_name: String,
    /// Key or chord the user presses (e.g. `"F8"` or `"Ctrl+Y"`).
    pub trigger: String,
    /// Key emulated ONLY to `mod_name` while physical presses of `emulate` are swallowed for it.
    pub emulate: String,
    /// Optional human-readable description shown on the right of the Key Bindings card.
    #[serde(default)]
    pub label: String,
}

/// Reads the optional `VIPER_BUTTONS` PE export from a VIper mod DLL. Returns an empty vec for
/// older mods or non-PE files.
pub fn read_mod_buttons(dll_path: &Path) -> Vec<ModButtonSpec> {
    let Ok(bytes) = std::fs::read(dll_path) else {
        return Vec::new();
    };
    read_mod_buttons_from_bytes(&bytes)
}

pub fn read_mod_buttons_from_bytes(bytes: &[u8]) -> Vec<ModButtonSpec> {
    let Ok(pe) = viper_patch::pe::Pe::parse(bytes) else {
        return Vec::new();
    };
    let Ok(exports) = pe.exports(bytes) else {
        return Vec::new();
    };
    let Some((_, rva)) = exports.into_iter().find(|(name, _)| name == viper_rt::layout::BUTTONS_EXPORT) else {
        return Vec::new();
    };
    let Ok(json) = pe.cstr(bytes, rva) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<ModButtonSpec>>(&json).unwrap_or_default()
}

/// Resolves the first free chord from a button's priority-ordered `defaults` list (e.g.
/// `["Ctrl+Y", "Ctrl+P", "F9"]`) against `used`, skipping `Ctrl+R` and every chord in `used`
/// (which includes all user-reserved keys, defaulting to `F1`).
pub fn pick_priority_default(defaults: &[String], used: &HashSet<Chord>) -> Option<Chord> {
    let ctrl_r = Chord::new(Key::R).ctrl();
    for raw in defaults {
        let Ok(chords) = parse_bindings(raw) else {
            continue;
        };
        let Some(&chord) = chords.first() else {
            continue;
        };
        if chord == ctrl_r || used.contains(&chord) {
            continue;
        }
        return Some(chord);
    }
    None
}

/// Function keys eligible for automatic assignment to newly enabled mods' `"menu"` button.
pub const AUTO_ASSIGN_KEYS: &[&str] = &["F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];

/// Modifier prefixes tried, in order, on `AUTO_ASSIGN_KEYS` once the bare keys are all taken.
const AUTO_ASSIGN_MODIFIERS: &[&str] = &["", "Shift+", "Ctrl+", "Alt+", "Ctrl+Shift+"];

/// Compiled default bindings of store mods' actions other than `menu` (which the launcher
/// assigns), keyed by DLL stem. Our mods' defaults are plain keys no other store mod, VIper or
/// Keyboard and Mouse Settings uses (the 2026-12-10 sweep); retired mods keep their old ones. The SDK binds these when the mod's toml has no `keys.<action>`,
/// so auto-assignment must not hand them out. An action of `"*"` means the name is unknown (a
/// binary-only mod): always reserved.
const COMPILED_DEFAULT_KEYS: &[(&str, &[(&str, &str)])] = &[
    ("viper_better_snapmatic", &[("snap_photo", "X"), ("record_reel", "NumpadMultiply"), ("take_screenshot", "Pause"), ("clean_frame", "NumpadDecimal")]),
    ("viper_call_911", &[("call_911", "Alt+9")]),
    ("viper_crime_syndicate", &[("syndicate_backup", "I"), ("syndicate_scan", "O"), ("syndicate_dismiss", "U")]),
    ("viper_dive_and_shoot", &[("dive_shoot", "1")]),
    ("viper_fps", &[("fps_cull_now", "Ctrl+Delete"), ("fps_auto", "Ctrl+End"), ("fps_overlay", "Ctrl+Home"), ("fps_benchmark", "Ctrl+PageDown"), ("fps_tier_next", "Ctrl+PageUp")]),
    ("viper_fpv_drone", &[("*", "Ctrl+F6, Ctrl+F8")]),
    ("viper_first_person", &[("*", "Ctrl+Shift+F5")]),
    ("viper_hostage_shield", &[("grab_hostage", "2"), ("throw_hostage", "3"), ("execute_hostage", "4")]),
    ("viper_kidnap_ransom", &[("kidnap_npc", "5"), ("backseat_ambush", "6")]),
    ("viper_lfr", &[("call_911", "9")]),
    ("viper_manual_transmission", &[("transmission_mode", "End"), ("shift_up", "PageUp, Shift+PageUp"), ("shift_down", "PageDown, Shift+PageDown")]),
    ("viper_multiplayer", &[("mp_unstuck", "F2"), ("mp_tp_friend", "F3"), ("mp_voice_mute", "Shift+F3"), ("mp_voice_range", "Ctrl+F3"), ("mp_status", "Alt+F3")]),
    ("viper_noclip", &[("*", "Delete")]),
    ("viper_epoch_mod_menu", &[("*", "Insert")]),
    ("viper_outfit_lock", &[("npc_menu", "Numpad5")]),
    ("viper_partner_loot", &[("partner_loot", "7"), ("slap_partner", "8")]),
    ("viper_partner_slap", &[("slap_partner", "Alt+G")]),
    ("viper_passenger_seat_stash", &[("seat_stash_quick", "Numpad3"), ("inventory_anywhere", "Numpad9")]),
    ("viper_remove_flight_ceiling", &[("weapons_menu", "Minus")]),
    ("viper_safehouses", &[("hotel_interact", "E")]),
    ("viper_screenshot_mod", &[("take_screenshot", "F12")]),
    ("viper_unlock_map", &[("save_waypoint", "Numpad1"), ("go_waypoint", "Numpad2"), ("toggle_reveal", "0")]),
    ("viper_vicefy", &[("vicefy_play_pause", "Numpad7"), ("vicefy_next_track", "Numpad8")]),
    ("viper_vr", &[("recenter", "Home")]),
    ("viper_waypoint", &[("save_waypoint", "F10"), ("go_waypoint", "F11")]),
    ("viper_weapon_cycle", &[("prev_weapon_in_category", "NumpadSubtract"), ("next_weapon_in_category", "NumpadAdd")]),
];

fn compiled_defaults(stem: &str) -> &'static [(&'static str, &'static str)] {
    COMPILED_DEFAULT_KEYS
        .iter()
        .find(|(s, _)| s.eq_ignore_ascii_case(stem))
        .map(|(_, d)| *d)
        .unwrap_or(&[])
}

/// Candidate menu chords in assignment order: bare `F5`–`F12`, then `Shift+`, `Ctrl+`, `Alt+`,
/// `Ctrl+Shift+` on the same keys.
fn auto_assign_candidates() -> impl Iterator<Item = Chord> {
    AUTO_ASSIGN_MODIFIERS
        .iter()
        .flat_map(|m| AUTO_ASSIGN_KEYS.iter().filter_map(move |k| format!("{m}{k}").parse().ok()))
}

/// Default menu binding for the built-in VIper Trainer (`viper_trainer`).
pub const DEFAULT_TRAINER_MENU_KEYS: &str = "F4, M";

/// Whether `stem` is the built-in Default Mod trainer.
pub fn is_default_trainer(stem: &str) -> bool {
    stem.eq_ignore_ascii_case("viper_trainer")
}

/// Whether `stem` is the multiplayer mod (`viper_multiplayer`), whose primary menu action is
/// registered as `mp_menu` rather than `menu`.
pub fn is_multiplayer(stem: &str) -> bool {
    stem.eq_ignore_ascii_case("viper_multiplayer")
}

/// The `[keys]` action name that opens `stem`'s primary menu.
pub fn menu_action_for(stem: &str) -> &'static str {
    if is_multiplayer(stem) {
        "mp_menu"
    } else {
        "menu"
    }
}

/// Built-in infrastructure mods that have no in-game menu and should not consume an `F#` key.
pub fn is_utility_mod_without_menu(stem: &str) -> bool {
    stem.eq_ignore_ascii_case("viper_kbm") || stem.eq_ignore_ascii_case("viper_hotload")
}

fn read_config(path: &Path) -> Config {
    match std::fs::read_to_string(path) {
        Ok(text) => Config::parse(&text).0,
        Err(_) => Config::default(),
    }
}

/// Parses a configured VIper overlay hotkey string (`"F10"`, `"Ctrl+Shift+O"`, `"none"`, etc.)
/// into an [`viper_loader::OverlayChord`] for [`viper_loader::RootKeyDetector`].
pub fn overlay_chord(binding: &str) -> Option<viper_loader::OverlayChord> {
    let trimmed = binding.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("unbound")
    {
        return None;
    }
    let chords = parse_bindings(trimmed).ok()?;
    let c = chords.first()?;
    Some(viper_loader::OverlayChord::new(c.key.vk(), c.ctrl, c.shift, c.alt))
}

fn reserved_chords_for_mods_dir(mods_dir: &Path) -> HashSet<Chord> {
    match mods_dir.parent() {
        Some(home) => viper_patch::update::reserved_chords_in(home).into_iter().collect(),
        None => [Chord::new(Key::F1)].into_iter().collect(),
    }
}

fn reserved_chord_error(chord: Chord) -> String {
    if chord == Chord::new(Key::F1) {
        tr!("native.keybinds.f1Reserved")
    } else {
        let name = format_bindings(&[chord]);
        format!("{name} is marked as reserved and cannot be bound (un-reserve it in Key Bindings first)")
    }
}

fn collect_used_chords(mods_dir: &Path, enabled_stems: &[String]) -> HashSet<Chord> {
    let mut used = reserved_chords_for_mods_dir(mods_dir);
    // Also reserve the user's configured VIper Overlay hotkey (default F10) when present so
    // auto-assign does not collide with the overlay toggle.
    if let Some(parent) = mods_dir.parent() {
        let overlay_raw = std::fs::read_to_string(parent.join(viper_patch::loader::OVERLAY_HOTKEY_FILE))
            .ok();
        if let Some(raw) = overlay_raw {
            if let Ok(chords) = parse_bindings(raw.trim()) {
                used.extend(chords);
            }
        }
    }

    // Also respect any global `[keys]` in `<game_dir>/viper.toml`.
    if let Some(game_dir) = mods_dir.parent() {
        let global_cfg = read_config(&game_dir.join("viper.toml"));
        for (_, v) in global_cfg.section(SECTION_KEYS) {
            if let Ok(chords) = parse_bindings(v) {
                used.extend(chords);
            }
        }
    }

    for stem in enabled_stems {
        let cfg = read_config(&mods_dir.join(format!("{stem}.toml")));
        let menu_action = menu_action_for(stem);
        let mut saw_menu = false;
        let mut configured: HashSet<String> = HashSet::new();
        for (k, v) in cfg.section(SECTION_KEYS) {
            if k.eq_ignore_ascii_case(menu_action) || k.eq_ignore_ascii_case("menu") {
                saw_menu = true;
            }
            configured.insert(k.to_ascii_lowercase());
            if let Ok(chords) = parse_bindings(v) {
                used.extend(chords);
            }
        }
        // Compiled defaults apply to every action the toml leaves unset.
        for (action, keys) in compiled_defaults(stem) {
            if *action == "*" || !configured.contains(*action) {
                if let Ok(chords) = parse_bindings(keys) {
                    used.extend(chords);
                }
            }
        }
        if is_default_trainer(stem) && !saw_menu {
            used.insert(Chord::new(Key::F4));
            used.insert(Chord::new(Key::M));
        }
    }
    used
}

fn list_enabled_stems(mods_dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(mods_dir) else {
        return Vec::new();
    };
    let mut stems: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_file())
        // A native DLL (a LARP mod dropped here) is left out of the game, so it gets no key.
        .filter(|e| !std::fs::read(e.path()).is_ok_and(|b| viper_patch::mods::is_native_dll(&b)))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            if name.to_ascii_lowercase().ends_with(".dll") {
                Some(name[..name.len() - 4].to_string())
            } else {
                None
            }
        })
        .collect();
    stems.sort_by_key(|s| s.to_ascii_lowercase());
    stems
}

/// Automatically assigns priority-ordered defaults for every button declared in `VIPER_BUTTONS`
/// AND assigns the next free `F5`–`F12` key to any enabled mod (other than the Default Mod trainer
/// and utility mods) that does not yet have a `keys.menu` entry in `mods/<stem>.toml`.
/// When all bare keys are taken it falls back to `Shift+F5`…, then `Ctrl+`, `Alt+`, `Ctrl+Shift+`,
/// so a mod is never left on its compiled default (which may clash). Chords already bound in any
/// enabled mod's toml, `viper.toml`, or a known compiled default are skipped.
///
/// An existing `keys.<id>` entry (including an explicit `"none"`) is never changed.
/// Returns `(stem, assigned_key)` for each button/menu that was assigned a key.
pub fn ensure_auto_assigned_menu_keys(mods_dir: &Path) -> Vec<(String, String)> {
    let enabled = list_enabled_stems(mods_dir);
    if enabled.is_empty() {
        return Vec::new();
    }
    let mut used = collect_used_chords(mods_dir, &enabled);
    let mut assigned = Vec::new();

    for stem in &enabled {
        let dll_path = mods_dir.join(format!("{stem}.dll"));
        let buttons = read_mod_buttons(&dll_path);
        let toml_path = mods_dir.join(format!("{stem}.toml"));
        let mut cfg = read_config(&toml_path);
        let mut dirty = false;

        // 1. Resolve priority-ordered defaults declared in `VIPER_BUTTONS` (e.g. ["Ctrl+Y", "Ctrl+P", "F9"]).
        for btn in &buttons {
            let id = btn.id.trim().to_ascii_lowercase();
            if id.is_empty() || btn.defaults.is_empty() {
                continue;
            }
            if is_default_trainer(stem) && id == "menu" {
                continue;
            }
            let key_field = format!("keys.{id}");
            if cfg.get(&key_field).is_some() {
                continue;
            }
            if let Some(chord) = pick_priority_default(&btn.defaults, &used) {
                let key_name = chord.to_string();
                cfg.set(&key_field, &key_name);
                used.insert(chord);
                dirty = true;
                println!("keybinds: assigned priority default {key_name} to {stem}.{id}");
                assigned.push((stem.clone(), key_name));
            }
        }

        // 2. Fallback F5–F12 pool for mods' primary menu button (`menu` or `mp_menu`) if still unset,
        // migrating legacy `[keys] menu = ...` on mods with a custom primary menu action.
        if !is_default_trainer(stem) && !is_utility_mod_without_menu(stem) {
            let menu_action = menu_action_for(stem);
            let menu_key = format!("keys.{menu_action}");
            if cfg.get(&menu_key).is_none() {
                if menu_action != "menu" {
                    if let Some(legacy) = cfg.get("keys.menu").map(str::to_string) {
                        cfg.remove("keys.menu");
                        cfg.set(&menu_key, &legacy);
                        if let Ok(chords) = parse_bindings(&legacy) {
                            used.extend(chords);
                        }
                        dirty = true;
                        println!("keybinds: migrated {stem}'s menu ({legacy}) to {menu_action}");
                        assigned.push((stem.clone(), legacy));
                    }
                }
                if cfg.get(&menu_key).is_none() {
                    if let Some(chord) = auto_assign_candidates().find(|c| !used.contains(c)) {
                        let key_name = chord.to_string();
                        cfg.set(&menu_key, &key_name);
                        used.insert(chord);
                        dirty = true;
                        println!("keybinds: assigned {key_name} to {stem}'s {menu_action}");
                        assigned.push((stem.clone(), key_name));
                    }
                }
            }
        }

        if dirty {
            let _ = std::fs::write(&toml_path, cfg.to_toml().as_bytes());
        }
    }
    assigned
}

// ---- Per-mod key emulation / remaps (`%LOCALAPPDATA%\VIper\key_remaps.toml`) -------------------

fn remaps_path(home: &Path) -> std::path::PathBuf {
    home.join("key_remaps.toml")
}

fn escape_toml_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn unquote_toml(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let inner = &v[1..v.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some(o) => {
                        out.push('\\');
                        out.push(o);
                    }
                    None => break,
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        v.to_string()
    }
}

/// Loads all per-mod key remap/emulation rules from `<home>/key_remaps.toml`.
pub fn load_key_remaps(home: &Path) -> Vec<KeyRemapRule> {
    let Ok(text) = std::fs::read_to_string(remaps_path(home)) else {
        return Vec::new();
    };
    parse_key_remaps_toml(&text)
}

pub fn parse_key_remaps_toml(text: &str) -> Vec<KeyRemapRule> {
    let mut out = Vec::new();
    let mut in_block = false;
    let mut id = String::new();
    let mut mod_name = String::new();
    let mut trigger = String::new();
    let mut emulate = String::new();
    let mut label = String::new();

    let flush = |out: &mut Vec<KeyRemapRule>,
                 id: &mut String,
                 m: &mut String,
                 t: &mut String,
                 e: &mut String,
                 l: &mut String| {
        if !m.is_empty() && !t.is_empty() && !e.is_empty() {
            let rule_id = if id.is_empty() {
                format!("remap-{}", out.len() + 1)
            } else {
                id.clone()
            };
            out.push(KeyRemapRule {
                id: rule_id,
                mod_name: m.clone(),
                trigger: t.clone(),
                emulate: e.clone(),
                label: l.clone(),
            });
        }
        id.clear();
        m.clear();
        t.clear();
        e.clear();
        l.clear();
    };

    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[remap]]" {
            if in_block {
                flush(&mut out, &mut id, &mut mod_name, &mut trigger, &mut emulate, &mut label);
            }
            in_block = true;
            continue;
        }
        if line.starts_with('[') {
            if in_block {
                flush(&mut out, &mut id, &mut mod_name, &mut trigger, &mut emulate, &mut label);
                in_block = false;
            }
            continue;
        }
        if !in_block {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let v = unquote_toml(v);
            match k.trim() {
                "id" => id = v,
                "mod" => mod_name = v,
                "trigger" => trigger = v,
                "emulate" => emulate = v,
                "label" => label = v,
                _ => {}
            }
        }
    }
    if in_block {
        flush(&mut out, &mut id, &mut mod_name, &mut trigger, &mut emulate, &mut label);
    }
    out
}

pub fn format_key_remaps_toml(rules: &[KeyRemapRule]) -> String {
    let mut out = String::from("# VIper per-mod keypress interception & emulation rules\n");
    for r in rules {
        out.push_str("\n[[remap]]\n");
        out.push_str(&format!("id = \"{}\"\n", escape_toml_str(&r.id)));
        out.push_str(&format!("mod = \"{}\"\n", escape_toml_str(&r.mod_name)));
        out.push_str(&format!("trigger = \"{}\"\n", escape_toml_str(&r.trigger)));
        out.push_str(&format!("emulate = \"{}\"\n", escape_toml_str(&r.emulate)));
        if !r.label.is_empty() {
            out.push_str(&format!("label = \"{}\"\n", escape_toml_str(&r.label)));
        }
    }
    out
}

pub fn save_key_remaps(home: &Path, rules: &[KeyRemapRule]) -> Result<(), String> {
    let _ = std::fs::create_dir_all(home);
    let path = remaps_path(home);
    let content = format_key_remaps_toml(rules);
    std::fs::write(&path, content.as_bytes())
        .map_err(|e| with_write_hint(format!("Could not save {}: {e}", path.display()), &e))
}

/// Validates and adds or updates one per-mod key remap rule.
pub fn upsert_key_remap(
    home: &Path,
    id: Option<String>,
    mod_name: String,
    trigger: String,
    emulate: String,
    label: String,
) -> Result<Vec<KeyRemapRule>, String> {
    let mod_name = mod_name.trim().to_string();
    if mod_name.is_empty() {
        return Err("Select a target mod for this key remap.".to_string());
    }
    let trigger_chord: Chord = trigger
        .trim()
        .parse()
        .map_err(|e| format!("Invalid trigger key \"{trigger}\": {e}"))?;
    let emulate_chord: Chord = emulate
        .trim()
        .parse()
        .map_err(|e| format!("Invalid emulated key \"{emulate}\": {e}"))?;
    let reserved: HashSet<Chord> = viper_patch::update::reserved_chords_in(home).into_iter().collect();
    if reserved.contains(&trigger_chord) {
        return Err(reserved_chord_error(trigger_chord));
    }
    let mut rules = load_key_remaps(home);
    let rule_id = id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            let mut n = rules.len() + 1;
            loop {
                let candidate = format!("remap-{n}");
                if !rules.iter().any(|r| r.id == candidate) {
                    break candidate;
                }
                n += 1;
            }
        });
    let rule = KeyRemapRule {
        id: rule_id.clone(),
        mod_name,
        trigger: trigger_chord.to_string(),
        emulate: emulate_chord.to_string(),
        label: label.trim().to_string(),
    };
    if let Some(slot) = rules.iter_mut().find(|r| r.id == rule_id) {
        *slot = rule;
    } else {
        rules.push(rule);
    }
    save_key_remaps(home, &rules)?;
    Ok(rules)
}

pub fn delete_key_remap(home: &Path, id: &str) -> Result<Vec<KeyRemapRule>, String> {
    let mut rules = load_key_remaps(home);
    rules.retain(|r| r.id != id);
    save_key_remaps(home, &rules)?;
    Ok(rules)
}

/// `message` (already in the launcher's language), with the "run as administrator" hint when
/// Windows refused the write.
fn with_write_hint(message: String, err: &std::io::Error) -> String {
    if viper_patch::fetch::is_permission_denied(err) {
        tr!("native.keybinds.writeBlocked", message = message)
    } else {
        message
    }
}

/// Validates and saves `keys.<action> = "<binding>"` into `mods/<stem>.toml`.
///
/// Rejects `F1` (reserved by VIctory's in-game overlay) and malformed chord strings.
/// Returns the normalized binding string (e.g. `"F5"`, `"F4, M"`, or `"none"`).
pub fn set_mod_key_binding(mods_dir: &Path, stem: &str, action: &str, binding: &str) -> Result<String, String> {
    let raw_action = action.trim().to_ascii_lowercase();
    if raw_action.is_empty() || !raw_action.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return Err(tr!("native.keybinds.invalidAction", action = raw_action));
    }
    let menu_action = menu_action_for(stem);
    let action = if raw_action == "menu" && menu_action != "menu" {
        menu_action.to_string()
    } else {
        raw_action
    };
    let chords = parse_bindings(binding).map_err(|e| tr!("native.keybinds.invalidBinding", binding = binding, error = e))?;
    let reserved = reserved_chords_for_mods_dir(mods_dir);
    if let Some(&blocked) = chords.iter().find(|c| reserved.contains(c)) {
        return Err(reserved_chord_error(blocked));
    }
    let normalized = format_bindings(&chords);
    let _ = std::fs::create_dir_all(mods_dir);
    let toml_path = mods_dir.join(format!("{stem}.toml"));
    let mut cfg = read_config(&toml_path);
    if action == menu_action && menu_action != "menu" {
        cfg.remove("keys.menu");
    }
    cfg.set(&format!("keys.{action}"), &normalized);
    std::fs::write(&toml_path, cfg.to_toml().as_bytes())
        .map_err(|e| with_write_hint(tr!("native.keybinds.saveFailed", path = toml_path.display(), error = e), &e))?;
    Ok(normalized)
}

/// Resets `keys.<action>` for `stem` back to its default:
/// - Default Mod `menu`: `"F4, M"`
/// - Other mods' primary menu (`menu`, or `mp_menu` for `viper_multiplayer`): removes any override
///   and auto-assigns the next free chord (`F5`–`F12`, then modifier chords)
/// - Any other action: `"none"`
pub fn reset_mod_key_binding(mods_dir: &Path, stem: &str, action: &str) -> Result<String, String> {
    let action = action.trim().to_ascii_lowercase();
    let menu_action = menu_action_for(stem);
    if action == "menu" || action == menu_action {
        if is_default_trainer(stem) {
            return set_mod_key_binding(mods_dir, stem, "menu", DEFAULT_TRAINER_MENU_KEYS);
        }
        let toml_path = mods_dir.join(format!("{stem}.toml"));
        let mut cfg = read_config(&toml_path);
        cfg.remove("keys.menu");
        cfg.remove(&format!("keys.{menu_action}"));
        let _ = std::fs::create_dir_all(mods_dir);
        std::fs::write(&toml_path, cfg.to_toml().as_bytes())
            .map_err(|e| with_write_hint(tr!("native.keybinds.resetFailed", path = toml_path.display(), error = e), &e))?;
        let assigned = ensure_auto_assigned_menu_keys(mods_dir);
        if let Some((_, key)) = assigned.into_iter().find(|(s, _)| s.eq_ignore_ascii_case(stem)) {
            return Ok(key);
        }
        return Ok("none".to_string());
    }
    set_mod_key_binding(mods_dir, stem, &action, "none")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp_mods(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("viper-keybinds-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mods = dir.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        mods
    }

    #[test]
    fn auto_assigns_f5_through_f12_and_respects_explicit_none() {
        let mods = tmp_mods("auto");
        std::fs::write(mods.join("viper_trainer.dll"), b"dll").unwrap();
        std::fs::write(mods.join("viper_kbm.dll"), b"dll").unwrap();
        std::fs::write(mods.join("alpha_mod.dll"), b"dll").unwrap();
        std::fs::write(mods.join("beta_mod.dll"), b"dll").unwrap();
        std::fs::write(mods.join("gamma_mod.dll"), b"dll").unwrap();
        std::fs::write(mods.join("gamma_mod.toml"), "[keys]\nmenu = \"none\"\n").unwrap();

        let assigned = ensure_auto_assigned_menu_keys(&mods);
        assert_eq!(
            assigned,
            vec![
                ("alpha_mod".to_string(), "F5".to_string()),
                ("beta_mod".to_string(), "F6".to_string()),
            ]
        );
        assert!(!mods.join("viper_kbm.toml").exists(), "utility mod skipped");
        assert!(!mods.join("viper_trainer.toml").exists(), "default trainer skipped");
        assert_eq!(read_config(&mods.join("gamma_mod.toml")).get("keys.menu"), Some("none"));

        // Running again is a no-op.
        assert!(ensure_auto_assigned_menu_keys(&mods).is_empty());

        // Enabling another mod gets F7.
        std::fs::write(mods.join("delta_mod.dll"), b"dll").unwrap();
        assert_eq!(
            ensure_auto_assigned_menu_keys(&mods),
            vec![("delta_mod".to_string(), "F7".to_string())]
        );

        let _ = std::fs::remove_dir_all(mods.parent().unwrap());
    }

    #[test]
    fn set_and_reset_validate_and_persist() {
        let mods = tmp_mods("set-reset");
        std::fs::write(mods.join("viper_trainer.dll"), b"dll").unwrap();
        std::fs::write(mods.join("my_mod.dll"), b"dll").unwrap();

        assert!(set_mod_key_binding(&mods, "my_mod", "menu", "F1").is_err(), "F1 reserved");
        assert!(set_mod_key_binding(&mods, "my_mod", "menu", "NotAKey").is_err());

        assert_eq!(set_mod_key_binding(&mods, "my_mod", "menu", "ctrl+f8").unwrap(), "Ctrl+F8");
        assert_eq!(read_config(&mods.join("my_mod.toml")).get("keys.menu"), Some("Ctrl+F8"));

        assert_eq!(reset_mod_key_binding(&mods, "my_mod", "menu").unwrap(), "F5");
        assert_eq!(reset_mod_key_binding(&mods, "viper_trainer", "menu").unwrap(), "F4, M");

        let _ = std::fs::remove_dir_all(mods.parent().unwrap());
    }

    #[test]
    fn compiled_default_table_parses() {
        for (stem, defaults) in COMPILED_DEFAULT_KEYS {
            for (action, keys) in *defaults {
                assert!(parse_bindings(keys).is_ok(), "{stem}.{action} = {keys}");
            }
        }
    }

    #[test]
    fn full_pool_falls_back_to_free_modifier_chords() {
        let mods = tmp_mods("pool-full");
        // Eight mods hold F5..F12; Shift+F5 is taken by a player binding.
        for (i, k) in AUTO_ASSIGN_KEYS.iter().enumerate() {
            std::fs::write(mods.join(format!("held_{i}.dll")), b"dll").unwrap();
            std::fs::write(mods.join(format!("held_{i}.toml")), format!("[keys]\nmenu = \"{k}\"\n")).unwrap();
        }
        std::fs::write(mods.join("held_0.toml"), "[keys]\nmenu = \"F5\"\nquick = \"Shift+F5\"\n").unwrap();
        std::fs::write(mods.join("new_a.dll"), b"dll").unwrap();
        std::fs::write(mods.join("new_b.dll"), b"dll").unwrap();

        let assigned = ensure_auto_assigned_menu_keys(&mods);
        assert_eq!(
            assigned,
            vec![
                ("new_a".to_string(), "Shift+F6".to_string()),
                ("new_b".to_string(), "Shift+F7".to_string()),
            ]
        );
        assert_eq!(read_config(&mods.join("new_a.toml")).get("keys.menu"), Some("Shift+F6"));
        // Existing bindings untouched, and a second run changes nothing.
        assert_eq!(read_config(&mods.join("held_5.toml")).get("keys.menu"), Some("F10"));
        assert!(ensure_auto_assigned_menu_keys(&mods).is_empty());
        let _ = std::fs::remove_dir_all(mods.parent().unwrap());
    }

    #[test]
    fn avoids_compiled_defaults_and_keeps_player_keys() {
        let mods = tmp_mods("compiled");
        // The retired waypoint mod compiles F10/F11; screenshot-mod compiles F12 (its menu is
        // set by the player to F5, so F5 is used too).
        std::fs::write(mods.join("viper_waypoint.dll"), b"dll").unwrap();
        std::fs::write(mods.join("viper_waypoint.toml"), "[keys]\nmenu = \"none\"\ngo_waypoint = \"Ctrl+O\"\n").unwrap();
        std::fs::write(mods.join("viper_screenshot_mod.dll"), b"dll").unwrap();
        std::fs::write(mods.join("viper_screenshot_mod.toml"), "[keys]\nmenu = \"F5\"\n").unwrap();
        for m in ["m1", "m2", "m3", "m4", "m5", "m6"] {
            std::fs::write(mods.join(format!("{m}.dll")), b"dll").unwrap();
        }
        let keys: Vec<String> = ensure_auto_assigned_menu_keys(&mods).into_iter().map(|(_, k)| k).collect();
        // F10 (compiled save_waypoint) and F12 (compiled take_screenshot) are skipped; F11 is
        // free because the player rebound go_waypoint.
        assert_eq!(keys, vec!["F6", "F7", "F8", "F9", "F11", "Shift+F5"]);
        assert_eq!(read_config(&mods.join("viper_waypoint.toml")).get("keys.menu"), Some("none"));
        assert_eq!(read_config(&mods.join("viper_screenshot_mod.toml")).get("keys.menu"), Some("F5"));
        let _ = std::fs::remove_dir_all(mods.parent().unwrap());
    }

    /// A native DLL (here the smallest PE32 image) in the mods folder is left out of the game, so it
    /// must not get a menu key or a `<stem>.toml`.
    #[test]
    fn native_dlls_get_no_key_or_toml() {
        let mods = tmp_mods("native");
        let mut pe32 = vec![0u8; 0x100];
        pe32[0..2].copy_from_slice(b"MZ");
        pe32[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        pe32[0x40..0x44].copy_from_slice(b"PE\0\0");
        pe32[0x40 + 24..0x40 + 26].copy_from_slice(&0x10Bu16.to_le_bytes());
        assert!(viper_patch::mods::is_native_dll(&pe32));
        std::fs::write(mods.join("larp_dummy_mod.dll"), &pe32).unwrap();
        std::fs::write(mods.join("alpha_mod.dll"), b"dll").unwrap();
        assert_eq!(ensure_auto_assigned_menu_keys(&mods), vec![("alpha_mod".to_string(), "F5".to_string())]);
        assert!(!mods.join("larp_dummy_mod.toml").exists());
        let _ = std::fs::remove_dir_all(mods.parent().unwrap());
    }

    #[test]
    fn priority_default_picks_first_free_key() {
        let defaults = vec!["Ctrl+Y".to_string(), "Ctrl+P".to_string(), "F9".to_string()];
        let mut used = HashSet::new();
        assert_eq!(pick_priority_default(&defaults, &used), Some(Chord::new(Key::Y).ctrl()));

        used.insert(Chord::new(Key::Y).ctrl());
        assert_eq!(pick_priority_default(&defaults, &used), Some(Chord::new(Key::P).ctrl()));

        used.insert(Chord::new(Key::P).ctrl());
        assert_eq!(pick_priority_default(&defaults, &used), Some(Chord::new(Key::F9)));

        used.insert(Chord::new(Key::F9));
        assert_eq!(pick_priority_default(&defaults, &used), None);
    }

    #[test]
    fn key_remaps_toml_roundtrip() {
        let dir = std::env::temp_dir().join(format!("viper-remaps-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let rules = upsert_key_remap(
            &dir,
            None,
            "Kerosene.asi".into(),
            "ctrl+f8".into(),
            "f5".into(),
            "Open Kerosene".into(),
        )
        .unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].trigger, "Ctrl+F8");
        assert_eq!(rules[0].emulate, "F5");

        let loaded = load_key_remaps(&dir);
        assert_eq!(loaded, rules);

        let after_del = delete_key_remap(&dir, &rules[0].id).unwrap();
        assert!(after_del.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multiplayer_uses_mp_menu_accepts_slash_and_migrates_legacy_menu() {
        let mods = tmp_mods("multiplayer-slash");
        std::fs::write(mods.join("viper_multiplayer.dll"), b"dll").unwrap();
        // Legacy launcher wrote `[keys] menu = "NumpadDivide"`, which viper_multiplayer ignored.
        std::fs::write(mods.join("viper_multiplayer.toml"), "[keys]\nmenu = \"NumpadDivide\"\n").unwrap();

        assert_eq!(
            ensure_auto_assigned_menu_keys(&mods),
            vec![("viper_multiplayer".to_string(), "NumpadDivide".to_string())]
        );
        let migrated = read_config(&mods.join("viper_multiplayer.toml"));
        assert_eq!(migrated.get("keys.mp_menu"), Some("NumpadDivide"));
        assert_eq!(migrated.get("keys.menu"), None);

        // Remapping via either "menu" or "mp_menu" to "/" (main Slash key) writes `keys.mp_menu = "Slash"`.
        assert_eq!(set_mod_key_binding(&mods, "viper_multiplayer", "menu", "/").unwrap(), "Slash");
        let saved = read_config(&mods.join("viper_multiplayer.toml"));
        assert_eq!(saved.get("keys.mp_menu"), Some("Slash"));
        assert_eq!(saved.get("keys.menu"), None);

        // Resetting assigns the next free F5..F12 key to `keys.mp_menu`.
        assert_eq!(reset_mod_key_binding(&mods, "viper_multiplayer", "mp_menu").unwrap(), "F5");
        let reset = read_config(&mods.join("viper_multiplayer.toml"));
        assert_eq!(reset.get("keys.mp_menu"), Some("F5"));
        assert_eq!(reset.get("keys.menu"), None);

        let _ = std::fs::remove_dir_all(mods.parent().unwrap());
    }

    #[test]
    fn user_reserved_keys_block_auto_assign_and_manual_binding_and_f1_is_toggleable() {
        let mods = tmp_mods("reserved-toggle");
        let home = mods.parent().unwrap();
        std::fs::write(mods.join("alpha_mod.dll"), b"dll").unwrap();
        std::fs::write(mods.join("beta_mod.dll"), b"dll").unwrap();

        // Reserve F5 and F6 -> auto-assign must skip both and hand out F7 and F8.
        viper_patch::update::toggle_reserved_key_in(home, "F5").unwrap();
        viper_patch::update::toggle_reserved_key_in(home, "F6").unwrap();
        let assigned = ensure_auto_assigned_menu_keys(&mods);
        assert_eq!(
            assigned,
            vec![
                ("alpha_mod".to_string(), "F7".to_string()),
                ("beta_mod".to_string(), "F8".to_string()),
            ]
        );

        // Manual binding and remap trigger reject F5 while reserved.
        assert!(set_mod_key_binding(&mods, "alpha_mod", "menu", "F5").is_err());
        assert!(upsert_key_remap(home, None, "Kerosene.asi".into(), "F5".into(), "F9".into(), String::new()).is_err());

        // Default F1 is still rejected until un-reserved.
        assert!(set_mod_key_binding(&mods, "alpha_mod", "menu", "F1").is_err());

        // Un-reserving F1 allows binding F1 on runtimes that don't use it!
        viper_patch::update::toggle_reserved_key_in(home, "F1").unwrap();
        assert_eq!(set_mod_key_binding(&mods, "alpha_mod", "menu", "F1").unwrap(), "F1");
        assert!(upsert_key_remap(home, None, "Kerosene.asi".into(), "F1".into(), "F9".into(), String::new()).is_ok());

        let _ = std::fs::remove_dir_all(home);
    }
}
