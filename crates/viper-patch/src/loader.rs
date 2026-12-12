//! VIper in the player's own runtime: what the launcher (and `viper.exe install`) puts where.
//!
//! VIper never writes the game executable. Every runtime that runs the game loads VIper itself:
//!
//! | Runtime | Route | What goes where |
//! |---|---|---|
//! | VIctory, FoxHound, Ocean Drive | mods folder | [`STUB_FILE`] in `%VICTORY_HOME%\mods` (default `%LOCALAPPDATA%\victory\mods`) |
//! | Darner | mods folder + `DARNER_MODS=1` (user environment), else the proxy | [`STUB_FILE`] in `%DARNER_HOME%\mods` (default `%LOCALAPPDATA%\darner\mods`); [`PROXY_FILE`] beside the Darner exe when its log says mods were off |
//! | LARP, LARP (AMD) | mods folder | [`STUB_FILE`] in `%LOCALAPPDATA%\larp\mods` |
//! | ReVIctory, VIctory-xmem, VODKA (no mods folder) | proxy | [`PROXY_FILE`] beside the runtime's exe (never over somebody else's) |
//!
//! The stub and the proxy start `<VIper folder>\core\viper_core.dll` ([`CORE_FILE`]), which loads
//! the mods in `<VIper folder>\mods` into the game and writes a status file per game process
//! (`<VIper folder>\status\<pid>.json`, [`StatusFile`]) the launcher shows as "Running from ...".
//! The VIper folder is `%VIPER_HOME%`, default `%LOCALAPPDATA%\VIper` ([`home`]).
//!
//! The player's choices (a runtime switched off, an exe picked with "Find my folder", the Darner
//! route) are kept in `<VIper folder>\runtimes.toml` ([`Settings`]).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// What a runtime's mods folder gets. A `.dll` name: FoxHound loads only `*.dll` from its folder.
pub const STUB_FILE: &str = "viper_asi.dll";
/// The core, in `<VIper folder>\core`.
pub const CORE_FILE: &str = "viper_core.dll";
/// For a runtime without a mods folder that imports XInput (ReVIctory, VIctory-xmem, VODKA, and
/// Darner when `DARNER_MODS` doesn't reach it): this DLL beside its executable forwards XInput to
/// the system's and starts VIper (`loader/proxy`).
pub const PROXY_FILE: &str = "xinput1_4.dll";
/// The player's runtime choices, in the VIper folder.
pub const SETTINGS_FILE: &str = "runtimes.toml";
/// Status files of the games VIper ran in, in the VIper folder.
pub const STATUS_DIR: &str = "status";

/// `viper_asi.dll`, when it was built before this launcher (`build.sh`).
#[cfg(viper_asi_stub)]
pub fn stub() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_ASI_STUB_PATH")))
}
#[cfg(not(viper_asi_stub))]
pub fn stub() -> Option<&'static [u8]> {
    None
}

/// `viper_core.dll`, when it was built before this launcher (`build.sh`).
#[cfg(viper_asi_core)]
pub fn core() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_ASI_CORE_PATH")))
}
#[cfg(not(viper_asi_core))]
pub fn core() -> Option<&'static [u8]> {
    None
}

/// The `xinput1_4.dll` proxy, when it was built before this launcher (`build.sh`).
#[cfg(viper_asi_proxy)]
pub fn proxy() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_ASI_PROXY_PATH")))
}
#[cfg(not(viper_asi_proxy))]
pub fn proxy() -> Option<&'static [u8]> {
    None
}

/// The VIper folder: `%VIPER_HOME%`, else `%LOCALAPPDATA%\VIper` (where the stub looks too).
pub fn home() -> Option<PathBuf> {
    home_from(&|k| std::env::var_os(k))
}

fn home_from(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(h) = env("VIPER_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(h));
    }
    env("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|l| PathBuf::from(l).join("VIper"))
}

// ---- runtimes ------------------------------------------------------------------------------------

/// The runtimes VIper knows how to get into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// VIctory and the runtimes that share its mods folder (FoxHound, Ocean Drive).
    Victory,
    Darner,
    /// LARP, LARP (AMD) and the LARP forks that read `%LOCALAPPDATA%\larp\mods`.
    Larp,
    /// A runtime without a mods folder: ReVIctory, VIctory-xmem, VODKA.
    Proxy,
}

impl Kind {
    pub const fn id(self) -> &'static str {
        match self {
            Kind::Victory => "victory",
            Kind::Darner => "darner",
            Kind::Larp => "larp",
            Kind::Proxy => "proxy",
        }
    }
}

/// How VIper gets into one runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Route {
    /// [`STUB_FILE`] in the runtime's mods folder.
    ModsFolder,
    /// Darner: [`STUB_FILE`] in `darner\mods` and `DARNER_MODS=1` in the user's environment.
    DarnerMods,
    /// [`PROXY_FILE`] beside the runtime's executable.
    Proxy,
}

/// What the launcher's "Your runtimes" page shows for one runtime.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeView {
    /// `victory`, `darner`, `larp`, or `proxy:<exe path>` for each proxy runtime.
    pub id: String,
    pub kind: Kind,
    /// Display name: "VIctory", "Darner", "LARP", or the exe's name.
    pub name: String,
    pub route: Route,
    /// The mods folder or the exe VIper is in (or would go in).
    pub place: String,
    /// The runtime was found on this PC (its folder or exe exists).
    pub found: bool,
    pub enabled: bool,
    /// VIper's files are in place for it now.
    pub installed: bool,
    /// Why not, or what to do ("Find my Darner folder", "another xinput1_4.dll is there", ...).
    pub note: Option<String>,
    /// The last game it ran, from its status file.
    pub last: Option<StatusFile>,
}

/// The player's choices, `<VIper folder>\runtimes.toml`.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    /// Runtime id -> its settings.
    #[serde(default)]
    pub runtime: BTreeMap<String, RuntimeSettings>,
    /// Executables the player picked with "Find my <runtime> folder", or the launcher saw run.
    #[serde(default)]
    pub exes: Vec<String>,
    /// `DARNER_MODS=1` was put into the user's environment by VIper.
    #[serde(default)]
    pub darner_env_set: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeSettings {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Darner only: the route in use (`darner-mods` first, `proxy` once its log said mods were off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<Route>,
}

fn yes() -> bool {
    true
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            route: None,
        }
    }
}

impl Settings {
    pub fn load(home: &Path) -> Self {
        std::fs::read_to_string(home.join(SETTINGS_FILE))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        put(&home.join(SETTINGS_FILE), text.as_bytes()).map(|_| ())
    }

    pub fn enabled(&self, id: &str) -> bool {
        self.runtime.get(id).is_none_or(|r| r.enabled)
    }

    fn darner_route(&self) -> Route {
        self.runtime
            .get(Kind::Darner.id())
            .and_then(|r| r.route)
            .unwrap_or(Route::DarnerMods)
    }
}

/// Where the mods-folder runtimes keep their folders on this PC (from the environment).
#[derive(Debug, Clone, PartialEq)]
pub struct Folders {
    pub victory: Option<PathBuf>,
    pub darner: Option<PathBuf>,
    pub larp: Option<PathBuf>,
}

impl Folders {
    pub fn here() -> Self {
        Self::from_env(&|k| std::env::var_os(k))
    }

    fn from_env(env: &dyn Fn(&str) -> Option<OsString>) -> Self {
        let local = env("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from);
        let own = |var: &str, name: &str| {
            env(var)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| local.as_ref().map(|l| l.join(name)))
        };
        Self {
            victory: own("VICTORY_HOME", "victory"),
            darner: own("DARNER_HOME", "darner"),
            larp: local.as_ref().map(|l| l.join("larp")),
        }
    }
}

/// Strings only a runtime that loads a mods folder carries (its log lines about loading one).
const VICTORY_MARK: &[u8] = b"(victory\\mods)";
const DARNER_MARK: &[u8] = b"(darner\\mods)";
const LARP_MARK: &[u8] = b"larp::mods";
const VODKA_MARK: &[u8] = b"VODKA-BUILD-ID:";

fn has(bytes: &[u8], m: &[u8]) -> bool {
    bytes.windows(m.len()).any(|w| w == m)
}

/// Whether the runtime executable `bytes` loads DLLs from a mods folder (so the stub can start
/// VIper in it). ReVIctory 0.2.0 and VIctory-xmem 0.1.0 don't.
pub fn runtime_loads_mods(bytes: &[u8]) -> bool {
    [VICTORY_MARK, DARNER_MARK, LARP_MARK].iter().any(|m| has(bytes, m))
}

/// Which runtime the executable `bytes` is, as far as getting VIper in goes. `None`: not a
/// runtime VIper can get into (no mods folder and no XInput import).
pub fn classify(bytes: &[u8]) -> Option<Kind> {
    if has(bytes, DARNER_MARK) {
        Some(Kind::Darner)
    } else if has(bytes, LARP_MARK) && !has(bytes, VODKA_MARK) {
        Some(Kind::Larp)
    } else if has(bytes, VICTORY_MARK) {
        Some(Kind::Victory)
    } else if runtime_imports_xinput(bytes) {
        Some(Kind::Proxy)
    } else {
        None
    }
}

/// Whether the runtime executable `bytes` imports `xinput1_4.dll` (so [`PROXY_FILE`] beside it is
/// loaded with it).
pub fn runtime_imports_xinput(bytes: &[u8]) -> bool {
    crate::pe::Pe::parse(bytes)
        .and_then(|pe| pe.imports(bytes))
        .is_ok_and(|imps| imps.iter().any(|(dll, _, _)| dll.eq_ignore_ascii_case(PROXY_FILE)))
}

/// Whether `bytes` is VIper's proxy (any version): it names `viper_core_start`.
pub fn is_our_proxy(bytes: &[u8]) -> bool {
    has(bytes, b"viper_core_start\0")
}

/// Writes `bytes` to `path` unless it holds them already (beside it, then renamed over it).
/// `Ok(false)`: unchanged.
fn put(path: &Path, bytes: &[u8]) -> Result<bool, String> {
    if std::fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(false);
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| crate::fetch::format_io_error("cannot create", p, &e))?;
    }
    let tmp = path.with_extension("viper.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| crate::fetch::format_io_error("cannot write", &tmp, &e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        crate::fetch::format_io_error("cannot write", path, &e)
    })?;
    Ok(true)
}

/// Puts the proxy beside `runtime_exe`. Refuses to replace an `xinput1_4.dll` that is not VIper's
/// (a player's own, a controller fix).
pub fn install_proxy(runtime_exe: &Path, proxy: &[u8]) -> Result<PathBuf, String> {
    let dir = runtime_exe.parent().ok_or("the runtime has no folder")?;
    let dest = dir.join(PROXY_FILE);
    if let Ok(have) = std::fs::read(&dest) {
        if !is_our_proxy(&have) {
            return Err(format!("{} is somebody else's; VIper leaves it alone", dest.display()));
        }
    }
    put(&dest, proxy)?;
    Ok(dest)
}

/// Removes VIper's proxy beside `runtime_exe` (never somebody else's file).
pub fn remove_proxy(runtime_exe: &Path) -> bool {
    let Some(dest) = runtime_exe.parent().map(|d| d.join(PROXY_FILE)) else {
        return false;
    };
    std::fs::read(&dest).is_ok_and(|b| is_our_proxy(&b)) && std::fs::remove_file(&dest).is_ok()
}

/// Puts the stub into `mods_dir`.
pub fn install_stub(mods_dir: &Path, stub: &[u8]) -> Result<bool, String> {
    put(&mods_dir.join(STUB_FILE), stub)
}

/// Removes the stub from `mods_dir`.
pub fn remove_stub(mods_dir: &Path) -> bool {
    std::fs::remove_file(mods_dir.join(STUB_FILE)).is_ok()
}

// ---- status files ----------------------------------------------------------------------------------

/// One game process VIper ran in, as the core wrote it (`loader/core`, `Status`).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all(serialize = "camelCase"))]
pub struct StatusFile {
    pub pid: u32,
    pub parent_pid: u32,
    pub started_at: u64,
    pub heartbeat: u64,
    pub core_version: String,
    pub runtime_exe: String,
    pub via: String,
    /// `waiting`, `running`, `unsupported`, `no-mods`, `failed`, `child`.
    pub state: String,
    pub detail: String,
    pub game_build_ok: bool,
    pub early_registration: bool,
    pub hooked_after_imports: bool,
    pub mods_loaded: Vec<String>,
    pub mods_refused: Vec<RefusedMod>,
    pub legacy_paths: Vec<String>,
    /// Filled by the launcher: the core's heartbeat is fresh (the game is running).
    #[serde(skip_deserializing)]
    pub live: bool,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RefusedMod {
    pub name: String,
    pub why: String,
}

/// A status file counts as live while its heartbeat is this recent (the core writes every 5 s).
pub const LIVE_SECS: u64 = 15;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Every status file in the VIper folder, newest first, `live` filled in. Files of processes that
/// only handed the game to a child (`child`) are left out.
pub fn statuses(home: &Path) -> Vec<StatusFile> {
    statuses_at(home, unix_now())
}

fn statuses_at(home: &Path, now: u64) -> Vec<StatusFile> {
    let Ok(rd) = std::fs::read_dir(home.join(STATUS_DIR)) else {
        return Vec::new();
    };
    let mut out: Vec<StatusFile> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|e| serde_json::from_slice::<StatusFile>(&std::fs::read(e.path()).ok()?).ok())
        .filter(|s| s.state != "child")
        .map(|mut s| {
            s.live = matches!(s.state.as_str(), "running" | "waiting") && now.saturating_sub(s.heartbeat) <= LIVE_SECS;
            s
        })
        .collect();
    out.sort_by(|a, b| b.started_at.cmp(&a.started_at).then(b.heartbeat.cmp(&a.heartbeat)));
    out
}

/// The game running now with VIper in it, if any.
pub fn running(home: &Path) -> Option<StatusFile> {
    statuses(home).into_iter().find(|s| s.live && s.state == "running")
}

/// Which runtime a status file is from: its route ([`StatusFile::via`]) and executable.
pub fn kind_of(s: &StatusFile) -> Option<Kind> {
    let via = s.via.to_ascii_lowercase().replace('/', "\\");
    if via.ends_with(&format!("\\{PROXY_FILE}")) {
        let exe = s.runtime_exe.to_ascii_lowercase();
        return Some(if exe.contains("darner") { Kind::Darner } else { Kind::Proxy });
    }
    if via.contains("\\victory\\mods\\") {
        Some(Kind::Victory)
    } else if via.contains("\\darner\\mods\\") {
        Some(Kind::Darner)
    } else if via.contains("\\larp\\mods\\") || via.contains("\\bin\\mods\\") {
        Some(Kind::Larp)
    } else {
        None
    }
}

/// The name shown for a runtime executable: FoxHound, ReVIctory, ... from its file and folder.
pub fn display_name(exe: &str) -> String {
    let l = exe.to_ascii_lowercase();
    let file = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_string();
    for (needle, name) in [
        ("revictory", "ReVIctory"),
        ("xmem", "VIctory-xmem"),
        ("vodka", "VODKA"),
        ("foxhound", "FoxHound"),
        ("ocean", "Ocean Drive"),
        ("larp-amd", "LARP (AMD)"),
        ("larp", "LARP"),
        ("darner", "Darner"),
        ("leila", "Leila"),
        ("victory", "VIctory"),
    ] {
        if l.contains(needle) {
            return name.into();
        }
    }
    file
}

// ---- Darner --------------------------------------------------------------------------------------

/// What Darner's newest play log (`<darner home>\logs\darner-play-*.log`) says about its mods
/// folder: `Some(true)` mods were on, `Some(false)` they were off (`DARNER_MODS` didn't reach it),
/// `None` no log since `since` (unix seconds) or it says neither.
pub fn darner_mods_seen(darner_home: &Path, since: u64) -> Option<bool> {
    let rd = std::fs::read_dir(darner_home.join("logs")).ok()?;
    let newest = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("darner-play-"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max()?;
    let modified = newest.0.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if modified < since {
        return None;
    }
    // The verdict sits near the top of the log; don't read gigabytes.
    let mut head = vec![0u8; 256 * 1024];
    let n = std::io::Read::read(&mut std::fs::File::open(&newest.1).ok()?, &mut head).ok()?;
    let text = String::from_utf8_lossy(&head[..n]);
    if text.contains("MODS ARE ON (DARNER_MODS=1)") || text.contains("mod (darner\\mods): loaded") {
        Some(true)
    } else if text.contains("were NOT loaded (mods are off)") {
        Some(false)
    } else {
        None
    }
}

/// Puts `DARNER_MODS=1` into the user's environment (`HKCU\Environment`, announced to running
/// programs with `WM_SETTINGCHANGE`; `setx` does both).
#[cfg(windows)]
pub fn set_darner_mods_env() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let ok = std::process::Command::new("setx")
        .args(["DARNER_MODS", "1"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .map_err(|e| format!("setx: {e}"))?
        .status
        .success();
    ok.then_some(()).ok_or_else(|| "setx DARNER_MODS 1 failed".into())
}
#[cfg(not(windows))]
pub fn set_darner_mods_env() -> Result<(), String> {
    Ok(())
}

// ---- the install pass ----------------------------------------------------------------------------

/// Executables of runtimes on this PC VIper knows about: the ones `viper.exe` manages in its own
/// folder, the ones the player added to `viper.exe`, the ones the player picked ("Find my folder"),
/// and the ones a status file says ran.
pub fn known_exes(program_dir: &Path, home: &Path, settings: &Settings) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for rel in [
        "viper-darner.exe",
        "viper-victory.exe",
        "viper-revictory.exe",
        "viper-victory-xmem.exe",
        "runtimes/foxhound/victory.exe",
        "runtimes/larp/Larp/bin/larp.exe",
        "runtimes/larp-amd/bin/larp.exe",
    ] {
        out.push(program_dir.join(rel));
    }
    for r in crate::update::saved_runtimes(program_dir) {
        if let crate::update::RuntimeKind::Victory { path } = r.kind {
            out.push(PathBuf::from(path));
        }
    }
    out.extend(settings.exes.iter().map(PathBuf::from));
    out.extend(
        statuses(home)
            .into_iter()
            .map(|s| PathBuf::from(s.runtime_exe))
            .filter(|p| !p.as_os_str().is_empty()),
    );
    let mut seen = Vec::new();
    out.retain(|p| {
        let key = p.to_string_lossy().to_ascii_lowercase();
        let keep = p.is_file() && !key.contains("\\.viper-rt-") && !seen.contains(&key);
        seen.push(key);
        keep
    });
    out
}

/// What the install pass decided for each runtime, for the "Your runtimes" page. Writes nothing.
pub fn plan(program_dir: &Path, home: &Path, folders: &Folders) -> Vec<RuntimeView> {
    let settings = Settings::load(home);
    let all = statuses(home);
    let last = |k: Kind, exe: Option<&Path>| {
        all.iter()
            .find(|s| {
                kind_of(s) == Some(k)
                    && exe.is_none_or(|e| Path::new(&s.runtime_exe).eq(e) || s.runtime_exe.eq_ignore_ascii_case(&e.to_string_lossy()))
            })
            .cloned()
    };
    let exes = known_exes(program_dir, home, &settings);
    let classified: Vec<(PathBuf, Option<Kind>)> = exes
        .iter()
        .map(|p| (p.clone(), std::fs::read(p).ok().and_then(|b| classify(&b))))
        .collect();
    let mut out = Vec::new();
    for (kind, name, folder) in [
        (Kind::Victory, "VIctory, FoxHound, Ocean Drive", &folders.victory),
        (Kind::Darner, "Darner", &folders.darner),
        (Kind::Larp, "LARP", &folders.larp),
    ] {
        let id = kind.id();
        let exe_seen = classified.iter().any(|(_, k)| *k == Some(kind));
        let Some(folder) = folder else { continue };
        let mods = folder.join("mods");
        let found = folder.is_dir() || exe_seen;
        let enabled = settings.enabled(id);
        let mut route = Route::ModsFolder;
        let mut place = mods.display().to_string();
        let mut note = None;
        if kind == Kind::Darner {
            route = settings.darner_route();
            if route == Route::Proxy {
                match classified.iter().find(|(_, k)| *k == Some(Kind::Darner)) {
                    Some((exe, _)) => place = exe.display().to_string(),
                    None => note = Some("find-folder".into()),
                }
            }
        }
        let installed = match route {
            Route::Proxy => Path::new(&place)
                .parent()
                .is_some_and(|d| std::fs::read(d.join(PROXY_FILE)).is_ok_and(|b| is_our_proxy(&b))),
            _ => mods.join(STUB_FILE).is_file(),
        };
        out.push(RuntimeView {
            id: id.into(),
            kind,
            name: name.into(),
            route,
            place,
            found,
            enabled,
            installed,
            note,
            last: last(kind, None),
        });
    }
    for (exe, k) in &classified {
        if *k != Some(Kind::Proxy) {
            continue;
        }
        let id = format!("proxy:{}", exe.display());
        let have = std::fs::read(exe.with_file_name(PROXY_FILE)).ok();
        let note = have.as_ref().filter(|b| !is_our_proxy(b)).map(|_| "other-xinput".to_string());
        out.push(RuntimeView {
            enabled: settings.enabled(&id),
            id,
            kind: Kind::Proxy,
            name: display_name(&exe.to_string_lossy()),
            route: Route::Proxy,
            place: exe.display().to_string(),
            found: true,
            installed: have.as_ref().is_some_and(|b| is_our_proxy(b)),
            note,
            last: last(Kind::Proxy, Some(exe)),
        });
    }
    out
}

/// The install pass the launcher runs at every start (and `viper.exe install`): the core into the
/// VIper folder; for each runtime, VIper's file in (enabled) or out (switched off); Darner's
/// `DARNER_MODS`, and the switch to the proxy when its log says mods were off; the built-in mods
/// seeded into the mods folder; mod files of older VIper versions moved from the game folder
/// ([`crate::migrate`]). Returns one line per thing done, for the log.
pub fn install_everything(program_dir: &Path, quiet: bool) -> Result<Vec<String>, String> {
    let home = home().ok_or("no %LOCALAPPDATA% to keep VIper in")?;
    install_into(program_dir, &home, &Folders::here(), quiet)
}

/// [`install_everything`] with every folder given (tests).
pub fn install_into(program_dir: &Path, home: &Path, folders: &Folders, quiet: bool) -> Result<Vec<String>, String> {
    let (Some(core), Some(stub), Some(proxy)) = (core(), stub(), proxy()) else {
        return Err("this VIper was built without its loader (viper_asi.dll, viper_core.dll, xinput1_4.dll)".into());
    };
    install_files(program_dir, home, folders, core, stub, proxy, quiet)
}

fn install_files(
    program_dir: &Path,
    home: &Path,
    folders: &Folders,
    core: &[u8],
    stub: &[u8],
    proxy: &[u8],
    quiet: bool,
) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    std::fs::create_dir_all(home.join(crate::mods::MODS_DIR)).map_err(|e| crate::fetch::format_io_error("cannot create", home, &e))?;
    if put(&home.join("core").join(CORE_FILE), core)? {
        lines.push(format!("loader         core updated in {}", home.join("core").display()));
    }
    let mut settings = Settings::load(home);
    // Darner: DARNER_MODS first; the proxy once its log says mods stayed off.
    if let Some(dh) = &folders.darner {
        if settings.enabled(Kind::Darner.id()) && dh.is_dir() {
            if !settings.darner_env_set {
                match set_darner_mods_env() {
                    Ok(()) => {
                        settings.darner_env_set = true;
                        lines.push("loader         DARNER_MODS=1 set for Darner".into());
                    }
                    Err(e) => lines.push(format!("loader         could not set DARNER_MODS: {e}")),
                }
            }
            let installed_at = std::fs::metadata(dh.join("mods").join(STUB_FILE))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(u64::MAX, |d| d.as_secs());
            if settings.darner_route() == Route::DarnerMods && darner_mods_seen(dh, installed_at) == Some(false) {
                settings.runtime.entry(Kind::Darner.id().into()).or_default().route = Some(Route::Proxy);
                lines.push(
                    "loader         Darner did not load its mods folder (DARNER_MODS did not reach it): switching it to xinput1_4.dll"
                        .into(),
                );
            }
        }
    }
    let views = plan(program_dir, home, folders);
    for v in &views {
        let r: Result<Option<String>, String> = match (v.route, v.enabled) {
            (Route::ModsFolder | Route::DarnerMods, true) if v.found => {
                install_stub(Path::new(&v.place), stub).map(|w| w.then(|| format!("loader         {} -> {}", STUB_FILE, v.place)))
            }
            (Route::ModsFolder | Route::DarnerMods, false) => {
                Ok(remove_stub(Path::new(&v.place)).then(|| format!("loader         {} off: stub removed", v.name)))
            }
            (Route::Proxy, true) if v.note.is_none() => install_proxy(Path::new(&v.place), proxy)
                .map(|_| (!v.installed).then(|| format!("loader         {} -> beside {}", PROXY_FILE, v.place))),
            (Route::Proxy, false) => Ok(remove_proxy(Path::new(&v.place)).then(|| format!("loader         {} off: proxy removed", v.name))),
            _ => Ok(None),
        };
        match r {
            Ok(Some(l)) => lines.push(l),
            Ok(None) => {}
            Err(e) => lines.push(format!("loader         {}: {e}", v.name)),
        }
        // Darner on the proxy keeps its stub too: whichever loads first starts VIper, once.
        if v.kind == Kind::Darner && v.route == Route::Proxy && v.enabled {
            if let Some(dh) = &folders.darner {
                let _ = install_stub(&dh.join("mods"), stub);
            }
        }
    }
    settings.save(home)?;
    if crate::mods::seed(home)? {
        lines.push(format!(
            "mods           built-in mods put into {}",
            crate::mods::dir(home).display()
        ));
    }
    let game_dirs: Vec<PathBuf> = crate::update::saved_game_exe(program_dir)
        .and_then(|g| g.parent().map(Path::to_path_buf))
        .into_iter()
        .chain(std::iter::once(program_dir.to_path_buf()))
        .collect();
    for g in game_dirs {
        match crate::migrate::run(&g, home) {
            Ok(r) if r.copied > 0 => lines.push(format!(
                "mods           {} file(s) moved over from {} (originals kept)",
                r.copied,
                g.display()
            )),
            Ok(_) => {}
            Err(e) => lines.push(format!("mods           moving files from {}: {e}", g.display())),
        }
    }
    if !quiet && lines.is_empty() {
        lines.push("loader         everything in place".into());
    }
    Ok(lines)
}

/// Switches a runtime on or off ("Your runtimes"), then runs the install pass.
pub fn set_enabled(program_dir: &Path, id: &str, enabled: bool) -> Result<Vec<String>, String> {
    let home = home().ok_or("no %LOCALAPPDATA%")?;
    let mut s = Settings::load(&home);
    s.runtime.entry(id.into()).or_default().enabled = enabled;
    s.save(&home)?;
    install_everything(program_dir, true)
}

/// Adds a runtime executable the player picked ("Find my <runtime> folder") after checking it is
/// one VIper can get into, then runs the install pass. Returns what it is.
pub fn add_exe(program_dir: &Path, exe: &Path) -> Result<Kind, String> {
    let bytes = std::fs::read(exe).map_err(|e| crate::fetch::format_io_error("cannot read", exe, &e))?;
    let kind = classify(&bytes).ok_or_else(|| format!("{} is not a runtime VIper can load into", exe.display()))?;
    let home = home().ok_or("no %LOCALAPPDATA%")?;
    let mut s = Settings::load(&home);
    let p = exe.display().to_string();
    if !s.exes.iter().any(|e| e.eq_ignore_ascii_case(&p)) {
        s.exes.push(p);
    }
    s.save(&home)?;
    install_everything(program_dir, true)?;
    Ok(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("viper-loader-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn home_folder() {
        assert_eq!(
            home_from(&env_of(&[("LOCALAPPDATA", "C:\\L")])),
            Some(PathBuf::from("C:\\L").join("VIper"))
        );
        assert_eq!(
            home_from(&env_of(&[("LOCALAPPDATA", "C:\\L"), ("VIPER_HOME", "D:\\V")])),
            Some(PathBuf::from("D:\\V"))
        );
        assert_eq!(home_from(&env_of(&[])), None);
    }

    #[test]
    fn runtime_folders() {
        let f = Folders::from_env(&env_of(&[("LOCALAPPDATA", "/l"), ("DARNER_HOME", "/d")]));
        assert_eq!(f.victory, Some(PathBuf::from("/l/victory")));
        assert_eq!(f.darner, Some(PathBuf::from("/d")), "a runtime home of its own");
        assert_eq!(f.larp, Some(PathBuf::from("/l/larp")));
        assert_eq!(Folders::from_env(&env_of(&[])).victory, None);
    }

    #[test]
    fn classifies_runtimes() {
        assert_eq!(classify(b"..Mod \x00 loaded (victory\\mods)\x00.."), Some(Kind::Victory));
        assert_eq!(classify(b"INFO mod (darner\\mods): loaded"), Some(Kind::Darner));
        assert_eq!(classify(b"apps\\larp\\src\\mods.rs larp::mods message"), Some(Kind::Larp));
        assert_eq!(classify(b"VICTORY_DATA_DIR mods"), None, "a bare word is not enough");
        assert!(runtime_loads_mods(b"x(victory\\mods)x"));
    }

    #[test]
    fn status_files_and_routes() {
        let d = tmp("status");
        let s = d.join(STATUS_DIR);
        std::fs::create_dir_all(&s).unwrap();
        let file = |pid: u32, state: &str, via: &str, exe: &str, started: u64, beat: u64| {
            format!(
                r#"{{"version":1,"pid":{pid},"parent_pid":1,"started_at":{started},"heartbeat":{beat},"core_version":"0.1.0","runtime_exe":"{exe}","via":"{via}","detail":"","state":"{state}","game_build_ok":true,"early_registration":true,"hooked_after_imports":false,"mods_loaded":["viper_trainer.dll"],"legacy_paths":[],"mods_refused":[{{"name":"bad.dll","why":"it imports functions"}}]}}"#
            )
        };
        std::fs::write(
            s.join("10.json"),
            file(
                10,
                "running",
                "C:\\\\U\\\\AppData\\\\Local\\\\victory\\\\mods\\\\viper_asi.dll",
                "C:\\\\rt\\\\victory.exe",
                1000,
                1990,
            ),
        )
        .unwrap();
        std::fs::write(s.join("11.json"), file(11, "child", "x", "y", 2000, 2000)).unwrap();
        std::fs::write(
            s.join("12.json"),
            file(
                12,
                "running",
                "E:\\\\rt\\\\revictory\\\\xinput1_4.dll",
                "E:\\\\rt\\\\revictory\\\\victory.exe",
                900,
                950,
            ),
        )
        .unwrap();
        std::fs::write(s.join("13.json"), "not json").unwrap();
        let all = statuses_at(&d, 2000);
        assert_eq!(
            all.iter().map(|s| s.pid).collect::<Vec<_>>(),
            [10, 12],
            "newest first, child and broken left out"
        );
        assert!(all[0].live && !all[1].live, "a heartbeat 10 s old is live, 1050 s is not");
        assert_eq!(all[0].mods_refused[0].why, "it imports functions");
        assert_eq!(kind_of(&all[0]), Some(Kind::Victory));
        assert_eq!(kind_of(&all[1]), Some(Kind::Proxy));
        let darner_proxy = StatusFile {
            via: "D:\\darner\\xinput1_4.dll".into(),
            runtime_exe: "D:\\darner\\darner.exe".into(),
            ..Default::default()
        };
        assert_eq!(kind_of(&darner_proxy), Some(Kind::Darner));
        let json = serde_json::to_string(&all[0]).unwrap();
        assert!(
            json.contains("\"modsLoaded\"") && json.contains("\"live\":true"),
            "camelCase for the page: {json}"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn darner_log_verdict() {
        let d = tmp("darner");
        assert_eq!(darner_mods_seen(&d, 0), None, "no logs");
        std::fs::create_dir_all(d.join("logs")).unwrap();
        std::fs::write(
            d.join("logs").join("darner-play-1.log"),
            "Mods: 1 file(s) in C:\\x were NOT loaded (mods are off). To load them...",
        )
        .unwrap();
        assert_eq!(darner_mods_seen(&d, 0), Some(false));
        assert_eq!(darner_mods_seen(&d, u64::MAX), None, "older than the stub: no verdict");
        std::fs::write(
            d.join("logs").join("darner-play-2.log"),
            "MODS ARE ON (DARNER_MODS=1): third-party code",
        )
        .unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(d.join("logs").join("darner-play-2.log"))
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(darner_mods_seen(&d, 0), Some(true));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn proxy_beside_the_runtime_but_never_over_somebody_elses() {
        let d = tmp("proxy");
        let rt = d.join("viper-revictory.exe");
        let ours = b"MZ..viper_core_start\0..v1".to_vec();
        assert_eq!(install_proxy(&rt, &ours).unwrap(), d.join(PROXY_FILE));
        let newer = b"MZ..viper_core_start\0..v2".to_vec();
        install_proxy(&rt, &newer).unwrap();
        assert_eq!(std::fs::read(d.join(PROXY_FILE)).unwrap(), newer, "ours is updated");
        assert!(remove_proxy(&rt));
        std::fs::write(d.join(PROXY_FILE), b"MZ someone's controller fix").unwrap();
        assert!(install_proxy(&rt, &ours).unwrap_err().contains("somebody else's"));
        assert!(!remove_proxy(&rt), "never removes somebody else's");
        assert_eq!(std::fs::read(d.join(PROXY_FILE)).unwrap(), b"MZ someone's controller fix");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The whole install pass on a fake PC: VIctory's and LARP's folders exist, Darner's doesn't,
    /// a switched-off runtime gets its stub removed, the core and the built-in mods land in the
    /// VIper folder, and running it again changes nothing.
    #[test]
    fn install_pass_on_a_fake_pc() {
        let d = tmp("pass");
        let (home, local, prog) = (d.join("VIper"), d.join("local"), d.join("prog"));
        for p in [local.join("victory"), local.join("larp"), prog.clone()] {
            std::fs::create_dir_all(p).unwrap();
        }
        let folders = Folders {
            victory: Some(local.join("victory")),
            darner: Some(local.join("darner")),
            larp: Some(local.join("larp")),
        };
        let lines = install_files(&prog, &home, &folders, b"core", b"stub", b"MZ viper_core_start\0", true).unwrap();
        assert!(lines.iter().any(|l| l.contains("core updated")), "{lines:?}");
        assert_eq!(std::fs::read(home.join("core").join(CORE_FILE)).unwrap(), b"core");
        assert_eq!(std::fs::read(local.join("victory").join("mods").join(STUB_FILE)).unwrap(), b"stub");
        assert_eq!(std::fs::read(local.join("larp").join("mods").join(STUB_FILE)).unwrap(), b"stub");
        assert!(!local.join("darner").exists(), "no Darner on this PC: nothing created for it");
        let again = install_files(&prog, &home, &folders, b"core", b"stub", b"MZ viper_core_start\0", true).unwrap();
        assert!(
            !again.iter().any(|l| l.contains("->") || l.contains("core updated")),
            "nothing to do: {again:?}"
        );
        // Switched off: the stub goes.
        let mut s = Settings::load(&home);
        s.runtime.entry("larp".into()).or_default().enabled = false;
        s.save(&home).unwrap();
        install_files(&prog, &home, &folders, b"core", b"stub", b"MZ viper_core_start\0", true).unwrap();
        assert!(!local.join("larp").join("mods").join(STUB_FILE).exists());
        let views = plan(&prog, &home, &folders);
        let larp = views.iter().find(|v| v.id == "larp").unwrap();
        assert!(!larp.enabled && !larp.installed);
        let victory = views.iter().find(|v| v.id == "victory").unwrap();
        assert!(victory.enabled && victory.installed && victory.found);
        assert!(!views.iter().find(|v| v.id == "darner").unwrap().found);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn display_names() {
        assert_eq!(display_name("C:\\VIper\\viper-revictory.exe"), "ReVIctory");
        assert_eq!(display_name("D:\\Games\\runtimes\\larp-amd\\bin\\larp.exe"), "LARP (AMD)");
        assert_eq!(display_name("D:\\x\\Foxhound\\victory.exe"), "FoxHound");
        assert_eq!(display_name("D:\\x\\other.exe"), "other.exe");
    }
}
