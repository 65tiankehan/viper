//! VIper in the player's own runtime: what the launcher (and `viper.exe install`) puts where.
//!
//! VIper never writes the game executable. Every runtime that runs the game loads VIper itself:
//!
//! | Runtime | Route | What goes where |
//! |---|---|---|
//! | VIctory, FoxHound, Ocean Drive | mods folder | [`STUB_FILE`] in `%VICTORY_HOME%\mods` (default `%LOCALAPPDATA%\victory\mods`) |
//! | Darner | mods folder + `DARNER_MODS=1` (user environment), else the proxy | [`STUB_FILE`] in `%DARNER_HOME%\mods` (default `%LOCALAPPDATA%\darner\mods`); [`PROXY_FILE`] beside the Darner exe when its log says mods were off |
//! | LARP, LARP (AMD) | mods folder | [`STUB_FILE`] in `%LOCALAPPDATA%\larp\mods` |
//! | Clancy | mods folder | [`STUB_FILE`] in `%LOCALAPPDATA%\clancy\mods` |
//! | VODKA | its mods folder | [`STUB_FILE`] in the `mods` folder beside `vodka.exe` (found from the runtime the player picked, `vodka-launcher.exe` included, a status file, or its installer's uninstall entry) |
//! | ReVIctory, VIctory-xmem (no mods folder) | proxy | [`PROXY_FILE`] beside the runtime's exe (never over somebody else's) |
//!
//! The stub and the proxy start `<VIper folder>\core\viper_core.dll` ([`CORE_FILE`]), which loads
//! the mods in `<VIper folder>\mods` into the game and writes a status file per game process
//! (`<VIper folder>\status\<pid>.json`, [`StatusFile`]) the launcher shows as "Running from ...".
//! The VIper folder is `%VIPER_HOME%`, default `%LOCALAPPDATA%\VIper` ([`home`]).
//!
//! The player's choices (a runtime switched off, an exe picked with "Find my folder", the Darner
//! route) are kept in `<VIper folder>\runtimes.toml` ([`Settings`]).
//!
//! Saves: every runtime keeps the game's saves in one VIper folder, `<VIper folder>\data`
//! ([`saves_dir`]), however the game is started. The runtimes read their data folder from
//! `VICTORY_DATA_DIR` (VIctory, ReVIctory, FoxHound, VIctory-xmem, VIctory-NVIDIA),
//! `DARNER_DATA_DIR` (Darner) and `LARP_DATA_DIR` (LARP, LARP (AMD)); the install pass puts those
//! into the user's environment ([`DATA_VARS`]), unless the player set one to a folder of their own
//! (then that folder is used and shown) or switched "Share saves" off. Runtimes whose own launcher
//! sets the folder itself keep their own: LARP started through its package's `launch.ps1`
//! (`<package>\data`), VODKA (its launcher's folder) and Leila (`LEILA_DATA_DIR`). Saves from
//! every place they can be ([`save_sources`]) are brought into VIper's folder slot by slot, the
//! later save winning (`viper-play`'s `saves`).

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
/// Fallback proxy DLL name when `xinput1_4.dll` is already owned by a third-party tool.
pub const VERSION_PROXY_FILE: &str = "version.dll";
/// The player's runtime choices, in the VIper folder.
pub const SETTINGS_FILE: &str = "runtimes.toml";
/// Status files of the games VIper ran in, in the VIper folder.
pub const STATUS_DIR: &str = "status";
/// The path of `viper.exe`, in the VIper folder: the core starts it beside a game the player
/// started without it (`viper.exe --attach <pid>`).
pub const LAUNCHER_FILE: &str = "launcher.txt";
/// The startup notice in the player's language (`<n>\t<text>` lines), in the VIper folder; the
/// core gives it to the built-in host mod.
pub const NOTICE_FILE: &str = "notice.txt";
/// User-configured primary hotkey for the in-game VIper overlay (e.g. `"F10"`, `"Ctrl+Shift+O"`,
/// or `"none"`), in the VIper folder so both `viper.exe --overlay` and `viper_core.dll` share it.
pub const OVERLAY_HOTKEY_FILE: &str = "overlay_hotkey.txt";
/// User-configured reserved keys blocked from manual binding and auto-assign (one chord per line;
/// missing file defaults to `["F1"]`, empty file means no keys are reserved).
pub const RESERVED_KEYS_FILE: &str = "reserved_keys.txt";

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

/// The `version.dll` fallback proxy, when it was built before this launcher (`build.sh`).
#[cfg(viper_asi_version_proxy)]
pub fn version_proxy() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_ASI_VERSION_PROXY_PATH")))
}
#[cfg(not(viper_asi_version_proxy))]
pub fn version_proxy() -> Option<&'static [u8]> {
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
    /// Clancy (`clancy-larp`): reads `%LOCALAPPDATA%\clancy\mods` (plus sibling `mods` folders).
    Clancy,
    /// A runtime without a mods folder: ReVIctory, VIctory-xmem.
    Proxy,
    /// VODKA: its own `mods` folder beside `vodka.exe` (its README: "copy trusted .dll or .asi
    /// files directly into the mods folder beside vodka.exe").
    Vodka,
}

impl Kind {
    pub const fn id(self) -> &'static str {
        match self {
            Kind::Victory => "victory",
            Kind::Darner => "darner",
            Kind::Larp => "larp",
            Kind::Clancy => "clancy",
            Kind::Proxy => "proxy",
            Kind::Vodka => "vodka",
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
    /// Where its saves are when the player starts it.
    pub saves: Option<String>,
    pub saves_route: SavesRoute,
    /// The variable it reads its data folder from.
    pub saves_var: Option<String>,
    /// Folders it keeps its own saves in besides (LARP's package folders started through
    /// `launch.ps1`); VIper copies their saves in.
    pub saves_also: Vec<String>,
}

/// How a runtime finds VIper's save folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SavesRoute {
    /// VIper's folder, through the variable the install pass set.
    Variable,
    /// The folder the player put into the variable themselves.
    YourVariable,
    /// Its own folder (its own launcher sets it, or "Share saves" is off); VIper copies its saves in.
    OwnFolder,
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
    /// The data-folder variables ([`DATA_VARS`]) VIper put into the user's environment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_env_set: Vec<String>,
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
    pub clancy: Option<PathBuf>,
    /// `%LOCALAPPDATA%`, where the runtimes keep their own folders.
    pub local: Option<PathBuf>,
    /// The data-folder variables ([`DATA_VARS`]) in the user's environment now.
    pub data_vars: BTreeMap<String, String>,
}

impl Folders {
    pub fn here() -> Self {
        let mut f = Self::from_env(&|k| std::env::var_os(k));
        // The user's own (persistent) values, not this process's: those are what a runtime the
        // player starts gets.
        f.data_vars = DATA_VARS
            .iter()
            .filter_map(|(v, _)| SystemUserEnv.get(v).map(|x| (v.to_string(), x)))
            .collect();
        f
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
            clancy: local.as_ref().map(|l| l.join("clancy")),
            data_vars: DATA_VARS
                .iter()
                .filter_map(|(v, _)| env(v).filter(|x| !x.is_empty()).map(|x| (v.to_string(), x.to_string_lossy().into_owned())))
                .collect(),
            local,
        }
    }
}

/// Strings only a runtime that loads a mods folder carries (its log lines about loading one).
const VICTORY_MARK: &[u8] = b"(victory\\mods)";
const DARNER_MARK: &[u8] = b"(darner\\mods)";
const LARP_MARK: &[u8] = b"larp::mods";
const CLANCY_MARK: &[u8] = b"clancy::mods";
const CLANCY_NO_MODS_MARK: &[u8] = b"CLANCY_NO_MODS";
const VODKA_MARK: &[u8] = b"VODKA-BUILD-ID:";
const VODKA_MODS_MARK: &[u8] = b"vodka::mods";

fn has(bytes: &[u8], m: &[u8]) -> bool {
    bytes.windows(m.len()).any(|w| w == m)
}

/// Whether the runtime executable `bytes` loads DLLs from a mods folder (so the stub can start
/// VIper in it). ReVIctory 0.2.0 and VIctory-xmem 0.1.0 don't.
pub fn runtime_loads_mods(bytes: &[u8]) -> bool {
    [
        VICTORY_MARK,
        DARNER_MARK,
        LARP_MARK,
        CLANCY_MARK,
        CLANCY_NO_MODS_MARK,
        VODKA_MARK,
        VODKA_MODS_MARK,
    ]
    .iter()
    .any(|m| has(bytes, m))
}

/// Which runtime the executable `bytes` is, as far as getting VIper in goes. `None`: not a
/// runtime VIper can get into (no mods folder and no XInput import).
pub fn classify(bytes: &[u8]) -> Option<Kind> {
    if has(bytes, VODKA_MARK) || has(bytes, VODKA_MODS_MARK) {
        Some(Kind::Vodka)
    } else if has(bytes, CLANCY_MARK) || has(bytes, CLANCY_NO_MODS_MARK) {
        Some(Kind::Clancy)
    } else if has(bytes, DARNER_MARK) {
        Some(Kind::Darner)
    } else if has(bytes, LARP_MARK) {
        Some(Kind::Larp)
    } else if has(bytes, VICTORY_MARK) {
        Some(Kind::Victory)
    } else if runtime_imports_xinput(bytes) {
        Some(Kind::Proxy)
    } else {
        None
    }
}

/// Whether the runtime executable `bytes` imports `dll_name` (case-insensitive).
pub fn runtime_imports_dll(bytes: &[u8], dll_name: &str) -> bool {
    crate::pe::Pe::parse(bytes)
        .and_then(|pe| pe.imports(bytes))
        .is_ok_and(|imps| imps.iter().any(|(dll, _, _)| dll.eq_ignore_ascii_case(dll_name)))
}

/// Whether the runtime executable `bytes` imports `xinput1_4.dll` (so [`PROXY_FILE`] beside it is
/// loaded with it).
pub fn runtime_imports_xinput(bytes: &[u8]) -> bool {
    runtime_imports_dll(bytes, PROXY_FILE)
}

/// Whether the runtime executable `bytes` imports `version.dll` (so [`VERSION_PROXY_FILE`] beside
/// it can be used as a fallback when `xinput1_4.dll` is already owned by another tool).
pub fn runtime_imports_version(bytes: &[u8]) -> bool {
    runtime_imports_dll(bytes, VERSION_PROXY_FILE)
}

/// Returns whether VIper's proxy (either `xinput1_4.dll` or `version.dll`) is currently installed
/// beside `runtime_exe`.
pub fn has_our_proxy(runtime_exe: &Path) -> bool {
    let Some(dir) = runtime_exe.parent() else { return false };
    [PROXY_FILE, VERSION_PROXY_FILE]
        .iter()
        .any(|f| std::fs::read(dir.join(f)).is_ok_and(|b| is_our_proxy(&b)))
}

/// Picks the best proxy slot beside `runtime_exe` without ever overwriting a foreign DLL:
/// 1. `xinput1_4.dll` if absent or already VIper's.
/// 2. `version.dll` if `xinput1_4.dll` is foreign, `version_proxy_available` is true,
///    `runtime_exe` imports `version.dll`, and `version.dll` is absent or already VIper's.
/// Otherwise returns `Err("other-xinput")`.
pub fn choose_proxy_slot(runtime_exe: &Path, version_proxy_available: bool) -> Result<&'static str, &'static str> {
    let dir = runtime_exe.parent().ok_or("other-xinput")?;
    let xinput_path = dir.join(PROXY_FILE);
    match std::fs::read(&xinput_path) {
        Err(_) => return Ok(PROXY_FILE),
        Ok(b) if is_our_proxy(&b) => return Ok(PROXY_FILE),
        Ok(_) => {}
    }
    if version_proxy_available {
        let imports_ver = std::fs::read(runtime_exe).is_ok_and(|b| runtime_imports_version(&b));
        if imports_ver {
            let ver_path = dir.join(VERSION_PROXY_FILE);
            match std::fs::read(&ver_path) {
                Err(_) => return Ok(VERSION_PROXY_FILE),
                Ok(b) if is_our_proxy(&b) => return Ok(VERSION_PROXY_FILE),
                Ok(_) => {}
            }
        }
    }
    Err("other-xinput")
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

/// Puts the best available proxy (`xinput1_4.dll`, or `version.dll` fallback when `xinput1_4.dll`
/// is owned by another tool and `runtime_exe` imports `version.dll`) beside `runtime_exe`.
/// Never overwrites a foreign DLL.
pub fn install_proxy_auto(
    runtime_exe: &Path,
    xinput_proxy: &[u8],
    version_proxy: Option<&[u8]>,
) -> Result<PathBuf, String> {
    let dir = runtime_exe.parent().ok_or("the runtime has no folder")?;
    let slot = choose_proxy_slot(runtime_exe, version_proxy.is_some()).map_err(|_| {
        format!(
            "{} is somebody else's and {} fallback is unavailable; VIper leaves it alone",
            dir.join(PROXY_FILE).display(),
            VERSION_PROXY_FILE
        )
    })?;
    let bytes = if slot == VERSION_PROXY_FILE {
        version_proxy.ok_or("version.dll proxy is not embedded")?
    } else {
        xinput_proxy
    };
    let dest = dir.join(slot);
    put(&dest, bytes)?;
    // If we moved back to xinput1_4.dll, clean up any stale VIper-owned version.dll (never foreign).
    if slot == PROXY_FILE {
        let old_ver = dir.join(VERSION_PROXY_FILE);
        if std::fs::read(&old_ver).is_ok_and(|b| is_our_proxy(&b)) {
            let _ = std::fs::remove_file(&old_ver);
        }
    }
    Ok(dest)
}

/// Removes VIper's proxy (`xinput1_4.dll` and/or `version.dll`) beside `runtime_exe` (never
/// somebody else's file).
pub fn remove_proxy(runtime_exe: &Path) -> bool {
    let Some(dir) = runtime_exe.parent() else {
        return false;
    };
    let mut removed = false;
    for file in [PROXY_FILE, VERSION_PROXY_FILE] {
        let dest = dir.join(file);
        if std::fs::read(&dest).is_ok_and(|b| is_our_proxy(&b)) && std::fs::remove_file(&dest).is_ok() {
            removed = true;
        }
    }
    removed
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
    /// The game executable the player started (the core finds it on the runtime's command line or
    /// behind the game's image mapping); its folder is the game folder.
    pub game_exe: String,
    pub via: String,
    /// `waiting`, `running`, `unsupported`, `no-mods`, `failed`, `child`.
    pub state: String,
    pub detail: String,
    pub game_build_ok: bool,
    pub early_registration: bool,
    pub hooked_after_imports: bool,
    /// The player started this game without `viper.exe`; the core started the launcher beside it.
    pub launcher_started: bool,
    /// The title waited at its entry point for Play in the launcher.
    pub held: bool,
    /// Shared beta-log session ID written by `viper_core.dll` so periodic DLL uploads and the
    /// launcher's final exit upload coalesce into one server bundle.
    #[serde(default)]
    pub session_id: String,
    pub mods_loaded: Vec<String>,
    pub mods_refused: Vec<RefusedMod>,
    pub legacy_paths: Vec<String>,
    /// VISE state in this game process: `"builtin"`, `"external"`, `"disabled"`, or `"failed"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vise_state: Option<String>,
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

/// The status file of game process `pid`.
pub fn status_of(home: &Path, pid: u32) -> Option<StatusFile> {
    statuses(home).into_iter().find(|s| s.pid == pid)
}

/// The game running now with VIper in it, if any.
pub fn running(home: &Path) -> Option<StatusFile> {
    statuses(home).into_iter().find(|s| s.live && s.state == "running")
}

/// Which runtime a status file is from: its route ([`StatusFile::via`]) and executable.
pub fn kind_of(s: &StatusFile) -> Option<Kind> {
    let via = s.via.to_ascii_lowercase().replace('/', "\\");
    if via.ends_with(&format!("\\{PROXY_FILE}")) || via.ends_with(&format!("\\{VERSION_PROXY_FILE}")) {
        let exe = s.runtime_exe.to_ascii_lowercase();
        return Some(if exe.contains("darner") { Kind::Darner } else { Kind::Proxy });
    }
    if via.ends_with(&format!("\\mods\\{STUB_FILE}")) && s.runtime_exe.to_ascii_lowercase().contains("vodka") {
        return Some(Kind::Vodka);
    }
    if via.contains("\\clancy\\mods\\")
        || (via.ends_with(&format!("\\mods\\{STUB_FILE}")) && s.runtime_exe.to_ascii_lowercase().contains("clancy"))
    {
        return Some(Kind::Clancy);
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
        ("clancy", "Clancy"),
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
    if let Some(f) = user_env_file() {
        return file_env_set(&f, "DARNER_MODS", Some("1"));
    }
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

// ---- the save folder -----------------------------------------------------------------------------

/// VIper's save folder, which every runtime uses: `<VIper folder>\data`.
pub fn saves_dir(home: &Path) -> PathBuf {
    home.join("data")
}

/// The variables the runtimes read their data folder (saves) from, and which runtimes read each
/// (checked with each runtime's `config` command and in its executable, 2026-12-12).
pub const DATA_VARS: [(&str, &str); 3] = [
    ("VICTORY_DATA_DIR", "VIctory, ReVIctory, FoxHound, VIctory-xmem, VIctory-NVIDIA"),
    ("DARNER_DATA_DIR", "Darner"),
    ("LARP_DATA_DIR", "LARP, LARP (AMD)"),
];

fn same_path(a: &str, b: &Path) -> bool {
    let norm = |s: &str| s.trim_end_matches(['\\', '/']).replace('/', "\\").to_ascii_lowercase();
    norm(a) == norm(&b.to_string_lossy())
}

/// Where a runtime that reads `var` keeps its saves when the player starts it.
fn saves_of(var: &str, own: Option<PathBuf>, folders: &Folders, home: &Path, share: bool) -> (Option<String>, SavesRoute) {
    if !share {
        return (own.map(|p| p.display().to_string()), SavesRoute::OwnFolder);
    }
    match folders.data_vars.get(var) {
        Some(v) if !v.is_empty() && !same_path(v, &saves_dir(home)) => (Some(v.clone()), SavesRoute::YourVariable),
        _ => (Some(saves_dir(home).display().to_string()), SavesRoute::Variable),
    }
}

/// LARP package folders among `classified` (a `bin\launch.ps1` beside `larp.exe`): started that
/// way, LARP keeps its saves in `<package>\data`.
fn larp_packages(classified: &[(PathBuf, Option<Kind>)]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = classified
        .iter()
        .filter(|(_, k)| *k == Some(Kind::Larp))
        .filter_map(|(exe, _)| {
            let bin = exe.parent()?;
            bin.join("launch.ps1").is_file().then(|| bin.parent().unwrap_or(bin).join("data"))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The user's persistent environment (`HKCU\Environment`).
pub trait UserEnv {
    fn get(&self, name: &str) -> Option<String>;
    /// Sets `name` (`None`: removes it) and tells running programs (`WM_SETTINGCHANGE`), so the
    /// next runtime the player starts from Explorer or a launcher has it.
    fn set(&self, name: &str, value: Option<&str>) -> Result<(), String>;
}

/// The real one: `HKCU\Environment`. With `VIPER_USER_ENV_FILE` set (the emulator test harness,
/// `private/tools/vtest`), a `NAME=VALUE` file in its place, so a test never changes the PC's
/// environment.
pub struct SystemUserEnv;

/// The test harness's stand-in for the user's environment (see [`SystemUserEnv`]).
fn user_env_file() -> Option<PathBuf> {
    std::env::var_os("VIPER_USER_ENV_FILE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn file_env_get(file: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.to_string())
        .filter(|v| !v.is_empty())
}

fn file_env_set(file: &Path, name: &str, value: Option<&str>) -> Result<(), String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.split_once('=').is_some_and(|(k, _)| k.eq_ignore_ascii_case(name)))
        .map(String::from)
        .collect();
    if let Some(v) = value {
        lines.push(format!("{name}={v}"));
    }
    std::fs::write(file, lines.join("\n") + "\n").map_err(|e| e.to_string())
}

#[cfg(windows)]
mod user_env_sys {
    use std::ffi::c_void;
    pub const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    #[link(name = "advapi32")]
    extern "system" {
        pub fn RegGetValueW(k: isize, sub: *const u16, v: *const u16, flags: u32, ty: *mut u32, d: *mut c_void, n: *mut u32) -> i32;
        pub fn RegOpenKeyExW(k: isize, sub: *const u16, opt: u32, sam: u32, out: *mut isize) -> i32;
        pub fn RegSetValueExW(k: isize, v: *const u16, r: u32, ty: u32, d: *const u8, n: u32) -> i32;
        pub fn RegDeleteValueW(k: isize, v: *const u16) -> i32;
        pub fn RegCloseKey(k: isize) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        pub fn SendMessageTimeoutW(h: isize, m: u32, w: usize, l: isize, f: u32, t: u32, r: *mut usize) -> isize;
    }
    pub fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[cfg(windows)]
impl UserEnv for SystemUserEnv {
    fn get(&self, name: &str) -> Option<String> {
        if let Some(f) = user_env_file() {
            return file_env_get(&f, name);
        }
        use user_env_sys::*;
        let (sub, v) = (w("Environment"), w(name));
        let mut buf = vec![0u16; 2048];
        let mut n = (buf.len() * 2) as u32;
        // RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, sub.as_ptr(), v.as_ptr(), 0x2 | 0x4 | 0x1000_0000, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut n) };
        if r != 0 {
            return None;
        }
        buf.truncate((n as usize / 2).saturating_sub(1));
        Some(String::from_utf16_lossy(&buf)).filter(|s| !s.is_empty())
    }

    fn set(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        if let Some(f) = user_env_file() {
            return file_env_set(&f, name, value);
        }
        use user_env_sys::*;
        let mut key = 0isize;
        // KEY_SET_VALUE
        let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w("Environment").as_ptr(), 0, 0x2, &mut key) };
        if r != 0 {
            return Err(format!("HKCU\\Environment: error {r}"));
        }
        let n = w(name);
        let r = match value {
            Some(v) => {
                let data = w(v);
                // REG_SZ
                unsafe { RegSetValueExW(key, n.as_ptr(), 0, 1, data.as_ptr().cast(), (data.len() * 2) as u32) }
            }
            None => match unsafe { RegDeleteValueW(key, n.as_ptr()) } {
                2 => 0, // not there
                r => r,
            },
        };
        unsafe { RegCloseKey(key) };
        if r != 0 {
            return Err(format!("{name}: error {r}"));
        }
        let env = w("Environment");
        let mut res = 0usize;
        // HWND_BROADCAST, WM_SETTINGCHANGE, SMTO_ABORTIFHUNG
        unsafe { SendMessageTimeoutW(0xFFFF, 0x001A, 0, env.as_ptr() as isize, 0x2, 2000, &mut res) };
        Ok(())
    }
}

#[cfg(not(windows))]
impl UserEnv for SystemUserEnv {
    fn get(&self, name: &str) -> Option<String> {
        match user_env_file() {
            Some(f) => file_env_get(&f, name),
            None => std::env::var(name).ok().filter(|v| !v.is_empty()),
        }
    }
    fn set(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        match user_env_file() {
            Some(f) => file_env_set(&f, name, value),
            None => Ok(()),
        }
    }
}

/// Puts VIper's save folder into the data-folder variables ([`DATA_VARS`]) of the user's
/// environment, so every runtime uses it however the game is started. A variable the player set
/// to a folder of their own is left alone. With "Share saves" off, the variables VIper set are
/// taken out again. Returns one line per change.
pub fn set_data_vars(home: &Path, share: bool, env: &dyn UserEnv, settings: &mut Settings) -> Vec<String> {
    let want = saves_dir(home);
    let want_s = want.display().to_string();
    let mut lines = Vec::new();
    for (var, who) in DATA_VARS {
        let now = env.get(var);
        let ours = settings.data_env_set.iter().any(|v| v == var);
        if !share {
            if ours && now.as_deref().is_some_and(|v| same_path(v, &want)) {
                match env.set(var, None) {
                    Ok(()) => lines.push(format!("saves          {var} taken out (Share saves is off)")),
                    Err(e) => lines.push(format!("saves          could not take out {var}: {e}")),
                }
            }
            settings.data_env_set.retain(|v| v != var);
            continue;
        }
        match now {
            Some(v) if same_path(&v, &want) => {
                if !ours {
                    settings.data_env_set.push(var.into());
                }
            }
            Some(v) if !ours => {
                if !lines.iter().any(|l: &String| l.contains(var)) {
                    lines.push(format!("saves          {var} is yours ({v}): {who} keep their saves there"));
                }
            }
            _ => match env.set(var, Some(&want_s)) {
                Ok(()) => {
                    if !ours {
                        settings.data_env_set.push(var.into());
                    }
                    lines.push(format!("saves          {var}={want_s} set for {who}"));
                }
                Err(e) => lines.push(format!("saves          could not set {var}: {e}")),
            },
        }
    }
    lines
}

/// Every other place a player's saves can be, for the import into VIper's folder: each runtime's
/// own default data folder (`%LOCALAPPDATA%\victory`, `revictory`, `foxhound`, `darner`, `larp`,
/// and `%VICTORY_HOME%`, `%DARNER_HOME%`), a folder the player put into a data-folder variable,
/// the data (`data`, `state`) folders beside every runtime VIper knows of and LARP's package
/// folders, the `runtimes\...\data` folders of the game and program folders. Labelled; only
/// existing folders; VIper's own folder left out.
pub fn save_sources(program_dir: &Path, home: &Path, folders: &Folders) -> Vec<(String, PathBuf)> {
    let mut c: Vec<(String, PathBuf)> = Vec::new();
    if let Some(l) = &folders.local {
        for (sub, label) in [
            ("victory", "VIctory"),
            ("revictory", "ReVIctory"),
            ("foxhound", "FoxHound"),
            ("darner", "Darner"),
            ("larp", "LARP"),
            ("clancy", "Clancy"),
        ] {
            c.push((label.into(), l.join(sub).join("data")));
        }
    }
    if let Some(v) = &folders.victory {
        c.push(("VIctory".into(), v.join("data")));
    }
    if let Some(d) = &folders.darner {
        c.push(("Darner".into(), d.join("data")));
    }
    for (var, _) in DATA_VARS {
        if let Some(v) = folders.data_vars.get(var) {
            c.push((format!("%{var}%"), PathBuf::from(v)));
        }
    }
    let settings = Settings::load(home);
    for exe in known_exes(program_dir, home, &settings) {
        let name = display_name(&exe.to_string_lossy());
        let Some(dir) = exe.parent() else { continue };
        for sub in ["data", "state"] {
            c.push((name.clone(), dir.join(sub)));
        }
        if dir.join("launch.ps1").is_file()
            || (name == "Clancy" && dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin")))
        {
            c.push((name.clone(), dir.parent().unwrap_or(dir).join("data")));
        }
    }
    let game_dir = crate::update::saved_game_exe(program_dir).and_then(|g| g.parent().map(Path::to_path_buf));
    for base in game_dir.iter().chain(std::iter::once(&program_dir.to_path_buf())) {
        let Ok(rd) = std::fs::read_dir(base.join("runtimes")) else { continue };
        for e in rd.flatten() {
            let rt = e.path();
            let label = display_name(&rt.to_string_lossy());
            c.push((label.clone(), rt.join("data")));
            if let Ok(rd2) = std::fs::read_dir(&rt) {
                for e2 in rd2.flatten() {
                    if e2.path().is_dir() {
                        c.push((label.clone(), e2.path().join("data")));
                    }
                }
            }
        }
    }
    let ours = saves_dir(home);
    let mut seen: Vec<String> = vec![ours.to_string_lossy().to_ascii_lowercase()];
    c.retain(|(_, p)| {
        let key = p.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_ascii_lowercase();
        let keep = p.is_dir() && !seen.contains(&key);
        seen.push(key);
        keep
    });
    c
}

// ---- the install pass ----------------------------------------------------------------------------

/// Extracts the leading executable path from a custom runtime command line (quoted or unquoted).
pub fn leading_command_exe(command: &str) -> Option<PathBuf> {
    let trimmed = command.trim();
    let token = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else if trimmed.to_ascii_lowercase().ends_with(".exe") && Path::new(trimmed).is_file() {
        trimmed
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    };
    (!token.is_empty()).then(|| PathBuf::from(token))
}

/// Executables of runtimes on this PC VIper knows about: the ones `viper.exe` manages in its own
/// folder, the ones the player added to `viper.exe`, the ones the player picked ("Find my folder"),
/// and the ones a status file says ran.
pub fn known_exes(program_dir: &Path, home: &Path, settings: &Settings) -> Vec<PathBuf> {
    known_exes_with(program_dir, home, settings, &[])
}

/// [`known_exes`] plus any runtime executable passed on this invocation (for example CLI
/// `--runtime <path>` or `viper.toml` `[viper] runtime`).
pub fn known_exes_with(
    program_dir: &Path,
    home: &Path,
    settings: &Settings,
    extra_exes: &[PathBuf],
) -> Vec<PathBuf> {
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
        match r.kind {
            crate::update::RuntimeKind::Victory { path } => out.push(PathBuf::from(path)),
            crate::update::RuntimeKind::Custom { command } => {
                if let Some(p) = leading_command_exe(&command) {
                    out.push(p);
                }
            }
        }
    }
    out.extend(settings.exes.iter().map(PathBuf::from));
    out.extend(extra_exes.iter().cloned());
    out.extend(
        statuses(home)
            .into_iter()
            .map(|s| PathBuf::from(s.runtime_exe))
            .filter(|p| !p.as_os_str().is_empty()),
    );
    out.extend(vodka_installs());
    // A launcher picked in place of its runtime: VODKA's `vodka-launcher.exe` runs `vodka.exe`
    // beside it, which is what loads the title (and mods).
    let runtimes: Vec<PathBuf> = out.iter().filter_map(|p| runtime_beside_launcher(p)).collect();
    out.extend(runtimes);
    let mut seen = Vec::new();
    out.retain(|p| {
        let key = p.to_string_lossy().to_ascii_lowercase();
        let keep = p.is_file() && !key.contains("\\.viper-rt-") && !seen.contains(&key);
        seen.push(key);
        keep
    });
    out
}

/// The runtime a launcher program starts:
/// - `vodka.exe` beside `vodka-launcher.exe`
/// - `bin/clancy.exe` (or sibling `clancy.exe`) beside `Clancy Launcher.exe`
/// - `bin/larp.exe` (or sibling `larp.exe` / other wrapped runner) beside `AmerLauncher.exe`,
///   `AmericasLauncher.exe`, or any other `*launcher*.exe` wrapper that sits next to a classified
///   runtime executable.
pub fn runtime_beside_launcher(exe: &Path) -> Option<PathBuf> {
    let name = exe.file_name()?.to_string_lossy().to_ascii_lowercase();
    let dir = exe.parent()?;
    match name.as_str() {
        "vodka-launcher.exe" => [dir.join("vodka.exe"), dir.join("bin").join("vodka.exe")]
            .into_iter()
            .find(|p| p.is_file()),
        "clancy launcher.exe" | "clancy-launcher.exe" => [dir.join("bin").join("clancy.exe"), dir.join("clancy.exe")]
            .into_iter()
            .find(|p| p.is_file()),
        "amerlauncher.exe" | "americaslauncher.exe" => [
            dir.join("bin").join("larp.exe"),
            dir.join("larp.exe"),
            dir.join("bin").join("clancy.exe"),
            dir.join("vodka.exe"),
            dir.join("bin").join("vodka.exe"),
            dir.join("bin").join("darner.exe"),
            dir.join("darner.exe"),
            dir.join("bin").join("victory.exe"),
            dir.join("victory.exe"),
        ]
        .into_iter()
        .find(|p| p.is_file()),
        _ if name.ends_with(".exe") && name.contains("launcher") => [
            dir.join("bin").join("larp.exe"),
            dir.join("larp.exe"),
            dir.join("bin").join("clancy.exe"),
            dir.join("clancy.exe"),
            dir.join("vodka.exe"),
            dir.join("bin").join("vodka.exe"),
            dir.join("bin").join("darner.exe"),
            dir.join("darner.exe"),
            dir.join("bin").join("victory.exe"),
            dir.join("victory.exe"),
        ]
        .into_iter()
        .find(|p| p.is_file() && std::fs::read(p).ok().and_then(|b| classify(&b)).is_some()),
        _ => None,
    }
}

/// Reads `paths.larpExe` from VODKA Launcher's `launcher-config.json`, if present.
pub fn vodka_launcher_config_exe(config_path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(config_path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let p = v.get("paths")?.get("larpExe")?.as_str()?.trim();
    (!p.is_empty()).then(|| PathBuf::from(p))
}

/// `vodka.exe` of VODKA installed with its setup program (per user: `HKCU\...\Uninstall\*`,
/// `DisplayName` VODKA, `InstallLocation`) or configured in VODKA Launcher's
/// `%APPDATA%\app.skuza.vodka\launcher-config.json` (`paths.larpExe`).
#[cfg(windows)]
fn vodka_installs() -> Vec<PathBuf> {
    use std::os::windows::process::CommandExt;
    let mut found = Vec::new();
    if let Some(app) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from) {
        if let Some(exe) = vodka_launcher_config_exe(&app.join("app.skuza.vodka").join("launcher-config.json")) {
            found.push(exe);
        }
    }
    if let Ok(out) = std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall", "/s", "/f", "VODKA", "/d"])
        .creation_flags(0x0800_0000)
        .output()
    {
        let keys: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.starts_with("HKEY_"))
            .map(String::from)
            .collect();
        for k in keys {
            let Ok(o) = std::process::Command::new("reg")
                .args(["query", &k, "/v", "InstallLocation"])
                .creation_flags(0x0800_0000)
                .output()
            else {
                continue;
            };
            for l in String::from_utf8_lossy(&o.stdout).lines() {
                if let Some((_, v)) = l.split_once("REG_SZ") {
                    let dir = PathBuf::from(v.trim().trim_matches('"'));
                    found.push(dir.join("vodka.exe"));
                }
            }
        }
    }
    found
}
#[cfg(not(windows))]
fn vodka_installs() -> Vec<PathBuf> {
    let _ = vodka_launcher_config_exe;
    Vec::new()
}

/// What the install pass decided for each runtime, for the "Your runtimes" page. Writes nothing.
pub fn plan(program_dir: &Path, home: &Path, folders: &Folders) -> Vec<RuntimeView> {
    plan_with(program_dir, home, folders, &[])
}

/// [`plan`] with extra runtime executables included for this invocation.
pub fn plan_with(
    program_dir: &Path,
    home: &Path,
    folders: &Folders,
    extra_exes: &[PathBuf],
) -> Vec<RuntimeView> {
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
    let exes = known_exes_with(program_dir, home, &settings, extra_exes);
    let share = crate::update::share_saves(program_dir);
    let classified: Vec<(PathBuf, Option<Kind>)> = exes
        .iter()
        .map(|p| (p.clone(), std::fs::read(p).ok().and_then(|b| classify(&b))))
        .collect();
    let mut out = Vec::new();
    for (kind, name, folder) in [
        (Kind::Victory, "VIctory, FoxHound, Ocean Drive", &folders.victory),
        (Kind::Darner, "Darner", &folders.darner),
        (Kind::Larp, "LARP", &folders.larp),
        (Kind::Clancy, "Clancy", &folders.clancy),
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
            Route::Proxy => has_our_proxy(Path::new(&place)),
            _ => mods.join(STUB_FILE).is_file(),
        };
        let (saves, saves_route, saves_var) = if kind == Kind::Clancy {
            // Clancy's launcher gives it its own data folder (`CLANCY_DATA_DIR`, beside its install)
            // with Clancy-specific `settings.ini` / `menu_style.ini`.
            (None, SavesRoute::OwnFolder, Some("CLANCY_DATA_DIR".into()))
        } else {
            let (var, own) = match kind {
                Kind::Darner => ("DARNER_DATA_DIR", folder.join("data")),
                Kind::Larp => ("LARP_DATA_DIR", folder.join("data")),
                _ => ("VICTORY_DATA_DIR", folder.join("data")),
            };
            let (s, r) = saves_of(var, Some(own), folders, home, share);
            (s, r, Some(var.into()))
        };
        let saves_also = if kind == Kind::Larp { larp_packages(&classified) } else { Vec::new() };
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
            saves,
            saves_route,
            saves_var,
            saves_also: saves_also.iter().map(|p| p.display().to_string()).collect(),
        });
    }
    for (exe, k) in &classified {
        if *k != Some(Kind::Vodka) {
            continue;
        }
        let id = format!("vodka:{}", exe.display());
        let mods = exe.with_file_name("mods");
        out.push(RuntimeView {
            enabled: settings.enabled(&id),
            id,
            kind: Kind::Vodka,
            name: "VODKA".into(),
            route: Route::ModsFolder,
            place: mods.display().to_string(),
            found: true,
            installed: mods.join(STUB_FILE).is_file(),
            note: None,
            last: last(Kind::Vodka, Some(exe)),
            // VODKA's launcher gives it its own folder (`LARP_DATA_DIR` from its config).
            saves: None,
            saves_route: SavesRoute::OwnFolder,
            saves_var: Some("LARP_DATA_DIR".into()),
            saves_also: Vec::new(),
        });
    }
    for (exe, k) in &classified {
        if *k != Some(Kind::Proxy) {
            continue;
        }
        let id = format!("proxy:{}", exe.display());
        let note = choose_proxy_slot(exe, version_proxy().is_some()).err().map(str::to_string);
        let name = display_name(&exe.to_string_lossy());
        let (saves, saves_route, saves_var) = match name.as_str() {
            // VODKA's launcher gives it its own folder (`LARP_DATA_DIR` from its config).
            "VODKA" => (None, SavesRoute::OwnFolder, Some("LARP_DATA_DIR".to_string())),
            n => {
                // ReVIctory's own default is `%LOCALAPPDATA%\revictory\data` (it ignores
                // `VICTORY_HOME`); the others named here are VIctory builds.
                let sub = if n == "ReVIctory" { "revictory" } else { "victory" };
                let own = folders.local.as_ref().map(|l| l.join(sub).join("data"));
                let (s, r) = saves_of("VICTORY_DATA_DIR", own, folders, home, share);
                (s, r, Some("VICTORY_DATA_DIR".to_string()))
            }
        };
        out.push(RuntimeView {
            enabled: settings.enabled(&id),
            id,
            kind: Kind::Proxy,
            name,
            route: Route::Proxy,
            place: exe.display().to_string(),
            found: true,
            installed: has_our_proxy(exe),
            note,
            last: last(Kind::Proxy, Some(exe)),
            saves,
            saves_route,
            saves_var,
            saves_also: Vec::new(),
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
    install_everything_with(program_dir, &[], quiet)
}

/// [`install_everything`] plus any runtime executables passed on this invocation (e.g. CLI
/// `--runtime <vodka.exe>`), so one-off runtimes that need files beside their exe (VODKA's
/// `mods\viper_asi.dll`, proxy runtimes' `xinput1_4.dll`) get them installed before launch.
pub fn install_everything_with(
    program_dir: &Path,
    extra_exes: &[PathBuf],
    quiet: bool,
) -> Result<Vec<String>, String> {
    let home = home().ok_or("no %LOCALAPPDATA% to keep VIper in")?;
    install_into_with(program_dir, &home, &Folders::here(), extra_exes, quiet)
}

/// [`install_everything`] with every folder given (tests).
pub fn install_into(program_dir: &Path, home: &Path, folders: &Folders, quiet: bool) -> Result<Vec<String>, String> {
    install_into_with(program_dir, home, folders, &[], quiet)
}

/// [`install_everything_with`] with every folder given (tests).
pub fn install_into_with(
    program_dir: &Path,
    home: &Path,
    folders: &Folders,
    extra_exes: &[PathBuf],
    quiet: bool,
) -> Result<Vec<String>, String> {
    // One pass at a time (the launcher runs one at start and one before a game starts).
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(core), Some(stub), Some(proxy)) = (core(), stub(), proxy()) else {
        return Err("this VIper was built without its loader (viper_asi.dll, viper_core.dll, xinput1_4.dll)".into());
    };
    let mut lines = install_files_with(program_dir, home, folders, extra_exes, core, stub, proxy, quiet, &SystemUserEnv)?;
    // The launcher the core starts beside a game the player started without it.
    if let Ok(exe) = std::env::current_exe() {
        let is_viper = exe
            .file_name()
            .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("viper"));
        if is_viper && put(&home.join(LAUNCHER_FILE), exe.display().to_string().as_bytes())? {
            lines.push(format!("loader         launcher for games started elsewhere: {}", exe.display()));
        }
    }
    Ok(lines)
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn install_files(
    program_dir: &Path,
    home: &Path,
    folders: &Folders,
    core: &[u8],
    stub: &[u8],
    proxy: &[u8],
    quiet: bool,
    user_env: &dyn UserEnv,
) -> Result<Vec<String>, String> {
    install_files_with(program_dir, home, folders, &[], core, stub, proxy, quiet, user_env)
}

#[allow(clippy::too_many_arguments)]
fn install_files_with(
    program_dir: &Path,
    home: &Path,
    folders: &Folders,
    extra_exes: &[PathBuf],
    core: &[u8],
    stub: &[u8],
    proxy: &[u8],
    quiet: bool,
    user_env: &dyn UserEnv,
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
    // One save folder for every runtime, however the game is started.
    lines.extend(set_data_vars(home, crate::update::share_saves(program_dir), user_env, &mut settings));
    settings.save(home)?;
    let views = plan_with(program_dir, home, folders, extra_exes);
    for v in &views {
        let r: Result<Option<String>, String> = match (v.route, v.enabled) {
            (Route::ModsFolder | Route::DarnerMods, true) if v.found => {
                install_stub(Path::new(&v.place), stub).map(|w| w.then(|| format!("loader         {} -> {}", STUB_FILE, v.place)))
            }
            (Route::ModsFolder | Route::DarnerMods, false) => {
                Ok(remove_stub(Path::new(&v.place)).then(|| format!("loader         {} off: stub removed", v.name)))
            }
            (Route::Proxy, true) if v.note.is_none() => install_proxy_auto(Path::new(&v.place), proxy, version_proxy())
                .map(|dest| {
                    let fname = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| PROXY_FILE.into());
                    (!v.installed).then(|| format!("loader         {fname} -> beside {}", v.place))
                }),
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

    #[test]
    fn version_proxy_fallback_when_xinput_is_foreign() {
        // Minimal valid PE64 image with a single `.rdata` section importing `version.dll`.
        let mut pe = vec![0u8; 0x600];
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes()); // Machine AMD64
        pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections = 1
        pe[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes()); // SizeOfOptionalHeader
        let opt = 0x98;
        pe[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes()); // PE32+
        pe[opt + 0x6c..opt + 0x70].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
        // DataDirectory[1] = Import Table at RVA 0x1000, size 40
        pe[opt + 0x78..opt + 0x7c].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[opt + 0x7c..opt + 0x80].copy_from_slice(&40u32.to_le_bytes());
        // Section header `.rdata` at 0x188: VirtualSize=0x200, VirtualAddress=0x1000, RawSize=0x200, RawPtr=0x200
        let sec = opt + 0xf0;
        pe[sec..sec + 6].copy_from_slice(b".rdata");
        pe[sec + 8..sec + 12].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[sec + 16..sec + 20].copy_from_slice(&0x200u32.to_le_bytes());
        pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
        // Import descriptor at file 0x200 (RVA 0x1000): NameRva = 0x1040, FirstThunk = 0x1060
        pe[0x200 + 12..0x200 + 16].copy_from_slice(&0x1040u32.to_le_bytes());
        pe[0x200 + 16..0x200 + 20].copy_from_slice(&0x1060u32.to_le_bytes());
        pe[0x240..0x24c].copy_from_slice(b"version.dll\0");
        // IAT entry at RVA 0x1060 (file 0x260) pointing to hint/name at RVA 0x1080 (file 0x280)
        pe[0x260..0x268].copy_from_slice(&0x1080u64.to_le_bytes());
        pe[0x282..0x296].copy_from_slice(b"GetFileVersionInfoW\0");

        assert!(runtime_imports_version(&pe));

        let d = tmp("version_proxy");
        let rt = d.join("revictory.exe");
        std::fs::write(&rt, &pe).unwrap();
        let foreign_xinput = b"MZ external VISE xinput1_4.dll".to_vec();
        std::fs::write(d.join(PROXY_FILE), &foreign_xinput).unwrap();

        let our_xinput = b"MZ..viper_core_start\0..xinput".to_vec();
        let our_version = b"MZ..viper_core_start\0..version".to_vec();

        // With foreign xinput1_4.dll present, auto-install chooses version.dll and leaves xinput untouched.
        assert_eq!(choose_proxy_slot(&rt, true), Ok(VERSION_PROXY_FILE));
        let installed = install_proxy_auto(&rt, &our_xinput, Some(&our_version)).unwrap();
        assert_eq!(installed, d.join(VERSION_PROXY_FILE));
        assert!(has_our_proxy(&rt));
        assert_eq!(std::fs::read(d.join(PROXY_FILE)).unwrap(), foreign_xinput);
        assert_eq!(std::fs::read(d.join(VERSION_PROXY_FILE)).unwrap(), our_version);

        // Removing VIper's proxy removes version.dll while keeping foreign xinput1_4.dll intact.
        assert!(remove_proxy(&rt));
        assert!(!d.join(VERSION_PROXY_FILE).exists());
        assert_eq!(std::fs::read(d.join(PROXY_FILE)).unwrap(), foreign_xinput);

        // If BOTH xinput1_4.dll and version.dll are foreign, refuse both cleanly.
        std::fs::write(d.join(VERSION_PROXY_FILE), b"MZ foreign version.dll").unwrap();
        assert_eq!(choose_proxy_slot(&rt, true), Err("other-xinput"));
        assert!(install_proxy_auto(&rt, &our_xinput, Some(&our_version)).is_err());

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
            clancy: Some(local.join("clancy")),
            local: Some(local.clone()),
            data_vars: BTreeMap::new(),
        };
        let env = FakeEnv::default();
        let lines = install_files(&prog, &home, &folders, b"core", b"stub", b"MZ viper_core_start\0", true, &env).unwrap();
        let data = saves_dir(&home).display().to_string();
        for (var, _) in DATA_VARS {
            assert_eq!(env.get(var).as_deref(), Some(data.as_str()), "{var} points at VIper's save folder");
        }
        assert!(lines.iter().any(|l| l.contains("core updated")), "{lines:?}");
        assert_eq!(std::fs::read(home.join("core").join(CORE_FILE)).unwrap(), b"core");
        assert_eq!(std::fs::read(local.join("victory").join("mods").join(STUB_FILE)).unwrap(), b"stub");
        assert_eq!(std::fs::read(local.join("larp").join("mods").join(STUB_FILE)).unwrap(), b"stub");
        assert!(!local.join("darner").exists(), "no Darner on this PC: nothing created for it");
        let again = install_files(&prog, &home, &folders, b"core", b"stub", b"MZ viper_core_start\0", true, &env).unwrap();
        assert!(
            !again.iter().any(|l| l.contains("->") || l.contains("core updated")),
            "nothing to do: {again:?}"
        );
        // Switched off: the stub goes.
        let mut s = Settings::load(&home);
        s.runtime.entry("larp".into()).or_default().enabled = false;
        s.save(&home).unwrap();
        install_files(&prog, &home, &folders, b"core", b"stub", b"MZ viper_core_start\0", true, &env).unwrap();
        assert!(!local.join("larp").join("mods").join(STUB_FILE).exists());
        let views = plan(&prog, &home, &folders);
        let larp = views.iter().find(|v| v.id == "larp").unwrap();
        assert!(!larp.enabled && !larp.installed);
        let victory = views.iter().find(|v| v.id == "victory").unwrap();
        assert!(victory.enabled && victory.installed && victory.found);
        assert!(!views.iter().find(|v| v.id == "darner").unwrap().found);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[derive(Default)]
    struct FakeEnv(std::cell::RefCell<BTreeMap<String, String>>);

    impl UserEnv for FakeEnv {
        fn get(&self, name: &str) -> Option<String> {
            self.0.borrow().get(name).cloned()
        }
        fn set(&self, name: &str, value: Option<&str>) -> Result<(), String> {
            match value {
                Some(v) => self.0.borrow_mut().insert(name.into(), v.into()),
                None => self.0.borrow_mut().remove(name),
            };
            Ok(())
        }
    }

    fn folders_at(local: &Path, env: &FakeEnv) -> Folders {
        Folders {
            victory: Some(local.join("victory")),
            darner: Some(local.join("darner")),
            larp: Some(local.join("larp")),
            clancy: Some(local.join("clancy")),
            local: Some(local.to_path_buf()),
            data_vars: env.0.borrow().clone(),
        }
    }

    /// The data-folder variables: set to VIper's save folder, a player's own value left alone,
    /// nothing changed the second time, and only VIper's taken out with "Share saves" off.
    #[test]
    fn user_env_file_stands_in_for_the_registry() {
        let d = tmp("envfile");
        let f = d.join("user-env.txt");
        file_env_set(&f, "VICTORY_DATA_DIR", Some("E:\\x")).unwrap();
        file_env_set(&f, "DARNER_MODS", Some("1")).unwrap();
        assert_eq!(file_env_get(&f, "victory_data_dir").as_deref(), Some("E:\\x"));
        file_env_set(&f, "VICTORY_DATA_DIR", None).unwrap();
        assert_eq!(file_env_get(&f, "VICTORY_DATA_DIR"), None);
        assert_eq!(file_env_get(&f, "DARNER_MODS").as_deref(), Some("1"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn data_vars_set_kept_and_taken_out() {
        let d = tmp("datavars");
        let home = d.join("VIper");
        let env = FakeEnv::default();
        env.set("DARNER_DATA_DIR", Some("D:\\MyDarnerSaves")).unwrap();
        let mut s = Settings::default();
        let lines = set_data_vars(&home, true, &env, &mut s);
        let data = saves_dir(&home).display().to_string();
        assert_eq!(env.get("VICTORY_DATA_DIR").as_deref(), Some(data.as_str()));
        assert_eq!(env.get("LARP_DATA_DIR").as_deref(), Some(data.as_str()));
        assert_eq!(env.get("DARNER_DATA_DIR").as_deref(), Some("D:\\MyDarnerSaves"), "the player's own stays");
        assert!(lines.iter().any(|l| l.contains("DARNER_DATA_DIR is yours")), "{lines:?}");
        assert_eq!(s.data_env_set, ["VICTORY_DATA_DIR", "LARP_DATA_DIR"]);
        let again = set_data_vars(&home, true, &env, &mut s);
        assert!(!again.iter().any(|l| l.contains(" set for ")), "nothing to set again: {again:?}");
        // Share saves off: VIper's go, the player's stays.
        set_data_vars(&home, false, &env, &mut s);
        assert_eq!(env.get("VICTORY_DATA_DIR"), None);
        assert_eq!(env.get("LARP_DATA_DIR"), None);
        assert_eq!(env.get("DARNER_DATA_DIR").as_deref(), Some("D:\\MyDarnerSaves"));
        assert!(s.data_env_set.is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Where each runtime's saves are: VIper's folder through the variable, the player's own
    /// folder when they set one, each runtime's own default with "Share saves" off (ReVIctory's is
    /// `revictory\data`), and LARP's package folders listed beside.
    #[test]
    fn saves_folder_per_runtime() {
        let d = tmp("savesview");
        let (home, local, prog) = (d.join("VIper"), d.join("local"), d.join("prog"));
        for p in [local.join("victory"), local.join("larp"), local.join("darner"), prog.join("runtimes/larp/Larp/bin")] {
            std::fs::create_dir_all(p).unwrap();
        }
        // ReVIctory managed by viper.exe (no mods folder: the proxy) and a LARP package.
        let mut rev = b"MZ".to_vec();
        rev.resize(64, 0);
        std::fs::write(prog.join("viper-revictory.exe"), &rev).unwrap();
        std::fs::write(prog.join("runtimes/larp/Larp/bin/larp.exe"), b"MZ.. larp::mods ..").unwrap();
        std::fs::write(prog.join("runtimes/larp/Larp/bin/launch.ps1"), b"$env:LARP_DATA_DIR = ...").unwrap();
        let env = FakeEnv::default();
        env.set("DARNER_DATA_DIR", Some("D:\\Mine")).unwrap();
        let views = plan(&prog, &home, &folders_at(&local, &env));
        let by = |id: &str| views.iter().find(|v| v.id == id).unwrap().clone();
        let data = saves_dir(&home).display().to_string();
        let v = by("victory");
        assert_eq!((v.saves.as_deref(), v.saves_route, v.saves_var.as_deref()), (Some(data.as_str()), SavesRoute::Variable, Some("VICTORY_DATA_DIR")));
        let dn = by("darner");
        assert_eq!((dn.saves.as_deref(), dn.saves_route), (Some("D:\\Mine"), SavesRoute::YourVariable));
        let l = by("larp");
        assert_eq!(l.saves_var.as_deref(), Some("LARP_DATA_DIR"));
        assert_eq!(l.saves_also, [prog.join("runtimes/larp/Larp/data").display().to_string()]);
        // ReVIctory is classified by its XInput import, which this fake exe lacks: check the
        // proxy rows through saves_of directly.
        let f = folders_at(&local, &env);
        let own = Some(local.join("revictory").join("data"));
        assert_eq!(saves_of("VICTORY_DATA_DIR", own.clone(), &f, &home, true), (Some(data.clone()), SavesRoute::Variable));
        assert_eq!(
            saves_of("VICTORY_DATA_DIR", own, &f, &home, false),
            (Some(local.join("revictory").join("data").display().to_string()), SavesRoute::OwnFolder)
        );
        // Share saves off: each runtime's own folder.
        crate::update::set_share_saves(&prog, false).unwrap();
        let views = plan(&prog, &home, &folders_at(&local, &env));
        let v = views.iter().find(|v| v.id == "victory").unwrap();
        assert_eq!((v.saves.clone(), v.saves_route), (Some(local.join("victory").join("data").display().to_string()), SavesRoute::OwnFolder));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every place a player's saves can be is found, ReVIctory's own folder and the `state`
    /// folder beside a runtime included; VIper's own folder and missing folders are not.
    #[test]
    fn save_sources_find_every_place() {
        let d = tmp("sources");
        let (home, local, prog) = (d.join("VIper"), d.join("local"), d.join("prog"));
        let old = d.join("revictory-v0.2.0");
        for p in [
            local.join("revictory/data/7952987A/saves"),
            local.join("victory/data"),
            local.join("darner/data"),
            saves_dir(&home),
            prog.join("runtimes/larp/Larp/data"),
            prog.join("runtimes/larp-amd/data"),
            old.join("state/7952987A/saves"),
        ] {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(old.join("victory.exe"), b"MZ").unwrap();
        let mut s = Settings::default();
        s.exes.push(old.join("victory.exe").display().to_string());
        s.save(&home).unwrap();
        let env = FakeEnv::default();
        env.set("VICTORY_DATA_DIR", Some(&d.join("custom").display().to_string())).unwrap();
        std::fs::create_dir_all(d.join("custom")).unwrap();
        let found = save_sources(&prog, &home, &folders_at(&local, &env));
        let has = |p: PathBuf| found.iter().any(|(_, f)| *f == p);
        assert!(has(local.join("revictory/data")), "{found:?}");
        assert!(found.iter().any(|(l, f)| l == "ReVIctory" && *f == local.join("revictory/data")));
        assert!(has(local.join("victory/data")) && has(local.join("darner/data")));
        assert!(has(prog.join("runtimes/larp/Larp/data")) && has(prog.join("runtimes/larp-amd/data")));
        assert!(has(old.join("state")), "the state folder beside a runtime: {found:?}");
        assert!(has(d.join("custom")), "a folder in a data variable");
        assert!(!has(saves_dir(&home)), "never VIper's own");
        assert!(!has(local.join("larp/data")), "missing folders are left out");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// beta.7: a player who picked VODKA's `vodka-launcher.exe` got nothing placed for VODKA.
    /// The install pass now finds `vodka.exe` beside it and puts the stub into VODKA's own `mods`
    /// folder beside it (VODKA's documented mods folder), and the status file names it VODKA.
    #[test]
    fn vodka_picked_by_its_launcher_gets_the_stub_in_its_mods_folder() {
        let d = tmp("vodka");
        let (home, local, prog) = (d.join("VIper"), d.join("local"), d.join("prog"));
        let vdir = d.join("Downloads").join("vodka-win64");
        for p in [local.clone(), prog.clone(), vdir.clone()] {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(vdir.join("vodka.exe"), b"MZ.. vodka::mods .. VODKA-BUILD-ID:ad61e45734ef-20261212201213; ..").unwrap();
        std::fs::write(vdir.join("vodka-launcher.exe"), b"MZ tauri launcher").unwrap();
        assert_eq!(runtime_beside_launcher(&vdir.join("vodka-launcher.exe")), Some(vdir.join("vodka.exe")));
        assert_eq!(classify(&std::fs::read(vdir.join("vodka.exe")).unwrap()), Some(Kind::Vodka));
        let mut s = Settings::default();
        s.exes.push(vdir.join("vodka-launcher.exe").display().to_string());
        s.save(&home).unwrap();
        let env = FakeEnv::default();
        let folders = folders_at(&local, &env);
        install_files(&prog, &home, &folders, b"core", b"stub", b"MZ viper_core_start\0", true, &env).unwrap();
        assert_eq!(std::fs::read(vdir.join("mods").join(STUB_FILE)).unwrap(), b"stub", "the stub in VODKA's mods folder");
        assert!(!vdir.join(PROXY_FILE).exists());
        let v = plan(&prog, &home, &folders).into_iter().find(|v| v.kind == Kind::Vodka).unwrap();
        assert!(v.installed && v.enabled && v.route == Route::ModsFolder);
        let st = StatusFile {
            runtime_exe: vdir.join("vodka.exe").display().to_string().replace('/', "\\"),
            via: vdir.join("mods").join(STUB_FILE).display().to_string().replace('/', "\\"),
            ..Default::default()
        };
        assert_eq!(kind_of(&st), Some(Kind::Vodka));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// beta.9: a one-off VODKA passed via CLI `--runtime <path-to-vodka.exe>` (not in
    /// `saved_runtimes` or `settings.exes`) still receives the stub in `<vodka_dir>\mods\`.
    #[test]
    fn cli_runtime_vodka_gets_the_stub_without_being_saved() {
        let d = tmp("cli-vodka");
        let (home, local, prog) = (d.join("VIper"), d.join("local"), d.join("prog"));
        let vdir = d.join("custom-vodka").join("bin");
        for p in [local.clone(), prog.clone(), vdir.clone()] {
            std::fs::create_dir_all(p).unwrap();
        }
        let vodka_exe = vdir.join("vodka.exe");
        std::fs::write(&vodka_exe, b"MZ.. vodka::mods ..").unwrap();
        assert_eq!(classify(&std::fs::read(&vodka_exe).unwrap()), Some(Kind::Vodka));
        let env = FakeEnv::default();
        let folders = folders_at(&local, &env);
        install_files_with(
            &prog,
            &home,
            &folders,
            std::slice::from_ref(&vodka_exe),
            b"core",
            b"stub",
            b"MZ viper_core_start\0",
            true,
            &env,
        )
        .unwrap();
        assert_eq!(
            std::fs::read(vdir.join("mods").join(STUB_FILE)).unwrap(),
            b"stub",
            "one-off CLI --runtime vodka.exe gets the stub in its sibling mods folder"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn clancy_launcher_and_runtime_get_the_stub_in_clancy_mods() {
        let d = tmp("clancy");
        let (home, local, prog) = (d.join("VIper"), d.join("local"), d.join("prog"));
        let croot = d.join("Desktop").join("Clancy-larp");
        let cbin = croot.join("bin");
        for p in [local.clone(), prog.clone(), cbin.clone()] {
            std::fs::create_dir_all(p).unwrap();
        }
        let clancy_exe = cbin.join("clancy.exe");
        let launcher_exe = croot.join("Clancy Launcher.exe");
        std::fs::write(&clancy_exe, b"MZ.. clancy::mods .. CLANCY_NO_MODS ..").unwrap();
        std::fs::write(&launcher_exe, b"MZ clancy launcher").unwrap();
        assert_eq!(runtime_beside_launcher(&launcher_exe), Some(clancy_exe.clone()));
        assert_eq!(classify(&std::fs::read(&clancy_exe).unwrap()), Some(Kind::Clancy));
        assert!(runtime_loads_mods(b"x CLANCY_NO_MODS y"));
        let mut s = Settings::default();
        s.exes.push(launcher_exe.display().to_string());
        s.save(&home).unwrap();
        let env = FakeEnv::default();
        let folders = folders_at(&local, &env);
        install_files(&prog, &home, &folders, b"core", b"stub", b"MZ viper_core_start\0", true, &env).unwrap();
        assert_eq!(
            std::fs::read(local.join("clancy").join("mods").join(STUB_FILE)).unwrap(),
            b"stub",
            "the stub lands in %LOCALAPPDATA%\\clancy\\mods"
        );
        assert!(!cbin.join(PROXY_FILE).exists());
        let v = plan(&prog, &home, &folders).into_iter().find(|v| v.kind == Kind::Clancy).unwrap();
        assert!(v.found && v.installed && v.enabled && v.route == Route::ModsFolder);
        assert_eq!(v.saves_var.as_deref(), Some("CLANCY_DATA_DIR"));
        let st = StatusFile {
            runtime_exe: clancy_exe.display().to_string().replace('/', "\\"),
            via: local.join("clancy").join("mods").join(STUB_FILE).display().to_string().replace('/', "\\"),
            ..Default::default()
        };
        assert_eq!(kind_of(&st), Some(Kind::Clancy));
        let st_bin = StatusFile {
            runtime_exe: clancy_exe.display().to_string().replace('/', "\\"),
            via: cbin.join("mods").join(STUB_FILE).display().to_string().replace('/', "\\"),
            ..Default::default()
        };
        assert_eq!(kind_of(&st_bin), Some(Kind::Clancy));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn amer_launcher_and_generic_launcher_wrappers_resolve_to_wrapped_runtime() {
        let d = tmp("amer-launcher");
        let (home, local, prog) = (d.join("VIper"), d.join("local"), d.join("prog"));
        let pkg = d.join("Player 1");
        let bin = pkg.join("bin");
        for p in [local.clone(), prog.clone(), bin.clone()] {
            std::fs::create_dir_all(p).unwrap();
        }
        let launcher_exe = pkg.join("AmerLauncher.exe");
        let larp_exe = bin.join("larp.exe");
        std::fs::write(&launcher_exe, b"MZ amer launcher").unwrap();
        std::fs::write(&larp_exe, b"MZ.. larp::mods ..").unwrap();
        assert_eq!(runtime_beside_launcher(&launcher_exe), Some(larp_exe.clone()));

        // Generic `*launcher*.exe` wrapper next to a classified runtime also unwraps cleanly.
        let generic = pkg.join("CustomLarpLauncher.exe");
        std::fs::write(&generic, b"MZ wrapper").unwrap();
        assert_eq!(runtime_beside_launcher(&generic), Some(larp_exe.clone()));

        // Non-launcher executable is never unwrapped.
        let other = pkg.join("helper.exe");
        std::fs::write(&other, b"MZ").unwrap();
        assert_eq!(runtime_beside_launcher(&other), None);

        // Install pass sees `AmerLauncher.exe` -> unwraps `bin/larp.exe` -> places stub in larp\mods.
        let env = FakeEnv::default();
        let folders = folders_at(&local, &env);
        install_files_with(
            &prog,
            &home,
            &folders,
            std::slice::from_ref(&launcher_exe),
            b"core",
            b"stub",
            b"MZ viper_core_start\0",
            true,
            &env,
        )
        .unwrap();
        assert_eq!(
            std::fs::read(local.join("larp").join("mods").join(STUB_FILE)).unwrap(),
            b"stub",
            "AmerLauncher.exe unwraps to bin/larp.exe and installs stub in larp\\mods"
        );

        // VODKA launcher-config.json `paths.larpExe` discovery.
        let cfg = d.join("launcher-config.json");
        std::fs::write(&cfg, r#"{"paths":{"larpExe":"D:\\Vodka\\vodka.exe"}}"#).unwrap();
        assert_eq!(vodka_launcher_config_exe(&cfg), Some(PathBuf::from(r"D:\Vodka\vodka.exe")));

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn display_names() {
        assert_eq!(display_name("C:\\VIper\\viper-revictory.exe"), "ReVIctory");
        assert_eq!(display_name("D:\\Games\\Clancy-larp\\bin\\clancy.exe"), "Clancy");
        assert_eq!(display_name("D:\\Games\\runtimes\\larp-amd\\bin\\larp.exe"), "LARP (AMD)");
        assert_eq!(display_name("D:\\x\\Foxhound\\victory.exe"), "FoxHound");
        assert_eq!(display_name("D:\\x\\other.exe"), "other.exe");
    }
}
