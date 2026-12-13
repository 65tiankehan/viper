//! Unified save folder discovery, import, and safe backup-before-import across runtimes.
//!
//! Every runtime keeps the game's saves in VIper's folder, `%LOCALAPPDATA%\VIper\data`, however
//! the game is started: the install pass puts it into `VICTORY_DATA_DIR`, `DARNER_DATA_DIR` and
//! `LARP_DATA_DIR` in the user's environment (`viper_patch::loader::set_data_vars`), and
//! `viper.exe` gives it to the runtimes it starts. [`import_all`] brings the saves from every other
//! place they can be (`viper_patch::loader::save_sources`) into it, slot by slot, the later save
//! winning, at install, at every launcher start and before a game starts.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use viper_patch::update::{RuntimeEntry, RuntimeKind};

use crate::runtime::{ManagedRuntime, RuntimeSelection};

/// A detected save directory on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedSaveSource {
    pub label: String,
    pub path: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub modified_epoch: u64,
    pub is_active: bool,
}

/// Result of importing saves from one folder into another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    pub files_copied: usize,
    pub backup_path: Option<PathBuf>,
}

fn local_app_data() -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(local));
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(home).join(".local").join("share"));
        }
    }
    None
}

/// The unified save directory shared across all runtimes (`%LOCALAPPDATA%\VIper\data` on Windows,
/// or `$HOME/.local/share/VIper/data` on non-Windows).
pub fn shared_saves_dir() -> Option<PathBuf> {
    shared_saves_dir_in(local_app_data().as_deref())
}

fn shared_saves_dir_in(local_app: Option<&Path>) -> Option<PathBuf> {
    local_app.map(|base| base.join("VIper").join("data"))
}

fn backups_root_in(local_app: Option<&Path>) -> PathBuf {
    local_app
        .map(|base| base.join("VIper").join("save-backups"))
        .unwrap_or_else(|| std::env::temp_dir().join("VIper").join("save-backups"))
}

/// Extracts the executable path from a saved `RuntimeEntry`.
fn runtime_entry_exe(entry: &RuntimeEntry) -> Option<PathBuf> {
    match &entry.kind {
        RuntimeKind::Victory { path } => {
            let p = path.trim();
            (!p.is_empty()).then(|| PathBuf::from(p))
        }
        RuntimeKind::Custom { command } => {
            let trimmed = command.trim();
            let token = if let Some(rest) = trimmed.strip_prefix('"') {
                rest.split('"').next().unwrap_or("")
            } else {
                trimmed.split_whitespace().next().unwrap_or("")
            };
            (!token.is_empty()).then(|| PathBuf::from(token))
        }
    }
}

/// Matches `main.rs`: LARP's `bin/launch.ps1` stores `data/` under the parent of `bin/`.
fn larp_root_from_exe(exe: &Path) -> PathBuf {
    let rt_dir = exe.parent().unwrap_or(exe);
    rt_dir.parent().unwrap_or(rt_dir).to_path_buf()
}

fn is_larp_exe(exe: &Path) -> bool {
    exe.file_name()
        .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("larp"))
}

fn is_darner_exe(exe: &Path) -> bool {
    exe.file_name()
        .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("darner"))
}

/// Returns the active save directory given the current `share_saves` toggle and selected runtime.
pub fn active_saves_dir(
    share_saves: bool,
    selected_runtime: Option<&str>,
    saved_runtimes: &[RuntimeEntry],
    game_dir: Option<&Path>,
    program_dir: &Path,
) -> Option<PathBuf> {
    active_saves_dir_in(
        local_app_data().as_deref(),
        share_saves,
        selected_runtime,
        saved_runtimes,
        game_dir,
        program_dir,
    )
}

fn active_saves_dir_in(
    local_app: Option<&Path>,
    share_saves: bool,
    selected_runtime: Option<&str>,
    saved_runtimes: &[RuntimeEntry],
    game_dir: Option<&Path>,
    program_dir: &Path,
) -> Option<PathBuf> {
    if share_saves {
        return shared_saves_dir_in(local_app);
    }

    match RuntimeSelection::parse(selected_runtime) {
        RuntimeSelection::Managed { runtime, .. } => match runtime {
            ManagedRuntime::Darner => local_app.map(|b| b.join("darner").join("data")),
            ManagedRuntime::Larp | ManagedRuntime::LarpAmd => {
                let exe = runtime.exe_path(program_dir);
                let prog_data = larp_root_from_exe(&exe).join("data");
                if !prog_data.is_dir() {
                    if let Some(gd) = game_dir {
                        let sub = if runtime == ManagedRuntime::LarpAmd {
                            "larp-amd"
                        } else {
                            "larp"
                        };
                        let gd_direct = gd.join("runtimes").join(sub).join("data");
                        if gd_direct.is_dir() {
                            return Some(gd_direct);
                        }
                    }
                }
                Some(prog_data)
            }
            // Each runtime's own default (its `config` command, 2026-12-12): ReVIctory keeps
            // `%LOCALAPPDATA%\revictory\data`, FoxHound `foxhound\data`, the VIctory builds
            // `victory\data`.
            ManagedRuntime::ReVictory => local_app.map(|b| b.join("revictory").join("data")),
            ManagedRuntime::FoxHound => local_app.map(|b| b.join("foxhound").join("data")),
            ManagedRuntime::VictoryNvidia | ManagedRuntime::VictoryXmem => {
                local_app.map(|b| b.join("victory").join("data"))
            }
        },
        RuntimeSelection::Saved(id) => {
            if let Some(entry) = saved_runtimes.iter().find(|r| r.id == id) {
                if let Some(exe) = runtime_entry_exe(entry) {
                    if is_larp_exe(&exe) {
                        return Some(larp_root_from_exe(&exe).join("data"));
                    }
                    if is_darner_exe(&exe) {
                        return local_app.map(|b| b.join("darner").join("data"));
                    }
                }
            }
            local_app.map(|b| b.join("victory").join("data"))
        }
        RuntimeSelection::Auto => local_app.map(|b| b.join("victory").join("data")),
    }
}

/// Recursively counts files, sums bytes, and finds the newest modification timestamp in `dir`.
fn dir_stats(dir: &Path) -> (usize, u64, u64) {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut newest = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                files += 1;
                bytes = bytes.saturating_add(meta.len());
                if let Ok(m) = meta.modified() {
                    if let Ok(dur) = m.duration_since(UNIX_EPOCH) {
                        newest = newest.max(dur.as_secs());
                    }
                }
            }
        }
    }
    (files, bytes, newest)
}

fn canonical_key(path: &Path) -> PathBuf {
    let p = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        PathBuf::from(p.to_string_lossy().to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        p
    }
}

fn push_larp_sub_candidates(
    out: &mut Vec<(String, PathBuf)>,
    base: &Path,
    subdir: &str,
    label_prefix: &str,
) {
    let root = base.join("runtimes").join(subdir);
    if !root.is_dir() {
        return;
    }
    let direct = root.join("data");
    if direct.is_dir() {
        out.push((label_prefix.to_string(), direct));
    }
    if let Ok(entries) = std::fs::read_dir(&root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let data = p.join("data");
                if data.is_dir() {
                    let sub_name = entry.file_name().to_string_lossy().into_owned();
                    out.push((format!("{label_prefix} ({sub_name})"), data));
                }
            }
        }
    }
}

/// Scans known VIctory, Darner, LARP, and saved custom runtime save locations.
///
/// Deduplicates canonicalized paths and includes any existing directory with at least one file
/// (empty directories are omitted unless they are the currently active save folder).
pub fn scan_save_sources(
    active: Option<&Path>,
    saved_runtimes: &[RuntimeEntry],
    game_dir: Option<&Path>,
    program_dir: &Path,
) -> Vec<DetectedSaveSource> {
    scan_save_sources_in(
        local_app_data().as_deref(),
        active,
        saved_runtimes,
        game_dir,
        program_dir,
        &loader_sources(program_dir),
    )
}

/// The places `viper_patch::loader::save_sources` knows (each runtime's own folder, the folders
/// beside the runtimes VIper knows of, a player's own data variable, LARP packages).
fn loader_sources(program_dir: &Path) -> Vec<(String, PathBuf)> {
    match viper_patch::loader::home() {
        Some(home) => viper_patch::loader::save_sources(program_dir, &home, &viper_patch::loader::Folders::here()),
        None => Vec::new(),
    }
}

fn scan_save_sources_in(
    local_app: Option<&Path>,
    active: Option<&Path>,
    saved_runtimes: &[RuntimeEntry],
    game_dir: Option<&Path>,
    program_dir: &Path,
    extra: &[(String, PathBuf)],
) -> Vec<DetectedSaveSource> {
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();

    if let Some(local) = local_app {
        candidates.push(("VIper Shared".into(), local.join("VIper").join("data")));
        candidates.push(("VIctory".into(), local.join("victory").join("data")));
        candidates.push(("ReVIctory".into(), local.join("revictory").join("data")));
        candidates.push(("FoxHound".into(), local.join("foxhound").join("data")));
        candidates.push(("Darner".into(), local.join("darner").join("data")));
        candidates.push(("LARP (LocalAppData)".into(), local.join("larp").join("data")));
    }
    candidates.extend(extra.iter().cloned());

    if let Some(gd) = game_dir {
        push_larp_sub_candidates(&mut candidates, gd, "larp", "LARP");
        push_larp_sub_candidates(&mut candidates, gd, "larp-amd", "LARP AMD");
    }

    push_larp_sub_candidates(&mut candidates, program_dir, "larp", "LARP");
    push_larp_sub_candidates(&mut candidates, program_dir, "larp-amd", "LARP AMD");

    for entry in saved_runtimes {
        if let Some(exe) = runtime_entry_exe(entry) {
            if is_larp_exe(&exe) {
                let data = larp_root_from_exe(&exe).join("data");
                candidates.push((format!("{} (LARP)", entry.name), data));
            }
        }
    }

    let active_key = active.map(canonical_key);
    if let Some(act) = active {
        candidates.push((tr!("native.saves.activeFolderLabel"), act.to_path_buf()));
    }

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut results: Vec<DetectedSaveSource> = Vec::new();

    for (label, path) in candidates {
        if !path.is_dir() {
            continue;
        }
        let key = canonical_key(&path);
        if !seen.insert(key.clone()) {
            continue;
        }
        let is_active = active_key.as_ref().is_some_and(|ak| ak == &key);
        // Only folders that hold save slots: the folder beside a runtime that lives in the game folder
        // is the game's own `data` (58 GB of map files on Ohad, 2026-12-12), not saves.
        if !is_active && scan_slots(&path).is_empty() {
            continue;
        }
        let (file_count, total_bytes, modified_epoch) = dir_stats(&path);
        results.push(DetectedSaveSource {
            label,
            path: path.display().to_string(),
            file_count,
            total_bytes,
            modified_epoch,
            is_active,
        });
    }

    results.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| b.modified_epoch.cmp(&a.modified_epoch))
            .then_with(|| a.label.cmp(&b.label))
    });
    results
}

/// Copies `src` to `dst` and gives the copy the original's modification time, so a copied save
/// (in a backup or an import) still shows when it was really saved.
fn copy_file_keep_mtime(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::copy(src, dst)
        .map_err(|e| tr!("native.saves.cannotCopy", from = src.display(), to = dst.display(), error = e))?;
    if let Ok(modified) = std::fs::metadata(src).and_then(|m| m.modified()) {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .open(dst)
            .and_then(|f| f.set_modified(modified));
    }
    Ok(())
}

/// Copies `src` into `dst` recursively (keeping modification times); returns the files copied.
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<usize, String> {
    let mut copied = Vec::new();
    copy_dir_logged(src, dst, &mut copied)?;
    Ok(copied.len())
}

/// [`copy_dir_recursive`], recording every destination file written in `copied`.
fn copy_dir_logged(src: &Path, dst: &Path, copied: &mut Vec<PathBuf>) -> Result<(), String> {
    std::fs::create_dir_all(dst)
        .map_err(|e| tr!("native.saves.cannotCreate", path = dst.display(), error = e))?;
    let entries = std::fs::read_dir(src)
        .map_err(|e| tr!("native.saves.cannotRead", path = src.display(), error = e))?;
    for entry in entries {
        let entry = entry.map_err(|e| tr!("native.saves.cannotReadEntry", path = src.display(), error = e))?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let meta = entry
            .metadata()
            .map_err(|e| tr!("native.saves.cannotStat", path = src_path.display(), error = e))?;
        if meta.is_dir() {
            copy_dir_logged(&src_path, &dst_path, copied)?;
        } else if meta.is_file() {
            copy_file_keep_mtime(&src_path, &dst_path)?;
            copied.push(dst_path);
        }
    }
    Ok(())
}

// --- Save slots -----------------------------------------------------------------------------
//
// The runtimes keep the game's saves as `<data>\<title id>\saves\<user>\<scid>\<container>\v<N>\`
// (`manifest`, `0` = the data, `1` = a header), one container per save slot (`SARC0015~<hash>`
// for a story slot, `Player~<hash>`, `SettingsProfileSettings~<hash>`), `N` counting up with every
// save. The header holds the save's own time (u64 Unix seconds at 0x10) and its title in UTF-16
// ("(Autosave) Gone Fishing"). Everything else in a data folder (a runtime's `settings.ini`,
// pipeline and shader caches, logs, `storage\`) is not a save and never decides which saves win.

/// Offset of the save time (u64 LE, Unix seconds) in a version's `1` header.
const HEADER_TIME_OFFSET: usize = 0x10;
/// Where the header's UTF-16 title search starts.
const HEADER_TITLE_OFFSET: usize = 0x20;
/// Modification-time tolerance when a slot has no readable header time.
const MTIME_TOLERANCE_SECS: u64 = 2;
/// Backups VIper makes in the new naming scheme that are kept (older ones are removed; backups in
/// any other naming, such as the old `<unix seconds>` ones, are never removed).
const BACKUPS_KEPT: usize = 10;
const BACKUP_MARK: &str = " before ";

/// One save slot (a container) in a data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SaveSlot {
    /// Path from the data folder: `<title id>/saves/<user>/<scid>/<container>`.
    key: PathBuf,
    /// The container folder on disk.
    dir: PathBuf,
    /// The newest complete `v<N>`.
    version: u64,
    /// The save's own time from the header, when it has a readable one.
    header_time: Option<u64>,
    /// The newest modification time of the files in that version.
    mtime: u64,
    title: Option<String>,
}

impl SaveSlot {
    /// Whether this slot holds a later save than `other` (same slot, another folder).
    fn is_newer_than(&self, other: &SaveSlot) -> bool {
        match (self.header_time, other.header_time) {
            (Some(a), Some(b)) => a > b,
            _ => self.mtime > other.mtime.saturating_add(MTIME_TOLERANCE_SECS),
        }
    }

    fn describe(&self) -> String {
        let when = self.header_time.unwrap_or(self.mtime);
        let title = self.title.as_deref().map(|t| format!(" \"{t}\"")).unwrap_or_default();
        format!("{} v{}{title} saved {}", self.key.display(), self.version, format_epoch(when))
    }
}

/// A case-insensitive, separator-independent form of a slot key, for matching across folders.
fn slot_match_key(key: &Path) -> String {
    key.components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join("/")
}

fn parse_version_dir(name: &str) -> Option<u64> {
    let digits = name.strip_prefix('v').or_else(|| name.strip_prefix('V'))?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

/// The save time and title from a version's `1` header.
fn read_header(bytes: &[u8]) -> (Option<u64>, Option<String>) {
    let time = bytes
        .get(HEADER_TIME_OFFSET..HEADER_TIME_OFFSET + 8)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        // 2017-07-14 .. 2096-10-02: anything else is not a time.
        .filter(|t| (1_500_000_000..4_000_000_000).contains(t));
    let mut title = None;
    if bytes.len() > HEADER_TITLE_OFFSET {
        let units: Vec<u16> = bytes[HEADER_TITLE_OFFSET..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let mut i = 0;
        while i < units.len() {
            let start = i;
            while i < units.len() && units[i] >= 0x20 && units[i] != 0xFFFF {
                i += 1;
            }
            if i - start >= 3 {
                if let Ok(s) = String::from_utf16(&units[start..i]) {
                    if s.chars().all(|c| !c.is_control()) {
                        title = Some(s);
                        break;
                    }
                }
            }
            i += 1;
        }
    }
    (time, title)
}

fn newest_mtime(dir: &Path) -> u64 {
    dir_stats(dir).2
}

/// Reads `dir` as a save container: its newest version with a `manifest`.
fn read_slot(key: PathBuf, dir: &Path) -> Option<SaveSlot> {
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let Some(n) = parse_version_dir(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        let p = entry.path();
        if p.join("manifest").is_file() && best.as_ref().is_none_or(|(b, _)| n > *b) {
            best = Some((n, p));
        }
    }
    let (version, vdir) = best?;
    let (header_time, title) = std::fs::read(vdir.join("1"))
        .map(|b| read_header(&b))
        .unwrap_or((None, None));
    Some(SaveSlot {
        key,
        dir: dir.to_path_buf(),
        version,
        header_time,
        mtime: newest_mtime(&vdir),
        title,
    })
}

fn is_container(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            parse_version_dir(&e.file_name().to_string_lossy()).is_some()
                && e.path().join("manifest").is_file()
        })
    })
}

/// The title folders in a data folder: `(name, folder)` for each child holding `saves\`, or the
/// folder itself when it is a title folder (a player picking `...\data\7952987A`).
fn title_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    if root.join("saves").is_dir() {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return vec![(name, root.to_path_buf())];
    }
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let p = e.path();
            if p.join("saves").is_dir() {
                out.push((e.file_name().to_string_lossy().into_owned(), p));
            }
        }
    }
    out.sort();
    out
}

/// Every save slot in the data folder `root`.
fn scan_slots(root: &Path) -> Vec<SaveSlot> {
    let mut out = Vec::new();
    for (title, tdir) in title_dirs(root) {
        let base = PathBuf::from(&title).join("saves");
        let mut stack = vec![(tdir.join("saves"), base, 0u32)];
        while let Some((dir, key, depth)) = stack.pop() {
            if is_container(&dir) {
                if let Some(slot) = read_slot(key, &dir) {
                    out.push(slot);
                }
                continue;
            }
            if depth >= 6 {
                continue;
            }
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    stack.push((e.path(), key.join(e.file_name()), depth + 1));
                }
            }
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

/// Where a slot with `key` lives in the data folder `root`: the title folder is matched without
/// case, and `root` may itself be the title folder.
fn slot_dir_in(root: &Path, key: &Path) -> PathBuf {
    let mut comps = key.components();
    let title = comps.next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    let rest: PathBuf = comps.collect();
    let tdir = title_dirs(root)
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&title))
        .map(|(_, d)| d)
        .unwrap_or_else(|| root.join(&title));
    tdir.join(rest)
}

/// Local time as `YYYY-MM-DD HH-MM-SS` (file-name safe), for backup folder names.
fn stamp_now() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut t) };
        return format!(
            "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        );
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format_epoch(secs).replace(':', "-")
    }
}

/// `YYYY-MM-DD HH:MM:SS` (UTC) for Unix seconds.
fn format_epoch(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn file_name_safe(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_().".contains(c) { c } else { '_' })
        .collect();
    cleaned.trim().chars().take(60).collect()
}

/// A backup folder made on first use: `<backups>\<local time> before <reason>\`, with `sync.log`
/// listing everything the sync did.
struct Backup {
    root: PathBuf,
    reason: String,
    dir: Option<PathBuf>,
    log: Vec<String>,
    /// Slots kept because they hold the later save, where the other folder's (older) save of the
    /// same slot had many more versions: it may hold more progress (a new game's first autosave
    /// is later than a long-played save). The player decides ("Use that save").
    conflicts: Vec<Conflict>,
    /// Saves the player turned down ("Use that save" on a conflict): `(slot, save time)`. A save of
    /// that slot from that time or earlier never replaces what the player chose.
    declined: Vec<Declined>,
}

/// A save the player turned down for a slot (they took an older one instead).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Declined {
    pub slot: String,
    /// The turned-down save's own time: saves of the slot up to it stay out.
    pub upto: u64,
}

/// A slot VIper kept by the save's own time, while another folder has an older save of it with
/// more versions behind it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    pub slot: String,
    pub kept_title: String,
    pub kept_time: u64,
    pub kept_versions: u64,
    pub other_title: String,
    pub other_time: u64,
    pub other_versions: u64,
    pub other_label: String,
    /// The folder holding the other save (to import from, whole).
    pub other_path: String,
}

impl Backup {
    fn new(root: &Path, reason: &str) -> Self {
        Backup {
            root: root.to_path_buf(),
            reason: file_name_safe(reason),
            dir: None,
            log: Vec::new(),
            conflicts: Vec::new(),
            declined: Vec::new(),
        }
    }

    fn dir(&mut self) -> Result<PathBuf, String> {
        if let Some(ref d) = self.dir {
            return Ok(d.clone());
        }
        let base = format!("{}{BACKUP_MARK}{}", stamp_now(), self.reason);
        let mut candidate = self.root.join(&base);
        let mut n = 2;
        while candidate.exists() {
            candidate = self.root.join(format!("{base} ({n})"));
            n += 1;
        }
        std::fs::create_dir_all(&candidate)
            .map_err(|e| tr!("native.saves.cannotCreateBackup", path = candidate.display(), error = e))?;
        self.dir = Some(candidate.clone());
        Ok(candidate)
    }

    fn note(&mut self, line: String) {
        println!("saves          {line}");
        self.log.push(line);
    }

    /// Writes `sync.log` and removes the oldest backups beyond [`BACKUPS_KEPT`].
    fn finish(self) -> Option<PathBuf> {
        let dir = self.dir?;
        let mut text = self.log.join("\r\n");
        text.push_str("\r\n");
        let _ = std::fs::write(dir.join("sync.log"), text);
        prune_backups(&self.root, BACKUPS_KEPT);
        Some(dir)
    }
}

/// Removes the oldest of VIper's dated backups (`YYYY-MM-DD HH-MM-SS before ...`) beyond `keep`.
fn prune_backups(root: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    let mut dated: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let b = name.as_bytes();
            let dated = b.len() > 19
                && b[..4].iter().all(u8::is_ascii_digit)
                && b[4] == b'-'
                && b[10] == b' '
                && name.contains(BACKUP_MARK);
            dated.then(|| (name, e.path()))
        })
        .collect();
    dated.sort();
    let excess = dated.len().saturating_sub(keep);
    for (name, path) in dated.into_iter().take(excess) {
        match std::fs::remove_dir_all(&path) {
            Ok(()) => println!("saves          removed old backup {name}"),
            Err(e) => eprintln!("VIper: could not remove old save backup {}: {e}", path.display()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncMode {
    /// Add slots the destination lacks and replace only slots holding an older save.
    NewerOnly,
    /// Bring every slot of the source (the player asked for this folder's saves).
    TakeAll,
}

/// Syncs the save slots of `src_root` into `dst_root`, slot by slot. A replaced slot is moved
/// into `backup` first and then holds exactly the source's versions (no mix of both folders').
/// Returns the files copied and the slots added or replaced.
fn sync_slots(
    src_root: &Path,
    src_label: &str,
    dst_root: &Path,
    mode: SyncMode,
    backup: &mut Backup,
) -> Result<(usize, usize), String> {
    let src_slots = scan_slots(src_root);
    let dst_slots = scan_slots(dst_root);
    let mut copied_files = 0usize;
    let mut slots = 0usize;
    let dst_had_slots = !dst_slots.is_empty();
    for src in &src_slots {
        let mkey = slot_match_key(&src.key);
        let existing = dst_slots.iter().find(|d| slot_match_key(&d.key) == mkey);
        let target = match existing {
            Some(d) => d.dir.clone(),
            None => slot_dir_in(dst_root, &src.key),
        };
        if let Some(dst) = existing {
            let turned_down = backup
                .declined
                .iter()
                .any(|d| d.slot == mkey && src.header_time.unwrap_or(src.mtime) <= d.upto);
            if mode == SyncMode::NewerOnly && turned_down {
                println!("saves          left out {} from {src_label}: the player chose another save of it", src.describe());
                continue;
            }
            if mode == SyncMode::NewerOnly && !src.is_newer_than(dst) {
                let same = src.version == dst.version && src.header_time == dst.header_time;
                if !same && src.version > dst.version.saturating_mul(4).max(dst.version + 10) {
                    backup.conflicts.push(Conflict {
                        slot: slot_match_key(&src.key),
                        kept_title: dst.title.clone().unwrap_or_default(),
                        kept_time: dst.header_time.unwrap_or(dst.mtime),
                        kept_versions: dst.version,
                        other_title: src.title.clone().unwrap_or_default(),
                        other_time: src.header_time.unwrap_or(src.mtime),
                        other_versions: src.version,
                        other_label: src_label.split(" (").next().unwrap_or(src_label).to_string(),
                        other_path: src_root.display().to_string(),
                    });
                }
                if !same {
                    println!(
                    "saves          kept {} (not older than {src_label}'s {})",
                    dst.describe(),
                    src.describe()
                    );
                }
                continue;
            }
            let bdir = backup.dir()?.join(&dst.key);
            let mut saved = Vec::new();
            copy_dir_logged(&dst.dir, &bdir, &mut saved)?;
            backup.note(format!(
                "backed up {} ({} file(s)) -> {}",
                dst.describe(),
                saved.len(),
                bdir.display()
            ));
            std::fs::remove_dir_all(&dst.dir)
                .map_err(|e| tr!("native.saves.cannotReplace", path = dst.dir.display(), error = e))?;
        }
        let mut written = Vec::new();
        copy_dir_logged(&src.dir, &target, &mut written)?;
        copied_files += written.len();
        slots += 1;
        let verb = if existing.is_some() { "replaced" } else { "added" };
        let older = existing.map(|d| format!(" (was {})", d.describe())).unwrap_or_default();
        backup.note(format!("{verb} {} from {src_label}{older}", src.describe()));
        for f in &written {
            backup.note(format!("  copied {}", f.display()));
        }
    }
    // A destination that had no saves yet also gets the game's own profile folder (`storage\`),
    // never a runtime's settings or caches.
    if !dst_had_slots && !src_slots.is_empty() {
        for (title, tdir) in title_dirs(src_root) {
            let storage = tdir.join("storage");
            let dst_storage = slot_dir_in(dst_root, &PathBuf::from(&title)).join("storage");
            if storage.is_dir() && !dst_storage.exists() {
                let mut written = Vec::new();
                copy_dir_logged(&storage, &dst_storage, &mut written)?;
                copied_files += written.len();
                for f in &written {
                    backup.note(format!("  copied {}", f.display()));
                }
            }
        }
    }
    Ok((copied_files, slots))
}

/// Safely imports saves from `src_dir` into `dst_dir`.
///
/// Rejects if `src_dir` and `dst_dir` resolve to the same folder or if `src_dir` has no files.
/// When the source has the runtimes' save layout, every save slot it holds replaces the same slot
/// in `dst_dir` (other slots, and the destination's settings and caches, are left alone); a slot it
/// replaces is first copied to `%LOCALAPPDATA%\VIper\save-backups\<local time> before import ...`.
/// A folder without that layout is copied whole, after a backup of all of `dst_dir`.
pub fn import_saves_from(src_dir: &Path, dst_dir: &Path) -> Result<ImportSummary, String> {
    import_saves_from_with_backups(src_dir, dst_dir, &backups_root_in(local_app_data().as_deref()))
}

fn import_saves_from_with_backups(
    src_dir: &Path,
    dst_dir: &Path,
    backups_root: &Path,
) -> Result<ImportSummary, String> {
    if !src_dir.is_dir() {
        return Err(tr!("native.saves.sourceMissing", path = src_dir.display()));
    }
    let src_key = canonical_key(src_dir);
    let dst_key = canonical_key(dst_dir);
    if src_key == dst_key {
        return Err(tr!("native.saves.sameFolder"));
    }
    if dst_key.starts_with(&src_key) || src_key.starts_with(&dst_key) {
        return Err(tr!("native.saves.nestedFolders"));
    }

    let (src_files, _, _) = dir_stats(src_dir);
    if src_files == 0 {
        return Err(tr!("native.saves.sourceEmpty", path = src_dir.display()));
    }
    let src_name = src_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "folder".into());
    let mut backup = Backup::new(backups_root, &format!("import from {src_name}"));

    if !scan_slots(src_dir).is_empty() {
        let (files_copied, _) =
            sync_slots(src_dir, &src_dir.display().to_string(), dst_dir, SyncMode::TakeAll, &mut backup)?;
        return Ok(ImportSummary {
            files_copied,
            backup_path: backup.finish(),
        });
    }

    // No save slots: never copy a folder whole. A folder without the saves layout is not a save
    // folder (it was the game's own data once, and filled the disk).
    drop(backup);
    Err(tr!("native.saves.sourceEmpty", path = src_dir.display()))
}

/// Data folders other launchers own (VODKA's, Leila's): their runtimes run with their own folder
/// and settings, so VIper never pulls saves out of them into the shared folder on its own.
pub fn other_launcher_data_dirs(saved_runtimes: &[RuntimeEntry]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let app_data = std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from);
    let no_env = |_: &str| None;
    // VODKA's launcher on its own (`%APPDATA%\app.skuza.vodka`, or `F:\UserData\larp-launcher`).
    let user_data = cfg!(windows).then(|| PathBuf::from(r"F:\UserData"));
    let mut vodka_bases: Vec<PathBuf> = Vec::new();
    if let Some(ud) = user_data.as_deref().filter(|d| d.is_dir()) {
        vodka_bases.push(ud.join("larp-launcher"));
    }
    if let Some(ad) = app_data.as_deref() {
        vodka_bases.push(ad.join("app.skuza.vodka"));
    }
    // VODKA builds registered as custom runtimes (portable launcher beside them).
    for entry in saved_runtimes {
        let Some(exe) = runtime_entry_exe(entry) else {
            continue;
        };
        let Some(rt_dir) = exe.parent().filter(|d| !d.as_os_str().is_empty()) else {
            continue;
        };
        let named_vodka = exe
            .file_name()
            .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("vodka"));
        if named_vodka || rt_dir.join("vodka-launcher.exe").is_file() {
            if let Some(b) = crate::vodka::launcher_base(rt_dir, user_data.as_deref(), app_data.as_deref()) {
                vodka_bases.push(b);
            }
        }
        let named_clancy = exe
            .file_name()
            .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("clancy"));
        if named_clancy {
            let root = if rt_dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin")) {
                rt_dir.parent().unwrap_or(rt_dir)
            } else {
                rt_dir
            };
            out.push(root.join("data"));
        }
    }
    for base in vodka_bases {
        let text = std::fs::read_to_string(base.join("launcher-config.json")).ok();
        if let Some(d) = crate::vodka::plan(&base, Some(&base), text.as_deref(), &no_env).data_dir {
            out.push(d);
        }
        out.push(base.join("data"));
    }
    if let Some(install) = crate::leila::this_install_dir() {
        out.push(install.join("data"));
    }
    out.sort();
    out.dedup();
    out
}

fn is_excluded(path: &Path, excluded: &[PathBuf]) -> bool {
    let key = canonical_key(path);
    excluded.iter().any(|e| {
        let ek = canonical_key(e);
        key.starts_with(&ek) || ek.starts_with(&key)
    })
}

/// What the last import brought into VIper's save folder (`<VIper folder>\saves-import.json`),
/// shown in the launcher's Saves section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    /// Unix seconds.
    pub at: u64,
    pub from: Vec<ImportedFrom>,
    /// The backup of the slots it replaced.
    pub backup: Option<String>,
    /// Older saves elsewhere that may hold more progress than the one kept (see [`Conflict`]).
    #[serde(default)]
    pub conflicts: Vec<Conflict>,
    /// Saves the player turned down (see [`Declined`]); kept across imports.
    #[serde(default)]
    pub declined: Vec<Declined>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedFrom {
    pub label: String,
    pub path: String,
    /// Save slots added or replaced by a later save.
    pub slots: usize,
    pub files: usize,
}

pub const IMPORT_REPORT_FILE: &str = "saves-import.json";

/// The player took the saves of `folder` ("Use that save"): its conflicts are settled.
pub fn conflict_settled(folder: &Path) {
    if let Some(path) = viper_patch::loader::home().map(|h| h.join(IMPORT_REPORT_FILE)) {
        settle_in(&path, folder);
    }
}

fn settle_in(path: &Path, folder: &Path) {
    let Some(mut r) = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<ImportReport>(&b).ok()) else { return };
    let key = canonical_key(folder);
    let (taken, rest): (Vec<Conflict>, Vec<Conflict>) =
        r.conflicts.into_iter().partition(|c| canonical_key(Path::new(&c.other_path)) == key);
    r.conflicts = rest;
    for c in taken {
        r.declined.retain(|d| d.slot != c.slot);
        r.declined.push(Declined { slot: c.slot, upto: c.kept_time });
    }
    if let Ok(text) = serde_json::to_vec_pretty(&r) {
        let _ = std::fs::write(path, text);
    }
}

/// The last import, if any brought something.
pub fn last_import(home: &Path) -> Option<ImportReport> {
    serde_json::from_slice(&std::fs::read(home.join(IMPORT_REPORT_FILE)).ok()?).ok()
}

/// Brings the saves from every other place they can be into VIper's save folder (with "Share
/// saves" on; off, each runtime keeps its own): at install, at every launcher start and before
/// `viper.exe` starts a game. Slot by slot (see [`sync_slots`]): a slot VIper's folder lacks is
/// added, a slot is replaced only when the other folder holds a later save of it (by the save's
/// own time), and nothing but save slots is ever compared or copied (a runtime's `settings.ini`
/// or pipeline cache being newer means nothing). Other launchers' own folders (VODKA's, Leila's,
/// [`other_launcher_data_dirs`]) are never read. A replaced slot is first copied to
/// `%LOCALAPPDATA%\VIper\save-backups\<local time> before sync ...\` (the last 10 are kept).
/// Running it again changes nothing. Returns the files copied, when any.
pub fn import_all(program_dir: &Path, also_excluded: &[PathBuf]) -> Option<usize> {
    if !viper_patch::update::share_saves(program_dir) {
        return None;
    }
    let shared = shared_saves_dir()?;
    let saved_runtimes = viper_patch::update::saved_runtimes(program_dir);
    let game_dir = viper_patch::update::saved_game_exe(program_dir).and_then(|g| g.parent().map(Path::to_path_buf));
    let mut excluded = other_launcher_data_dirs(&saved_runtimes);
    excluded.extend(also_excluded.iter().cloned());
    let report = viper_patch::loader::home().map(|h| h.join(IMPORT_REPORT_FILE));
    let _ = std::fs::create_dir_all(&shared);
    maybe_auto_seed_shared_saves_in(
        local_app_data().as_deref(),
        &shared,
        &saved_runtimes,
        game_dir.as_deref(),
        program_dir,
        &excluded,
        &loader_sources(program_dir),
        report.as_deref(),
    )
}

#[allow(clippy::too_many_arguments)]
fn maybe_auto_seed_shared_saves_in(
    local_app: Option<&Path>,
    shared_dir: &Path,
    saved_runtimes: &[RuntimeEntry],
    game_dir: Option<&Path>,
    program_dir: &Path,
    excluded: &[PathBuf],
    extra: &[(String, PathBuf)],
    report: Option<&Path>,
) -> Option<usize> {
    let shared_key = canonical_key(shared_dir);
    let sources: Vec<DetectedSaveSource> = scan_save_sources_in(
        local_app,
        Some(shared_dir),
        saved_runtimes,
        game_dir,
        program_dir,
        extra,
    )
    .into_iter()
    .filter(|s| s.file_count > 0 && canonical_key(Path::new(&s.path)) != shared_key)
    .filter(|s| {
        let skip = is_excluded(Path::new(&s.path), excluded);
        if skip {
            println!(
                "saves          not syncing from {} ({}): another launcher's own folder",
                s.label, s.path
            );
        }
        !skip
    })
    .collect();
    if sources.is_empty() {
        return None;
    }

    let mut backup = Backup::new(&backups_root_in(local_app), "sync to VIper Shared");
    let before: Option<ImportReport> = report.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok());
    backup.declined = before.as_ref().map(|b| b.declined.clone()).unwrap_or_default();
    let mut total = 0usize;
    let mut from = Vec::new();
    for src in &sources {
        let label = format!("{} ({})", src.label, src.path);
        match sync_slots(Path::new(&src.path), &label, shared_dir, SyncMode::NewerOnly, &mut backup) {
            Ok((files, slots)) => {
                total += files;
                if slots > 0 {
                    from.push(ImportedFrom {
                        label: src.label.clone(),
                        path: src.path.clone(),
                        slots,
                        files,
                    });
                }
            }
            Err(e) => eprintln!("VIper: could not sync shared saves from {}: {e}", src.path),
        }
    }
    let mut conflicts = std::mem::take(&mut backup.conflicts);
    conflicts.dedup_by(|a, b| a.slot == b.slot && a.other_path == b.other_path);
    for c in &conflicts {
        println!(
            "saves          kept \"{}\" ({} saves) as the later save; {} has an older \"{}\" with {} saves behind it",
            c.kept_title, c.kept_versions, c.other_label, c.other_title, c.other_versions
        );
    }
    let backup_dir = backup.finish();
    if let Some(b) = &backup_dir {
        println!("saves          backup of the replaced saves: {}", b.display());
    }
    if let Some(path) = report {
        // What came in now (or, when nothing did, what came in last time), the conflicts now, and
        // the saves the player turned down.
        let declined = before.as_ref().map(|b| b.declined.clone()).unwrap_or_default();
        let r = if from.is_empty() {
            before.clone().map(|b| ImportReport { conflicts: conflicts.clone(), ..b })
        } else {
            Some(ImportReport {
                at: std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
                from,
                backup: backup_dir.map(|b| b.display().to_string()),
                conflicts: conflicts.clone(),
                declined,
            })
        }
        .or_else(|| (!conflicts.is_empty()).then(|| ImportReport { conflicts: conflicts.clone(), ..Default::default() }));
        if let Some(r) = r.filter(|r| before.as_ref() != Some(r)) {
            if let Ok(text) = serde_json::to_vec_pretty(&r) {
                let _ = std::fs::write(path, text);
            }
        }
    }
    (total > 0).then_some(total)
}

/// Opens a directory in the OS file manager (creating it first if missing).
pub fn open_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| tr!("native.saves.cannotCreate", path = dir.display(), error = e))?;
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(dir)
            .spawn()
            .map_err(|e| tr!("native.saves.cannotOpenExplorer", error = e))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dir)
            .spawn()
            .map_err(|e| tr!("native.saves.cannotOpenFinder", error = e))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| tr!("native.saves.cannotOpenFileManager", error = e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn tmp(name: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let id = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "viper-saves-test-{}-{}-{id}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(path: &Path, content: &[u8]) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    #[test]
    fn scan_save_sources_finds_dedupes_and_filters_empty() {
        let root = tmp("scan");
        let local = root.join("local");
        let game = root.join("game");
        let prog = root.join("prog");

        let victory_data = local.join("victory").join("data");
        let darner_data = local.join("darner").join("data");
        let larp_empty = local.join("larp").join("data");
        let larp_game = game.join("runtimes").join("larp").join("Larp").join("data");
        let custom_larp_exe = root.join("custom-larp").join("bin").join("larp.exe");
        let custom_larp_data = root.join("custom-larp").join("data");

        std::fs::create_dir_all(&victory_data).unwrap(); // active even when empty
        std::fs::create_dir_all(&larp_empty).unwrap(); // non-active empty -> should be ignored
        make_slot(&darner_data, "Player~1", 1, OLDER, b"darner-save");
        make_slot(&larp_game, "Player~2", 1, OLDER, b"larp-save-data");
        write_file(&custom_larp_exe, b"");
        make_slot(&custom_larp_data, "Player~3", 1, OLDER, b"12345");
        // A runtime beside the game: its "data" is the game's own (map files, no saves layout).
        let game_data = local.join("foxhound").join("data");
        write_file(&game_data.join("ttdb").join("maps").join("ttdb_maps_6_7.ttpf"), b"map");

        let saved = vec![RuntimeEntry {
            id: "my-larp".into(),
            name: "My LARP".into(),
            kind: RuntimeKind::Victory {
                path: custom_larp_exe.display().to_string(),
            },
        }];

        let found = scan_save_sources_in(
            Some(&local),
            Some(&victory_data),
            &saved,
            Some(&game),
            &prog,
            &[],
        );

        // Expect victory (active, empty), darner, larp_game, custom_larp (4 total; larp_empty omitted).
        assert_eq!(found.len(), 4, "found: {found:?}");
        assert!(found[0].is_active, "active folder should sort first");
        assert_eq!(found[0].file_count, 0);

        let paths: Vec<PathBuf> = found.iter().map(|s| canonical_key(Path::new(&s.path))).collect();
        assert!(paths.contains(&canonical_key(&victory_data)));
        assert!(paths.contains(&canonical_key(&darner_data)));
        assert!(paths.contains(&canonical_key(&larp_game)));
        assert!(paths.contains(&canonical_key(&custom_larp_data)));
        assert!(!paths.contains(&canonical_key(&larp_empty)));
        assert!(!paths.contains(&canonical_key(&game_data)), "a folder without saves is never offered");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_saves_creates_backup_and_copies_recursively() {
        let root = tmp("import");
        let src = root.join("src");
        let dst = root.join("dst");
        let backups = root.join("backups");

        make_slot(&src, "Player~a", 2, MORNING, b"new-save");
        make_slot(&dst, "Player~a", 1, OLDER, b"old-save");

        // Same directory should be rejected.
        assert!(import_saves_from_with_backups(&src, &src, &backups).is_err());

        // Empty source should be rejected.
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(import_saves_from_with_backups(&empty, &dst, &backups).is_err());

        // A folder without the saves layout (the game's own data) is refused and nothing is copied
        // (2026-12-12: importing the game's `data` filled the disk).
        let game_data = root.join("game").join("data");
        write_file(&game_data.join("ttdb").join("maps").join("ttdb_maps_6_7.ttpf"), b"map");
        assert!(import_saves_from_with_backups(&game_data, &dst, &backups).is_err());
        assert!(!dst.join("ttdb").exists());

        // A real import replaces the slot, after backing the old one up.
        let summary = import_saves_from_with_backups(&src, &dst, &backups).unwrap();
        assert!(summary.files_copied > 0);
        let backup = summary.backup_path.expect("the replaced slot is backed up");
        assert!(backup.starts_with(&backups));
        assert!(slot_dir(&dst, "Player~a").join("v2").join("0").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    const TITLE: &str = "7952987A";
    const SCID: &str = "0009000000000001/00000000-0000-0000-0000-00007952987a";
    // 2026-12-11 05:10 and 2026-12-10 20:00 (UTC): "this morning" and an older save.
    const MORNING: u64 = 1_796_965_800;
    const OLDER: u64 = 1_796_932_800;

    fn set_mtime(path: &Path, secs: u64) {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    }

    fn mtime_of(path: &Path) -> u64 {
        std::fs::metadata(path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn header(saved_at: u64, title: &str) -> Vec<u8> {
        let mut h = vec![0u8; 0x128];
        h[0..4].copy_from_slice(&6u32.to_le_bytes());
        h[0x10..0x18].copy_from_slice(&saved_at.to_le_bytes());
        for (i, u) in title.encode_utf16().enumerate() {
            h[0x28 + 2 * i..0x2A + 2 * i].copy_from_slice(&u.to_le_bytes());
        }
        h
    }

    /// Writes save slot `container` version `version` into the data folder `data`, its files dated
    /// `saved_at`, and returns the version folder.
    fn make_slot(data: &Path, container: &str, version: u64, saved_at: u64, payload: &[u8]) -> PathBuf {
        let vdir = data
            .join(TITLE)
            .join("saves")
            .join(SCID)
            .join(container)
            .join(format!("v{version}"));
        write_file(&vdir.join("manifest"), container.as_bytes());
        write_file(&vdir.join("0"), payload);
        write_file(&vdir.join("1"), &header(saved_at, &format!("(Autosave) {container}")));
        for f in ["manifest", "0", "1"] {
            set_mtime(&vdir.join(f), saved_at);
        }
        vdir
    }

    fn slot_dir(data: &Path, container: &str) -> PathBuf {
        data.join(TITLE).join("saves").join(SCID).join(container)
    }

    fn backups_in(root: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(root)
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn header_time_and_title_are_read() {
        let (t, title) = read_header(&header(MORNING, "(Autosave) Gone Fishing"));
        assert_eq!(t, Some(MORNING));
        assert_eq!(title.as_deref(), Some("(Autosave) Gone Fishing"));
        assert_eq!(read_header(&[0u8; 8]), (None, None));
        assert_eq!(format_epoch(MORNING), "2026-12-11 05:10:00");
    }

    /// The reported loss: another launcher wrote a new settings.ini and pipeline cache into its data
    /// folder, which made that folder "newer", and its older save replaced the shared one.
    #[test]
    fn newer_settings_and_cache_never_bring_an_older_save_over_a_newer_one() {
        let root = tmp("vodka-scenario");
        let local = root.join("local");
        let shared = local.join("VIper").join("data");
        let other = local.join("larp").join("data");

        make_slot(&shared, "SARC0015~f3ad35e1a05a7da0", 480, MORNING, b"morning-progress");
        make_slot(&other, "SARC0015~f3ad35e1a05a7da0", 471, OLDER, b"older-progress");
        let now = MORNING + 3600;
        write_file(&other.join(TITLE).join("settings.ini"), b"upscaler=dlss");
        set_mtime(&other.join(TITLE).join("settings.ini"), now);
        write_file(&other.join("pipelines").join("cache.bin"), &[7u8; 4096]);
        set_mtime(&other.join("pipelines").join("cache.bin"), now);

        let r = maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &[], None);
        assert_eq!(r, None);
        let slot = slot_dir(&shared, "SARC0015~f3ad35e1a05a7da0");
        assert_eq!(std::fs::read(slot.join("v480").join("0")).unwrap(), b"morning-progress");
        assert!(!slot.join("v471").exists(), "no version of the older save is mixed in");
        assert!(!shared.join(TITLE).join("settings.ini").exists(), "settings never copied");
        assert!(!shared.join("pipelines").exists(), "caches never copied");
        assert!(backups_in(&local.join("VIper").join("save-backups")).is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slots_merge_one_by_one_newest_save_wins() {
        let root = tmp("per-slot");
        let local = root.join("local");
        let shared = local.join("VIper").join("data");
        let darner = local.join("darner").join("data");

        // Shared: newer story slot, older Player slot.
        make_slot(&shared, "SARC0015~a", 480, MORNING, b"shared-story-new");
        make_slot(&shared, "Player~b", 120, OLDER, b"shared-player-old");
        // Darner: older story slot, newer Player slot (two versions), and a slot shared lacks.
        make_slot(&darner, "SARC0015~a", 471, OLDER, b"darner-story-old");
        make_slot(&darner, "Player~b", 121, MORNING - 60, b"darner-player-prev");
        make_slot(&darner, "Player~b", 122, MORNING, b"darner-player-new");
        make_slot(&darner, "SARC0016~c", 3, OLDER, b"darner-second-slot");

        let r = maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &[], None);
        assert_eq!(r, Some(9), "Player (2 versions x 3 files) + SARC0016 (3 files)");

        let story = slot_dir(&shared, "SARC0015~a");
        assert_eq!(std::fs::read(story.join("v480").join("0")).unwrap(), b"shared-story-new");
        assert!(!story.join("v471").exists());

        let player = slot_dir(&shared, "Player~b");
        assert_eq!(std::fs::read(player.join("v122").join("0")).unwrap(), b"darner-player-new");
        assert!(!player.join("v120").exists(), "a replaced slot holds only the newer folder's versions");

        let added = slot_dir(&shared, "SARC0016~c");
        assert_eq!(std::fs::read(added.join("v3").join("0")).unwrap(), b"darner-second-slot");

        // The replaced Player slot is in a clearly named backup, with its own times and a log.
        let backups = backups_in(&local.join("VIper").join("save-backups"));
        assert_eq!(backups.len(), 1);
        let b = &backups[0];
        let name = b.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.contains(" before sync to VIper Shared"), "{name}");
        let backed = slot_dir(b, "Player~b").join("v120");
        assert_eq!(std::fs::read(backed.join("0")).unwrap(), b"shared-player-old");
        assert_eq!(mtime_of(&backed.join("0")), OLDER);
        assert!(!slot_dir(b, "SARC0015~a").exists(), "kept slots are not backed up");
        let log = std::fs::read_to_string(b.join("sync.log")).unwrap();
        assert!(log.contains("replaced") && log.contains("Player~b") && log.contains("added"), "{log}");

        // Running again changes nothing.
        let again = maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &[], None);
        assert_eq!(again, None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn auto_seed_fills_an_empty_shared_folder_with_saves_only() {
        let root = tmp("autoseed");
        let local = root.join("local");
        let shared = local.join("VIper").join("data");
        let darner = local.join("darner").join("data");
        make_slot(&darner, "SARC0015~a", 471, OLDER, b"darner-progress");
        write_file(&darner.join(TITLE).join("storage").join("settings").join("settings.xml"), b"<x/>");
        write_file(&darner.join(TITLE).join("settings.ini"), b"runtime settings");

        let seeded = maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &[], None);
        assert_eq!(seeded, Some(4));
        let v = slot_dir(&shared, "SARC0015~a").join("v471");
        assert_eq!(std::fs::read(v.join("0")).unwrap(), b"darner-progress");
        assert_eq!(mtime_of(&v.join("0")), OLDER, "copies keep the save's time");
        assert!(shared.join(TITLE).join("storage").join("settings").join("settings.xml").is_file());
        assert!(!shared.join(TITLE).join("settings.ini").exists());
        // The source is untouched, and nothing was overwritten, so there is no backup.
        assert_eq!(std::fs::read(slot_dir(&darner, "SARC0015~a").join("v471").join("0")).unwrap(), b"darner-progress");
        assert!(backups_in(&local.join("VIper").join("save-backups")).is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn another_launchers_folder_is_never_a_sync_source() {
        let root = tmp("excluded");
        let local = root.join("local");
        let shared = local.join("VIper").join("data");
        let other = local.join("larp").join("data");
        make_slot(&shared, "SARC0015~a", 10, OLDER, b"shared");
        make_slot(&other, "SARC0015~a", 11, MORNING, b"other-launcher");

        let r = maybe_auto_seed_shared_saves_in(
            Some(&local),
            &shared,
            &[],
            None,
            &root.join("prog"),
            std::slice::from_ref(&other),
            &[],
            None,
        );
        assert_eq!(r, None);
        assert_eq!(std::fs::read(slot_dir(&shared, "SARC0015~a").join("v10").join("0")).unwrap(), b"shared");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Each managed runtime's own save folder when "Share saves" is off: ReVIctory keeps
    /// `revictory\data` (it was mapped to VIctory's folder, so its saves looked reset), FoxHound
    /// `foxhound\data`, the VIctory builds `victory\data`; with sharing on, VIper's folder.
    #[test]
    fn each_runtime_maps_to_its_own_save_folder() {
        let local = PathBuf::from("L");
        let prog = PathBuf::from("P");
        let at = |share: bool, id: &str| active_saves_dir_in(Some(&local), share, Some(id), &[], None, &prog);
        assert_eq!(at(false, "managed:revictory"), Some(local.join("revictory").join("data")));
        assert_eq!(at(false, "managed:foxhound"), Some(local.join("foxhound").join("data")));
        assert_eq!(at(false, "managed:victory-xmem"), Some(local.join("victory").join("data")));
        assert_eq!(at(false, "managed:victory-nvidia"), Some(local.join("victory").join("data")));
        assert_eq!(at(false, "managed:darner"), Some(local.join("darner").join("data")));
        for id in ["managed:revictory", "managed:darner", "managed:larp", "auto"] {
            assert_eq!(at(true, id), Some(local.join("VIper").join("data")), "{id}");
        }
    }

    /// The Ohad report: ReVIctory's saves in `revictory\data` (12-11) and an older run's `state`
    /// folder (12-08, more versions) reach VIper's folder; the later save of a slot wins, a slot
    /// only one place has is added, and the report says what came from where. Again: nothing.
    #[test]
    fn revictory_and_other_places_are_imported() {
        let root = tmp("import-all");
        let local = root.join("local");
        let shared = local.join("VIper").join("data");
        let rev = local.join("revictory").join("data");
        let old = root.join("revictory-v0.2.0").join("state");
        make_slot(&rev, "SARC0015~a", 300, MORNING, b"revictory-1211");
        make_slot(&old, "SARC0015~a", 484, OLDER, b"older-run-1208");
        make_slot(&old, "Player~b", 12, OLDER, b"player-only-in-old");
        let report = root.join("saves-import.json");
        let extra = vec![("ReVIctory 0.2.0".to_string(), old.clone())];
        let r = maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &extra, Some(&report));
        assert!(r.is_some());
        let story = slot_dir(&shared, "SARC0015~a");
        assert_eq!(std::fs::read(story.join("v300").join("0")).unwrap(), b"revictory-1211", "the later save wins");
        assert!(!story.join("v484").exists());
        assert_eq!(std::fs::read(slot_dir(&shared, "Player~b").join("v12").join("0")).unwrap(), b"player-only-in-old");
        let rep: ImportReport = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
        assert!(rep.from.iter().any(|f| f.label == "ReVIctory" && f.slots == 1), "{rep:?}");
        assert!(rep.from.iter().any(|f| f.label == "ReVIctory 0.2.0" && f.slots == 1), "{rep:?}");
        assert!(rep.conflicts.is_empty(), "300 versions against 484 is no conflict: {rep:?}");
        // The sources are untouched.
        assert_eq!(std::fs::read(slot_dir(&old, "SARC0015~a").join("v484").join("0")).unwrap(), b"older-run-1208");
        let again = maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &extra, Some(&report));
        assert_eq!(again, None, "nothing new the second time");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The Ohad case: ReVIctory's own folder holds a new game's first autosave (v1, later), an
    /// older run's folder the long save (v484, earlier). The later one is kept, by the rule; the
    /// report names the other as a conflict so the player can take it, and taking it (import from
    /// that folder) brings it in after a backup of the kept one.
    #[test]
    fn a_new_games_autosave_against_a_long_save_is_a_conflict() {
        let root = tmp("conflict");
        let local = root.join("local");
        let shared = local.join("VIper").join("data");
        let rev = local.join("revictory").join("data");
        let old = root.join("revictory-v0.2.0").join("state");
        make_slot(&rev, "SARC0015~a", 1, MORNING, b"prologue");
        make_slot(&old, "SARC0015~a", 484, OLDER, b"gone-fishing");
        let report = root.join("saves-import.json");
        let extra = vec![("ReVIctory 0.2.0".to_string(), old.clone())];
        maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &extra, Some(&report));
        let story = slot_dir(&shared, "SARC0015~a");
        assert_eq!(std::fs::read(story.join("v1").join("0")).unwrap(), b"prologue", "the later save is kept");
        let rep: ImportReport = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
        assert_eq!(rep.conflicts.len(), 1, "{rep:?}");
        let c = &rep.conflicts[0];
        assert_eq!((c.kept_versions, c.other_versions, c.other_label.as_str()), (1, 484, "ReVIctory 0.2.0"));
        assert_eq!(c.other_path, old.display().to_string());
        // A start later: the conflict is still reported, what was imported stays shown.
        maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &extra, Some(&report));
        let again: ImportReport = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
        assert_eq!((again.conflicts.len(), again.from.len()), (1, rep.from.len()));
        // "Use that save": import from that folder (whole), the kept one backed up first.
        let r = import_saves_from_with_backups(&old, &shared, &local.join("VIper").join("save-backups")).unwrap();
        assert!(r.backup_path.is_some());
        assert_eq!(std::fs::read(slot_dir(&shared, "SARC0015~a").join("v484").join("0")).unwrap(), b"gone-fishing");
        settle_in(&report, &old);
        // The next starts keep the player's choice: the turned-down save stays out.
        maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &extra, Some(&report));
        assert_eq!(std::fs::read(slot_dir(&shared, "SARC0015~a").join("v484").join("0")).unwrap(), b"gone-fishing", "the choice holds");
        let after: ImportReport = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
        assert!(after.conflicts.is_empty() && after.declined.len() == 1, "{after:?}");
        // A save made after the choice (in the other folder) still comes in.
        make_slot(&rev, "SARC0015~a", 2, MORNING + 7200, b"played-later");
        maybe_auto_seed_shared_saves_in(Some(&local), &shared, &[], None, &root.join("prog"), &[], &extra, Some(&report));
        assert_eq!(std::fs::read(slot_dir(&shared, "SARC0015~a").join("v2").join("0")).unwrap(), b"played-later");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copies_keep_modification_times() {
        let root = tmp("mtime");
        let src = root.join("src");
        write_file(&src.join("a").join("b.bin"), b"x");
        set_mtime(&src.join("a").join("b.bin"), OLDER);
        assert_eq!(copy_dir_recursive(&src, &root.join("dst")).unwrap(), 1);
        assert_eq!(mtime_of(&root.join("dst").join("a").join("b.bin")), OLDER);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_import_takes_the_sources_slots_and_backs_up_what_it_replaces() {
        let root = tmp("manual-import");
        let src = root.join("src");
        let dst = root.join("dst");
        let backups = root.join("backups");
        make_slot(&src, "SARC0015~a", 5, OLDER, b"picked");
        make_slot(&dst, "SARC0015~a", 9, MORNING, b"current");
        make_slot(&dst, "Player~b", 2, MORNING, b"untouched");

        // The player picked the title folder itself.
        let s = import_saves_from_with_backups(&src.join(TITLE), &dst, &backups).unwrap();
        assert_eq!(s.files_copied, 3);
        let slot = slot_dir(&dst, "SARC0015~a");
        assert_eq!(std::fs::read(slot.join("v5").join("0")).unwrap(), b"picked");
        assert!(!slot.join("v9").exists());
        assert_eq!(std::fs::read(slot_dir(&dst, "Player~b").join("v2").join("0")).unwrap(), b"untouched");
        let b = s.backup_path.expect("backup");
        assert!(b.file_name().unwrap().to_string_lossy().contains(" before import from 7952987A"));
        assert_eq!(std::fs::read(slot_dir(&b, "SARC0015~a").join("v9").join("0")).unwrap(), b"current");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pruning_keeps_the_newest_dated_backups_and_never_old_style_ones() {
        let root = tmp("prune");
        std::fs::create_dir_all(root.join("1797052200")).unwrap();
        for d in 1..=12 {
            std::fs::create_dir_all(root.join(format!("2026-12-{d:02} 06-00-00 before sync to VIper Shared"))).unwrap();
        }
        prune_backups(&root, 10);
        let mut names: Vec<String> = backups_in(&root)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 11);
        assert_eq!(names[0], "1797052200");
        assert!(names[1].starts_with("2026-12-03"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn active_saves_dir_respects_share_toggle_and_runtime() {
        let root = tmp("active-dir");
        let local = root.join("local");
        let prog = root.join("prog");

        // share_saves = true always returns shared dir
        assert_eq!(
            active_saves_dir_in(Some(&local), true, Some("managed:darner"), &[], None, &prog),
            Some(local.join("VIper").join("data"))
        );

        // share_saves = false uses runtime-specific dirs
        assert_eq!(
            active_saves_dir_in(Some(&local), false, Some("managed:darner"), &[], None, &prog),
            Some(local.join("darner").join("data"))
        );
        assert_eq!(
            active_saves_dir_in(Some(&local), false, Some("managed:larp"), &[], None, &prog),
            Some(prog.join("runtimes").join("larp").join("Larp").join("data"))
        );
        assert_eq!(
            active_saves_dir_in(Some(&local), false, Some("managed:larp-amd"), &[], None, &prog),
            Some(prog.join("runtimes").join("larp-amd").join("data"))
        );
        assert_eq!(
            active_saves_dir_in(Some(&local), false, Some("managed:revictory"), &[], None, &prog),
            Some(local.join("revictory").join("data")),
            "ReVIctory's own folder, not VIctory's"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
