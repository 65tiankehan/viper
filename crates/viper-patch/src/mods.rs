//! The `mods` folder: every `*.dll` in `<VIper folder>/mods` (`%LOCALAPPDATA%\VIper\mods`, see
//! [`crate::loader::home`]) is loaded into the game by `viper_core.dll`, whatever runtime runs it.
//!
//! Installing a mod is putting its DLL there (by hand, or with the [store](crate::store)); removing
//! it is deleting it. A mod's settings sit next to it as `<name>.toml` (the loader hands them to
//! the mod). Mods load in file-name order (case-insensitive), which is also the order they see each
//! hook call in. Every function takes the folder the `mods` folder is in (the VIper folder; tests
//! pass a temporary one).

use std::path::{Path, PathBuf};

use crate::easy;

/// The folder, relative to the VIper folder.
pub const MODS_DIR: &str = "mods";

/// `<base>/mods`.
pub fn dir(game_dir: &Path) -> PathBuf {
    game_dir.join(MODS_DIR)
}

/// The paths of the mod DLLs in `<game_dir>/mods`, in link order (not in subfolders).
pub fn scan_files(game_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let d = dir(game_dir);
    let rd = match std::fs::read_dir(&d) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot list {}: {e}", d.display())),
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")))
        .filter(|p| !p.file_name().unwrap_or_default().to_string_lossy().starts_with('.'))
        .collect();
    paths.sort_by_key(|p| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase());
    Ok(paths)
}

/// Whether `dll` is a native (non-VIper) DLL: a 32-bit PE, or a 64-bit one with an entry point and
/// no `VIPER_LINK` export (a LARP mod, an ASI plugin, a proxy DLL dropped into the wrong folder).
/// The loader never loads such a file; the launcher shows it as not a VIper mod.
pub fn is_native_dll(dll: &[u8]) -> bool {
    let u16_at = |o: usize| dll.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]));
    let u32_at = |o: usize| dll.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
    if u16_at(0) == Some(0x5A4D) {
        if let Some(nt) = u32_at(0x3C).map(|v| v as usize) {
            if u32_at(nt) == Some(0x4550) && u16_at(nt + 24) == Some(0x10B) {
                return true;
            }
        }
    }
    let Ok(pe) = crate::pe::Pe::parse(dll) else { return false };
    pe.entry != 0 && pe.exports(dll).is_ok_and(|e| !e.iter().any(|(n, _)| n == viper_layout::LINK_EXPORT))
}

/// File name the built-in mod gets in the mods folder.
pub const BUILT_IN_FILE: &str = "viper_trainer.dll";
const BUILT_IN_UI_FILE: &str = "viper_trainer.ui.html";

/// File name the built-in K&M mod gets in the mods folder.
pub const BUILT_IN_KBM_FILE: &str = "viper_kbm.dll";
const BUILT_IN_KBM_UI_FILE: &str = "viper_kbm.ui.html";

/// Where the SHA-256 of the built-in mod copies VIper last put in the folder are kept.
const BUILT_IN_STATE: &str = ".built-in.sha256";
const BUILT_IN_KBM_STATE: &str = ".built-in-kbm.sha256";

/// SHA-256 of the trainers built into released versions of viper.exe (0.1.0 to 0.1.3). Versions
/// before 0.1.2 put the trainer in the folder without recording it in [`BUILT_IN_STATE`]; a copy
/// matching one of these is still VIper's own, untouched, and is updated.
const SHIPPED_BUILT_INS: &[&str] = &[
    "c0c1bf93bd83858118392295b3a13152da94622e1b6706f1c96e0bbe5759ac6e", // 0.1.0
    "27f4269ffbc5ee17a7df6bfd20a98d41c9b9dd64718a04fa6ae924d732bb7945", // 0.1.1
    "085452f1d4b3a56b6b2718961e02520d32dcf380312413b70cc58341a9b8a39b", // 0.1.2
    "c9c8e6a12d30fc265e08cf78e1672bb2a3513b027bc41eb0cc3aafd6fce286ea", // 0.1.3
    "650b495e4c38edadceee2767d529505efdf77b6ba817f7015ccece103ac4a512", // 0.2.0 (Marketplace Default Mod)
];

/// SHA-256 of built-in copies a VIper release shipped by mistake. Whatever version their record
/// claims, [`seed`] always replaces them with the bundled copy.
const BAD_BUILT_INS: &[&str] = &[
    // 0.2.25-beta.3 bundled a cut-down trainer (the stale committed source) as "0.2.42".
    "d7a3953e04040d8286b702a6cac78574485657708e1cef46d2ed3767b8436678",
];

fn is_bad_built_in(hash: &str) -> bool {
    BAD_BUILT_INS.iter().any(|h| h.eq_ignore_ascii_case(hash))
}

/// Removes stale `*.download` temp files left behind in `mods/` by interrupted or failed installs.
fn cleanup_stale_downloads(mods_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(mods_dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("download")) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Keeps `mods/viper_trainer.dll` and `mods/viper_kbm.dll` (with their `.ui.html` files) up to
/// date with the copies built into this program: creates them on first start, self-heals missing
/// or corrupt copies (while respecting `*.dll.disabled`), cleans stale `*.download` files, and
/// replaces untouched copies VIper or the Marketplace put there earlier.
pub fn seed(game_dir: &Path) -> Result<bool, String> {
    cleanup_stale_downloads(&dir(game_dir));
    let mut wrote = seed_trainer(game_dir)?;
    if seed_kbm(game_dir)? {
        wrote = true;
    }
    if seed_hot_loader(game_dir)? {
        wrote = true;
    }
    Ok(wrote)
}

#[derive(serde::Deserialize)]
struct MarketplaceRecordMeta {
    #[serde(default)]
    version: String,
    #[serde(default)]
    sha256: String,
}

#[derive(serde::Deserialize)]
struct MarketplaceStateMeta {
    #[serde(default)]
    installed: std::collections::BTreeMap<String, MarketplaceRecordMeta>,
}

/// Returns the Marketplace-recorded version for an on-disk DLL matching `sha256` (if any).
fn marketplace_version_for_hash(mods_dir: &Path, sha256: &str) -> Option<String> {
    let text = std::fs::read_to_string(mods_dir.join(".viper-marketplace.json")).ok()?;
    let state: MarketplaceStateMeta = serde_json::from_str(&text).ok()?;
    state
        .installed
        .values()
        .find(|r| !r.sha256.is_empty() && r.sha256.eq_ignore_ascii_case(sha256))
        .map(|r| r.version.clone())
}

/// Returns the signed-store-recorded version for an on-disk DLL matching `sha256` (if any).
fn store_version_for_hash(game_dir: &Path, sha256: &str) -> Option<String> {
    let state = crate::store::State::load(game_dir).ok()?;
    state
        .installed
        .values()
        .find(|i| !i.sha256.is_empty() && i.sha256.eq_ignore_ascii_case(sha256))
        .map(|i| i.version.clone())
}

/// Parses `.built-in*.sha256`: either legacy `"<sha256>"` or `"<sha256> <version>"`.
fn parse_built_in_state(text: &str) -> Option<(&str, Option<&str>)> {
    let mut parts = text.split_whitespace();
    let hash = parts.next()?;
    let version = parts.next();
    Some((hash, version))
}

struct BuiltInSpec<'a> {
    dll_file: &'a str,
    ui_file: &'a str,
    state_file: &'a str,
    bundled_dll: &'a [u8],
    bundled_version: &'a str,
    bundled_ui: Option<&'a str>,
    always_sync_ui: bool,
    shipped_hashes: &'a [&'a str],
    /// Copies shipped by mistake ([`BAD_BUILT_INS`]): always replaced with the bundled one.
    bad_hashes: &'a [&'a str],
}

fn seed_built_in(game_dir: &Path, spec: &BuiltInSpec<'_>) -> Result<bool, String> {
    use crate::signed::{is_newer, sha256_hex};
    let d = dir(game_dir);
    let file = d.join(spec.dll_file);
    let disabled = d.join(format!("{}.disabled", spec.dll_file));
    let ui_file = d.join(spec.ui_file);
    let state = d.join(spec.state_file);
    let now = sha256_hex(spec.bundled_dll);
    let state_value = format!("{now} {}", spec.bundled_version);
    let write = || -> Result<bool, String> {
        std::fs::create_dir_all(&d).map_err(|e| crate::fetch::format_io_error("cannot create", &d, &e))?;
        // A working copy being replaced is kept for rollback (a corrupt one is not worth keeping).
        if let Some(have) = std::fs::read(&file).ok().filter(|b| b.len() >= 4096 && b.starts_with(b"MZ")) {
            let sha = sha256_hex(&have);
            let version = marketplace_version_for_hash(&d, &sha)
                .or_else(|| store_version_for_hash(game_dir, &sha))
                .or_else(|| {
                    let t = std::fs::read_to_string(&state).ok()?;
                    let (h, v) = parse_built_in_state(&t)?;
                    h.eq_ignore_ascii_case(&sha).then(|| v.map(str::to_string)).flatten()
                })
                .unwrap_or_default();
            crate::rollback::keep_before_replace(
                game_dir,
                spec.dll_file,
                &now,
                crate::rollback::Label { version: &version, id: "", replaced_by: "" },
                |l| eprintln!("{l}"),
            );
        }
        crate::fetch::write_atomic(&file, spec.bundled_dll)?;
        if let Some(ui) = spec.bundled_ui {
            let _ = crate::fetch::write_atomic(&ui_file, ui.as_bytes());
        }
        crate::fetch::write_atomic(&state, state_value.as_bytes())?;
        Ok(true)
    };
    if !d.exists() {
        return write();
    }
    // If intentionally disabled via VIper (`<name>.dll.disabled`), respect that.
    if !file.exists() {
        if disabled.exists() {
            return Ok(false);
        }
        // Self-heal when never seeded OR deleted/missing after a failed install.
        return write();
    }
    let Ok(bytes) = std::fs::read(&file) else { return write() };
    // Self-heal truncated or corrupt DLLs (e.g. from an interrupted download).
    if bytes.len() < 4096 || !bytes.starts_with(b"MZ") {
        return write();
    }
    let have = sha256_hex(&bytes);
    // Rolled back by the player: held where it is until they unpin it.
    if have != now && crate::rollback::pinned(game_dir, spec.dll_file).is_some() {
        return Ok(false);
    }
    if have != now && spec.bad_hashes.iter().any(|h| h.eq_ignore_ascii_case(&have)) {
        return write();
    }
    if have == now {
        if let Some(ui) = spec.bundled_ui {
            let need_ui = if spec.always_sync_ui {
                std::fs::read_to_string(&ui_file).ok().as_deref() != Some(ui)
            } else {
                !ui_file.is_file()
            };
            if need_ui {
                let _ = crate::fetch::write_atomic(&ui_file, ui.as_bytes());
            }
        }
        if std::fs::read_to_string(&state).map_or(true, |s| s.trim() != state_value) {
            crate::fetch::write_atomic(&state, state_value.as_bytes())?;
        }
        return Ok(false);
    }
    // Never downgrade a Marketplace-installed copy: only overwrite when the bundled DLL
    // is strictly newer than the installed Marketplace version.
    if let Some(mp_ver) = marketplace_version_for_hash(&d, &have) {
        if is_newer(spec.bundled_version, &mp_ver) {
            return write();
        }
        return Ok(false);
    }
    // Same protection for signed-store installs (`.store.toml`).
    if let Some(store_ver) = store_version_for_hash(game_dir, &have) {
        if is_newer(spec.bundled_version, &store_ver) {
            return write();
        }
        return Ok(false);
    }
    // Previously seeded by VIper (`.built-in*.sha256`): upgrade if legacy (unversioned), if the
    // bundled version is strictly newer, or if it is the same version with other bytes (the record
    // says VIper put that copy there, so it can't be the player's build); never downgrade a newer
    // seeded copy.
    if let Ok(state_text) = std::fs::read_to_string(&state) {
        if let Some((recorded_hash, recorded_ver)) = parse_built_in_state(&state_text) {
            if recorded_hash.eq_ignore_ascii_case(&have) {
                if recorded_ver.is_none_or(|v| !is_newer(v, spec.bundled_version)) {
                    return write();
                }
                return Ok(false);
            }
        }
    }
    // A build VIper replaced earlier and the player rolled back to (and has since unpinned): one
    // of ours, so a newer bundled copy follows it again.
    if let Some(b) = crate::rollback::list(game_dir, spec.dll_file)
        .into_iter()
        .find(|b| b.sha256.eq_ignore_ascii_case(&have) && b.version != "unknown")
    {
        return if is_newer(spec.bundled_version, &b.version) { write() } else { Ok(false) };
    }
    // Known ancient built-in hashes (0.1.0..0.2.0) shipped before state tracking: upgrade.
    if spec.shipped_hashes.iter().any(|h| h.eq_ignore_ascii_case(&have)) {
        return write();
    }
    Ok(false) // the player's own build
}

fn seed_trainer(game_dir: &Path) -> Result<bool, String> {
    let Some(dll) = easy::default_mod() else { return Ok(false) };
    let bundled_version = easy::default_mod_version().unwrap_or(env!("CARGO_PKG_VERSION"));
    seed_built_in(
        game_dir,
        &BuiltInSpec {
            dll_file: BUILT_IN_FILE,
            ui_file: BUILT_IN_UI_FILE,
            state_file: BUILT_IN_STATE,
            bundled_dll: dll,
            bundled_version,
            bundled_ui: easy::default_trainer_ui(),
            always_sync_ui: false,
            shipped_hashes: SHIPPED_BUILT_INS,
            bad_hashes: BAD_BUILT_INS,
        },
    )
}

fn seed_kbm(game_dir: &Path) -> Result<bool, String> {
    let Some(dll) = easy::default_kbm_mod() else { return Ok(false) };
    let bundled_version = easy::default_kbm_version().unwrap_or(env!("CARGO_PKG_VERSION"));
    seed_built_in(
        game_dir,
        &BuiltInSpec {
            dll_file: BUILT_IN_KBM_FILE,
            ui_file: BUILT_IN_KBM_UI_FILE,
            state_file: BUILT_IN_KBM_STATE,
            bundled_dll: dll,
            bundled_version,
            bundled_ui: easy::default_kbm_ui(),
            always_sync_ui: true,
            shipped_hashes: &[],
            bad_hashes: &[],
        },
    )
}

/// The version of VIper's own copy of a built-in mod (`viper_trainer.dll`, `viper_kbm.dll`) in the
/// mods folder: the copy built into this program, or one the Marketplace or the store put there
/// (by its recorded SHA-256), or one an earlier VIper seeded. A missing copy counts as the bundled
/// one ([`seed`] puts it there on the next start). `None` for any other file, a disabled copy, or
/// the player's own build.
pub fn built_in_version(game_dir: &Path, dll_file: &str) -> Option<String> {
    if dll_file.eq_ignore_ascii_case(BUILT_IN_FILE) {
        let bundled = easy::default_mod().map(|d| (d, easy::default_mod_version().unwrap_or(env!("CARGO_PKG_VERSION"))));
        managed_built_in_version(game_dir, BUILT_IN_FILE, BUILT_IN_STATE, bundled, SHIPPED_BUILT_INS)
    } else if dll_file.eq_ignore_ascii_case(BUILT_IN_KBM_FILE) {
        let bundled_version = easy::default_kbm_version().unwrap_or(env!("CARGO_PKG_VERSION"));
        let bundled = easy::default_kbm_mod().map(|d| (d, bundled_version));
        // A copy an older VIper seeded without recording its version reads "0.0.0" (the trainer needs
        // that so a store update is offered). The K&M is never updated from the store, and seeding
        // puts the bundled copy there on the next Play, so show the bundled version instead.
        managed_built_in_version(game_dir, BUILT_IN_KBM_FILE, BUILT_IN_KBM_STATE, bundled, &[])
            .map(|v| if v == "0.0.0" { bundled_version.to_string() } else { v })
    } else {
        None
    }
}

/// Whether the store's `store_version` of the built-in mod `dll_file` should replace VIper's own
/// copy in the mods folder: only for the trainer (`viper_trainer.dll`, the store's `default-mod`),
/// and only when it is strictly newer than both that copy and the copy built into this launcher
/// (never a player's build or a disabled copy). Without the second check a launcher bundling a
/// newer trainer than the store's fetched the store's older one over an older seeded copy before
/// Play seeded its own (0.2.25-beta.3). The built-in K&M mod is never replaced automatically: the
/// store's `viper_kbm.dll` entry is a separate fork.
pub fn wants_built_in_store_update(game_dir: &Path, dll_file: &str, store_version: &str) -> bool {
    let bundled = easy::default_mod().and(easy::default_mod_version());
    wants_store_over(built_in_version(game_dir, dll_file).as_deref(), bundled, dll_file, store_version)
}

fn wants_store_over(have: Option<&str>, bundled: Option<&str>, dll_file: &str, store_version: &str) -> bool {
    dll_file.eq_ignore_ascii_case(BUILT_IN_FILE)
        && have.is_some_and(|have| crate::signed::is_newer(store_version, have))
        && bundled.is_none_or(|b| crate::signed::is_newer(store_version, b))
}

fn managed_built_in_version(
    game_dir: &Path,
    dll_file: &str,
    state_file: &str,
    bundled: Option<(&[u8], &str)>,
    shipped_hashes: &[&str],
) -> Option<String> {
    use crate::signed::sha256_hex;
    let d = dir(game_dir);
    let bundled_version = bundled.map(|(_, v)| v.to_string());
    let bytes = match std::fs::read(d.join(dll_file)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if d.join(format!("{dll_file}.disabled")).exists() {
                return None;
            }
            return bundled_version;
        }
        Err(_) => return None,
    };
    if bytes.len() < 4096 || !bytes.starts_with(b"MZ") {
        return bundled_version; // corrupt: seeding replaces it with the bundled copy
    }
    let have = sha256_hex(&bytes);
    if let Some((dll, v)) = bundled {
        if sha256_hex(dll) == have {
            return Some(v.to_string());
        }
    }
    // Copies [`seed`] replaces with the bundled one on the next Play show the bundled version.
    let replaced_by_seed = || bundled_version.clone().or_else(|| Some("0.0.0".into()));
    if is_bad_built_in(&have) {
        return replaced_by_seed();
    }
    if let Some(v) = marketplace_version_for_hash(&d, &have) {
        return Some(v);
    }
    if let Some(v) = store_version_for_hash(game_dir, &have) {
        return Some(v);
    }
    if let Ok(text) = std::fs::read_to_string(d.join(state_file)) {
        if let Some((hash, v)) = parse_built_in_state(&text) {
            if hash.eq_ignore_ascii_case(&have) {
                return match (v, bundled.map(|(_, b)| b)) {
                    // Legacy (unversioned) or not newer than the bundled copy: seeding replaces it.
                    (None, Some(_)) => replaced_by_seed(),
                    (Some(v), Some(b)) if !crate::signed::is_newer(v, b) => replaced_by_seed(),
                    (v, _) => Some(v.unwrap_or("0.0.0").to_string()),
                };
            }
        }
    }
    if shipped_hashes.iter().any(|h| h.eq_ignore_ascii_case(&have)) {
        return replaced_by_seed();
    }
    None
}

/// File name of the hot-reload host (`mods/hotload`, built into this patcher).
pub const HOT_LOADER_FILE: &str = "viper_hotload.dll";

/// `<base>/hotreload`: the mods in it are loaded while the game runs, and reloaded when they
/// change (`viper::hot`, `docs/hot-reload.md`). Hot reload is on while the folder exists.
pub fn hot_dir(game_dir: &Path) -> PathBuf {
    game_dir.join(viper_layout::HOT_DIR)
}

/// Puts the host mod built into this launcher into the mods folder (it shows the startup notice
/// in the game, and is the hot-reload host while the `hotreload` folder exists), or brings an
/// older copy up to date. One the player switched off (`.disabled`) stays off. The loader leaves
/// out a mod the hot-reload folder also has, so none runs twice. Returns whether it wrote the host.
pub fn seed_hot_loader(game_dir: &Path) -> Result<bool, String> {
    let host = dir(game_dir).join(HOT_LOADER_FILE);
    let Some(dll) = easy::hot_loader() else { return Ok(false) };
    if host.with_extension("dll.disabled").is_file() || std::fs::read(&host).is_ok_and(|b| b == dll) {
        return Ok(false);
    }
    std::fs::create_dir_all(dir(game_dir)).map_err(|e| format!("cannot create {}: {e}", dir(game_dir).display()))?;
    std::fs::write(&host, dll).map_err(|e| format!("cannot write {}: {e}", host.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {

    #[test]
    fn shipped_built_ins_are_sha256_hex() {
        for h in super::SHIPPED_BUILT_INS {
            assert_eq!(h.len(), 64, "{h}");
            assert!(h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{h}");
        }
    }

    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("viper-mods-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(MODS_DIR)).unwrap();
        d
    }

    #[test]
    fn the_built_in_copy_follows_updates_unless_changed() {
        let Some(dll) = easy::default_mod() else { return };
        let d = std::env::temp_dir().join(format!("viper-mods-test-seed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let file = dir(&d).join(BUILT_IN_FILE);
        assert!(seed(&d).unwrap(), "first start creates it");
        assert_eq!(std::fs::read(&file).unwrap(), dll);
        assert!(!seed(&d).unwrap(), "nothing to do");
        // An older built-in copy, recorded as ours: replaced.
        std::fs::write(&file, b"older trainer").unwrap();
        std::fs::write(dir(&d).join(BUILT_IN_STATE), crate::signed::sha256_hex(b"older trainer")).unwrap();
        assert!(seed(&d).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll);
        // The player's own valid PE build: kept.
        let mut custom = vec![0u8; 4096];
        custom[0] = b'M';
        custom[1] = b'Z';
        custom[2..12].copy_from_slice(b"my trainer");
        std::fs::write(&file, &custom).unwrap();
        assert!(!seed(&d).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), custom);
        // Corrupt / truncated DLL + stale .download file: self-healed and cleaned up.
        let stale = dir(&d).join("viper_trainer.dll.download");
        std::fs::write(&stale, b"partial").unwrap();
        std::fs::write(&file, b"corrupt").unwrap();
        assert!(seed(&d).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll);
        assert!(!stale.exists());
        // Accidentally deleted (without .disabled): self-healed.
        std::fs::remove_file(&file).unwrap();
        assert!(seed(&d).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll);
        // Intentionally disabled via VIper (.disabled): stays disabled.
        let disabled = dir(&d).join(format!("{BUILT_IN_FILE}.disabled"));
        std::fs::rename(&file, &disabled).unwrap();
        assert!(!seed(&d).unwrap());
        assert!(!file.exists());
        assert!(disabled.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn host_mod_seeded_and_kept_current() {
        let d = tmp("hot");
        let Some(dll) = easy::hot_loader() else {
            assert!(!seed_hot_loader(&d).unwrap(), "no host built in");
            return;
        };
        assert!(seed_hot_loader(&d).unwrap(), "seeded without a hotreload folder");
        assert!(!seed_hot_loader(&d).unwrap(), "already current");
        let host = dir(&d).join(HOT_LOADER_FILE);
        std::fs::write(&host, b"older host").unwrap();
        assert!(seed_hot_loader(&d).unwrap(), "an older copy is replaced");
        assert_eq!(std::fs::read(&host).unwrap(), dll);
        std::fs::rename(&host, host.with_extension("dll.disabled")).unwrap();
        assert!(!seed_hot_loader(&d).unwrap(), "switched off stays off");
        assert!(!host.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn no_folder_is_no_mods() {
        let d = std::env::temp_dir().join("viper-mods-test-none-at-all");
        assert!(scan_files(&d).unwrap().is_empty());
    }

    fn fake_pe(tag: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; 4096];
        buf[0] = b'M';
        buf[1] = b'Z';
        let n = tag.len().min(buf.len() - 2);
        buf[2..2 + n].copy_from_slice(&tag[..n]);
        buf
    }

    fn write_marketplace_record(mods_dir: &Path, id: &str, file: &str, version: &str, bytes: &[u8]) {
        let sha = crate::signed::sha256_hex(bytes);
        let json = format!(
            r#"{{"installed":{{"{id}":{{"file":"{file}","name":"Default Mod","version":"{version}","sha256":"{sha}"}}}}}}"#
        );
        std::fs::write(mods_dir.join(".viper-marketplace.json"), json).unwrap();
    }

    fn trainer_spec<'a>(dll: &'a [u8], version: &'a str) -> BuiltInSpec<'a> {
        BuiltInSpec {
            dll_file: BUILT_IN_FILE,
            ui_file: BUILT_IN_UI_FILE,
            state_file: BUILT_IN_STATE,
            bundled_dll: dll,
            bundled_version: version,
            bundled_ui: Some("<html>trainer</html>"),
            always_sync_ui: false,
            shipped_hashes: SHIPPED_BUILT_INS,
            bad_hashes: BAD_BUILT_INS,
        }
    }

    #[test]
    fn seed_missing_and_corrupt_dlls() {
        let d = std::env::temp_dir().join(format!("viper-mods-test-missing-corrupt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let bundled = fake_pe(b"trainer-0.2.38");
        let spec = trainer_spec(&bundled, "0.2.38");
        let file = dir(&d).join(BUILT_IN_FILE);

        // Missing folder & DLL -> seeded.
        assert!(seed_built_in(&d, &spec).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), bundled);
        assert!(!seed_built_in(&d, &spec).unwrap(), "second run is a no-op");

        // Missing DLL (deleted) -> self-healed.
        std::fs::remove_file(&file).unwrap();
        assert!(seed_built_in(&d, &spec).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), bundled);

        // Truncated (< 4096 bytes) -> self-healed.
        std::fs::write(&file, b"MZshort").unwrap();
        assert!(seed_built_in(&d, &spec).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), bundled);

        // Non-MZ (>= 4096 bytes) -> self-healed.
        std::fs::write(&file, vec![0x90u8; 4096]).unwrap();
        assert!(seed_built_in(&d, &spec).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), bundled);

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// beta.3 shipped a cut-down trainer as "0.2.42": a copy on the bad list is replaced even when
    /// its record claims a newer version than the bundled one.
    #[test]
    fn seed_replaces_a_known_bad_copy_whatever_its_record_says() {
        let d = tmp("bad-built-in");
        let m = dir(&d);
        let file = m.join(BUILT_IN_FILE);
        let bad = fake_pe(b"trainer-cut-down");
        let good = fake_pe(b"trainer-0.2.43-full");
        let bad_hash = crate::signed::sha256_hex(&bad);
        std::fs::create_dir_all(&m).unwrap();
        std::fs::write(&file, &bad).unwrap();
        std::fs::write(m.join(BUILT_IN_STATE), format!("{bad_hash} 9.9.9")).unwrap();
        let bad_list = [bad_hash.as_str()];
        let mut spec = trainer_spec(&good, "0.2.43");
        // Without the bad list, the "newer" record protects it ...
        assert!(!seed_built_in(&d, &spec).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), bad);
        // ... with it, it is replaced.
        spec.bad_hashes = &bad_list;
        assert!(seed_built_in(&d, &spec).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), good);
        assert!(super::BAD_BUILT_INS.contains(&"d7a3953e04040d8286b702a6cac78574485657708e1cef46d2ed3767b8436678"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// VIper's own seeded copy (its hash is in the record) at the bundled version but with other
    /// bytes is replaced; a newer seeded copy is still kept.
    #[test]
    fn seed_replaces_its_own_copy_at_the_same_version_with_other_bytes() {
        let d = tmp("same-version-seed");
        let m = dir(&d);
        let file = m.join(BUILT_IN_FILE);
        let old = fake_pe(b"trainer-0.2.42-a");
        let new = fake_pe(b"trainer-0.2.42-b");
        assert!(seed_built_in(&d, &trainer_spec(&old, "0.2.42")).unwrap());
        assert!(seed_built_in(&d, &trainer_spec(&new, "0.2.42")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), new);
        // Seeded 0.2.44 is not replaced by a launcher bundling 0.2.42.
        let newer = fake_pe(b"trainer-0.2.44");
        assert!(seed_built_in(&d, &trainer_spec(&newer, "0.2.44")).unwrap());
        assert!(!seed_built_in(&d, &trainer_spec(&new, "0.2.42")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), newer);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A newer bundled copy keeps the one it replaces for rollback; a rolled-back (pinned) copy
    /// is not seeded over.
    #[test]
    fn seed_keeps_the_replaced_copy_and_respects_a_pin() {
        let d = tmp("seed-rollback");
        let file = dir(&d).join(BUILT_IN_FILE);
        let old = fake_pe(b"trainer-0.2.40");
        let new = fake_pe(b"trainer-0.2.41");
        assert!(seed_built_in(&d, &trainer_spec(&old, "0.2.40")).unwrap());
        assert!(seed_built_in(&d, &trainer_spec(&new, "0.2.41")).unwrap());
        let kept = crate::rollback::list(&d, BUILT_IN_FILE);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].version, "0.2.40");
        crate::rollback::restore(&d, BUILT_IN_FILE, &kept[0].sha256, "0.2.41").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), old);
        let newer = fake_pe(b"trainer-0.2.42");
        assert!(!seed_built_in(&d, &trainer_spec(&newer, "0.2.42")).unwrap(), "pinned: left alone");
        assert_eq!(std::fs::read(&file).unwrap(), old);
        crate::rollback::unpin(&d, BUILT_IN_FILE).unwrap();
        assert!(seed_built_in(&d, &trainer_spec(&newer, "0.2.42")).unwrap());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// An unversioned copy an older VIper seeded shows the bundled version (seeding replaces it on
    /// the next Play), not "v0.0.0".
    #[test]
    fn legacy_seeded_trainer_shows_the_bundled_version() {
        let d = tmp("legacy-display");
        let m = dir(&d);
        std::fs::create_dir_all(&m).unwrap();
        let legacy = fake_pe(b"trainer-from-0.2.24");
        let bundled = fake_pe(b"trainer-0.2.43");
        std::fs::write(m.join(BUILT_IN_FILE), &legacy).unwrap();
        std::fs::write(m.join(BUILT_IN_STATE), crate::signed::sha256_hex(&legacy)).unwrap();
        let v = managed_built_in_version(&d, BUILT_IN_FILE, BUILT_IN_STATE, Some((&bundled, "0.2.43")), SHIPPED_BUILT_INS);
        assert_eq!(v.as_deref(), Some("0.2.43"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn seed_upgrades_older_and_never_downgrades_newer_marketplace() {
        let d = tmp("semver");
        let m = dir(&d);
        let file = m.join(BUILT_IN_FILE);

        let dll_38 = fake_pe(b"trainer-0.2.38");
        let dll_39 = fake_pe(b"trainer-0.2.39-marketplace");
        let dll_39_hotfix = fake_pe(b"trainer-0.2.39-hotfix");
        let dll_40 = fake_pe(b"trainer-0.2.40-bundled");

        // 1. Seed 0.2.38 initially.
        assert!(seed_built_in(&d, &trainer_spec(&dll_38, "0.2.38")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll_38);

        // 2. Marketplace updates on-disk DLL to 0.2.39.
        std::fs::write(&file, &dll_39).unwrap();
        write_marketplace_record(&m, "default-mod", BUILT_IN_FILE, "0.2.39", &dll_39);

        // Launching with older viper.exe (bundled 0.2.38) MUST NOT downgrade 0.2.39!
        assert!(!seed_built_in(&d, &trainer_spec(&dll_38, "0.2.38")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll_39);

        // Same-version Marketplace hotfix (0.2.39 on disk vs different 0.2.39 bundled) MUST NOT be overwritten!
        std::fs::write(&file, &dll_39_hotfix).unwrap();
        write_marketplace_record(&m, "default-mod", BUILT_IN_FILE, "0.2.39", &dll_39_hotfix);
        assert!(!seed_built_in(&d, &trainer_spec(&dll_39, "0.2.39")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll_39_hotfix);

        // 3. Upgrading viper.exe to a strictly newer bundled version (0.2.40 > 0.2.39) DOES upgrade.
        assert!(seed_built_in(&d, &trainer_spec(&dll_40, "0.2.40")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll_40);

        // 4. Running an older viper.exe (0.2.38) after 0.2.40 was seeded MUST NOT downgrade via .built-in.sha256!
        assert!(!seed_built_in(&d, &trainer_spec(&dll_38, "0.2.38")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll_40);

        // 5. Legacy unversioned .built-in.sha256 (from older viper.exe) upgrades cleanly.
        let legacy_old = fake_pe(b"trainer-legacy-old");
        std::fs::write(&file, &legacy_old).unwrap();
        std::fs::write(m.join(BUILT_IN_STATE), crate::signed::sha256_hex(&legacy_old)).unwrap();
        assert!(seed_built_in(&d, &trainer_spec(&dll_40, "0.2.40")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), dll_40);

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The player's report: VIper bundles trainer 0.2.39, the store has 0.2.40. Before the update
    /// the seeded copy is VIper's own at 0.2.39 and the store copy is wanted; after the launcher
    /// downloads 0.2.40 (what `install_from_cloudflare` writes: the DLL plus its
    /// `.viper-marketplace.json` record), every later start keeps it and nothing more is wanted.
    #[test]
    fn store_trainer_newer_than_bundled_is_wanted_then_kept() {
        let d = tmp("store-wins");
        let m = dir(&d);
        let file = m.join(BUILT_IN_FILE);
        let bundled = fake_pe(b"trainer-0.2.39-bundled");
        let store = fake_pe(b"trainer-0.2.40-store");
        let spec = trainer_spec(&bundled, "0.2.39");
        let version = |d: &Path| managed_built_in_version(d, BUILT_IN_FILE, BUILT_IN_STATE, Some((&bundled, "0.2.39")), SHIPPED_BUILT_INS);

        // Fresh install, nothing seeded yet: the bundled version is what will be there.
        assert_eq!(version(&d).as_deref(), Some("0.2.39"));
        assert!(seed_built_in(&d, &spec).unwrap());
        assert_eq!(version(&d).as_deref(), Some("0.2.39"));
        assert!(crate::signed::is_newer("0.2.40", &version(&d).unwrap()), "store copy wanted");

        // The launcher downloads 0.2.40 from the store.
        std::fs::write(&file, &store).unwrap();
        write_marketplace_record(&m, "default-mod", BUILT_IN_FILE, "0.2.40", &store);
        for _ in 0..3 {
            assert!(!seed_built_in(&d, &spec).unwrap(), "seeding never puts the older bundled copy back");
            assert_eq!(std::fs::read(&file).unwrap(), store);
        }
        assert_eq!(version(&d).as_deref(), Some("0.2.40"));
        assert!(!crate::signed::is_newer("0.2.40", &version(&d).unwrap()), "nothing more wanted");

        // Same copy recorded by the older signed store (`.store.toml`) instead: also kept, also 0.2.40.
        std::fs::remove_file(m.join(".viper-marketplace.json")).unwrap();
        let mut st = crate::store::State::default();
        st.installed.insert(
            "default-mod".into(),
            crate::store::Installed { file: BUILT_IN_FILE.into(), version: "0.2.40".into(), sha256: crate::signed::sha256_hex(&store) },
        );
        st.save(&d).unwrap();
        assert!(!seed_built_in(&d, &spec).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), store);
        assert_eq!(version(&d).as_deref(), Some("0.2.40"));

        // A trainer the player put there with no record: kept, and never auto-replaced.
        std::fs::remove_file(m.join(".store.toml")).unwrap();
        let own = fake_pe(b"my-own-trainer");
        std::fs::write(&file, &own).unwrap();
        assert!(!seed_built_in(&d, &spec).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), own);
        assert_eq!(version(&d), None);

        // Disabled: left alone.
        std::fs::rename(&file, m.join(format!("{BUILT_IN_FILE}.disabled"))).unwrap();
        assert_eq!(version(&d), None);

        // Not a built-in file at all.
        assert_eq!(built_in_version(&d, "viper_other.dll"), None);
        assert!(!wants_built_in_store_update(&d, "viper_other.dll", "9.9.9"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// VIper 0.2.24's trainer seeding, as it is in the released viper.exe: the folder copy is
    /// "ours", and replaced with the bundled one, when its SHA-256 is the recorded built-in hash,
    /// one of [`SHIPPED_BUILT_INS`], or appears anywhere in `.viper-marketplace.json`.
    fn seed_0_2_24_replaces(mods_dir: &Path, have: &str) -> bool {
        let state = std::fs::read_to_string(mods_dir.join(BUILT_IN_STATE)).unwrap_or_default();
        let marketplace = std::fs::read_to_string(mods_dir.join(".viper-marketplace.json")).is_ok_and(|t| t.contains(have));
        marketplace || state.trim() == have || SHIPPED_BUILT_INS.contains(&have)
    }

    /// The `v0.2.40-old` report: on 0.2.24 the store update is put back to the bundled trainer on
    /// every Play; the next VIper keeps it, and picks the store version up from that broken state.
    #[test]
    fn store_update_reverted_by_0_2_24_is_kept_from_now_on() {
        use crate::signed::sha256_hex;
        let d = tmp("v0224");
        let m = dir(&d);
        let file = m.join(BUILT_IN_FILE);
        let bundled_38 = fake_pe(b"trainer-0.2.38-bundled-in-0.2.24");
        let store_40 = fake_pe(b"trainer-0.2.40-store");

        // 0.2.24: seeded 0.2.38 (unversioned state), then Update writes 0.2.40 and its record.
        std::fs::write(&file, &bundled_38).unwrap();
        std::fs::write(m.join(BUILT_IN_STATE), sha256_hex(&bundled_38)).unwrap();
        std::fs::write(&file, &store_40).unwrap();
        write_marketplace_record(&m, "default-mod", BUILT_IN_FILE, "0.2.40", &store_40);
        // Play on 0.2.24: the record makes the store copy "ours", so it is replaced.
        assert!(seed_0_2_24_replaces(&m, &sha256_hex(&store_40)), "0.2.24 reverts the update");
        // Fixed seeding: kept.
        assert!(!seed_built_in(&d, &trainer_spec(&bundled_38, "0.2.38")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), store_40);

        // A player who already went through the revert on 0.2.24 (bundled bytes on disk, a
        // 0.2.40 record for other bytes), then updates VIper (bundled 0.2.39): the bundled copy
        // is refreshed, and the store 0.2.40 is wanted over it.
        std::fs::write(&file, &bundled_38).unwrap();
        let bundled_39 = fake_pe(b"trainer-0.2.39-bundled");
        assert!(seed_built_in(&d, &trainer_spec(&bundled_39, "0.2.39")).unwrap());
        let v = managed_built_in_version(&d, BUILT_IN_FILE, BUILT_IN_STATE, Some((&bundled_39, "0.2.39")), SHIPPED_BUILT_INS);
        assert_eq!(v.as_deref(), Some("0.2.39"));
        assert!(crate::signed::is_newer("0.2.40", &v.unwrap()));
        // ...downloaded (as the launcher's automatic update does) and kept.
        std::fs::write(&file, &store_40).unwrap();
        assert!(!seed_built_in(&d, &trainer_spec(&bundled_39, "0.2.39")).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), store_40);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn seed_respects_disabled_and_kbm_marketplace_version() {
        let d = tmp("disabled-kbm");
        let m = dir(&d);

        // Disabled trainer stays untouched.
        let bundled_trainer = fake_pe(b"trainer-0.2.39");
        let disabled_trainer = m.join(format!("{BUILT_IN_FILE}.disabled"));
        std::fs::write(&disabled_trainer, &bundled_trainer).unwrap();
        assert!(!seed_built_in(&d, &trainer_spec(&bundled_trainer, "0.2.39")).unwrap());
        assert!(!m.join(BUILT_IN_FILE).exists());
        assert!(disabled_trainer.exists());

        // Newer Marketplace K&M DLL (0.2.0) is preserved when bundled K&M is older (0.1.0).
        let kbm_old = fake_pe(b"kbm-0.1.0");
        let kbm_new = fake_pe(b"kbm-0.2.0-marketplace");
        let kbm_file = m.join(BUILT_IN_KBM_FILE);
        std::fs::write(&kbm_file, &kbm_new).unwrap();
        write_marketplace_record(&m, "viper-kbm", BUILT_IN_KBM_FILE, "0.2.0", &kbm_new);
        let kbm_spec = BuiltInSpec {
            dll_file: BUILT_IN_KBM_FILE,
            ui_file: BUILT_IN_KBM_UI_FILE,
            state_file: BUILT_IN_KBM_STATE,
            bundled_dll: &kbm_old,
            bundled_version: "0.1.0",
            bundled_ui: Some("<html>kbm</html>"),
            always_sync_ui: true,
            shipped_hashes: &[],
            bad_hashes: &[],
        };
        assert!(!seed_built_in(&d, &kbm_spec).unwrap());
        assert_eq!(std::fs::read(&kbm_file).unwrap(), kbm_new);

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// An older VIper's K&M copy whose state record has no version shows the bundled version,
    /// never "v0.0.0" (that placeholder is only for the trainer's store-update check).
    #[test]
    fn unversioned_kbm_record_shows_the_bundled_version() {
        let d = tmp("kbm-unversioned");
        let m = dir(&d);
        std::fs::create_dir_all(&m).unwrap();
        let old = fake_pe(b"kbm-seeded-by-0.2.24");
        std::fs::write(m.join(BUILT_IN_KBM_FILE), &old).unwrap();
        std::fs::write(m.join(BUILT_IN_KBM_STATE), crate::signed::sha256_hex(&old)).unwrap();
        let want = easy::default_kbm_version().unwrap_or(env!("CARGO_PKG_VERSION"));
        assert_eq!(built_in_version(&d, BUILT_IN_KBM_FILE).as_deref(), Some(want));
        assert_ne!(built_in_version(&d, BUILT_IN_KBM_FILE).as_deref(), Some("0.0.0"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The store's `viper_kbm.dll` (keyboard-and-mouse-settings) is a separate fork: a newer store
    /// version is never auto-installed over VIper's own K&M copy, while the trainer still is.
    /// A launcher bundling a newer trainer than the store's never fetches the store's older one,
    /// even over an older copy an earlier VIper seeded (beta.3: 0.2.41 over 0.2.38 with 0.2.42 bundled).
    #[test]
    fn store_trainer_must_beat_the_bundled_one_too() {
        assert!(!wants_store_over(Some("0.2.38"), Some("0.2.42"), BUILT_IN_FILE, "0.2.41"));
        assert!(wants_store_over(Some("0.2.38"), Some("0.2.42"), BUILT_IN_FILE, "0.2.43"));
        assert!(wants_store_over(Some("0.2.38"), None, BUILT_IN_FILE, "0.2.41"));
        assert!(!wants_store_over(Some("0.2.42"), Some("0.2.42"), BUILT_IN_FILE, "0.2.41"));
        assert!(!wants_store_over(None, Some("0.2.38"), BUILT_IN_FILE, "0.2.41"), "player's own build");
        assert!(!wants_store_over(Some("0.1.0"), None, BUILT_IN_KBM_FILE, "0.1.1"));
    }

    #[test]
    fn kbm_is_never_auto_updated_from_the_store() {
        let d = tmp("kbm-no-auto");
        let m = dir(&d);
        std::fs::create_dir_all(&m).unwrap();
        let kbm = fake_pe(b"kbm-0.1.0-bundled");
        std::fs::write(m.join(BUILT_IN_KBM_FILE), &kbm).unwrap();
        std::fs::write(m.join(BUILT_IN_KBM_STATE), format!("{} 0.1.0", crate::signed::sha256_hex(&kbm))).unwrap();
        // VIper's own seeded K&M copy at 0.1.0 is known, but 0.1.1 in the store is not wanted.
        assert_eq!(
            managed_built_in_version(&d, BUILT_IN_KBM_FILE, BUILT_IN_KBM_STATE, None, &[]).as_deref(),
            Some("0.1.0")
        );
        assert!(!wants_built_in_store_update(&d, BUILT_IN_KBM_FILE, "0.1.1"));
        assert!(!wants_built_in_store_update(&d, "VIPER_KBM.DLL", "9.9.9"));
        // The trainer (VIper's own seeded copy) is still updated to a newer store version (newer than
        // whatever trainer this build bundles, too: see `store_trainer_must_beat_the_bundled_one_too`).
        let trainer = fake_pe(b"trainer-0.2.38");
        std::fs::write(m.join(BUILT_IN_FILE), &trainer).unwrap();
        std::fs::write(m.join(BUILT_IN_STATE), format!("{} 0.2.38", crate::signed::sha256_hex(&trainer))).unwrap();
        assert!(wants_built_in_store_update(&d, BUILT_IN_FILE, "99.0.0"));
        assert!(!wants_built_in_store_update(&d, BUILT_IN_FILE, "0.2.38"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
