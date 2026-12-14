//! The mod store: a signed index of mods, installed into the `mods` folder.
//!
//! The index (`store-v1.toml` + `.sig`, published with each release) lists every mod with
//! its download URL, size and SHA-256, and is signed with the release key, so a mod is only ever
//! installed byte-for-byte as it was listed. Each index carries a `serial`; an index older than
//! one already seen is refused, so nobody can serve a stale index to keep an old mod version in
//! place.
//!
//! What the store installed is recorded in `mods/.store.toml`. Only those files are ever updated or
//! removed by the store: a DLL the user put in `mods` themselves is left alone, and the store
//! refuses to install over it. Settings (`mods/<name>.toml`) are the user's and never touched.
//!
//! The index also lists **revoked** builds (by SHA-256): a mod found to be malicious or badly
//! broken after it was listed. Every time the index is read, a DLL in `mods` that is one of them
//! is moved to `mods/.disabled/` (out of what gets linked) and the reason is shown; the store
//! never installs one.
//!
//! Mods merged into another one are listed as **replaced** (`[[replaced]]`, with every SHA-256 the
//! store published for them). A copy of one of those builds is swapped for the mod that took it
//! over: that mod is installed if it isn't yet (turned off if the old one was off), the old DLL is
//! removed, and the player is told once. The old mod's hotkeys (`[keys]` in `mods/<old>.toml`)
//! are added to the new mod's settings where it has no binding for that action yet (actions can be
//! renamed on the way, see `signed::Replaced::keys`); the old settings file stays where it is, for
//! the new mod to read the rest. A DLL by that name with any other SHA-256 is the user's own and
//! left alone. Builds of a replaced mod may also be revoked, for launchers without `[[replaced]]`
//! (they disable them); this one swaps them instead, also a copy such a launcher already moved to
//! `mods/.disabled/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use viper_layout::ABI_VERSION;

use crate::fetch::write_atomic;
use crate::mods;
use crate::signed::{self, sha256_hex, Replaced, StoreIndex, StoreMod, MAX_DOC};

/// Where the index is published.
pub const INDEX_FILE: &str = "store-v1.toml";

/// Where revoked mods are moved, inside the mods folder.
pub const DISABLED_DIR: &str = ".disabled";
/// Largest mod accepted.
const MAX_MOD: u64 = 64 << 20;
const STATE_FILE: &str = ".store.toml";

/// A mod the store installed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub file: String,
    pub version: String,
    pub sha256: String,
}

/// A replaced mod that was swapped for the mod that took it over, kept until the launcher has
/// told the player (see [`take_notices`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// The replaced mod.
    pub id: String,
    pub replaced_by: String,
    /// "Partner Slap is now part of Partner Loot".
    pub message: String,
}

/// `mods/.store.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The newest index serial seen.
    #[serde(default)]
    pub serial: u64,
    #[serde(default)]
    pub installed: BTreeMap<String, Installed>,
    /// Replacements not shown to the player yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
}

fn state_path(dir: &Path) -> PathBuf {
    mods::dir(dir).join(STATE_FILE)
}

impl State {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let p = state_path(dir);
        match std::fs::read_to_string(&p) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("cannot read {}: {e}", p.display())),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        write_atomic(&state_path(dir), text.as_bytes())
    }

    /// Forgets mods whose file the user deleted.
    fn prune(&mut self, dir: &Path) {
        let m = mods::dir(dir);
        self.installed
            .retain(|_, i| m.join(&i.file).exists() || disabled_path(&m, &i.file).exists());
    }
}

/// Downloads and checks the index, and records its serial.
pub fn fetch_index(url: &str, state: &mut State, _log: fn(&str)) -> Result<StoreIndex, String> {
    let (doc, sig) = crate::fetch::get_signed(url, MAX_DOC, 1024)?;
    accept_index(&doc, &sig, &signed::store_keys(), signed::now(), state)
}

/// [`fetch_index`] from the published index ([`crate::update::store_index_urls`]): the first
/// address, then its mirrors when that one can't be reached ([`crate::mirror::first_of`]). Each
/// copy is checked (signature, expiry, serial) as the first one would be.
pub fn fetch_published_index(state: &mut State, log: fn(&str)) -> Result<StoreIndex, String> {
    let urls = crate::update::store_index_urls();
    crate::mirror::first_of(&urls[0], &urls[1..], crate::mirror::falls_back, |u| fetch_index(u, state, log))
}

/// Whether `m` can run on this VIper (matching VIper link ABI, or a VISE mod).
pub fn runs_here(m: &StoreMod) -> bool {
    m.is_vise() || m.abi == ABI_VERSION
}

/// The published index, checked but without a mods folder's serial to compare (for showing the
/// store when the marketplace catalog can't be fetched; installing still goes through
/// [`install`], which compares it).
pub fn fetch_published_index_unrecorded() -> Result<StoreIndex, String> {
    fetch_published_index(&mut State::default(), |_| {})
}

/// Checks a downloaded index against `keys`, the time and the serial already seen.
pub fn accept_index(
    doc: &[u8],
    sig: &[u8],
    keys: &[ed25519_dalek::VerifyingKey],
    now: u64,
    state: &mut State,
) -> Result<StoreIndex, String> {
    record_serial(signed::parse_store(doc, sig, keys, now)?, state)
}

/// Refuses an index older than one already seen, and remembers its serial.
fn record_serial(index: StoreIndex, state: &mut State) -> Result<StoreIndex, String> {
    if index.serial < state.serial {
        return Err(format!(
            "the store index is older than one already seen (serial {} < {}); refusing it",
            index.serial, state.serial
        ));
    }
    state.serial = index.serial;
    Ok(index)
}

/// Moves every DLL in `mods` that the index revokes to `mods/.disabled/`, forgetting it if the
/// store installed it. Returns the files disabled.
pub fn disable_revoked(dir: &Path, index: &StoreIndex, state: &mut State, log: fn(&str)) -> Result<Vec<PathBuf>, String> {
    if index.revoked.is_empty() {
        return Ok(Vec::new());
    }
    // A withdrawn build is never offered back as a rollback either.
    let withdrawn: Vec<String> = index
        .revoked
        .iter()
        .filter(|r| !index.replaced.iter().any(|x| x.sha256s.iter().any(|h| h.eq_ignore_ascii_case(&r.sha256))))
        .map(|r| r.sha256.clone())
        .collect();
    crate::rollback::forget_builds(dir, &withdrawn);
    let mut done = Vec::new();
    for m in mods::scan_files(dir)? {
        let Ok(data) = std::fs::read(&m) else { continue };
        let sha = sha256_hex(&data);
        let Some(r) = index.revoked.iter().find(|r| r.sha256.eq_ignore_ascii_case(&sha)) else {
            continue;
        };
        // A build of a replaced mod is revoked only for launchers that can't swap it: this one
        // swaps it for its replacement instead (apply_replaced), keeping the feature.
        if index
            .replaced
            .iter()
            .any(|x| x.sha256s.iter().any(|h| h.eq_ignore_ascii_case(&sha)))
        {
            continue;
        }
        let name = m.file_name().unwrap_or_default().to_owned();
        let to = mods::dir(dir).join(DISABLED_DIR).join(&name);
        let parent = to.parent().unwrap();
        std::fs::create_dir_all(parent).map_err(|e| crate::fetch::format_io_error("cannot create", parent, &e))?;
        let _ = std::fs::remove_file(&to);
        std::fs::rename(&m, &to).map_err(|e| crate::fetch::format_io_error("cannot disable", &m, &e))?;
        log(&format!(
            "VIper: DISABLED {}: this build was withdrawn from the store ({}). It was moved to {}.",
            name.to_string_lossy(),
            r.reason,
            to.display()
        ));
        state.installed.retain(|_, i| !i.file.eq_ignore_ascii_case(&name.to_string_lossy()));
        done.push(to);
    }
    Ok(done)
}

/// Where a disabled mod's DLL is kept, next to the enabled name (`x.dll.disabled`): how the
/// launcher turns a mod off.
fn disabled_path(mods_dir: &Path, file: &str) -> PathBuf {
    mods_dir.join(format!("{file}.disabled"))
}

/// Swaps every installed copy of a replaced mod for the mod that took it over (see the module
/// docs). `also_ours` lists `(id, sha256)` of installs recorded elsewhere (the launcher's own
/// marketplace records), which count as the store's copy too. A replacement that can't be done
/// now (offline, a user's own build, the new mod needs a newer VIper) is logged and tried again
/// next time. Returns the replacements made, which are also kept in `state.notices`.
pub fn apply_replaced(dir: &Path, index: &StoreIndex, state: &mut State, also_ours: &[(String, String)], log: fn(&str)) -> Vec<Notice> {
    let mut done = Vec::new();
    for r in &index.replaced {
        match replace_one(dir, index, r, state, also_ours, log) {
            Ok(Some(n)) => done.push(n),
            Ok(None) => {}
            Err(e) => log(&format!("VIper: {e}")),
        }
    }
    done
}

/// Fetches the index and swaps installed replaced mods (see [`apply_replaced`]), for the launcher
/// when it shows the mods. Returns the index's replaced mods, so it can label any left in place;
/// what was swapped is in [`take_notices`].
pub fn check_replaced(dir: &Path, also_ours: &[(String, String)], log: fn(&str)) -> Result<Vec<Replaced>, String> {
    let mut state = State::load(dir)?;
    state.prune(dir);
    let index = fetch_published_index(&mut state, log)?;
    disable_revoked(dir, &index, &mut state, log)?;
    apply_replaced(dir, &index, &mut state, also_ours, log);
    state.save(dir)?;
    Ok(index.replaced)
}

/// Swaps replaced mod `id` for the mod that took it over, now (the launcher's Migrate button).
/// Returns the message for the player.
pub fn migrate(dir: &Path, id: &str, also_ours: &[(String, String)], log: fn(&str)) -> Result<String, String> {
    let mut state = State::load(dir)?;
    state.prune(dir);
    let index = fetch_published_index(&mut state, log)?;
    let r = index
        .replaced
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("the store does not list `{id}` as replaced"))?;
    let n = replace_one(dir, &index, r, &mut state, also_ours, log)?;
    state.save(dir)?;
    let n = n.ok_or_else(|| format!("{} is not installed", display(r)))?;
    // Shown now: no notice for it later.
    let _ = take_notices(dir);
    Ok(n.message)
}

/// The replacements made since the last call, emptied (so each is shown once).
pub fn take_notices(dir: &Path) -> Vec<Notice> {
    let Ok(mut state) = State::load(dir) else { return Vec::new() };
    let notices = std::mem::take(&mut state.notices);
    if !notices.is_empty() {
        let _ = state.save(dir);
    }
    notices
}

fn stem(file: &str) -> &str {
    file.strip_suffix(".dll").or_else(|| file.strip_suffix(".DLL")).unwrap_or(file)
}

/// Adds the `[keys]` bindings of the settings file `old` to the settings file `new` for every
/// action `new` doesn't bind yet, renaming actions by `rename` (old -> new name; an empty new name
/// drops the action). Never changes a binding `new` has. Creates `new` if needed. Returns the
/// actions added.
pub fn carry_keys(old: &Path, new: &Path, rename: &BTreeMap<String, String>) -> Result<Vec<String>, String> {
    use viper_rt::config::Config;
    let Ok(old_text) = std::fs::read_to_string(old) else {
        return Ok(Vec::new());
    };
    let new_text = match std::fs::read_to_string(new) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {e}", new.display())),
    };
    let (old_cfg, _) = Config::parse(&old_text);
    let (mut cfg, problems) = Config::parse(&new_text);
    if let Some(p) = problems.first() {
        return Err(format!("{}: {p}; not adding hotkeys to it", new.display()));
    }
    let mut added = Vec::new();
    for (action, key) in old_cfg.keys("keys") {
        let target = rename.get(action).map_or(action, String::as_str).trim();
        if target.is_empty() || key.trim().is_empty() || target.contains(['.', ' ', '=']) {
            continue;
        }
        let full = format!("keys.{target}");
        if cfg.get(&full).is_none() {
            cfg.set(&full, key);
            added.push(target.to_string());
        }
    }
    if !added.is_empty() {
        write_atomic(new, cfg.to_toml().as_bytes())?;
    }
    Ok(added)
}

fn display(r: &Replaced) -> &str {
    if r.name.trim().is_empty() {
        &r.id
    } else {
        r.name.trim()
    }
}

/// [`apply_replaced`] for one entry. `Ok(None)`: no copy of it is installed.
fn replace_one(
    dir: &Path,
    index: &StoreIndex,
    r: &Replaced,
    state: &mut State,
    also_ours: &[(String, String)],
    log: fn(&str),
) -> Result<Option<Notice>, String> {
    signed::check_mod_file(&r.file)?;
    let mods_dir = mods::dir(dir);
    let old = display(r);
    // The player rolled back to it: leave it until they unpin it.
    if let Some(p) = crate::rollback::pinned(dir, &r.file) {
        if crate::rollback::player_copy(dir, &r.file).is_some() {
            log(&format!("VIper: {old} is pinned to v{}; not swapping it for `{}`", p.version, r.replaced_by));
            return Ok(None);
        }
    }
    // `mods/.disabled/<file>`: where a launcher without [[replaced]] put it when the build was
    // also revoked; it was on until then.
    let copies: Vec<(PathBuf, bool)> = [
        (mods_dir.join(&r.file), true),
        (disabled_path(&mods_dir, &r.file), false),
        (mods_dir.join(DISABLED_DIR).join(&r.file), true),
    ]
    .into_iter()
    .filter(|(p, _)| p.is_file())
    .collect();
    if copies.is_empty() {
        if state.installed.remove(&r.id).is_some() {
            log(&format!("VIper: forgot {old}: it was replaced and is not installed"));
        }
        return Ok(None);
    }
    let recorded = state.installed.get(&r.id).map(|i| i.sha256.clone());
    let ours = |p: &Path| {
        std::fs::read(p).is_ok_and(|b| {
            let sha = sha256_hex(&b);
            r.sha256s.iter().chain(recorded.iter()).any(|h| h.eq_ignore_ascii_case(&sha))
                || also_ours.iter().any(|(id, h)| *id == r.id && h.eq_ignore_ascii_case(&sha))
        })
    };
    let ours: Vec<(PathBuf, bool)> = copies.iter().filter(|(p, _)| ours(p)).cloned().collect();
    if ours.is_empty() {
        return Err(format!(
            "{} is not a build the store published, so it was left alone ({old} is now part of `{}`; delete it by hand if you want)",
            copies[0].0.display(),
            r.replaced_by
        ));
    }
    let new = index.mods.iter().find(|m| m.id == r.replaced_by).ok_or_else(|| {
        format!(
            "{old} was replaced by `{}`, which the store does not list; keeping {old}",
            r.replaced_by
        )
    })?;
    if index.revoked.iter().any(|x| x.sha256.eq_ignore_ascii_case(&new.sha256)) {
        return Err(format!(
            "{old} was replaced by {} {}, which was withdrawn; keeping {old}",
            new.name, new.version
        ));
    }
    if new.abi != ABI_VERSION {
        return Err(format!(
            "{old} was replaced by {} {}, which needs a newer VIper; keeping {old}",
            new.name, new.version
        ));
    }
    let enabled = ours.iter().any(|(_, on)| *on);
    let new_on = mods_dir.join(&new.file);
    let new_off = disabled_path(&mods_dir, &new.file);
    let message = if !new_on.exists() && !new_off.exists() {
        // A failed download returns here, before anything of the old mod is touched.
        install_from(dir, new, state, log)?;
        if enabled {
            format!(
                "{old} is now part of {}: it was installed automatically and your settings were kept",
                new.name
            )
        } else {
            std::fs::rename(&new_on, &new_off).map_err(|e| format!("cannot turn off {}: {e}", new_on.display()))?;
            format!(
                "{old} is now part of {}: it was installed automatically, turned off like {old} was, and your settings were kept",
                new.name
            )
        }
    } else {
        format!("{old} is now part of {}, which you already have; your settings were kept", new.name)
    };
    let carried = carry_keys(
        &mods_dir.join(format!("{}.toml", stem(&r.file))),
        &mods_dir.join(format!("{}.toml", stem(&new.file))),
        &r.keys,
    );
    match carried {
        Ok(a) if !a.is_empty() => log(&format!("VIper: carried {old}'s hotkeys over to {}: {}", new.name, a.join(", "))),
        Ok(_) => {}
        Err(e) => log(&format!("VIper: {e}")),
    }
    // Kept for rollback before it goes (the enabled or turned-off copy; a copy a launcher without
    // [[replaced]] moved to .disabled/ is the same build).
    if crate::rollback::player_copy(dir, &r.file).is_some() {
        let version = state.installed.get(&r.id).map(|i| i.version.clone()).unwrap_or_default();
        if let Err(e) = crate::rollback::keep(
            dir,
            &r.file,
            crate::rollback::Label {
                version: &version,
                id: &r.id,
                replaced_by: &new.id,
            },
        ) {
            log(&format!("VIper: could not keep {old} for rollback: {e}"));
        }
    }
    for (p, _) in &ours {
        match std::fs::remove_file(p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot delete {}: {e}", p.display())),
        }
    }
    if ours.len() == copies.len() {
        let _ = std::fs::remove_file(mods_dir.join(format!("{}.ui.html", stem(&r.file))));
    }
    state.installed.remove(&r.id);
    log(&format!("VIper: {message}; removed {}", r.file));
    let n = Notice {
        id: r.id.clone(),
        replaced_by: new.id.clone(),
        message,
    };
    state.notices.retain(|x| x.id != n.id);
    state.notices.push(n.clone());
    let excess = state.notices.len().saturating_sub(32);
    state.notices.drain(..excess);
    Ok(Some(n))
}

/// One row of [`list`].
#[derive(Debug, Clone)]
pub struct Listing {
    pub m: StoreMod,
    /// The installed version, if the store installed it.
    pub installed: Option<String>,
    /// Built for this VIper's link ABI.
    pub compatible: bool,
}

/// The index, with what is installed.
pub fn list(dir: &Path) -> Result<Vec<Listing>, String> {
    let mut state = State::load(dir)?;
    state.prune(dir);
    let log: fn(&str) = |l| println!("{l}");
    let index = fetch_published_index(&mut state, log)?;
    disable_revoked(dir, &index, &mut state, log)?;
    state.save(dir)?;
    let vise_state = crate::vise::StoreState::load(dir);
    let mut out: Vec<Listing> = index
        .mods
        .into_iter()
        .map(|m| Listing {
            installed: state.installed.get(&m.id).map(|i| i.version.clone()),
            compatible: m.abi == ABI_VERSION,
            m,
        })
        .collect();
    for m in index.vise_mods {
        out.push(Listing {
            installed: vise_state.installed.get(&m.id).map(|i| i.version.clone()),
            compatible: true,
            m,
        });
    }
    Ok(out)
}

/// Whether `m` matches `query` (case-insensitive, in its id, name, author or description).
pub fn matches(m: &StoreMod, query: &str) -> bool {
    let q = query.to_lowercase();
    [&m.id, &m.name, &m.author, &m.description]
        .iter()
        .any(|s| s.to_lowercase().contains(&q))
}

fn download(m: &StoreMod, _log: fn(&str)) -> Result<Vec<u8>, String> {
    if m.size > MAX_MOD {
        return Err(format!("{}: {} bytes is more than a mod may be", m.id, m.size));
    }
    let mirrors = crate::mirror::mod_file_mirrors(&m.file, &m.sha256);
    crate::mirror::first_of(&m.url, &mirrors, crate::mirror::falls_back, |u| {
        crate::fetch::get_checked(u, m.size, &m.sha256)
    })
}

/// Installs (or updates) mod `id` from the index into `mods/`. Returns the installed version.
pub fn install(dir: &Path, id: &str, log: fn(&str)) -> Result<String, String> {
    let mut state = State::load(dir)?;
    state.prune(dir);
    let index = fetch_published_index(&mut state, log)?;
    disable_revoked(dir, &index, &mut state, log)?;
    let m = index
        .mods
        .iter()
        .chain(index.vise_mods.iter())
        .find(|m| m.id == id)
        .ok_or_else(|| match index.replaced.iter().find(|r| r.id == id) {
            Some(r) => format!("{} is now part of `{}`: install that instead", display(r), r.replaced_by),
            None => format!("the store has no mod `{id}`"),
        })?;
    let m = &m.on_channel(crate::rollback::Prefs::load(dir).wants_beta(&m.id));
    if index.revoked.iter().any(|r| r.sha256.eq_ignore_ascii_case(&m.sha256)) {
        return Err(format!("{} {} was withdrawn from the store", m.id, m.version));
    }
    install_from(dir, m, &mut state, log)?;
    state.save(dir)?;
    // Asked for by hand: a pin from a rollback is over.
    crate::rollback::unpin(dir, &m.file)?;
    Ok(m.version.clone())
}

/// Installs `m` (already from a checked index) and records it in `state`.
pub fn install_from(dir: &Path, m: &StoreMod, state: &mut State, log: fn(&str)) -> Result<(), String> {
    install_with(dir, m, state, log, |m| download(m, log))
}

/// [`install_from`] with the download passed in (tests run without a network).
///
/// The copy the player uses is the one updated: the enabled `x.dll` when there is one, else a
/// disabled `x.dll.disabled`, which stays disabled. A second copy under the other name (one on,
/// one off) is an older install and is removed, so the mod is listed once and its version is the
/// one just installed.
fn install_with(
    dir: &Path,
    m: &StoreMod,
    state: &mut State,
    log: fn(&str),
    fetch: impl FnOnce(&StoreMod) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    if m.is_vise() {
        signed::check_vise_mod_file(&m.file)?;
        log(&format!("downloading VISE mod {} {} ({} KiB)", m.name, m.version, m.size.div_ceil(1024)));
        let data = fetch(m)?;
        let cands = crate::vise::candidate_runtime_dirs(dir, &[]);
        let exts = crate::vise::detect_external_vise(dir, &cands);
        crate::vise::install_store_mod(dir, &m.id, &m.version, &m.file, &data, &exts)?;
        return Ok(());
    }
    signed::check_mod_file(&m.file)?;
    if m.abi != ABI_VERSION {
        return Err(format!(
            "{} {} is built for VIper ABI {}, this VIper links ABI {ABI_VERSION}; update VIper or wait for a new build of the mod",
            m.id, m.version, m.abi
        ));
    }
    let mods_dir = mods::dir(dir);
    let on = mods_dir.join(&m.file);
    let off = disabled_path(&mods_dir, &m.file);
    let (dest, other) = if !on.exists() && off.exists() { (off, on) } else { (on, off) };
    if let Ok(have) = std::fs::read(&dest) {
        let ours = state.installed.get(&m.id).is_some_and(|i| i.file.eq_ignore_ascii_case(&m.file));
        let same = sha256_hex(&have).eq_ignore_ascii_case(&m.sha256);
        if !ours && !same {
            return Err(format!(
                "{} already exists and was not installed by the store; move it away to install `{}`",
                dest.display(),
                m.id
            ));
        }
        if same {
            log(&format!("{} {} is already installed", m.name, m.version));
        }
    }
    if !std::fs::read(&dest).is_ok_and(|h| sha256_hex(&h).eq_ignore_ascii_case(&m.sha256)) {
        log(&format!("downloading {} {} ({} KiB)", m.name, m.version, m.size.div_ceil(1024)));
        let data = fetch(m)?;
        let prev = state
            .installed
            .get(&m.id)
            .filter(|i| i.file.eq_ignore_ascii_case(&m.file))
            .map(|i| i.version.clone())
            .unwrap_or_default();
        crate::rollback::keep_before_replace(
            dir,
            &m.file,
            &m.sha256,
            crate::rollback::Label {
                version: &prev,
                id: &m.id,
                replaced_by: "",
            },
            log,
        );
        write_atomic(&dest, &data)?;
        log(&format!("installed {} {} as {}", m.name, m.version, dest.display()));
    }
    if other.exists() {
        match std::fs::remove_file(&other) {
            Ok(()) => log(&format!("removed the second copy {}", other.display())),
            Err(e) => log(&format!("could not remove the second copy {}: {e}", other.display())),
        }
    }
    // A file renamed between versions: remove the old one.
    if let Some(prev) = state.installed.get(&m.id) {
        if !prev.file.eq_ignore_ascii_case(&m.file) {
            let _ = std::fs::remove_file(mods_dir.join(&prev.file));
            let _ = std::fs::remove_file(disabled_path(&mods_dir, &prev.file));
        }
    }
    state.installed.insert(
        m.id.clone(),
        Installed {
            file: m.file.clone(),
            version: m.version.clone(),
            sha256: m.sha256.clone(),
        },
    );
    Ok(())
}

/// Records a mod installed via the launcher's marketplace path in `mods/.store.toml`, so future
/// signed-store installs/upgrades/removals stay in sync with `.viper-marketplace.json`.
pub fn record_installed(dir: &Path, id: &str, file: &str, version: &str, sha256: &str) -> Result<(), String> {
    let mut state = State::load(dir)?;
    state.installed.insert(
        id.to_string(),
        Installed {
            file: file.to_string(),
            version: version.to_string(),
            sha256: sha256.to_string(),
        },
    );
    state.save(dir)
}

/// Drops any `mods/.store.toml` record for `id` or `file` (used when the launcher removes a mod
/// outside `store::remove` so stale records cannot linger).
pub fn forget_installed(dir: &Path, id: &str, file: &str) -> Result<(), String> {
    let mut state = State::load(dir)?;
    let before = state.installed.len();
    state.installed.remove(id);
    if !file.is_empty() {
        state.installed.retain(|_, i| !i.file.eq_ignore_ascii_case(file));
    }
    if state.installed.len() != before {
        state.save(dir)?;
    }
    Ok(())
}

/// Removes mod `id`, if the store installed it. Its settings file stays.
pub fn remove(dir: &Path, id: &str) -> Result<PathBuf, String> {
    let mut state = State::load(dir)?;
    if let Some(i) = state.installed.remove(id) {
        let p = mods::dir(dir).join(&i.file);
        for f in [p.clone(), disabled_path(&mods::dir(dir), &i.file)] {
            match std::fs::remove_file(&f) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot delete {}: {e}", f.display())),
            }
        }
        state.save(dir)?;
        return Ok(p);
    }
    let vise_state = crate::vise::StoreState::load(dir);
    if let Some(v) = vise_state.installed.get(id) {
        let p = crate::vise::root_dir(dir).join(&v.file);
        let cands = crate::vise::candidate_runtime_dirs(dir, &[]);
        let exts = crate::vise::detect_external_vise(dir, &cands);
        crate::vise::remove_mod(dir, id, &exts)?;
        return Ok(p);
    }
    Err(format!("`{id}` was not installed from the store (delete its file from the mods folder by hand)"))
}

/// Updates every mod the store installed to the index's version, when that is newer and built for
/// this VIper. A mod whose file was changed since it was installed is left alone. Returns the ids
/// updated.
pub fn upgrade_all(dir: &Path, log: fn(&str)) -> Result<Vec<String>, String> {
    let mut state = State::load(dir)?;
    state.prune(dir);
    if state.installed.is_empty() && mods::scan_files(dir)?.is_empty() {
        return Ok(Vec::new());
    }
    // Read even with no store mods installed: revocations apply to every DLL in the folder.
    let index = match fetch_published_index(&mut state, log) {
        Ok(i) => i,
        // No index published yet: nothing to update or revoke.
        Err(e) if crate::fetch::is_not_found(&e) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    disable_revoked(dir, &index, &mut state, log)?;
    let mut done: Vec<String> = apply_replaced(dir, &index, &mut state, &[], log)
        .into_iter()
        .map(|n| n.replaced_by)
        .collect();
    let prefs = crate::rollback::Prefs::load(dir);
    for (id, inst) in state.installed.clone() {
        let Some(m) = index.mods.iter().find(|m| m.id == id) else {
            continue;
        };
        if let Some(p) = prefs.pin(&inst.file) {
            log(&format!("{id} is pinned to v{} (rolled back); not updating it", p.version));
            continue;
        }
        let m = &m.on_channel(prefs.wants_beta(&id));
        if !signed::is_newer(&m.version, &inst.version) {
            continue;
        }
        if m.abi != ABI_VERSION {
            log(&format!("{id} {} needs a newer VIper; keeping {}", m.version, inst.version));
            continue;
        }
        if index.revoked.iter().any(|r| r.sha256.eq_ignore_ascii_case(&m.sha256)) {
            continue;
        }
        let have = std::fs::read(mods::dir(dir).join(&inst.file))
            .map(|b| sha256_hex(&b))
            .unwrap_or_default();
        if !have.eq_ignore_ascii_case(&inst.sha256) {
            log(&format!("{id}: its file was changed since it was installed; not updating it"));
            continue;
        }
        match install_from(dir, m, &mut state, log) {
            Ok(()) => done.push(id),
            Err(e) => log(&format!("{id}: {e}")),
        }
    }
    state.save(dir)?;
    done.sort();
    done.dedup();
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[9u8; 32])
    }

    const NOW: u64 = 1_800_000_000;

    fn index(serial: u64) -> (String, String) {
        let doc = format!("kind = \"viper-store\"\nformat = 1\nexpires = 1900000000\nserial = {serial}\n");
        let sig = signed::hex(&key().sign(doc.as_bytes()).to_bytes());
        (doc, sig)
    }

    #[test]
    fn older_index_is_refused() {
        let mut st = State::default();
        let (d, s) = index(5);
        accept_index(d.as_bytes(), s.as_bytes(), &[key().verifying_key()], NOW, &mut st).unwrap();
        assert_eq!(st.serial, 5);
        let (d, s) = index(4);
        assert!(accept_index(d.as_bytes(), s.as_bytes(), &[key().verifying_key()], NOW, &mut st).is_err());
        let (d, s) = index(5);
        assert!(accept_index(d.as_bytes(), s.as_bytes(), &[key().verifying_key()], NOW, &mut st).is_ok());
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("viper-store-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(mods::dir(&d)).unwrap();
        d
    }

    fn listed(file: &str, data: &[u8]) -> StoreMod {
        StoreMod {
            id: "coords".into(),
            name: "Coords".into(),
            version: "0.1.0".into(),
            author: "a".into(),
            description: "d".into(),
            file: file.into(),
            url: "https://example.invalid/x.dll".into(),
            sha256: sha256_hex(data),
            size: data.len() as u64,
            abi: ABI_VERSION,
            framework: "viper".into(),
            source: String::new(),
            license: String::new(),
            beta: None,
        }
    }

    #[test]
    fn never_installs_over_a_users_own_dll() {
        let d = tmp("own");
        std::fs::write(mods::dir(&d).join("viper_coords.dll"), b"the user's build").unwrap();
        let mut st = State::default();
        let e = install_from(&d, &listed("viper_coords.dll", b"store build"), &mut st, |_| {}).unwrap_err();
        assert!(e.contains("not installed by the store"), "{e}");
        assert_eq!(std::fs::read(mods::dir(&d).join("viper_coords.dll")).unwrap(), b"the user's build");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_identical_file_is_adopted_and_removable() {
        let d = tmp("same");
        std::fs::write(mods::dir(&d).join("viper_coords.dll"), b"store build").unwrap();
        let mut st = State::default();
        install_from(&d, &listed("viper_coords.dll", b"store build"), &mut st, |_| {}).unwrap();
        st.save(&d).unwrap();
        assert_eq!(State::load(&d).unwrap().installed["coords"].version, "0.1.0");
        remove(&d, "coords").unwrap();
        assert!(!mods::dir(&d).join("viper_coords.dll").exists());
        assert!(remove(&d, "coords").is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn revoked_builds_are_disabled() {
        let d = tmp("revoked");
        std::fs::write(mods::dir(&d).join("bad.dll"), b"malicious").unwrap();
        std::fs::write(mods::dir(&d).join("good.dll"), b"fine").unwrap();
        let mut st = State::default();
        st.installed.insert(
            "bad".into(),
            Installed {
                file: "bad.dll".into(),
                version: "1.0.0".into(),
                sha256: sha256_hex(b"malicious"),
            },
        );
        let index = StoreIndex {
            kind: signed::KIND_STORE.into(),
            format: signed::FORMAT,
            expires: u64::MAX,
            serial: 1,
            mods: Vec::new(),
            vise_mods: Vec::new(),
            replaced: Vec::new(),
            revoked: vec![signed::Revoked {
                sha256: sha256_hex(b"malicious"),
                reason: "steals saves".into(),
            }],
        };
        let off = disable_revoked(&d, &index, &mut st, |_| {}).unwrap();
        assert_eq!(off.len(), 1);
        assert!(!mods::dir(&d).join("bad.dll").exists());
        assert!(mods::dir(&d).join(DISABLED_DIR).join("bad.dll").exists());
        assert!(mods::dir(&d).join("good.dll").exists());
        assert!(st.installed.is_empty());
        let names: Vec<_> = mods::scan_files(&d).unwrap().into_iter().map(|p| p.file_stem().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["good"], "a disabled mod is not linked");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Serves `data` over http on localhost to every request; returns its URL.
    fn serve(data: &'static [u8]) -> String {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.dll", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                let mut buf = [0u8; 4096];
                let _ = c.read(&mut buf);
                let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()).as_bytes());
                let _ = c.write_all(data);
            }
        });
        url
    }

    const OLD: &[u8] = b"partner slap 0.1.0";
    const NEW: &[u8] = b"partner loot 0.2.0 with slap";

    fn merged(url: &str, abi: u32) -> StoreIndex {
        StoreIndex {
            kind: signed::KIND_STORE.into(),
            format: signed::FORMAT,
            expires: u64::MAX,
            serial: 1,
            vise_mods: Vec::new(),
            mods: vec![StoreMod {
                id: "partner-loot".into(),
                name: "Partner Loot".into(),
                version: "0.2.0".into(),
                file: "viper_partner_loot.dll".into(),
                url: url.into(),
                sha256: sha256_hex(NEW),
                size: NEW.len() as u64,
                abi,
                ..listed("x.dll", b"")
            }],
            revoked: Vec::new(),
            replaced: vec![Replaced {
                id: "partner-slap".into(),
                name: "Partner Slap".into(),
                file: "viper_partner_slap.dll".into(),
                replaced_by: "partner-loot".into(),
                sha256s: vec![sha256_hex(b"an older build"), sha256_hex(OLD)],
                reason: "merged".into(),
                keys: BTreeMap::from([("menu".to_string(), "slap_menu".to_string()), ("debug".to_string(), String::new())]),
            }],
        }
    }

    #[test]
    fn a_replaced_mod_is_swapped_for_its_successor_once() {
        let d = tmp("replaced");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), OLD).unwrap();
        std::fs::write(m.join("viper_partner_slap.toml"), "[keys]\nslap = \"G\"\n").unwrap();
        std::fs::write(m.join("viper_partner_slap.ui.html"), "<html></html>").unwrap();
        let mut st = State::default();
        let done = apply_replaced(&d, &merged(&serve(NEW), ABI_VERSION), &mut st, &[], |_| {});
        assert_eq!(done.len(), 1);
        assert_eq!(
            done[0].message,
            "Partner Slap is now part of Partner Loot: it was installed automatically and your settings were kept"
        );
        assert_eq!(std::fs::read(m.join("viper_partner_loot.dll")).unwrap(), NEW);
        assert!(!m.join("viper_partner_slap.dll").exists());
        assert!(!m.join("viper_partner_slap.ui.html").exists());
        assert!(m.join("viper_partner_slap.toml").exists(), "settings stay for the new mod to read");
        assert_eq!(st.installed["partner-loot"].version, "0.2.0");
        st.save(&d).unwrap();
        // Told once.
        assert_eq!(take_notices(&d).len(), 1);
        assert!(take_notices(&d).is_empty());
        // Nothing left to do the next time.
        let mut st = State::load(&d).unwrap();
        assert!(apply_replaced(&d, &merged("https://example.invalid/x", ABI_VERSION), &mut st, &[], |_| {}).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_replaced_mod_is_kept_for_rollback_and_a_pinned_one_is_left_alone() {
        let d = tmp("replaced-rollback");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), OLD).unwrap();
        std::fs::write(m.join("viper_partner_slap.toml"), "[keys]\nslap = \"G\"\n").unwrap();
        // Pinned (rolled back): not swapped.
        crate::rollback::pin(&d, "viper_partner_slap.dll", crate::rollback::Pin { version: "0.1.0".into(), ..Default::default() }).unwrap();
        let mut st = State::default();
        assert!(apply_replaced(&d, &merged(&serve(NEW), ABI_VERSION), &mut st, &[], |_| {}).is_empty());
        assert!(m.join("viper_partner_slap.dll").exists());
        // Unpinned: swapped, and the old build is kept, marked as replaced by its successor.
        crate::rollback::unpin(&d, "viper_partner_slap.dll").unwrap();
        assert_eq!(apply_replaced(&d, &merged(&serve(NEW), ABI_VERSION), &mut st, &[], |_| {}).len(), 1);
        assert!(!m.join("viper_partner_slap.dll").exists());
        let kept = crate::rollback::list(&d, "viper_partner_slap.dll");
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].sha256.as_str(), kept[0].replaced_by.as_str()), (sha256_hex(OLD).as_str(), "partner-loot"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_update_keeps_the_previous_build() {
        let d = tmp("update-keeps");
        let mut st = State::default();
        let v1 = listed("viper_coords.dll", b"build one");
        install_with(&d, &v1, &mut st, |_| {}, |_| Ok(b"build one".to_vec())).unwrap();
        assert!(crate::rollback::list(&d, "viper_coords.dll").is_empty(), "nothing replaced on a first install");
        let v2 = StoreMod { version: "0.2.0".into(), ..listed("viper_coords.dll", b"build two") };
        install_with(&d, &v2, &mut st, |_| {}, |_| Ok(b"build two".to_vec())).unwrap();
        let kept = crate::rollback::list(&d, "viper_coords.dll");
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].version.as_str(), kept[0].id.as_str()), ("0.1.0", "coords"));
        st.save(&d).unwrap();
        // Rolling back updates the store's record, so it reads 0.1.0 and the pin holds it.
        crate::rollback::restore(&d, "viper_coords.dll", &kept[0].sha256, "0.2.0").unwrap();
        let st = State::load(&d).unwrap();
        assert_eq!(st.installed["coords"].version, "0.1.0");
        assert_eq!(std::fs::read(mods::dir(&d).join("viper_coords.dll")).unwrap(), b"build one");
        assert_eq!(crate::rollback::pinned(&d, "viper_coords.dll").unwrap().version, "0.1.0");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn hotkeys_are_carried_over_without_overwriting() {
        let d = tmp("replaced-keys");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), OLD).unwrap();
        std::fs::write(
            m.join("viper_partner_slap.toml"),
            "[keys]\nslap_partner = \"G\"\nmenu = \"F7\"\ndebug = \"F12\"\npartner_loot = \"K\"\n\n[mod]\nrange = \"3\"\n",
        )
        .unwrap();
        // Already installed, with a binding of its own.
        std::fs::write(m.join("viper_partner_loot.dll"), b"installed loot").unwrap();
        std::fs::write(
            m.join("viper_partner_loot.toml"),
            "[keys]\npartner_loot = \"Alt+L\"\n\n[mod]\nlog = \"true\"\n",
        )
        .unwrap();
        let mut st = State::default();
        assert_eq!(
            apply_replaced(&d, &merged("https://example.invalid/x", ABI_VERSION), &mut st, &[], |_| {}).len(),
            1
        );
        let (cfg, problems) = viper_rt::config::Config::parse(&std::fs::read_to_string(m.join("viper_partner_loot.toml")).unwrap());
        assert!(problems.is_empty());
        assert_eq!(cfg.get("keys.partner_loot"), Some("Alt+L"), "a binding it has is never changed");
        assert_eq!(cfg.get("keys.slap_partner"), Some("G"), "same action name: carried over");
        assert_eq!(cfg.get("keys.slap_menu"), Some("F7"), "renamed action");
        assert_eq!(cfg.get("keys.menu"), None, "the old name is not bound");
        assert_eq!(cfg.get("keys.debug"), None, "renamed to nothing: dropped");
        assert_eq!(cfg.get("mod.log"), Some("true"), "its other settings stay");
        assert_eq!(cfg.get("mod.range"), None, "only hotkeys are carried");
        assert!(m.join("viper_partner_slap.toml").exists());
        // Nothing to add: the file is left as it is.
        let before = std::fs::read(m.join("viper_partner_loot.toml")).unwrap();
        let added = carry_keys(
            &m.join("viper_partner_slap.toml"),
            &m.join("viper_partner_loot.toml"),
            &merged("", 2).replaced[0].keys,
        )
        .unwrap();
        assert!(added.is_empty());
        assert_eq!(std::fs::read(m.join("viper_partner_loot.toml")).unwrap(), before);
        // A successor without settings gets a file with the hotkeys.
        let fresh = m.join("fresh.toml");
        assert_eq!(
            carry_keys(&m.join("viper_partner_slap.toml"), &fresh, &BTreeMap::new())
                .unwrap()
                .len(),
            4
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_turned_off_mod_is_replaced_by_a_turned_off_one() {
        let d = tmp("replaced-off");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll.disabled"), OLD).unwrap();
        let mut st = State::default();
        let done = apply_replaced(&d, &merged(&serve(NEW), ABI_VERSION), &mut st, &[], |_| {});
        assert_eq!(done.len(), 1);
        assert!(done[0].message.contains("turned off like Partner Slap was"), "{}", done[0].message);
        assert!(!m.join("viper_partner_loot.dll").exists());
        assert_eq!(std::fs::read(m.join("viper_partner_loot.dll.disabled")).unwrap(), NEW);
        assert!(!m.join("viper_partner_slap.dll.disabled").exists());
        let names: Vec<_> = mods::scan_files(&d).unwrap().into_iter().map(|p| p.file_stem().unwrap().to_string_lossy().into_owned()).collect();
        assert!(names.is_empty(), "nothing is linked: {names:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_installed_successor_keeps_its_own_state() {
        let d = tmp("replaced-have");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), OLD).unwrap();
        std::fs::write(m.join("viper_partner_loot.dll.disabled"), b"the player turned this off").unwrap();
        let mut st = State::default();
        // No download happens: the URL would fail.
        let done = apply_replaced(&d, &merged("https://example.invalid/x", ABI_VERSION), &mut st, &[], |_| {});
        assert_eq!(done.len(), 1);
        assert!(!m.join("viper_partner_slap.dll").exists());
        assert!(!m.join("viper_partner_loot.dll").exists());
        assert_eq!(
            std::fs::read(m.join("viper_partner_loot.dll.disabled")).unwrap(),
            b"the player turned this off"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_users_own_build_of_a_replaced_mod_is_left_alone() {
        let d = tmp("replaced-own");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), b"built it myself").unwrap();
        let mut st = State::default();
        let index = merged(&serve(NEW), ABI_VERSION);
        assert!(apply_replaced(&d, &index, &mut st, &[], |_| {}).is_empty());
        assert_eq!(std::fs::read(m.join("viper_partner_slap.dll")).unwrap(), b"built it myself");
        assert!(!m.join("viper_partner_loot.dll").exists());
        assert!(st.notices.is_empty());
        // A copy the launcher's own records say it installed counts as the store's.
        let rec = [("partner-slap".to_string(), sha256_hex(b"built it myself"))];
        assert_eq!(apply_replaced(&d, &index, &mut st, &rec, |_| {}).len(), 1);
        assert!(!m.join("viper_partner_slap.dll").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_revoked_build_of_a_replaced_mod_is_swapped_not_disabled() {
        let d = tmp("replaced-revoked");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), OLD).unwrap();
        let mut index = merged(&serve(NEW), ABI_VERSION);
        index.revoked.push(signed::Revoked {
            sha256: sha256_hex(OLD),
            reason: "now part of Partner Loot".into(),
        });
        let mut st = State::default();
        assert!(
            disable_revoked(&d, &index, &mut st, |_| {}).unwrap().is_empty(),
            "left for the swap"
        );
        assert_eq!(apply_replaced(&d, &index, &mut st, &[], |_| {}).len(), 1);
        assert_eq!(std::fs::read(m.join("viper_partner_loot.dll")).unwrap(), NEW);
        assert!(!m.join("viper_partner_slap.dll").exists());
        // A copy an older launcher already moved away (it was on): swapped for an enabled one.
        let d2 = tmp("replaced-revoked-before");
        let m2 = mods::dir(&d2);
        std::fs::create_dir_all(m2.join(DISABLED_DIR)).unwrap();
        std::fs::write(m2.join(DISABLED_DIR).join("viper_partner_slap.dll"), OLD).unwrap();
        assert_eq!(apply_replaced(&d2, &index, &mut State::default(), &[], |_| {}).len(), 1);
        assert_eq!(std::fs::read(m2.join("viper_partner_loot.dll")).unwrap(), NEW);
        assert!(!m2.join(DISABLED_DIR).join("viper_partner_slap.dll").exists());
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&d2).unwrap();
    }

    #[test]
    fn a_failed_download_keeps_the_old_mod_and_retries() {
        let d = tmp("replaced-offline");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), OLD).unwrap();
        let mut st = State::default();
        // Nothing listens there: the download fails.
        assert!(apply_replaced(&d, &merged("http://127.0.0.1:9/m.dll", ABI_VERSION), &mut st, &[], |_| {}).is_empty());
        assert_eq!(
            std::fs::read(m.join("viper_partner_slap.dll")).unwrap(),
            OLD,
            "still installed and on"
        );
        assert!(!m.join("viper_partner_loot.dll").exists());
        assert!(st.notices.is_empty());
        // The next time it works.
        assert_eq!(apply_replaced(&d, &merged(&serve(NEW), ABI_VERSION), &mut st, &[], |_| {}).len(), 1);
        assert!(!m.join("viper_partner_slap.dll").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_half_done_swap_finishes_next_time() {
        // Stopped after the new mod went in, before the old one was removed.
        let d = tmp("replaced-half");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), OLD).unwrap();
        std::fs::write(m.join("viper_partner_loot.dll"), NEW).unwrap();
        let mut st = State::default();
        let done = apply_replaced(&d, &merged("https://example.invalid/x", ABI_VERSION), &mut st, &[], |_| {});
        assert_eq!(done.len(), 1);
        assert!(done[0].message.contains("which you already have"), "{}", done[0].message);
        assert!(!m.join("viper_partner_slap.dll").exists());
        assert_eq!(std::fs::read(m.join("viper_partner_loot.dll")).unwrap(), NEW);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_successor_for_another_abi_keeps_the_old_mod() {
        let d = tmp("replaced-abi");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_partner_slap.dll"), OLD).unwrap();
        let mut st = State::default();
        assert!(apply_replaced(&d, &merged("https://example.invalid/x", ABI_VERSION + 1), &mut st, &[], |_| {}).is_empty());
        assert_eq!(std::fs::read(m.join("viper_partner_slap.dll")).unwrap(), OLD);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn wrong_abi_is_refused() {
        let d = tmp("abi");
        let mut m = listed("viper_coords.dll", b"x");
        m.abi = ABI_VERSION + 1;
        assert!(install_from(&d, &m, &mut State::default(), |_| {}).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_update_replaces_the_enabled_copy_and_removes_a_disabled_second_copy() {
        // The player had the mod twice: on (an older store build) and off (older still).
        let d = tmp("two-copies");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_coords.dll"), b"0.0.9 build").unwrap();
        std::fs::write(m.join("viper_coords.dll.disabled"), b"0.0.8 build").unwrap();
        let mut st = State::default();
        st.installed.insert(
            "coords".into(),
            Installed { file: "viper_coords.dll".into(), version: "0.0.9".into(), sha256: sha256_hex(b"0.0.9 build") },
        );
        let new = listed("viper_coords.dll", b"store build");
        install_with(&d, &new, &mut st, |_| {}, |_| Ok(b"store build".to_vec())).unwrap();
        assert_eq!(std::fs::read(m.join("viper_coords.dll")).unwrap(), b"store build");
        assert!(!m.join("viper_coords.dll.disabled").exists(), "the stale second copy is gone");
        assert_eq!(st.installed["coords"].version, "0.1.0");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_update_of_a_disabled_mod_keeps_it_disabled() {
        let d = tmp("disabled-only");
        let m = mods::dir(&d);
        std::fs::write(m.join("viper_coords.dll.disabled"), b"0.0.9 build").unwrap();
        let mut st = State::default();
        st.installed.insert(
            "coords".into(),
            Installed { file: "viper_coords.dll".into(), version: "0.0.9".into(), sha256: sha256_hex(b"0.0.9 build") },
        );
        st.prune(&d);
        assert!(st.installed.contains_key("coords"), "a disabled store mod is still the store's");
        let new = listed("viper_coords.dll", b"store build");
        install_with(&d, &new, &mut st, |_| {}, |_| Ok(b"store build".to_vec())).unwrap();
        assert!(!m.join("viper_coords.dll").exists(), "no second, enabled copy appears");
        assert_eq!(std::fs::read(m.join("viper_coords.dll.disabled")).unwrap(), b"store build");
        st.save(&d).unwrap();
        remove(&d, "coords").unwrap();
        assert!(!m.join("viper_coords.dll.disabled").exists(), "remove takes the disabled copy too");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
