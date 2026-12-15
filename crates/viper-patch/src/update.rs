//! Signed updates of VIper itself, including the updater.
//!
//! Every release publishes `update-v1.toml` (the files of the release, each with its download URL,
//! size and SHA-256) and `update-v1.toml.sig` (its Ed25519 signature; see [`crate::signed`] for
//! what the documents defend against). Before the game starts, [`check_and_apply`]:
//!
//! 1. takes the update lock (`.viper-update.lock`), so two copies never update at once, and
//!    finishes an update that was interrupted (see 6);
//! 2. downloads the manifest and checks its signature against the keys built into this program,
//!    its kind, format and expiry, and stops unless its version is newer than the running one;
//! 3. downloads every file that differs from what is installed, holding each to the manifest's
//!    size while it arrives and to its SHA-256 after: nothing goes further unless **all** are good;
//! 4. stages them next to where they go (`<file>.download`), so a full disk or a locked folder
//!    fails here, before anything installed has changed;
//! 5. **tests the new updater**: a new `viper.exe` (or a new copy of the running program) must run
//!    `--self-test` and report exactly the manifest's version, or nothing is installed. An update
//!    can therefore never install a program that can't start and update itself again;
//! 6. writes a journal of the swaps, then swaps every staged file into place (renames, retried
//!    while a virus scanner holds a fresh file). The running program is renamed aside to
//!    `<name>.previous.exe` and kept: if a new version misbehaves, run that one (it doesn't update
//!    itself) until a fixed release is out. If the process dies between swaps, the next start
//!    finds the journal and completes them, since every staged file was already verified.
//!
//! A bad release is fixed by publishing a newer one; nothing is ever downgraded. The user's own
//! files (`viper.toml`) are never replaced, and a bundled mod they deleted is not brought back.
//! Then mods installed from the [store](crate::store) are updated the same way.
//! `[viper] update = false` in `viper.toml` turns all of it off, as does the environment variable
//! `VIPER_NO_UPDATE`.
//!
//! A manifest may also carry test releases for some A/B test groups; each copy takes the newest
//! release its own group may have (see [`crate::ab`]).
//!
//! The manifest's file name carries its format (`-v1`). Should the format ever change, releases
//! keep publishing a `-v1` manifest describing a release whose updater reads the new format, so
//! every installed copy can still get there.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use viper_layout::ABI_VERSION;
use viper_rt::config::{Config, Settings};

use crate::fetch;
use crate::signed::{self, sha256_hex, FileEntry, MAX_DOC, PLATFORM};
use crate::store;

/// Where the newest release's files are published (GitLab).
pub const RELEASES_URL: &str = "https://gitlab.com/viper-mods-group/viper/-/releases/permalink/latest/downloads";
/// Redundant mirror for signed update manifests & beta binaries (viper-mods.com).
pub const SITE_RELEASES_URL: &str = "https://viper-mods.com/releases/latest";
/// Redundant mirror of the GitLab releases (Codeberg).
pub const CODEBERG_RELEASES_URL: &str = "https://codeberg.org/viper-community/viper/releases/download/latest";
/// Redundant mirror of the releases (GitHub).
pub const GITHUB_RELEASES_URL: &str = "https://github.com/viper-community/viper/releases/latest/download";

/// Downloads `url` and checks it; if that fails (for any reason: a mirror that lacks the file or
/// can't be reached is just skipped, and every copy is checked the same), tries the same file of
/// release `v{version}` on viper-mods.com and the GitHub, GitLab and Codeberg releases
/// ([`crate::mirror::release_file_urls`]).
fn get_checked_mirrored(url: &str, version: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    let name = url.rsplit('/').next().unwrap_or(url);
    let name = name.split(['?', '#']).next().unwrap_or(name);
    let mirrors = crate::mirror::release_file_urls(&format!("v{version}"), name);
    crate::mirror::first_of(url, &mirrors, |_| true, |u| fetch::get_checked(u, size, sha256))
}

/// The addresses of the signed store index: when using the default source, tries
/// `viper-mods.com` first (updated immediately on every mod publish), then GitLab, GitHub, and
/// Codeberg mirrors (see `scripts/publish-store-index.sh`).
pub fn store_index_urls() -> Vec<String> {
    let src = source();
    if src == RELEASES_URL {
        [SITE_RELEASES_URL, RELEASES_URL, GITHUB_RELEASES_URL, CODEBERG_RELEASES_URL]
            .into_iter()
            .map(|base| format!("{base}/{}", store::INDEX_FILE))
            .collect()
    } else {
        vec![format!("{src}/{}", store::INDEX_FILE)]
    }
}
/// The newest release's manifest.
pub const MANIFEST_FILE: &str = "update-v1.toml";
/// Points the updater and the store at another http(s) folder holding `update-v1.toml`,
/// `store-v1.toml` and their signatures (a mirror, or a test server). They must still be signed
/// with a release key, so this can't make the updater install anything else.
pub const SOURCE_ENV: &str = "VIPER_UPDATE_SOURCE";

/// The folder the signed documents come from: [`SOURCE_ENV`] if set to an http(s) URL, else
/// [`RELEASES_URL`].
pub fn source() -> String {
    match std::env::var(SOURCE_ENV) {
        Ok(u) if crate::fetch::is_web_url(&u) => u.trim_end_matches('/').to_string(),
        _ => RELEASES_URL.into(),
    }
}
/// Set in the environment to skip updates (the updater sets it for the programs it starts, so a
/// restart never checks twice).
pub const NO_UPDATE_ENV: &str = "VIPER_NO_UPDATE";
/// The argument every VIper program answers with [`self_test_line`].
pub const SELF_TEST_ARG: &str = "--self-test";
/// Programs of a release that must pass the self-test before they are installed (besides the
/// running one).
const SELF_TESTED: &[&str] = &["viper.exe"];
/// Largest single file of a release.
const MAX_FILE: u64 = 512 << 20;
const LOCK_FILE: &str = ".viper-update.lock";
const JOURNAL_FILE: &str = ".viper-update.journal";
/// A lock older than this was left by a process that died.
const STALE_LOCK: Duration = Duration::from_secs(30 * 60);
const SELF_TEST_TIMEOUT: Duration = Duration::from_secs(60);

/// What [`check_and_apply`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Turned off (`[viper] update = false`, `VIPER_NO_UPDATE`, or running `*.previous.exe`).
    Disabled,
    UpToDate,
    /// A newer release was not installed: the player chose to skip it, now or for a while.
    Skipped,
    /// Updated to `version`. With `restart`, the running program was replaced: start it again.
    Updated {
        version: String,
        restart: bool,
    },
}

pub struct Options {
    pub manifest_url: String,
    /// The version installed now.
    pub current_version: String,
    /// The running program, which is replaced by moving it aside.
    pub current_exe: Option<PathBuf>,
    /// Progress and warnings, one line each.
    pub log: fn(&str),
    /// Also update mods installed from the store.
    pub store: bool,
    /// Asked before a newer release is installed (not for an explicit `update` command).
    pub ask: fn(&Offer) -> Decision,
}

/// A newer release, as offered to the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub current: String,
    pub version: String,
    pub notes: String,
}

/// The player's answer to an [`Offer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Update,
    /// Not now; ask again next time.
    Skip,
    /// Not now, and don't ask (or check) again for this many days.
    SkipForDays(u32),
}

/// The days of "Don't ask me again" in the update prompt.
pub const SNOOZE_DAYS: u32 = 7;
const STATE_FILE: &str = ".viper-update-state.toml";

/// How a user-added runtime launches the game.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuntimeKind {
    /// An external VIctory executable, invoked as `<path> run <exe> --execute`.
    Victory { path: String },
    /// A custom command (`{exe}` is replaced with the game path, or appended if absent).
    Custom { command: String },
}

/// A user-added runtime saved in `.viper-update-state.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeEntry {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub kind: RuntimeKind,
}

/// What the updater remembers between runs (`.viper-update-state.toml`).
#[derive(Debug, Default, Serialize, Deserialize)]
struct UpdateState {
    /// Unix seconds before which the player asked not to be asked.
    #[serde(default)]
    snooze_until: u64,
    /// Stored `ab_group` (four hex digits, `0000` to `ffff`) when no local seed is available.
    #[serde(default, alias = "ab_id", skip_serializing_if = "String::is_empty")]
    ab_group: String,
    /// Opted into `ab_group`-exclusive beta/test releases via the launcher's "Become Beta Tester"
    /// toggle. When `false`, the copy's `ab_group` is still defined but not used for update checks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    beta: bool,
    /// Opted into automatic anonymized crash/session log uploads ("Autosend Crash Reports & Logs").
    /// `None` preserves pre-0.3.9 behavior (follows `beta`); once set explicitly, it is completely
    /// independent from the Beta Tester toggle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upload_logs: Option<bool>,
    /// Selected runtime id (empty = built-in VIctory).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    selected_runtime: String,
    /// The version the player went back from ([`roll_back`]): not offered again (a newer one is).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    went_back_from: String,
    /// Last user-selected game `.exe` path, remembered across launches.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    game_exe: String,
    /// Show the VIctory console window (with pause on exit/crash) when launching the game.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    show_console: bool,
    /// Skip automatic VIper update checks on startup/launch (for offline play or rapid mod testing).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    offline_mode: bool,
    /// The UI language the player picked: a language code, or empty for "Auto" (Windows' display
    /// language). The launcher writes the resolved code to `[viper] language` in the game's
    /// viper.toml for the in-game menus.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    language: String,
    /// The game's own language picked in the launcher: empty for Off (the game's choice),
    /// `"auto"` (Windows' language, when the game has it), `"match"` (VIper's UI language, when
    /// the game has it), or a game language code. Written as `[viper] game_language`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    game_language: String,
    /// One-click Performance Mode for lower-spec PCs (Series S 720p / 30 FPS + lighter preload).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    performance_mode: bool,
    /// Optional cap on VIctory shader compilation workers (`VICTORY_PRELOAD_JOBS`); 0 = Auto.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    preload_jobs: u32,
    /// Custom runtime environment variables (newline-separated `KEY=VALUE` lines, `#` comments ignored).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    custom_env_vars: String,
    /// Extra CLI arguments appended to the runtime command (whitespace / shell-quoted).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    custom_launch_args: String,
    /// Share one save folder across all runtimes (default `true` when unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    share_saves: Option<bool>,
    /// Store mod ids the player starred in the Mod Marketplace.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    favorite_mods: Vec<String>,
    /// User-configured primary hotkey for the in-game VIper overlay (`None` = default `"F10"`,
    /// `Some("none")` = unbound, or a chord like `"F9"` / `"Ctrl+Shift+O"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overlay_hotkey: Option<String>,
    /// Previously added VIctory / custom runtimes (must stay last: TOML requires tables/arrays-of-tables after scalars).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runtimes: Vec<RuntimeEntry>,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// The last user-selected game `.exe` path remembered in `dir`, if any.
pub fn saved_game_exe(dir: &Path) -> Option<PathBuf> {
    let p = UpdateState::load(dir).game_exe;
    if p.is_empty() { None } else { Some(PathBuf::from(p)) }
}

/// Remembers the user-selected game `.exe` path in `dir` so future launches don't ask again.
pub fn set_saved_game_exe(dir: &Path, exe: &Path) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.game_exe = exe.to_string_lossy().into_owned();
    state.save(dir)
}

/// Whether the "Become Beta Tester" toggle is enabled in `dir`.
pub fn is_beta_tester(dir: &Path) -> bool {
    UpdateState::load(dir).beta
}

/// Enables or disables the "Become Beta Tester" toggle in `dir`.
/// Enabling clears any update snooze so beta releases are checked right away.
/// Preserves the effective `upload_logs` choice so toggling beta never flips log uploads.
pub fn set_beta_tester(dir: &Path, enabled: bool) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    if state.upload_logs.is_none() {
        state.upload_logs = Some(state.beta);
    }
    state.beta = enabled;
    if enabled {
        state.snooze_until = 0;
    }
    state.save(dir)
}

/// Whether the "Autosend Crash Reports & Logs" toggle is enabled in `dir`.
/// Falls back to `beta` for pre-0.3.9 configs that have no explicit `upload_logs` entry yet.
pub fn upload_logs(dir: &Path) -> bool {
    let state = UpdateState::load(dir);
    state.upload_logs.unwrap_or(state.beta)
}

/// Enables or disables the "Autosend Crash Reports & Logs" toggle in `dir`.
pub fn set_upload_logs(dir: &Path, enabled: bool) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.upload_logs = Some(enabled);
    state.save(dir)
}

/// Default primary hotkey for the in-game VIper overlay.
pub const DEFAULT_OVERLAY_HOTKEY: &str = "F10";

/// Keys reserved by default (`F1` is used by VIctory's overlay; users can toggle it off or add
/// extra reserved keys so auto-assign and manual capture skip them).
pub const DEFAULT_RESERVED_KEYS: &[&str] = &["F1"];

/// Normalizes a single user-supplied key/chord string (`"f1"` -> `"F1"`, `"ctrl+f5"` -> `"Ctrl+F5"`).
pub fn normalize_reserved_key(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("unbound")
    {
        return Err("empty key binding".to_string());
    }
    let chords = viper_rt::keys::parse_bindings(trimmed)
        .map_err(|_| format!("invalid key binding: {trimmed}"))?;
    let first = chords
        .first()
        .ok_or_else(|| format!("invalid key binding: {trimmed}"))?;
    Ok(viper_rt::keys::format_bindings(&[*first]))
}

/// Reads the reserved keys list from `<home>/reserved_keys.txt`.
///
/// Missing file returns [`DEFAULT_RESERVED_KEYS`] (`["F1"]`). An existing empty/comment-only file
/// means the user explicitly un-reserved every key (`[]`).
pub fn reserved_keys_in(home: &Path) -> Vec<String> {
    let path = home.join(crate::loader::RESERVED_KEYS_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return DEFAULT_RESERVED_KEYS.iter().map(|s| (*s).to_string()).collect();
    };
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(norm) = normalize_reserved_key(line) {
            if !out.iter().any(|k: &String| k.eq_ignore_ascii_case(&norm)) {
                out.push(norm);
            }
        }
    }
    out
}

/// Parses `<home>/reserved_keys.txt` (defaulting to `[F1]` when absent) into [`viper_rt::keys::Chord`]s.
pub fn reserved_chords_in(home: &Path) -> Vec<viper_rt::keys::Chord> {
    reserved_keys_in(home)
        .into_iter()
        .filter_map(|s| viper_rt::keys::parse_bindings(&s).ok()?.into_iter().next())
        .collect()
}

/// Writes `keys` (normalized & deduplicated) to `<home>/reserved_keys.txt`.
pub fn save_reserved_keys_in(home: &Path, keys: &[String]) -> Result<Vec<String>, String> {
    let mut normalized = Vec::new();
    for raw in keys {
        let norm = normalize_reserved_key(raw)?;
        if !normalized.iter().any(|k: &String| k.eq_ignore_ascii_case(&norm)) {
            normalized.push(norm);
        }
    }
    let _ = std::fs::create_dir_all(home);
    let path = home.join(crate::loader::RESERVED_KEYS_FILE);
    let mut body = String::from("# VIper reserved keys (blocked from manual binding and auto-assign)\n");
    for k in &normalized {
        body.push_str(k);
        body.push('\n');
    }
    std::fs::write(&path, body.as_bytes())
        .map_err(|e| format!("could not save {}: {e}", path.display()))?;
    Ok(normalized)
}

/// Toggles `raw` in or out of `<home>/reserved_keys.txt`.
/// Returns `(normalized_key, now_reserved, updated_list)`.
pub fn toggle_reserved_key_in(home: &Path, raw: &str) -> Result<(String, bool, Vec<String>), String> {
    let norm = normalize_reserved_key(raw)?;
    let mut list = reserved_keys_in(home);
    let now_reserved = if let Some(pos) = list.iter().position(|k| k.eq_ignore_ascii_case(&norm)) {
        list.remove(pos);
        false
    } else {
        list.push(norm.clone());
        true
    };
    let saved = save_reserved_keys_in(home, &list)?;
    Ok((norm, now_reserved, saved))
}

/// Resets `<home>/reserved_keys.txt` back to [`DEFAULT_RESERVED_KEYS`] (`["F1"]`).
pub fn reset_reserved_keys_in(home: &Path) -> Result<Vec<String>, String> {
    let defaults: Vec<String> = DEFAULT_RESERVED_KEYS.iter().map(|s| (*s).to_string()).collect();
    save_reserved_keys_in(home, &defaults)
}

/// Normalizes a user-supplied overlay hotkey string (`"F10"`, `"Ctrl+Shift+O"`, `"none"`, etc.).
/// Rejects `F1` (default reserved key) and invalid key strings.
pub fn normalize_overlay_hotkey(raw: &str) -> Result<String, String> {
    normalize_overlay_hotkey_with_reserved(raw, &[viper_rt::keys::Chord::new(viper_rt::keys::Key::F1)])
}

/// Normalizes a user-supplied overlay hotkey string against the caller's active reserved chords.
pub fn normalize_overlay_hotkey_with_reserved(
    raw: &str,
    reserved: &[viper_rt::keys::Chord],
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("unbound")
    {
        return Ok("none".to_string());
    }
    let chords = viper_rt::keys::parse_bindings(trimmed)
        .map_err(|_| format!("invalid key binding: {trimmed}"))?;
    let Some(first) = chords.first() else {
        return Ok("none".to_string());
    };
    if reserved.contains(first) {
        let name = viper_rt::keys::format_bindings(&[*first]);
        if *first == viper_rt::keys::Chord::new(viper_rt::keys::Key::F1) {
            return Err("F1 is reserved by the runtime and cannot be bound (un-reserve F1 in Key Bindings to use it)".to_string());
        }
        return Err(format!("{name} is marked as reserved and cannot be bound (un-reserve it in Key Bindings first)"));
    }
    Ok(viper_rt::keys::format_bindings(&[*first]))
}

/// Configured primary hotkey for the in-game VIper overlay (default `"F10"`, or `"none"`).
/// Reads `%LOCALAPPDATA%\VIper\overlay_hotkey.txt` first so `--overlay` and desktop launches
/// always stay in sync even when started from different directories, falling back to `dir`'s
/// `.viper-update-state.toml`.
pub fn overlay_hotkey(dir: &Path) -> String {
    if let Some(home) = crate::loader::home() {
        if let Ok(text) = std::fs::read_to_string(home.join(crate::loader::OVERLAY_HOTKEY_FILE)) {
            if let Ok(norm) = normalize_overlay_hotkey_with_reserved(&text, &[]) {
                return norm;
            }
        }
    }
    UpdateState::load(dir)
        .overlay_hotkey
        .and_then(|s| normalize_overlay_hotkey_with_reserved(&s, &[]).ok())
        .unwrap_or_else(|| DEFAULT_OVERLAY_HOTKEY.to_string())
}

/// Persists the primary hotkey for the in-game VIper overlay (in both `dir`'s update state and
/// `%LOCALAPPDATA%\VIper\overlay_hotkey.txt` so `viper_core.dll` and `--overlay` share it).
pub fn set_overlay_hotkey(dir: &Path, binding: &str) -> Result<String, String> {
    let reserved = crate::loader::home()
        .map(|h| reserved_chords_in(&h))
        .unwrap_or_else(|| vec![viper_rt::keys::Chord::new(viper_rt::keys::Key::F1)]);
    let norm = normalize_overlay_hotkey_with_reserved(binding, &reserved)?;
    let mut state = UpdateState::load(dir);
    state.overlay_hotkey = if norm == DEFAULT_OVERLAY_HOTKEY {
        None
    } else {
        Some(norm.clone())
    };
    state.save(dir)?;
    if let Some(home) = crate::loader::home() {
        let _ = std::fs::create_dir_all(&home);
        let _ = std::fs::write(home.join(crate::loader::OVERLAY_HOTKEY_FILE), norm.as_bytes());
    }
    Ok(norm)
}

/// Whether the "Show Console" toggle is enabled in `dir`.
pub fn show_console(dir: &Path) -> bool {
    UpdateState::load(dir).show_console
}

/// Enables or disables the "Show Console" toggle in `dir`.
pub fn set_show_console(dir: &Path, enabled: bool) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.show_console = enabled;
    state.save(dir)
}

/// Whether Offline Mode is enabled in `dir` (skips automatic VIper update checks).
pub fn offline_mode(dir: &Path) -> bool {
    UpdateState::load(dir).offline_mode
}

/// Enables or disables Offline Mode in `dir`.
pub fn set_offline_mode(dir: &Path, enabled: bool) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.offline_mode = enabled;
    state.save(dir)
}

/// The UI language picked in `dir` (a code), or `""` for Auto.
pub fn language(dir: &Path) -> String {
    UpdateState::load(dir).language
}

/// Saves the UI language (`""` or `"auto"` for Auto).
pub fn set_language(dir: &Path, code: &str) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    let code = code.trim();
    state.language = if code.eq_ignore_ascii_case("auto") { String::new() } else { code.chars().take(16).collect() };
    state.save(dir)
}

/// The game language picked in `dir` (`""` = Off, `"auto"`, `"match"` or a game language code).
pub fn game_language(dir: &Path) -> String {
    UpdateState::load(dir).game_language
}

/// Saves the game language choice (`""` or `"off"` for Off).
pub fn set_game_language(dir: &Path, choice: &str) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    let c = choice.trim();
    state.game_language = if c.eq_ignore_ascii_case("off") { String::new() } else { c.chars().take(16).collect() };
    state.save(dir)
}

/// The store mod ids starred as favorites in the Mod Marketplace, saved in `dir`.
pub fn favorite_mods(dir: &Path) -> Vec<String> {
    UpdateState::load(dir).favorite_mods
}

/// Saves the Mod Marketplace favorites (store mod ids; blanks and duplicates dropped) in `dir`.
pub fn set_favorite_mods(dir: &Path, ids: &[String]) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    let mut clean: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if !id.is_empty() && id.len() <= 128 && !clean.iter().any(|c| c == id) {
            clean.push(id.to_string());
        }
    }
    clean.truncate(1000);
    state.favorite_mods = clean;
    state.save(dir)
}

/// Whether Performance Mode (Series S 720p / 30 FPS) is enabled in `dir`.
pub fn performance_mode(dir: &Path) -> bool {
    UpdateState::load(dir).performance_mode
}

/// Enables or disables Performance Mode in `dir`.
pub fn set_performance_mode(dir: &Path, enabled: bool) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.performance_mode = enabled;
    state.save(dir)
}

/// Configured `VICTORY_PRELOAD_JOBS` worker cap (`0` = Auto).
pub fn preload_jobs(dir: &Path) -> u32 {
    UpdateState::load(dir).preload_jobs
}

/// Sets the `VICTORY_PRELOAD_JOBS` worker cap (`0` = Auto).
pub fn set_preload_jobs(dir: &Path, jobs: u32) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.preload_jobs = jobs;
    state.save(dir)
}

/// Custom runtime environment variables (`KEY=VALUE` per line, `#` comments ignored).
pub fn custom_env_vars(dir: &Path) -> String {
    UpdateState::load(dir).custom_env_vars
}

/// Saves custom runtime environment variables (`KEY=VALUE` per line).
pub fn set_custom_env_vars(dir: &Path, vars: &str) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.custom_env_vars = vars.to_string();
    state.save(dir)
}

/// Custom extra CLI arguments appended to the runtime launch command.
pub fn custom_launch_args(dir: &Path) -> String {
    UpdateState::load(dir).custom_launch_args
}

/// Saves custom extra CLI arguments appended to the runtime launch command.
pub fn set_custom_launch_args(dir: &Path, args: &str) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.custom_launch_args = args.to_string();
    state.save(dir)
}

/// Whether saves are shared across all runtimes (defaults to `true`).
pub fn share_saves(dir: &Path) -> bool {
    UpdateState::load(dir).share_saves.unwrap_or(true)
}

/// Enables or disables sharing one save folder across all runtimes.
pub fn set_share_saves(dir: &Path, enabled: bool) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    state.share_saves = Some(enabled);
    state.save(dir)
}

/// Parses newline-separated `KEY=VALUE` lines, ignoring blank lines and `#` comments.
///
/// Outer matching single or double quotes around `VALUE` are stripped.
pub fn parse_custom_env_vars(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || key.contains(char::is_whitespace) || key.contains('\0') {
            continue;
        }
        let val = val.trim();
        let val = if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            &val[1..val.len() - 1]
        } else {
            val
        };
        out.push((key.to_string(), val.to_string()));
    }
    out
}

/// Parses whitespace-separated extra CLI arguments with single/double quote support.
///
/// Backslashes are preserved literally for Windows paths, except `\"` inside double quotes.
pub fn parse_custom_launch_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            Some('"') => {
                if ch == '\\' && chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else if ch == '"' {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch.is_whitespace() {
                    if in_token {
                        args.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                } else if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_token = true;
                } else {
                    cur.push(ch);
                    in_token = true;
                }
            }
            _ => unreachable!(),
        }
    }
    if in_token {
        args.push(cur);
    }
    args
}

/// Prefix for a selected runtime id that pins a specific upstream `trustno1-coder/VIctory-NVIDIA`
/// release tag (for example `"victory-release:v2026.11.28.03"`).
pub const VICTORY_RELEASE_PREFIX: &str = "victory-release:";

/// Prefix for a selected built-in managed runtime id (for example `"managed:revictory"` or
/// `"managed:victory-nvidia:v2026.12.01.01"`).
pub const MANAGED_RUNTIME_PREFIX: &str = "managed:";

/// Explicit runtime id meaning "auto-detect best runtime for this PC" (persisted as empty string).
pub const AUTO_RUNTIME_ID: &str = "auto";

/// Known managed runtime slugs accepted in `"managed:<slug>[:<tag>]"`.
pub const MANAGED_RUNTIME_SLUGS: [&str; 7] = [
    "darner",
    "larp",
    "larp-amd",
    "victory-nvidia",
    "revictory",
    "victory-xmem",
    "foxhound",
];

fn is_valid_release_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && !tag.contains("..")
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Extracts the upstream VIctory release tag from a pinned runtime id (`"victory-release:<tag>"`),
/// rejecting empty or unsafe tags.
pub fn parse_victory_release_id(id: &str) -> Option<&str> {
    let tag = id.strip_prefix(VICTORY_RELEASE_PREFIX)?.trim();
    is_valid_release_tag(tag).then_some(tag)
}

/// Parses a managed runtime id (`"managed:<slug>"` or `"managed:<slug>:<tag>"`), returning
/// `(slug, optional_pinned_tag)`.
pub fn parse_managed_runtime_id(id: &str) -> Option<(&str, Option<&str>)> {
    let rest = id.strip_prefix(MANAGED_RUNTIME_PREFIX)?;
    let (slug, tag) = match rest.split_once(':') {
        Some((s, t)) => {
            let t = t.trim();
            if !is_valid_release_tag(t) {
                return None;
            }
            (s.trim(), Some(t))
        }
        None => (rest.trim(), None),
    };
    if !MANAGED_RUNTIME_SLUGS.contains(&slug) {
        return None;
    }
    Some((slug, tag))
}

/// Previously added runtimes in `dir`.
pub fn saved_runtimes(dir: &Path) -> Vec<RuntimeEntry> {
    UpdateState::load(dir).runtimes
}

/// The currently selected runtime id in `dir` (`None` means Auto-detect best managed runtime).
///
/// Returns a `"managed:<slug>[:<tag>]"`, legacy `"victory-release:<tag>"`, or the `id` of a saved
/// external/custom runtime entry.
pub fn selected_runtime_id(dir: &Path) -> Option<String> {
    let state = UpdateState::load(dir);
    if state.selected_runtime.is_empty() || state.selected_runtime == AUTO_RUNTIME_ID {
        return None;
    }
    if parse_managed_runtime_id(&state.selected_runtime).is_some()
        || parse_victory_release_id(&state.selected_runtime).is_some()
        || state.runtimes.iter().any(|r| r.id == state.selected_runtime)
    {
        Some(state.selected_runtime)
    } else {
        None
    }
}

/// The currently pinned upstream VIctory release tag, if the player selected a specific version
/// (`"victory-release:<tag>"`) rather than Auto, another managed runtime, or a custom runtime.
pub fn selected_victory_release(dir: &Path) -> Option<String> {
    let state = UpdateState::load(dir);
    parse_victory_release_id(&state.selected_runtime).map(str::to_owned)
}

/// The currently selected external/custom runtime (`None` means Auto or a built-in managed runtime).
pub fn selected_runtime(dir: &Path) -> Option<RuntimeEntry> {
    let state = UpdateState::load(dir);
    if state.selected_runtime.is_empty() || state.selected_runtime == AUTO_RUNTIME_ID {
        return None;
    }
    state.runtimes.into_iter().find(|r| r.id == state.selected_runtime)
}

/// Selects a runtime by `id` (`None` / `""` / `"auto"` = Auto-detect, `"managed:<slug>[:<tag>]"`
/// = explicit managed runtime, `"victory-release:<tag>"` = legacy pinned VIctory-NVIDIA release,
/// or a saved external/custom runtime id).
pub fn select_runtime(dir: &Path, id: Option<&str>) -> Result<(), String> {
    let mut state = UpdateState::load(dir);
    match id {
        None | Some("") | Some(AUTO_RUNTIME_ID) => state.selected_runtime.clear(),
        Some(id) => {
            if parse_managed_runtime_id(id).is_none()
                && parse_victory_release_id(id).is_none()
                && !state.runtimes.iter().any(|r| r.id == id)
            {
                return Err(format!("unknown runtime `{id}`"));
            }
            state.selected_runtime = id.to_string();
        }
    }
    state.save(dir)
}

/// Adds a new VIctory or custom runtime with a user-chosen `name`, selects it, and returns it.
pub fn add_runtime(dir: &Path, name: &str, kind: RuntimeKind) -> Result<RuntimeEntry, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("runtime name cannot be empty".into());
    }
    let mut state = UpdateState::load(dir);
    let base: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    let base = if base.is_empty() { "runtime".to_string() } else { base };
    let mut id = base.clone();
    let mut n = 2u32;
    while state.runtimes.iter().any(|r| r.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    let entry = RuntimeEntry {
        id: id.clone(),
        name: name.to_string(),
        kind,
    };
    state.runtimes.push(entry.clone());
    state.selected_runtime = id;
    state.save(dir)?;
    Ok(entry)
}

/// Removes a saved external/custom runtime by `id`, resetting `selected_runtime` to Auto (`None`)
/// if the removed runtime was currently selected, and returns the removed entry.
pub fn remove_runtime(dir: &Path, id: &str) -> Result<RuntimeEntry, String> {
    let mut state = UpdateState::load(dir);
    let pos = state
        .runtimes
        .iter()
        .position(|r| r.id == id)
        .ok_or_else(|| format!("unknown runtime `{id}`"))?;
    let removed = state.runtimes.remove(pos);
    if state.selected_runtime == id {
        state.selected_runtime.clear();
    }
    state.save(dir)?;
    Ok(removed)
}

/// This copy's `ab_group` (see [`crate::ab`]): [`crate::ab::GROUP_ENV`] if set, else from the
/// local `ab_group` seed, else a random group kept in the VIper folder.
///
/// Always defined even when "Become Beta Tester" is off; whether it is used for `[[test]]` update
/// checks is decided by [`active_ab_group`].
pub fn ab_group(dir: &Path) -> u16 {
    if let Some(g) = std::env::var(crate::ab::GROUP_ENV)
        .ok()
        .and_then(|g| crate::ab::parse_group(&g).ok())
    {
        return g;
    }
    if let Some(g) = crate::ab::system_ab_group() {
        return g;
    }
    let mut state = UpdateState::load(dir);
    if !state.ab_group.is_empty() {
        if let Ok(g) = crate::ab::parse_group(&state.ab_group) {
            return g;
        }
        return crate::ab::group_of(&state.ab_group);
    }
    let g = crate::ab::random_ab_group();
    state.ab_group = format!("{g:04x}");
    // Unsaved, the group may change next time; that is all.
    let _ = state.save(dir);
    g
}

/// The `ab_group` to use when checking `[[test]]` releases: `Some(group)` if [`crate::ab::GROUP_ENV`]
/// is set or "Become Beta Tester" is enabled, otherwise `None` (the copy's `ab_group` is still
/// defined and persisted by calling [`ab_group`], just not used).
pub fn active_ab_group(dir: &Path) -> Option<u16> {
    let env_override = std::env::var(crate::ab::GROUP_ENV)
        .ok()
        .and_then(|g| crate::ab::parse_group(&g).ok());
    let group = ab_group(dir);
    if env_override.is_some() || UpdateState::load(dir).beta {
        Some(group)
    } else {
        None
    }
}

impl UpdateState {
    fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(STATE_FILE))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }
    fn save(&self, dir: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        fetch::write_atomic(&dir.join(STATE_FILE), text.as_bytes())
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            manifest_url: format!("{}/{MANIFEST_FILE}", source()),
            current_version: env!("CARGO_PKG_VERSION").into(),
            current_exe: std::env::current_exe().ok(),
            log: |l| eprintln!("{l}"),
            store: true,
            ask: |_| Decision::Update,
        }
    }
}

/// What a program prints for `--self-test` when it can run and update itself.
pub fn self_test_line(version: &str) -> String {
    format!("viper self-test ok {version}")
}

/// The `--self-test` check: everything the updater needs at start works. Returns the line to print.
pub fn self_test(version: &str) -> Result<String, String> {
    signed::parse_keys(signed::PUBLIC_KEYS_TEXT)?;
    semver::Version::parse(version).map_err(|e| format!("version {version}: {e}"))?;
    Ok(self_test_line(version))
}

/// Whether `[viper] update` in `<dir>/viper.toml` allows updates (it does when the file or the
/// setting is missing).
pub fn enabled_in(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("viper.toml")) else {
        return true;
    };
    let (cfg, _) = Config::parse(&text);
    Settings::from_config(&cfg).0.update
}

/// `<dir>/<stem>.previous.exe` for `<dir>/<stem>.exe`.
pub fn previous_path(exe: &Path) -> PathBuf {
    let stem = exe.file_stem().unwrap_or_default().to_string_lossy();
    exe.with_file_name(format!("{stem}.previous.exe"))
}

fn is_previous(exe: &Path) -> bool {
    exe.file_stem()
        .is_some_and(|s| s.to_string_lossy().to_ascii_lowercase().ends_with(".previous"))
}

/// Checks for a newer signed release and installs it into `dir` (the VIper folder, which is the
/// game folder). Errors leave the installed files as they were; the caller should report them and
/// carry on with what is installed.
pub fn check_and_apply(dir: &Path, opts: &Options) -> Result<Outcome, String> {
    if opts.current_exe.as_deref().is_some_and(is_previous) {
        (opts.log)("VIper: this is the previous version, kept after an update; it doesn't update itself");
        return Ok(Outcome::Disabled);
    }
    if std::env::var_os(NO_UPDATE_ENV).is_some() || !enabled_in(dir) {
        // Still finish an interrupted update: half-swapped files are worse than either version.
        let _lock = Lock::take(dir)?;
        return Ok(match resume(dir, opts)? {
            Some(restart) => Outcome::Updated {
                version: "(interrupted update)".into(),
                restart,
            },
            None => Outcome::Disabled,
        });
    }
    run(dir, opts, true)
}

/// Checks whether a newer signed release is available in `opts.manifest_url` without installing it.
/// Returns `Ok(Some(Offer))` when an update is available (respecting `active_ab_group` and
/// `went_back_from`), or `Ok(None)` when up to date, disabled, snoozed, or no manifest exists.
pub fn check_offer(dir: &Path, opts: &Options) -> Result<Option<Offer>, String> {
    if opts.current_exe.as_deref().is_some_and(is_previous)
        || std::env::var_os(NO_UPDATE_ENV).is_some()
        || !enabled_in(dir)
    {
        return Ok(None);
    }
    if !cfg!(windows) && !cfg!(test) {
        return Ok(None);
    }
    let state = UpdateState::load(dir);
    let now = signed::now();
    if state.snooze_until > now {
        return Ok(None);
    }
    check_offer_inner(dir, opts, &state, now)
}

/// Immediately checks for an available update (ignoring `VIPER_NO_UPDATE` and snooze), used when
/// the user explicitly toggles "Become Beta Tester" or requests an update check.
pub fn check_offer_now(dir: &Path, opts: &Options) -> Result<Option<Offer>, String> {
    if opts.current_exe.as_deref().is_some_and(is_previous) {
        return Ok(None);
    }
    if !cfg!(windows) && !cfg!(test) {
        return Ok(None);
    }
    let state = UpdateState::load(dir);
    let now = signed::now();
    check_offer_inner(dir, opts, &state, now)
}

/// Fetches and verifies the signed update manifest from `manifest_url` — and, when using the
/// default GitLab URL, also checks [`SITE_RELEASES_URL`], [`CODEBERG_RELEASES_URL`] and [`GITHUB_RELEASES_URL`] in
/// parallel for redundancy —
/// returning the newest validly signed manifest for `active_group`.
fn fetch_best_manifest(
    manifest_url: &str,
    active_group: Option<u16>,
    keys: &[ed25519_dalek::VerifyingKey],
    now: u64,
) -> Result<Option<signed::UpdateManifest>, String> {
    let default_url = format!("{RELEASES_URL}/{MANIFEST_FILE}");
    let mut urls = vec![manifest_url.to_string()];
    if manifest_url == default_url {
        urls.push(format!("{SITE_RELEASES_URL}/{MANIFEST_FILE}"));
        urls.push(format!("{CODEBERG_RELEASES_URL}/{MANIFEST_FILE}"));
        urls.push(format!("{GITHUB_RELEASES_URL}/{MANIFEST_FILE}"));
    }

    let results: Vec<Result<Option<signed::UpdateManifest>, String>> = std::thread::scope(|s| {
        let handles: Vec<_> = urls
            .iter()
            .map(|url| {
                s.spawn(move || {
                    let sig_url = format!("{url}.sig");
                    let (doc, sig) = match (fetch::get(url, MAX_DOC), fetch::get(&sig_url, 4096)) {
                        (Ok(d), Ok(s)) => (d, s),
                        (Err(e), _) | (_, Err(e)) if fetch::is_not_found(&e) => return Ok(None),
                        (Err(e), _) | (_, Err(e)) => return Err(e),
                    };
                    let m = signed::parse_update(&doc, &sig, keys, now)?;
                    if m.platform != PLATFORM {
                        return Err(format!("the update is for {}, not {PLATFORM}", m.platform));
                    }
                    Ok(Some(m))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err("manifest fetch thread panicked".into())))
            .collect()
    });

    let mut best: Option<signed::UpdateManifest> = None;
    let mut any_ok = false;
    let mut errs: Vec<String> = Vec::new();
    for res in results {
        match res {
            Ok(Some(m)) => {
                any_ok = true;
                if best
                    .as_ref()
                    .is_none_or(|cur| signed::newer_manifest(&m, cur, active_group))
                {
                    best = Some(m);
                }
            }
            Ok(None) => {
                any_ok = true;
            }
            Err(e) => errs.push(e),
        }
    }
    if best.is_some() || any_ok {
        Ok(best)
    } else if errs.is_empty() {
        Err("could not fetch update manifest".into())
    } else {
        let first = errs.remove(0);
        Err(if crate::mirror::is_blocked(&first) {
            crate::mirror::blocked_message(manifest_url, &first, &errs)
        } else {
            first
        })
    }
}

fn check_offer_inner(dir: &Path, opts: &Options, state: &UpdateState, now: u64) -> Result<Option<Offer>, String> {
    let active_group = active_ab_group(dir);
    let keys = signed::release_keys();
    let Some(m) = fetch_best_manifest(&opts.manifest_url, active_group, &keys, now)? else {
        return Ok(None);
    };
    let r = m.release_for(active_group);
    if !signed::is_newer(r.version, &opts.current_version) || r.version == state.went_back_from || m.is_bad(r.version) {
        return Ok(None);
    }
    Ok(Some(Offer {
        current: opts.current_version.clone(),
        version: r.version.into(),
        notes: r.notes.into(),
    }))
}

/// Whether the running launcher is a known-bad version (`bad` in the signed manifest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadStatus {
    /// Not listed.
    NotBad,
    /// Listed, and this newer good release is there for the copy's channel: move to it without a
    /// click (the only update that is applied without asking).
    Fix(Offer),
    /// Listed, but no newer good release exists yet: warn and carry on.
    NoFix,
}

/// [`BadStatus`] of `current` in `m`, for a copy whose `[[test]]` group is `group` (`None` when
/// Beta Tester is off). Never a downgrade, and never to another bad version.
pub fn bad_status(m: &signed::UpdateManifest, current: &str, group: Option<u16>) -> BadStatus {
    if !m.is_bad(current) {
        return BadStatus::NotBad;
    }
    let r = m.release_for(group);
    if signed::is_newer(r.version, current) && !m.is_bad(r.version) {
        BadStatus::Fix(Offer {
            current: current.to_string(),
            version: r.version.to_string(),
            notes: r.notes.to_string(),
        })
    } else {
        BadStatus::NoFix
    }
}

/// Fetches the signed manifest and tells whether the running launcher is known-bad (see
/// [`bad_status`]). Offline / no manifest: [`BadStatus::NotBad`]. Ignores snooze and
/// `went_back_from`: a known-bad version is left even if the player went back to it.
pub fn check_bad(dir: &Path, opts: &Options) -> Result<BadStatus, String> {
    if opts.current_exe.as_deref().is_some_and(is_previous) || !cfg!(windows) && !cfg!(test) {
        return Ok(BadStatus::NotBad);
    }
    let active_group = active_ab_group(dir);
    let keys = signed::release_keys();
    let Some(m) = fetch_best_manifest(&opts.manifest_url, active_group, &keys, signed::now())? else {
        return Ok(BadStatus::NotBad);
    };
    Ok(bad_status(&m, &opts.current_version, active_group))
}

/// [`check_and_apply`], even when updates are turned off or snoozed, and without asking (for an
/// explicit `update` command).
pub fn check_and_apply_forced(dir: &Path, opts: &Options) -> Result<Outcome, String> {
    run(dir, opts, false)
}

fn run(dir: &Path, opts: &Options, ask: bool) -> Result<Outcome, String> {
    // Whatever happens, programs started from here on don't check again.
    std::env::set_var(NO_UPDATE_ENV, "1");
    let log = opts.log;
    let _lock = Lock::take(dir)?;
    if let Some(restart) = resume(dir, opts)? {
        return Ok(Outcome::Updated {
            version: "(interrupted update)".into(),
            restart,
        });
    }
    if !cfg!(windows) && !cfg!(test) {
        return Err(format!("releases are published for {PLATFORM} only"));
    }
    // Always ensure `ab_group` is defined; only use it for `[[test]]` releases if beta is enabled
    // (or `VIPER_AB_TEST_GROUP` is explicitly set).
    let active_group = active_ab_group(dir);
    let mut state = UpdateState::load(dir);
    let now = signed::now();
    if ask && state.snooze_until > now {
        // Asked not to be asked: no check either. Store mods are still checked (revocations).
        if opts.store {
            if let Err(e) = store::upgrade_all(dir, log) {
                log(&format!("VIper: mod updates skipped: {e}"));
            }
        }
        return Ok(Outcome::Skipped);
    }
    log("VIper: checking for updates");
    let keys = signed::release_keys();
    let Some(m) = fetch_best_manifest(&opts.manifest_url, active_group, &keys, now)? else {
        // Neither source has a manifest yet: nothing to update to, which is not an error.
        if opts.store {
            if let Err(e) = store::upgrade_all(dir, log) {
                log(&format!("VIper: mod updates skipped: {e}"));
            }
        }
        return Ok(Outcome::UpToDate);
    };
    let r = m.release_for(active_group);
    let mut newer = signed::is_newer(r.version, &opts.current_version);
    if newer && m.is_bad(r.version) {
        log(&format!("VIper: {} is listed as a known-bad version; not installed", r.version));
        newer = false;
    }
    if newer && ask && r.version == state.went_back_from {
        log(&format!("VIper: {} is available; not offered, since you went back from it", r.version));
        newer = false;
    }
    let decision = if newer && ask {
        (opts.ask)(&Offer {
            current: opts.current_version.clone(),
            version: r.version.into(),
            notes: r.notes.into(),
        })
    } else {
        Decision::Update
    };
    if let Decision::SkipForDays(days) = decision {
        state.snooze_until = now + u64::from(days) * 86_400;
        if let Err(e) = state.save(dir) {
            log(&format!("VIper: can't remember to wait {days} days: {e}"));
        }
    }
    let outcome = if newer && decision != Decision::Update {
        log(&format!("VIper: {} is available; skipped", r.version));
        Outcome::Skipped
    } else if newer {
        let test = r.groups.map_or(String::new(), |g| {
            format!(" (a test release, for A/B test groups {})", g.join(", "))
        });
        log(&format!("VIper: updating {} -> {}{test}", opts.current_version, r.version));
        if !r.notes.is_empty() {
            log(&format!("  {}", r.notes));
        }
        let restart = install(dir, r.files, r.version, opts)?;
        if r.abi != ABI_VERSION {
            log(&format!(
                "VIper: this release links mods built for VIper ABI {}; mods built for ABI {ABI_VERSION} need updating",
                r.abi
            ));
        }
        Outcome::Updated {
            version: r.version.into(),
            restart,
        }
    } else {
        Outcome::UpToDate
    };
    // A program about to be replaced doesn't update mods: the new one will, with its own rules.
    if opts.store && !matches!(outcome, Outcome::Updated { restart: true, .. }) {
        if let Err(e) = store::upgrade_all(dir, log) {
            log(&format!("VIper: mod updates skipped: {e}"));
        }
    }
    Ok(outcome)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Which files of a release need writing.
pub fn plan<'a>(dir: &Path, files: &'a [FileEntry]) -> Vec<&'a FileEntry> {
    files
        .iter()
        .filter(|f| {
            let dest = dir.join(&f.path);
            match std::fs::read(&dest) {
                Ok(have) => !f.keep && !sha256_hex(&have).eq_ignore_ascii_case(&f.sha256),
                Err(_) => !f.optional,
            }
        })
        .collect()
}

/// Where a file is staged: next to its destination (same volume, so the swap is a rename). A
/// program keeps its `.exe` ending so it can be run for the self-test.
fn staged_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".download");
    if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        s.push(".exe");
    }
    PathBuf::from(s)
}

/// One planned swap, as kept in the journal (paths relative to the VIper folder).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Swap {
    dest: String,
    staged: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    #[serde(default)]
    swap: Vec<Swap>,
}

fn rel(dir: &Path, p: &Path) -> String {
    p.strip_prefix(dir).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// Downloads, checks, stages, tests and swaps in every file that needs writing. Returns whether the
/// running program was replaced.
fn install(dir: &Path, files: &[FileEntry], version: &str, opts: &Options) -> Result<bool, String> {
    let log = opts.log;
    let todo = plan(dir, files);
    // 3. Download everything first.
    let mut got = Vec::with_capacity(todo.len());
    // Release zips, downloaded once however many files come out of each.
    let mut zips: Vec<(String, Vec<u8>)> = Vec::new();
    for f in &todo {
        signed::check_rel_path(&f.path)?;
        let too_big = |n: u64| n > MAX_FILE;
        if too_big(f.size) || f.archive_size.is_some_and(too_big) {
            return Err(format!("{}: more than an update file may be", f.path));
        }
        let data = match (&f.member, &f.archive_sha256, f.archive_size) {
            (Some(member), Some(zsha), Some(zsize)) => {
                if !zips.iter().any(|(u, _)| *u == f.url) {
                    let name = f.url.rsplit('/').next().unwrap_or(&f.url);
                    log(&format!("  downloading {name} ({} KiB)", zsize.div_ceil(1024)));
                    zips.push((f.url.clone(), get_checked_mirrored(&f.url, version, zsize, zsha)?));
                }
                let zip = &zips.iter().find(|(u, _)| *u == f.url).expect("just added").1;
                fetch::zip_member(zip, member, f.size, &f.sha256)?
            }
            (Some(_), _, _) => return Err(format!("{}: comes from a zip with no checksum", f.path)),
            _ => {
                log(&format!("  downloading {} ({} KiB)", f.path, f.size.div_ceil(1024)));
                get_checked_mirrored(&f.url, version, f.size, &f.sha256)?
            }
        };
        got.push((dir.join(&f.path), data));
    }
    drop(zips);
    // 4. Stage.
    let mut staged = Vec::with_capacity(got.len());
    let cleanup = |staged: &[(PathBuf, PathBuf)]| {
        for (_, s) in staged {
            let _ = std::fs::remove_file(s);
        }
    };
    for (dest, data) in &got {
        let s = staged_path(dest);
        if let Err(e) = write_synced(&s, data) {
            cleanup(&staged);
            return Err(e);
        }
        #[cfg(unix)]
        if s.extension().is_some_and(|e| e == "exe") {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o755));
        }
        staged.push((dest.clone(), s));
    }
    drop(got);
    // 5. The new updater must work, and be the version the manifest says: test each of the
    // release's programs as it will be after the update (staged if it changes, else the installed
    // one). A program left unchanged that reports another version would make every later start
    // offer this release again.
    let exe = opts.current_exe.as_deref();
    for f in files {
        let dest = dir.join(&f.path);
        let name = dest.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        let running = exe.is_some_and(|e| same_file(&dest, e));
        if !(running || SELF_TESTED.contains(&name.as_str())) {
            continue;
        }
        let after = staged
            .iter()
            .find(|(d, _)| *d == dest)
            .map(|(_, s)| s.clone())
            .unwrap_or(dest.clone());
        if !after.exists() {
            continue; // an optional program the player removed
        }
        if let Err(e) = run_self_test(&after, version) {
            cleanup(&staged);
            return Err(format!(
                "the release's {} failed its self-test, so nothing was installed: {e}",
                f.path
            ));
        }
    }
    // 6. Journal, then swap.
    let journal = Journal {
        swap: staged
            .iter()
            .map(|(d, s)| Swap {
                dest: rel(dir, d),
                staged: rel(dir, s),
            })
            .collect(),
    };
    let text = toml::to_string(&journal).map_err(|e| e.to_string())?;
    write_synced(&dir.join(JOURNAL_FILE), text.as_bytes()).inspect_err(|_| cleanup(&staged))?;
    let restart = swap_all(dir, &journal, exe)?;
    let _ = std::fs::remove_file(dir.join(JOURNAL_FILE));
    Ok(restart)
}

/// Completes an interrupted update. `None`: there was none. `Some(restart)`: done.
fn resume(dir: &Path, opts: &Options) -> Result<Option<bool>, String> {
    let path = dir.join(JOURNAL_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let journal: Journal = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    for s in &journal.swap {
        signed::check_rel_path(&s.dest)?;
        signed::check_rel_path(&s.staged)?;
    }
    (opts.log)("VIper: finishing an interrupted update");
    let restart = swap_all(dir, &journal, opts.current_exe.as_deref())?;
    let _ = std::fs::remove_file(&path);
    Ok(Some(restart))
}

/// Swaps every staged file into place; a swap already done (staged file gone) is skipped, so this
/// can run again after an interruption. Returns whether the running program was replaced.
fn swap_all(dir: &Path, journal: &Journal, exe: Option<&Path>) -> Result<bool, String> {
    let mut restart = false;
    for s in &journal.swap {
        let (dest, staged) = (dir.join(&s.dest), dir.join(&s.staged));
        if !staged.exists() {
            continue;
        }
        let is_program = dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && dest.exists();
        let running = exe.is_some_and(|e| same_file(&dest, e));
        if running || is_program {
            // Keep the program being replaced as `<name>.previous.exe` (and rename the running one
            // aside: Windows lets a running program be renamed, not overwritten).
            let prev = previous_path(&dest);
            let _ = std::fs::remove_file(&prev);
            rename_retry(&dest, &prev)?;
            if let Err(e) = rename_retry(&staged, &dest) {
                let _ = rename_retry(&prev, &dest);
                return Err(e);
            }
            restart |= running;
        } else {
            rename_retry(&staged, &dest)?;
        }
    }
    Ok(restart)
}

/// A rename, retried for a few seconds: virus scanners briefly lock files that were just written.
fn rename_retry(from: &Path, to: &Path) -> Result<(), String> {
    let mut wait = Duration::from_millis(100);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if Instant::now() >= deadline => {
                return Err(format!("cannot move {} to {}: {e}", from.display(), to.display()));
            }
            Err(_) => {
                std::thread::sleep(wait);
                wait = (wait * 2).min(Duration::from_secs(2));
            }
        }
    }
}

/// Writes a file and flushes it to disk, so a power cut can't leave a journal pointing at half a
/// file.
fn write_synced(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| fetch::format_io_error("cannot create", parent, &e))?;
    }
    let mut f = std::fs::File::create(path).map_err(|e| fetch::format_io_error("cannot write", path, &e))?;
    f.write_all(data)
        .and_then(|()| f.sync_all())
        .map_err(|e| fetch::format_io_error("cannot write", path, &e))
}

/// Runs `exe --self-test` and checks it reports `version`.
fn run_self_test(exe: &Path, version: &str) -> Result<(), String> {
    let (ok, out) = self_test_answer(exe)?;
    let want = self_test_line(version);
    if !ok || !out.lines().any(|l| l.trim() == want) {
        return Err(format!("it answered {:?}, expected {want:?}", out.trim()));
    }
    Ok(())
}

/// The version a program reports for `--self-test` (which also shows it can start).
pub fn version_of(exe: &Path) -> Result<String, String> {
    let (ok, out) = self_test_answer(exe)?;
    let prefix = self_test_line("");
    match out.lines().find_map(|l| l.trim().strip_prefix(prefix.trim_end())) {
        Some(v) if ok && semver::Version::parse(v.trim()).is_ok() => Ok(v.trim().to_string()),
        _ => Err(format!("it answered {:?} to {SELF_TEST_ARG}", out.trim())),
    }
}

/// What `<exe> --self-test` prints, and whether it succeeded.
fn self_test_answer(exe: &Path) -> Result<(bool, String), String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .arg(SELF_TEST_ARG)
        .env(NO_UPDATE_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start it: {e}"))?;
    let deadline = Instant::now() + SELF_TEST_TIMEOUT;
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("it did not finish".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut out = String::new();
    if let Some(mut o) = child.stdout.take() {
        use std::io::Read;
        let _ = o.read_to_string(&mut out);
    }
    Ok((status.success(), out))
}

/// The program the last update replaced (`<name>.previous.exe` next to `exe`) and its version,
/// when it is there and starts.
pub fn previous_version(exe: &Path) -> Option<(PathBuf, String)> {
    let prev = previous_path(exe);
    if !prev.is_file() || is_previous(exe) {
        return None;
    }
    version_of(&prev).ok().map(|v| (prev, v))
}

/// Goes back to the program the last update replaced, the player's choice: `exe` (running
/// `version`) and its `<name>.previous.exe` swap places, so the player can switch again the same
/// way, and `version` is not offered again as an update (a newer release is). Returns the version
/// now installed as `exe`; start it to use it.
pub fn roll_back(dir: &Path, exe: &Path, version: &str) -> Result<String, String> {
    if is_previous(exe) {
        return Err("this is already the kept earlier version; start the main program to switch".into());
    }
    let prev = previous_path(exe);
    if !prev.is_file() {
        return Err("no earlier version is kept (there is one after VIper has updated itself)".into());
    }
    let other = version_of(&prev).map_err(|e| format!("the kept version ({}) does not start: {e}", prev.display()))?;
    if other == version {
        return Err(format!("the kept version is {version} too: nothing to switch to"));
    }
    let _lock = Lock::take(dir)?;
    let stem = exe.file_stem().unwrap_or_default().to_string_lossy();
    let aside = exe.with_file_name(format!("{stem}.switching.exe"));
    let _ = std::fs::remove_file(&aside);
    // A running program can be renamed (not overwritten): move it aside, the kept one in.
    rename_retry(exe, &aside)?;
    if let Err(e) = rename_retry(&prev, exe) {
        let _ = rename_retry(&aside, exe);
        return Err(e);
    }
    rename_retry(&aside, &prev).map_err(|e| format!("switched to {other}, but {version} stays as {}: {e}", aside.display()))?;
    let mut state = UpdateState::load(dir);
    state.went_back_from = version.to_string();
    // Unsaved, the version left is offered again next time; the switch itself is done.
    let _ = state.save(dir);
    Ok(other)
}

/// The update lock: one file, created exclusively, removed when dropped.
struct Lock(PathBuf);

impl Lock {
    fn take(dir: &Path) -> Result<Self, String> {
        let p = dir.join(LOCK_FILE);
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(_) => return Ok(Self(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let age = std::fs::metadata(&p)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| SystemTime::now().duration_since(t).ok())
                        .unwrap_or_default();
                    if age < STALE_LOCK {
                        return Err("another VIper is updating right now; try again in a moment".into());
                    }
                    let _ = std::fs::remove_file(&p);
                }
                Err(e) => return Err(format!("cannot create {}: {e}", p.display())),
            }
        }
        Err(format!("cannot take the update lock {}", p.display()))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad_manifest(main: &str, tests: &[&str], bad: &[&str]) -> signed::UpdateManifest {
        signed::UpdateManifest {
            kind: "viper-update".into(),
            format: 1,
            expires: u64::MAX,
            issued: 0,
            version: main.into(),
            platform: PLATFORM.into(),
            abi: ABI_VERSION,
            notes: String::new(),
            bad: bad.iter().map(|s| s.to_string()).collect(),
            files: Vec::new(),
            tests: tests
                .iter()
                .map(|v| signed::TestRelease { groups: vec!["0000-ffff".into()], version: v.to_string(), abi: ABI_VERSION, notes: String::new(), files: Vec::new() })
                .collect(),
        }
    }

    #[test]
    fn a_known_bad_version_moves_to_a_newer_good_one() {
        // Beta channel: beta.3 is bad, beta.5 is good and newer: forced update.
        let m = bad_manifest("0.2.25", &["0.2.26-beta.5"], &["0.2.26-beta.3"]);
        assert!(matches!(bad_status(&m, "0.2.26-beta.3", Some(0x1234)), BadStatus::Fix(ref o) if o.version == "0.2.26-beta.5"));
        // Not listed: no change.
        assert_eq!(bad_status(&m, "0.2.26-beta.4", Some(0x1234)), BadStatus::NotBad);
        assert_eq!(bad_status(&m, "0.2.25", None), BadStatus::NotBad);
    }

    #[test]
    fn a_known_bad_version_without_a_good_newer_one_only_warns() {
        // Nothing newer for the copy's channel (stable copy, beta off): warning only, no downgrade.
        let m = bad_manifest("0.2.25", &["0.2.26-beta.5"], &["0.2.26-beta.3"]);
        assert_eq!(bad_status(&m, "0.2.26-beta.3", None), BadStatus::NoFix);
        // The newer release is itself bad: not applied.
        let m = bad_manifest("0.2.25", &["0.2.26-beta.4"], &["0.2.26-beta.3", "0.2.26-beta.4"]);
        assert_eq!(bad_status(&m, "0.2.26-beta.3", Some(0x1234)), BadStatus::NoFix);
        // And a bad release is never chosen as the one to offer.
        assert_eq!(m.release_for(Some(0x1234)).version, "0.2.25");
    }


    #[test]
    fn favorite_mods_persist_cleaned_and_keep_runtimes_last() {
        let dir = std::env::temp_dir().join(format!("viper-update-favs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        add_runtime(&dir, "My LARP", RuntimeKind::Custom { command: "larp.exe run".into() }).unwrap();
        set_favorite_mods(&dir, &["a".into(), " ".into(), "b".into(), "a".into()]).unwrap();
        assert_eq!(favorite_mods(&dir), vec!["a".to_string(), "b".to_string()]);
        // The state file still parses with the runtimes table after the favorites array.
        assert_eq!(saved_runtimes(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn entry(path: &str, data: &[u8], keep: bool, optional: bool) -> FileEntry {
        FileEntry {
            path: path.into(),
            url: format!("https://example.invalid/{path}"),
            sha256: sha256_hex(data),
            size: data.len() as u64,
            keep,
            optional,
            member: None,
            archive_sha256: None,
            archive_size: None,
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("viper-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("mods")).unwrap();
        d
    }

    #[test]
    fn plan_skips_current_kept_and_removed_files() {
        let d = tmp("plan");
        std::fs::write(d.join("same.exe"), b"v2").unwrap();
        std::fs::write(d.join("stale.exe"), b"v1").unwrap();
        std::fs::write(d.join("viper.toml"), b"mine").unwrap();
        let files = [
            entry("same.exe", b"v2", false, false),
            entry("stale.exe", b"v2", false, false),
            entry("new.txt", b"v2", false, false),
            entry("viper.toml", b"theirs", true, false),
            entry("mods/deleted.dll", b"v2", false, true),
        ];
        let todo: Vec<_> = plan(&d, &files).iter().map(|f| f.path.as_str()).collect();
        assert_eq!(todo, ["stale.exe", "new.txt"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn setting_turns_updates_off() {
        let d = tmp("setting");
        assert!(enabled_in(&d));
        std::fs::write(d.join("viper.toml"), "[viper]\nupdate = false\n").unwrap();
        assert!(!enabled_in(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn interrupted_swaps_are_completed_and_programs_kept() {
        let d = tmp("resume");
        std::fs::write(d.join("viper.exe"), b"old program").unwrap();
        std::fs::write(d.join("README.txt"), b"new readme").unwrap(); // already swapped
        std::fs::write(staged_path(&d.join("viper.exe")), b"new program").unwrap();
        std::fs::write(staged_path(&d.join("mods/a.dll")), b"new mod").unwrap();
        let journal = Journal {
            swap: ["README.txt", "viper.exe", "mods/a.dll"]
                .iter()
                .map(|p| Swap {
                    dest: p.to_string(),
                    staged: rel(&d, &staged_path(&d.join(p))),
                })
                .collect(),
        };
        std::fs::write(d.join(JOURNAL_FILE), toml::to_string(&journal).unwrap()).unwrap();
        let opts = Options {
            current_exe: None,
            log: |_| {},
            ..Options::default()
        };
        assert_eq!(resume(&d, &opts).unwrap(), Some(false));
        assert_eq!(std::fs::read(d.join("viper.exe")).unwrap(), b"new program");
        assert_eq!(std::fs::read(d.join("viper.previous.exe")).unwrap(), b"old program");
        assert_eq!(std::fs::read(d.join("mods/a.dll")).unwrap(), b"new mod");
        assert_eq!(std::fs::read(d.join("README.txt")).unwrap(), b"new readme");
        assert!(!d.join(JOURNAL_FILE).exists());
        assert_eq!(resume(&d, &opts).unwrap(), None, "done once");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_journal_cannot_point_outside() {
        let d = tmp("journal-escape");
        std::fs::write(d.join(JOURNAL_FILE), "[[swap]]\ndest = \"../evil\"\nstaged = \"x\"\n").unwrap();
        let opts = Options {
            current_exe: None,
            log: |_| {},
            ..Options::default()
        };
        assert!(resume(&d, &opts).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn one_updater_at_a_time() {
        let d = tmp("lock");
        let a = Lock::take(&d).unwrap();
        assert!(Lock::take(&d).is_err());
        drop(a);
        assert!(Lock::take(&d).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_previous_program_does_not_update() {
        let opts = Options {
            current_exe: Some(PathBuf::from("viper.previous.exe")),
            log: |_| {},
            ..Options::default()
        };
        assert_eq!(check_and_apply(Path::new("."), &opts).unwrap(), Outcome::Disabled);
        assert_eq!(previous_path(Path::new("x/viper.exe")), PathBuf::from("x/viper.previous.exe"));
    }

    /// The whole path against a real http(s) server, with a manifest signed by the release key:
    /// `VIPER_E2E_DIR` is a VIper folder whose `viper.exe` gets replaced, `VIPER_E2E_URL` the
    /// manifest (`CURL_CA_BUNDLE` can name the server's certificate). `VIPER_E2E_EXPECT` is `ok` or
    /// `refused`.
    #[test]
    #[ignore]
    fn end_to_end() {
        let dir = PathBuf::from(std::env::var("VIPER_E2E_DIR").unwrap());
        let opts = Options {
            manifest_url: std::env::var("VIPER_E2E_URL").unwrap(),
            current_version: "0.0.1".into(),
            current_exe: Some(dir.join("viper.exe")),
            log: |l| eprintln!("{l}"),
            store: false,
            ask: |_| Decision::Update,
        };
        let r = check_and_apply_forced(&dir, &opts);
        eprintln!("{r:?}");
        match std::env::var("VIPER_E2E_EXPECT").unwrap().as_str() {
            "ok" => assert!(matches!(r, Ok(Outcome::Updated { restart: true, .. }))),
            _ => assert!(r.is_err()),
        }
        assert!(!dir.join(JOURNAL_FILE).exists() && !dir.join(LOCK_FILE).exists());
    }

    #[test]
    fn snooze_is_remembered() {
        let d = tmp("snooze");
        assert_eq!(UpdateState::load(&d).snooze_until, 0);
        UpdateState {
            snooze_until: 42,
            ..Default::default()
        }
        .save(&d)
        .unwrap();
        assert_eq!(UpdateState::load(&d).snooze_until, 42);
        std::fs::write(d.join(STATE_FILE), "garbage = [").unwrap();
        assert_eq!(UpdateState::load(&d).snooze_until, 0, "a broken file just means: ask");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_ab_test_group_is_fixed() {
        let d = tmp("ab");
        let g = ab_group(&d);
        assert_eq!(ab_group(&d), g);
        if crate::ab::system_ab_group().is_none() {
            let stored = UpdateState::load(&d).ab_group;
            assert_eq!(stored, format!("{g:04x}"), "the fallback ab_group is kept");
            UpdateState {
                snooze_until: 9,
                ab_group: stored.clone(),
                ..Default::default()
            }
            .save(&d)
            .unwrap();
            assert_eq!(UpdateState::load(&d).ab_group, stored);
        }
        // Beta off: ab_group is still defined, but active_ab_group is None.
        assert!(!is_beta_tester(&d));
        assert_eq!(active_ab_group(&d), None);
        // Beta on: same ab_group is now active for [[test]] updates.
        set_beta_tester(&d, true).unwrap();
        assert!(is_beta_tester(&d));
        assert_eq!(ab_group(&d), g);
        assert_eq!(active_ab_group(&d), Some(g));
        // Beta off again: ab_group stays the same, active_ab_group returns to None.
        set_beta_tester(&d, false).unwrap();
        assert!(!is_beta_tester(&d));
        assert_eq!(ab_group(&d), g);
        assert_eq!(active_ab_group(&d), None);

        // Saved runtimes (VIctory & custom) persist and select cleanly.
        assert_eq!(selected_runtime(&d), None);
        let v = add_runtime(
            &d,
            "VIctory Dev",
            RuntimeKind::Victory {
                path: r"C:\Tools\victory.exe".into(),
            },
        )
        .unwrap();
        assert_eq!(selected_runtime(&d), Some(v.clone()));
        let c = add_runtime(
            &d,
            "Custom Emu",
            RuntimeKind::Custom {
                command: r#"emu.exe --run "{exe}""#.into(),
            },
        )
        .unwrap();
        assert_eq!(selected_runtime(&d), Some(c.clone()));
        assert_eq!(saved_runtimes(&d).len(), 2);
        select_runtime(&d, None).unwrap();
        assert_eq!(selected_runtime(&d), None);
        select_runtime(&d, Some(&v.id)).unwrap();
        assert_eq!(selected_runtime(&d), Some(v.clone()));

        // Removing an unselected runtime keeps the current selection intact.
        assert_eq!(remove_runtime(&d, &c.id).unwrap(), c);
        assert_eq!(saved_runtimes(&d).len(), 1);
        assert_eq!(selected_runtime(&d), Some(v.clone()));

        // Removing the currently selected runtime resets selection back to Auto (None).
        assert_eq!(remove_runtime(&d, &v.id).unwrap(), v);
        assert!(saved_runtimes(&d).is_empty());
        assert_eq!(selected_runtime(&d), None);
        assert_eq!(selected_runtime_id(&d), None);

        // Removing a non-existent runtime returns an error.
        assert!(remove_runtime(&d, &v.id).is_err());

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A stand-in program answering `--self-test` as VIper `version` would.
    #[cfg(unix)]
    fn fake_program(path: &Path, version: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\necho '{}'\n", self_test_line(version))).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_player_can_go_back_and_forth() {
        let d = tmp("rollback");
        let (exe, prev) = (d.join("viper.exe"), d.join("viper.previous.exe"));
        fake_program(&exe, "0.1.5");
        assert_eq!(previous_version(&exe), None, "nothing kept yet");
        assert!(roll_back(&d, &exe, "0.1.5").is_err());

        fake_program(&prev, "0.1.5");
        assert!(roll_back(&d, &exe, "0.1.5").is_err(), "the same version is no switch");
        fake_program(&prev, "0.1.4");
        assert_eq!(version_of(&exe).unwrap(), "0.1.5");
        assert_eq!(previous_version(&exe), Some((prev.clone(), "0.1.4".to_string())));
        assert_eq!(roll_back(&d, &exe, "0.1.5").unwrap(), "0.1.4");
        assert_eq!(version_of(&exe).unwrap(), "0.1.4");
        assert_eq!(version_of(&prev).unwrap(), "0.1.5", "the version left is kept, to switch back");
        assert_eq!(UpdateState::load(&d).went_back_from, "0.1.5", "and not offered again");
        assert!(!d.join("viper.switching.exe").exists() && !d.join(LOCK_FILE).exists());

        // The same way forward again.
        assert_eq!(roll_back(&d, &exe, "0.1.4").unwrap(), "0.1.5");
        assert_eq!(version_of(&exe).unwrap(), "0.1.5");
        // The kept program itself doesn't switch.
        assert!(roll_back(&d, &prev, "0.1.4").is_err());
        assert_eq!(previous_version(&prev), None);

        // A kept program that doesn't start is not switched to.
        std::fs::write(&prev, "not a program").unwrap();
        assert!(previous_version(&exe).is_none());
        assert!(roll_back(&d, &exe, "0.1.5").is_err());
        assert_eq!(version_of(&exe).unwrap(), "0.1.5", "nothing moved");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_snoozed_check_skips_without_asking() {
        let d = tmp("snoozed");
        UpdateState {
            snooze_until: i64::MAX as u64,
            ..Default::default()
        }
        .save(&d)
        .unwrap();
        let opts = Options {
            manifest_url: "https://example.invalid/never-fetched".into(),
            current_exe: None,
            log: |_| {},
            store: false,
            ask: |_| panic!("asked while snoozed"),
            ..Options::default()
        };
        assert_eq!(run(&d, &opts, true).unwrap(), Outcome::Skipped);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_store_index_has_mirrors() {
        if std::env::var_os(SOURCE_ENV).is_some() {
            return;
        }
        let urls = store_index_urls();
        assert_eq!(urls[0], format!("{SITE_RELEASES_URL}/store-v1.toml"));
        assert_eq!(urls[1], format!("{RELEASES_URL}/store-v1.toml"));
        assert_eq!(urls.len(), 4);
        assert!(urls.iter().all(|u| u.ends_with("/store-v1.toml")));
    }

    #[test]
    fn self_test_line_matches() {
        assert_eq!(self_test("1.2.3").unwrap(), self_test_line("1.2.3"));
        assert!(self_test("junk").is_err());
    }

    #[test]
    fn selects_and_validates_pinned_victory_release() {
        let d = tmp("victory-release-select");
        assert_eq!(parse_victory_release_id("victory-release:v2026.11.28.03"), Some("v2026.11.28.03"));
        assert_eq!(parse_victory_release_id("victory-release:"), None);
        assert_eq!(parse_victory_release_id("victory-release:../bad"), None);
        assert_eq!(parse_victory_release_id("other-runtime"), None);

        select_runtime(&d, Some("victory-release:v2026.11.28.03")).unwrap();
        assert_eq!(selected_runtime_id(&d).as_deref(), Some("victory-release:v2026.11.28.03"));
        assert_eq!(selected_victory_release(&d).as_deref(), Some("v2026.11.28.03"));
        assert!(selected_runtime(&d).is_none());

        assert!(select_runtime(&d, Some("victory-release:../evil")).is_err());
        assert!(select_runtime(&d, Some("nonexistent-custom")).is_err());

        select_runtime(&d, None).unwrap();
        assert_eq!(selected_runtime_id(&d), None);
        assert_eq!(selected_victory_release(&d), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn custom_runtime_settings_persist_and_parse() {
        let d = tmp("custom-runtime-settings");
        assert_eq!(custom_env_vars(&d), "");
        assert_eq!(custom_launch_args(&d), "");

        let env_text = "\n# comment line\nVICTORY_LOG=info\n  DARNER_FOO = \"bar baz\"  \nBAD LINE\n=empty_key\nLARP_DIR='C:\\Games\\GTA 6'\n";
        let args_text = "--fps 60 --profile \"C:\\My Profiles\\fast.toml\" --tag='hello world' --escaped=\"a\\\"b\"";

        set_custom_env_vars(&d, env_text).unwrap();
        set_custom_launch_args(&d, args_text).unwrap();

        assert_eq!(custom_env_vars(&d), env_text);
        assert_eq!(custom_launch_args(&d), args_text);

        assert_eq!(
            parse_custom_env_vars(&custom_env_vars(&d)),
            vec![
                ("VICTORY_LOG".into(), "info".into()),
                ("DARNER_FOO".into(), "bar baz".into()),
                ("LARP_DIR".into(), "C:\\Games\\GTA 6".into()),
            ]
        );
        assert_eq!(
            parse_custom_launch_args(&custom_launch_args(&d)),
            vec![
                "--fps",
                "60",
                "--profile",
                "C:\\My Profiles\\fast.toml",
                "--tag=hello world",
                "--escaped=a\"b",
            ]
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn share_saves_defaults_true_and_persists() {
        let d = tmp("share-saves");
        assert!(share_saves(&d), "share_saves should default to true");

        set_share_saves(&d, false).unwrap();
        assert!(!share_saves(&d), "share_saves=false should persist");

        set_share_saves(&d, true).unwrap();
        assert!(share_saves(&d), "share_saves=true should persist");

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn upload_logs_is_independent_from_beta_and_preserves_legacy_beta_opt_in() {
        let d = tmp("upload-logs-toggle");
        // Fresh install: both off.
        assert!(!is_beta_tester(&d));
        assert!(!upload_logs(&d));

        // Turning on Beta Tester does NOT silently turn on log uploads.
        set_beta_tester(&d, true).unwrap();
        assert!(is_beta_tester(&d));
        assert!(!upload_logs(&d));

        // Turning on log uploads independently works whether beta is on or off.
        set_upload_logs(&d, true).unwrap();
        assert!(upload_logs(&d));
        set_beta_tester(&d, false).unwrap();
        assert!(!is_beta_tester(&d));
        assert!(upload_logs(&d), "disabling beta must keep explicit upload_logs=true");

        // Pre-0.3.9 state file with `beta = true` and no `upload_logs` key inherits true,
        // and can then be toggled off while staying a Beta Tester.
        let legacy = tmp("upload-logs-legacy");
        std::fs::write(legacy.join(STATE_FILE), "beta = true\n").unwrap();
        assert!(is_beta_tester(&legacy));
        assert!(upload_logs(&legacy));
        set_upload_logs(&legacy, false).unwrap();
        assert!(is_beta_tester(&legacy));
        assert!(!upload_logs(&legacy));

        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&legacy).unwrap();
    }

    #[test]
    fn overlay_hotkey_normalizes_and_persists() {
        assert_eq!(normalize_overlay_hotkey("f10").unwrap(), "F10");
        assert_eq!(normalize_overlay_hotkey("ctrl+shift+o").unwrap(), "Ctrl+Shift+O");
        assert_eq!(normalize_overlay_hotkey("none").unwrap(), "none");
        assert_eq!(normalize_overlay_hotkey("").unwrap(), "none");
        assert!(normalize_overlay_hotkey("F1").is_err(), "F1 is reserved");
        assert!(normalize_overlay_hotkey("NotAKey").is_err());

        let d = tmp("overlay-hotkey");
        let mut s = UpdateState::load(&d);
        assert_eq!(s.overlay_hotkey, None);
        s.overlay_hotkey = Some(normalize_overlay_hotkey("F9").unwrap());
        s.save(&d).unwrap();
        assert_eq!(UpdateState::load(&d).overlay_hotkey.as_deref(), Some("F9"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn reserved_keys_default_toggle_and_reset() {
        let d = tmp("reserved-keys");
        // Missing file defaults to ["F1"].
        assert_eq!(reserved_keys_in(&d), vec!["F1".to_string()]);
        assert_eq!(
            reserved_chords_in(&d),
            vec![viper_rt::keys::Chord::new(viper_rt::keys::Key::F1)]
        );

        // Toggle F2 on.
        let (k, now_res, list) = toggle_reserved_key_in(&d, "f2").unwrap();
        assert_eq!(k, "F2");
        assert!(now_res);
        assert_eq!(list, vec!["F1".to_string(), "F2".to_string()]);
        assert_eq!(reserved_keys_in(&d), vec!["F1".to_string(), "F2".to_string()]);

        // Toggle F1 off -> F1 is now un-reserved and overlay hotkey accepts F1!
        let (k, now_res, list) = toggle_reserved_key_in(&d, "F1").unwrap();
        assert_eq!(k, "F1");
        assert!(!now_res);
        assert_eq!(list, vec!["F2".to_string()]);
        assert_eq!(
            normalize_overlay_hotkey_with_reserved("F1", &reserved_chords_in(&d)).unwrap(),
            "F1"
        );
        assert!(normalize_overlay_hotkey_with_reserved("F2", &reserved_chords_in(&d)).is_err());

        // Toggle F2 off -> empty file persists empty list (does NOT revert to F1).
        let (_, now_res, list) = toggle_reserved_key_in(&d, "F2").unwrap();
        assert!(!now_res);
        assert!(list.is_empty());
        assert!(reserved_keys_in(&d).is_empty());

        // Reset restores ["F1"].
        assert_eq!(reset_reserved_keys_in(&d).unwrap(), vec!["F1".to_string()]);
        assert_eq!(reserved_keys_in(&d), vec!["F1".to_string()]);

        std::fs::remove_dir_all(&d).unwrap();
    }
}
