//! Mod & keybinding profiles persisted in `%LOCALAPPDATA%\VIper\profiles.json`.
//!
//! A profile stores ONLY:
//! - which VIper mods are toggled on,
//! - which VISE mods are toggled on,
//! - per-mod `[keys]` bindings, and
//! - per-mod keypress emulation/remap rules (`key_remaps.toml`).
//!
//! Global preferences (beta tester, VIper account, auto-send logs, language, selected runtime,
//! etc.) are intentionally excluded.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use viper_rt::config::{Config, SECTION_KEYS};

use crate::keybinds::{self, KeyRemapRule};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModProfile {
    pub id: String,
    pub name: String,
    /// Unix epoch milliseconds when last saved.
    #[serde(default)]
    pub updated_at: u64,
    /// Enabled VIper mod DLL stems (lowercase, without `.dll`).
    #[serde(default)]
    pub enabled_viper_mods: Vec<String>,
    /// Enabled VISE mod identifiers (store id or filename).
    #[serde(default)]
    pub enabled_vise_mods: Vec<String>,
    /// Per-mod `[keys]` maps (`stem -> { action -> binding }`).
    #[serde(default)]
    pub mod_keys: BTreeMap<String, BTreeMap<String, String>>,
    /// Per-mod keypress emulation/remap rules (`key_remaps.toml`).
    #[serde(default)]
    pub key_remaps: Vec<KeyRemapRule>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfilesFile {
    #[serde(default)]
    profiles: Vec<ModProfile>,
}

#[derive(Clone, Debug, Default)]
pub struct ApplyProfileResult {
    pub toggled_mods: usize,
    pub updated_key_files: usize,
    pub remaps_count: usize,
}

fn profiles_path(home: &Path) -> PathBuf {
    home.join("profiles.json")
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn load_profiles(home: &Path) -> Vec<ModProfile> {
    let Ok(bytes) = std::fs::read(profiles_path(home)) else {
        return Vec::new();
    };
    serde_json::from_slice::<ProfilesFile>(&bytes)
        .map(|f| f.profiles)
        .unwrap_or_default()
}

pub fn save_profiles(home: &Path, profiles: &[ModProfile]) -> Result<(), String> {
    let _ = std::fs::create_dir_all(home);
    let path = profiles_path(home);
    let tmp = home.join("profiles.json.tmp");
    let data = serde_json::to_vec_pretty(&ProfilesFile {
        profiles: profiles.to_vec(),
    })
    .map_err(|e| format!("Failed to serialize profiles: {e}"))?;
    std::fs::write(&tmp, &data)
        .map_err(|e| format!("Failed to write {}: {e}", tmp.display()))?;
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    std::fs::rename(&tmp, &path)
        .map_err(|e| format!("Failed to save {}: {e}", path.display()))
}

fn scan_viper_mod_stems(mods_dir: &Path) -> Vec<(String, bool)> {
    let Ok(rd) = std::fs::read_dir(mods_dir) else {
        return Vec::new();
    };
    let mut seen: BTreeMap<String, bool> = BTreeMap::new();
    for entry in rd.flatten() {
        if !entry.path().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if let Some(stem) = lower.strip_suffix(".dll") {
            seen.insert(stem.to_string(), true);
        } else if let Some(stem) = lower.strip_suffix(".dll.disabled") {
            seen.entry(stem.to_string()).or_insert(false);
        }
    }
    seen.into_iter().collect()
}

/// Captures the current mods toggle state + `[keys]` bindings + key remaps into a [`ModProfile`].
pub fn capture_current(
    mods_dir: &Path,
    home: &Path,
    name: String,
    existing_id: Option<String>,
) -> ModProfile {
    let mut enabled_viper_mods = Vec::new();
    let mut mod_keys: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

    for (stem, enabled) in scan_viper_mod_stems(mods_dir) {
        if enabled {
            enabled_viper_mods.push(stem.clone());
        }
        let toml_path = mods_dir.join(format!("{stem}.toml"));
        if let Ok(text) = std::fs::read_to_string(&toml_path) {
            let (cfg, _) = Config::parse(&text);
            let mut keys_map = BTreeMap::new();
            for (k, v) in cfg.section(SECTION_KEYS) {
                keys_map.insert(k.to_string(), v.to_string());
            }
            if !keys_map.is_empty() {
                mod_keys.insert(stem, keys_map);
            }
        }
    }

    let enabled_vise_mods: Vec<String> = viper_patch::vise::scan_mods(home)
        .into_iter()
        .filter(|m| m.enabled)
        .map(|m| m.id.unwrap_or(m.file))
        .collect();

    let key_remaps = keybinds::load_key_remaps(home);
    let now = now_epoch_ms();
    let id = existing_id.unwrap_or_else(|| {
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let slug = slug.trim_matches('-');
        let prefix = if slug.is_empty() { "profile" } else { slug };
        format!("{prefix}-{now}")
    });

    ModProfile {
        id,
        name: name.trim().to_string(),
        updated_at: now,
        enabled_viper_mods,
        enabled_vise_mods,
        mod_keys,
        key_remaps,
    }
}

pub fn create_profile(mods_dir: &Path, home: &Path, name: &str) -> Result<(ModProfile, Vec<ModProfile>), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Profile name cannot be empty.".to_string());
    }
    let mut profiles = load_profiles(home);
    let profile = capture_current(mods_dir, home, trimmed.to_string(), None);
    profiles.push(profile.clone());
    save_profiles(home, &profiles)?;
    Ok((profile, profiles))
}

pub fn overwrite_profile(mods_dir: &Path, home: &Path, id: &str) -> Result<(ModProfile, Vec<ModProfile>), String> {
    let mut profiles = load_profiles(home);
    let Some(existing) = profiles.iter().find(|p| p.id == id) else {
        return Err("Profile not found.".to_string());
    };
    let updated = capture_current(mods_dir, home, existing.name.clone(), Some(existing.id.clone()));
    if let Some(slot) = profiles.iter_mut().find(|p| p.id == id) {
        *slot = updated.clone();
    }
    save_profiles(home, &profiles)?;
    Ok((updated, profiles))
}

pub fn delete_profile(home: &Path, id: &str) -> Result<Vec<ModProfile>, String> {
    let mut profiles = load_profiles(home);
    profiles.retain(|p| p.id != id);
    save_profiles(home, &profiles)?;
    Ok(profiles)
}

/// Applies `profile` to `mods_dir` and `home`: toggles installed VIper/VISE mods, restores `[keys]`
/// (preserving `[mod]` settings), and writes `key_remaps.toml`.
pub fn apply_profile(
    profile: &ModProfile,
    mods_dir: &Path,
    home: &Path,
    external_vise: &[viper_patch::vise::ExternalVise],
) -> Result<ApplyProfileResult, String> {
    let mut res = ApplyProfileResult::default();
    let want_viper: BTreeSet<String> = profile
        .enabled_viper_mods
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    // 1. Toggle installed VIper mods.
    if let Ok(rd) = std::fs::read_dir(mods_dir) {
        // Collect exact filenames first so renames don't interfere with iteration.
        let mut files: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        files.sort();
        for fname in files {
            let lower = fname.to_ascii_lowercase();
            if let Some(stem) = lower.strip_suffix(".dll") {
                if !want_viper.contains(stem) {
                    let from = mods_dir.join(&fname);
                    let to = mods_dir.join(format!("{fname}.disabled"));
                    if std::fs::rename(&from, &to).is_ok() {
                        res.toggled_mods += 1;
                    }
                }
            } else if let Some(stem) = lower.strip_suffix(".dll.disabled") {
                if want_viper.contains(stem) {
                    let from = mods_dir.join(&fname);
                    let active_name = &fname[..fname.len() - ".disabled".len()];
                    let to = mods_dir.join(active_name);
                    if std::fs::rename(&from, &to).is_ok() {
                        res.toggled_mods += 1;
                    }
                }
            }
        }
    }

    // 2. Toggle installed VISE mods.
    let want_vise: BTreeSet<String> = profile
        .enabled_vise_mods
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    for vm in viper_patch::vise::scan_mods(home) {
        let key = vm.id.clone().unwrap_or_else(|| vm.file.clone());
        let want_on = want_vise.contains(&key.to_ascii_lowercase())
            || want_vise.contains(&vm.file.to_ascii_lowercase());
        if vm.enabled != want_on {
            if viper_patch::vise::set_mod_enabled(home, &key, want_on, external_vise).is_ok() {
                res.toggled_mods += 1;
            }
        }
    }

    // 3. Restore `[keys]` in every installed mod's `<stem>.toml`, preserving `[mod]` settings.
    for (stem, _) in scan_viper_mod_stems(mods_dir) {
        let toml_path = mods_dir.join(format!("{stem}.toml"));
        let existing_text = std::fs::read_to_string(&toml_path).unwrap_or_default();
        let (mut cfg, _) = Config::parse(&existing_text);
        let old_keys: Vec<String> = cfg
            .section(SECTION_KEYS)
            .into_iter()
            .map(|(k, _)| k.to_string())
            .collect();
        for k in old_keys {
            cfg.remove(&format!("keys.{k}"));
        }
        if let Some(new_keys) = profile
            .mod_keys
            .iter()
            .find(|(s, _)| s.eq_ignore_ascii_case(&stem))
            .map(|(_, m)| m)
        {
            for (k, v) in new_keys {
                cfg.set(&format!("keys.{k}"), v);
            }
        }
        let next_text = cfg.to_toml();
        if next_text != existing_text {
            let _ = std::fs::create_dir_all(mods_dir);
            if std::fs::write(&toml_path, next_text.as_bytes()).is_ok() {
                res.updated_key_files += 1;
            }
        }
    }

    // 4. Restore per-mod key emulation/remaps.
    keybinds::save_key_remaps(home, &profile.key_remaps)?;
    res.remaps_count = profile.key_remaps.len();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_captures_and_restores_only_mods_keys_and_remaps() {
        let root = std::env::temp_dir().join(format!("viper-profiles-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mods = root.join("mods");
        std::fs::create_dir_all(&mods).unwrap();

        std::fs::write(mods.join("alpha.dll"), b"dll").unwrap();
        std::fs::write(mods.join("beta.dll.disabled"), b"dll").unwrap();
        std::fs::write(mods.join("alpha.toml"), "[keys]\nmenu = \"F6\"\n\n[mod]\nspeed = 42\n").unwrap();
        keybinds::upsert_key_remap(&root, None, "Kerosene.asi".into(), "F8".into(), "F5".into(), "Kerosene".into()).unwrap();

        let (p1, list) = create_profile(&mods, &root, "Drift Setup").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(p1.enabled_viper_mods, vec!["alpha".to_string()]);
        assert_eq!(p1.mod_keys.get("alpha").and_then(|m| m.get("menu")).map(String::as_str), Some("F6"));
        assert_eq!(p1.key_remaps.len(), 1);

        // Mutate state: disable alpha, enable beta, change alpha key & keep [mod] speed = 99, clear remaps.
        std::fs::rename(mods.join("alpha.dll"), mods.join("alpha.dll.disabled")).unwrap();
        std::fs::rename(mods.join("beta.dll.disabled"), mods.join("beta.dll")).unwrap();
        std::fs::write(mods.join("alpha.toml"), "[keys]\nmenu = \"F9\"\n\n[mod]\nspeed = 99\n").unwrap();
        keybinds::save_key_remaps(&root, &[]).unwrap();

        let res = apply_profile(&p1, &mods, &root, &[]).unwrap();
        assert_eq!(res.toggled_mods, 2);
        assert!(mods.join("alpha.dll").exists());
        assert!(mods.join("beta.dll.disabled").exists());
        let after_toml = std::fs::read_to_string(mods.join("alpha.toml")).unwrap();
        let (cfg, _) = Config::parse(&after_toml);
        assert_eq!(cfg.get("keys.menu"), Some("F6"));
        assert_eq!(cfg.get("mod.speed"), Some("99"), "[mod] settings preserved");
        assert_eq!(keybinds::load_key_remaps(&root).len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }
}
