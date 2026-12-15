//! `viper.exe`: VIper's launcher, optional since 0.3.
//!
//! VIper gets into the game through the player's own runtime and launcher: the stub in a runtime's
//! mods folder or the `xinput1_4.dll` proxy beside it (`viper_patch::loader`), which load the mods
//! in `%LOCALAPPDATA%\VIper\mods` into the running game. The game executable is never changed.
//! This program puts those files in place for every runtime it finds (also `viper.exe install`),
//! runs the mod store and the settings, and shows "Running from <runtime>" while a game runs.
//!
//! It can still start the game itself with a runtime it manages (deprecated: the page recommends
//! the player's own launcher); VIper then gets in the same way. Before that, a newer signed VIper
//! release and newer versions of store mods are installed (`viper_patch::update`), unless
//! `viper.toml` says `update = false`. The version an update replaced is kept, and the window
//! offers to go back to it (and forward again).
//!
//! Command line: `viper [<game.exe>] [-- <arguments for the game>]`, plus the `mods`, `store ...`,
//! `update` and `install` commands. The game restarts itself by starting this program again with
//! the same arguments, so that form must keep working.
//!
//! On Windows it is a windowed program: double-clicked, it shows a small window with the steps
//! and a progress bar (see `ui`), never a console; its messages go to a log file. The command-line
//! uses print into the console they were started from.

// No console window when double-clicked.
#![cfg_attr(windows, windows_subsystem = "windows")]

// Hint NVIDIA Optimus and AMD Switchable Graphics drivers to prefer the discrete GPU.
// Exported from the PE image by build.rs on MSVC.
#[cfg(windows)]
#[used]
#[no_mangle]
pub static NvOptimusEnablement: u32 = 1;

#[cfg(windows)]
#[used]
#[no_mangle]
pub static AmdPowerXpressRequestHighPerformance: i32 = 1;

// First, so `tr!`/`trn!` are in scope in every module below.
#[macro_use]
#[allow(dead_code)]
mod i18n;
#[cfg_attr(not(windows), allow(dead_code))]
mod account;
mod attach;
mod beta_logs;
mod core_ipc;
#[cfg(windows)]
mod d3d12;
#[cfg(windows)]
mod dev_account;
mod emulator;
mod foxhound_profile;
#[cfg_attr(not(windows), allow(dead_code))]
mod install_funnel;
mod keybinds;
mod profiles;
mod leila;
mod overlay;
mod runtime;
mod runtime_detect;
mod saves;
mod surface_host;
#[cfg_attr(not(windows), allow(dead_code))] // used by `system`, which is Windows-only
mod crash_hints;
#[cfg(windows)]
mod system;
#[cfg(windows)]
mod tuned;
#[cfg(windows)]
mod ui;
mod victory_patch;
mod vodka;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::exit;

use viper_patch::find;

const HELP: &str = "\
viper: patch your own copy of the game with VIper and run it with VIctory

USAGE:
  viper                         (or double-click it) find the game, patch it, run it
  viper <game.exe>              the same, for this file (or drop the file onto viper.exe)
  viper --no-mods               run your original copy, unmodified
  viper --runtime <victory.exe> run the game with another VIctory build instead of the built-in
                                one (or: runtime = \"<path>\" under [viper] in viper.toml)
  viper patch [<game.exe>]      only make the modded copy (after changing the mods folder)
  viper ... -- <arguments>      pass arguments to the game
  viper --license               licenses, and where the source code is

viper.exe is VIper linked with VIctory, licensed under the GPL-3.0-or-later. Settings: viper.toml
next to the game. Logs: %LOCALAPPDATA%\\VIper\\launcher.log (starting the game), viper.log next to
the game (the mods, once the game runs).
";

/// The VIctory-NVIDIA commit built in (the rev in Cargo.toml).
const VICTORY_REV: &str = "d12eb1b23da4cad2f551a3dd49e82a87e564122a";

/// `viper --license`: what the GPL asks to go with the program, since it ships as viper.exe alone.
fn license() -> String {
    format!(
        "viper.exe {version}: VIper, licensed under the GNU General Public License, version 3 or (at\n\
         your option) any later version, without any warranty. Complete source code:\n\
         \x20 VIper:          https://gitlab.com/viper-mods-group/viper/-/tree/v{version}\n\
         \x20 VIctory-NVIDIA: https://github.com/trustno1-coder/VIctory-NVIDIA/tree/{VICTORY_REV}\n\
         \x20                 (fork of VIctory: https://github.com/Marvisak/VIctory)\n\
         The menu font is Tektur (license below).\n\n\
         ==== GNU General Public License, version 3 ====\n\n{gpl}\n\
         ==== Tektur font ====\n\n{tektur}",
        version = env!("CARGO_PKG_VERSION"),
        gpl = include_str!("../../../LICENSE"),
        tektur = include_str!("../../viper/menu/Tektur-OFL.txt"),
    )
}

/// Set by VIctory when the game restarts itself through this program.
const RELAUNCH_ENV: &str = "VICTORY_RELAUNCHED_FROM";
/// `viper.exe --self-test-ui [seconds]`: the launcher page renders (see `ui::self_test_ui`).
const SELF_TEST_UI_ARG: &str = "--self-test-ui";

/// Internal: set when the player clicked "Update & Play" so the updated launcher proceeds straight
/// into launching the game after restarting itself.
const AUTO_PLAY_ENV: &str = "VIPER_AUTO_PLAY";

/// Ensures only one interactive `viper.exe` launcher instance runs at a time on Windows.
/// If another instance is already open, focuses its window and returns `false`.
#[cfg(windows)]
static SINGLE_INSTANCE_HANDLE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(windows)]
fn acquire_single_instance() -> bool {
    use std::ffi::c_void;
    use std::ptr::null;
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> HANDLE;
    }

    let name: Vec<u16> = "Local\\VIperLauncherSingleInstance\0".encode_utf16().collect();
    // SAFETY: valid NUL-terminated UTF-16 mutex name.
    let h = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if h.is_null() {
        return true;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(h) };
        let title: Vec<u16> = "VIper\0".encode_utf16().collect();
        let hwnd = unsafe { FindWindowW(null(), title.as_ptr()) };
        if !hwnd.is_null() {
            unsafe {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
        }
        return false;
    }
    SINGLE_INSTANCE_HANDLE.store(h as isize, Ordering::Release);
    true
}

#[cfg(windows)]
fn release_single_instance() {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::Foundation::CloseHandle;
    let h = SINGLE_INSTANCE_HANDLE.swap(0, Ordering::AcqRel);
    if h != 0 {
        unsafe { CloseHandle(h as windows_sys::Win32::Foundation::HANDLE) };
    }
}

#[cfg(not(windows))]
fn acquire_single_instance() -> bool {
    true
}

#[cfg(not(windows))]
fn release_single_instance() {}

fn main() {
    #[cfg(windows)]
    d3d12::match_d3d12_core();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Asked by the updater before it installs this program: can it start and update itself?
    if std::env::args().nth(1).as_deref() == Some(viper_patch::update::SELF_TEST_ARG) {
        match viper_patch::update::self_test(env!("CARGO_PKG_VERSION")) {
            Ok(line) => {
                println!("{line}");
                exit(0)
            }
            Err(e) => {
                eprintln!("self-test failed: {e}");
                exit(1)
            }
        }
    }
    // The publish gate: opens the real launcher page in WebView2 off-screen and waits for it to say
    // it rendered (scripts/windows-gate.sh). Before the single-instance check, so a running
    // launcher can't make it exit silently; it never touches the player's game or settings.
    if std::env::args().nth(1).as_deref() == Some(SELF_TEST_UI_ARG) {
        #[cfg(windows)]
        {
            let timeout = std::env::args()
                .nth(2)
                .and_then(|s| s.parse::<u64>().ok())
                .map_or(ui::UI_READY_TIMEOUT, std::time::Duration::from_secs);
            match ui::self_test_ui(timeout) {
                Ok(line) => {
                    println!("{line}");
                    exit(0)
                }
                Err(e) => {
                    eprintln!("self-test-ui failed: {e}");
                    exit(1)
                }
            }
        }
        #[cfg(not(windows))]
        {
            eprintln!("self-test-ui: the launcher page needs Windows (WebView2)");
            exit(3)
        }
    }
    let first = args.first().and_then(|a| a.to_str()).unwrap_or("");
    // Command-line uses print into the console they were started from.
    let cli = matches!(first, "mods" | "store" | "update" | "rollback" | "install")
        || args.iter().any(|a| matches!(a.to_str(), Some("-h" | "--help" | "--license")));
    if cli {
        #[cfg(windows)]
        ui::attach_console();
        if args.iter().any(|a| a == "--license") {
            print!("{}", license());
            exit(0);
        }
        if args.iter().any(|a| matches!(a.to_str(), Some("-h" | "--help"))) {
            print!("{HELP}\n{}", viper_patch::cli::HELP);
            exit(0);
        }
        // `viper mods`, `viper store ...`, `viper update`, `viper install`.
        let text: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        if let Some(code) = viper_patch::cli::dispatch(&text) {
            if first == "install" && code == 0 {
                let prog = viper_patch::cli::program_dir();
                i18n::init(&prog);
                after_install(&prog);
            }
            exit(code);
        }
    }
    // In-game overlay host (`viper.exe --overlay --pid <game_pid> [--mods <count>]`), spawned
    // silently by `viper_core.dll` when the game starts: shows the top-right discoverability badge
    // until first open, opens the transparent in-game launcher on F10 / Ctrl+R, supervises phone
    // surfaces + mp-link, and exits cleanly when the game ends.
    if let Some(ov) = overlay::OverlayArgs::from_args(&args) {
        exit(run_overlay_session(ov));
    }

    // Started by the core beside a game the player started without viper.exe: an open launcher
    // takes that game over; else this one shows it.
    let attach_pid = attach::pid_from_args(&args);
    if std::env::var_os(RELAUNCH_ENV).is_none() && !acquire_single_instance() {
        #[cfg(windows)]
        if let Some(pid) = attach_pid {
            attach::forward(pid);
        }
        exit(0);
    }
    let args = match attach_pid {
        Some(pid) => {
            attach::attach(pid);
            attach::without_attach(&args)
        }
        None => args,
    };
    let code = launcher(&args);
    attach::let_go();
    exit(code)
}

/// Runs the silent in-game overlay host for `ov.pid` until that game process exits.
#[cfg(windows)]
fn run_overlay_session(ov: overlay::OverlayArgs) -> i32 {
    let Some(_guard) = overlay::win::acquire_overlay_mutex(ov.pid) else {
        return 0;
    };
    let program_dir = viper_patch::cli::program_dir();
    i18n::init(&program_dir);
    let viper_home = viper_patch::loader::home().unwrap_or_else(|| program_dir.clone());
    let log_path = viper_home.join("logs").join("overlay.log");
    let _ = std::fs::create_dir_all(log_path.parent().unwrap_or(&viper_home));

    let was_beta = viper_patch::update::is_beta_tester(&program_dir);
    let offline_mode = viper_patch::update::offline_mode(&program_dir);

    let progress = ui::Progress::open_overlay("VIper", ov.pid, ov.mods_count, &log_path);
    progress.set_beta(was_beta, &program_dir);
    progress.set_show_console(viper_patch::update::show_console(&program_dir));
    progress.set_offline_mode(offline_mode);
    progress.set_custom_runtime(
        &viper_patch::update::custom_env_vars(&program_dir),
        &viper_patch::update::custom_launch_args(&program_dir),
    );
    progress.set_share_saves(viper_patch::update::share_saves(&program_dir));
    progress.watch_runtimes();

    let recommendation = runtime_detect::recommend_runtime(&system::system_profile());
    let saved_runtimes = viper_patch::update::saved_runtimes(&program_dir);
    let initial_selected = viper_patch::update::selected_runtime_id(&program_dir);
    progress.set_runtimes(
        initial_selected.as_deref(),
        &saved_runtimes,
        &program_dir,
        recommendation,
    );

    let st = viper_patch::loader::status_of(&viper_home, ov.pid);
    let game_dir = attach::game_exe(ov.pid, std::time::Duration::from_secs(3))
        .and_then(|p| p.parent().map(PathBuf::from))
        .or_else(|| {
            viper_patch::update::saved_game_exe(&program_dir)
                .and_then(|p| p.parent().map(PathBuf::from))
        })
        .unwrap_or_else(|| program_dir.clone());
    i18n::set_game_dir(&game_dir);
    progress.set_game_dir(&game_dir);

    let runtime_dir = st
        .as_ref()
        .filter(|s| !s.runtime_exe.is_empty())
        .and_then(|s| std::path::Path::new(&s.runtime_exe).parent().map(PathBuf::from));

    // Supervise companion `mp-link` and 3D web phone `surface_host` for the whole game session
    // even if the player never opens the VIper overlay window.
    let mut companion_link = start_companion_mp_link(&viper_home, &game_dir, &program_dir);
    let surface = surface_host::SurfaceSupervisor::start(
        game_dir,
        program_dir.clone(),
        viper_home,
        runtime_dir,
        offline_mode,
    );

    if !offline_mode {
        progress.check_update_async(&program_dir);
    }
    Report::offer_switch(&progress, switch_offer());

    // Block until the game exits (the overlay window timer detects game exit and destroys itself).
    progress.wait_closed();
    surface.stop();
    companion_link.stop();
    0
}

#[cfg(not(windows))]
fn run_overlay_session(_ov: overlay::OverlayArgs) -> i32 {
    eprintln!("VIper: --overlay is Windows only");
    1
}

/// What the install pass leaves to the launcher (it needs the player's language or the save
/// code): the startup notice in the player's language for the core (`notice.txt`), and the saves
/// from every other place brought into VIper's folder. `viper.exe install` and every launcher
/// start run it.
fn after_install(program_dir: &std::path::Path) {
    if let Some(home) = viper_patch::loader::home() {
        write_notice(&home);
    }
    if let Some(n) = saves::import_all(program_dir, &[]) {
        println!("saves          {n} file(s) brought into VIper's save folder");
    }
}

/// `<VIper folder>\notice.txt`: the startup notice for 0..=200 mods, one `<n>\t<text>` line each.
fn write_notice(home: &std::path::Path) {
    let mut text = String::new();
    for n in 0..=200u32 {
        text.push_str(&format!("{n}\t{}\n", trn!("native.notice.loaded", n)));
    }
    let path = home.join(viper_patch::loader::NOTICE_FILE);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        let _ = std::fs::create_dir_all(home);
        let _ = std::fs::write(&path, text);
    }
}

/// What the launcher does, step by step, as the console log shows it (English; the window shows
/// [`STEP_KEYS`] in the player's language).
const STEPS: [&str; 6] = [
    "Checking for updates",
    "Finding your game",
    "Adding your mods",
    "Downloading default emulator",
    "Checking the emulator",
    "Starting the game",
];
/// The window's step names, as `native.*` keys, in [`STEPS`]' order.
#[cfg_attr(not(windows), allow(dead_code))]
const STEP_KEYS: [&str; 6] = [
    "native.step.checkUpdates",
    "native.step.findGame",
    "native.step.addMods",
    "native.step.downloadEmulator",
    "native.step.patchVictory",
    "native.step.startGame",
];
const STEP_UPDATE: usize = 0;
const STEP_FIND: usize = 1;
const STEP_MODS: usize = 2;
const STEP_EMU: usize = 3;
const STEP_PATCH_VICTORY: usize = 4;
const STEP_START: usize = 5;

/// Where the launcher reports its progress.
trait Report {
    fn step(&self, i: usize);
    fn skip(&self, i: usize);
    fn status(&self, text: &str);
    /// The game is starting in process `pid`.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn started(&self, pid: u32);
    /// Play, or play without mods: waits for the player to press Play (never autoplays).
    fn choose(&self, text: &str, mods_dir: &std::path::Path) -> Choice;
    /// Pauses at `step` in a waiting (yellow) state until the player clicks "Choose game exe file".
    fn wait_for_game(&self, _step: usize, _status: &str) -> Result<PathBuf, String> {
        find::game()
    }
    /// Returns a game `.exe` already picked via the launcher drawer before pressing Play, if any.
    fn picked_game_exe(&self) -> Option<PathBuf> {
        None
    }
    /// Sets the detected game folder so the Marketplace and Installed Mods tabs can inspect `mods/`.
    fn set_game_dir(&self, _dir: &std::path::Path) {}
    /// Offers switching to the other installed version: (the line with its `<a>` link, the
    /// question asked before switching).
    fn offer_switch(&self, _offer: Option<(String, String)>) {}
    /// Shows an available update in the launcher UI (large "Update & Play" + smaller "Play").
    fn set_update_available(&self, _offer: Option<viper_patch::update::Offer>) {}
    /// Sets the selected and previously added VIctory / custom runtimes, persisted in `dir`.
    fn set_runtimes(
        &self,
        _selected: Option<&str>,
        _saved: &[viper_patch::update::RuntimeEntry],
        _dir: &std::path::Path,
        _recommendation: &runtime_detect::RuntimeRecommendation,
    ) {}
    /// Shows the "Become Beta Tester" toggle with its current state, persisted in `dir`.
    fn set_beta(&self, _enabled: bool, _dir: &std::path::Path) {}
    /// Shows the "Autosend Crash Reports & Logs" toggle with its current state.
    fn set_upload_logs(&self, _enabled: bool) {}
    /// Shows the "Show Console" toggle with its current state, persisted in `dir`.
    fn set_show_console(&self, _enabled: bool) {}
    /// Shows the "Offline Mode" toggle with its current state, persisted in `dir`.
    fn set_offline_mode(&self, _enabled: bool) {}
    /// Runs the VIper update check asynchronously in the background so Play is never blocked.
    fn check_update_async(&self, _dir: &std::path::Path) {}
    /// Initializes Performance Mode state and detected hardware summary in the launcher UI.
    fn set_performance(
        &self,
        _enabled: bool,
        _preload_jobs: u32,
        _ram_gb: Option<u64>,
        _vram_gb: Option<u64>,
        _recommended: bool,
        _recommended_jobs: u32,
    ) {}
    /// Initializes custom runtime env vars and extra CLI launch args in the launcher UI.
    fn set_custom_runtime(&self, _env_vars: &str, _launch_args: &str) {}
    /// Initializes unified saves state in the launcher UI.
    fn set_share_saves(&self, _enabled: bool) {}

    fn watch_runtimes(&self) {}
    /// A short notice for the player (the window shows it as a toast).
    fn notice(&self, text: &str) {
        println!("{text}");
    }
}

/// What the player picked before the game starts.
#[cfg(windows)]
use ui::Choice;
#[cfg(not(windows))]
#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)]
enum Choice {
    Play,
    QuickPlay,
    UpdateAndPlay,
    UpdateOnly,
    WithoutMods,
    Switch,
}

#[cfg(windows)]
impl Report for ui::Progress {
    fn notice(&self, text: &str) {
        ui::Progress::notice(self, text);
    }
    fn step(&self, i: usize) {
        ui::Progress::step(self, i);
        println!("== {}", STEPS[i]);
    }
    fn skip(&self, i: usize) {
        ui::Progress::skip(self, i);
    }
    fn status(&self, text: &str) {
        ui::Progress::status(self, text);
        println!("{text}");
    }
    fn started(&self, pid: u32) {
        ui::Progress::ready(self, pid);
    }
    fn choose(&self, text: &str, mods_dir: &std::path::Path) -> Choice {
        let c = ui::Progress::choose(self, text, mods_dir);
        println!("choice: {c:?}");
        c
    }
    fn wait_for_game(&self, step: usize, status: &str) -> Result<PathBuf, String> {
        println!("waiting for game exe: {status}");
        ui::Progress::wait_for_game(self, step, status)
            .ok_or_else(|| tr!("native.launch.noGameChosen"))
    }
    fn picked_game_exe(&self) -> Option<PathBuf> {
        ui::Progress::picked_game_exe(self)
    }
    fn set_game_dir(&self, dir: &std::path::Path) {
        ui::Progress::set_game_dir(self, dir);
    }
    fn offer_switch(&self, offer: Option<(String, String)>) {
        ui::Progress::offer_switch(self, offer.map(|(link, confirm)| ui::Switch { link, confirm }));
    }
    fn set_update_available(&self, offer: Option<viper_patch::update::Offer>) {
        ui::Progress::set_update_available(self, offer);
    }
    fn set_runtimes(
        &self,
        selected: Option<&str>,
        saved: &[viper_patch::update::RuntimeEntry],
        dir: &std::path::Path,
        recommendation: &runtime_detect::RuntimeRecommendation,
    ) {
        ui::Progress::set_runtimes(self, selected, saved, dir, recommendation.clone());
    }
    fn set_beta(&self, enabled: bool, dir: &std::path::Path) {
        ui::Progress::set_beta(self, enabled, dir);
    }
    fn set_upload_logs(&self, enabled: bool) {
        ui::Progress::set_upload_logs(self, enabled);
    }
    fn set_show_console(&self, enabled: bool) {
        ui::Progress::set_show_console(self, enabled);
    }
    fn set_offline_mode(&self, enabled: bool) {
        ui::Progress::set_offline_mode(self, enabled);
    }
    fn check_update_async(&self, dir: &std::path::Path) {
        ui::Progress::check_update_async(self, dir);
    }
    fn set_performance(
        &self,
        enabled: bool,
        preload_jobs: u32,
        ram_gb: Option<u64>,
        vram_gb: Option<u64>,
        recommended: bool,
        recommended_jobs: u32,
    ) {
        ui::Progress::set_performance(
            self,
            enabled,
            preload_jobs,
            ram_gb,
            vram_gb,
            recommended,
            recommended_jobs,
        );
    }
    fn set_custom_runtime(&self, env_vars: &str, launch_args: &str) {
        ui::Progress::set_custom_runtime(self, env_vars, launch_args);
    }
    fn watch_runtimes(&self) {
        ui::Progress::watch_runtimes(self);
    }
    fn set_share_saves(&self, enabled: bool) {
        ui::Progress::set_share_saves(self, enabled);
    }
}

/// Without a window (other systems): the steps as lines.
#[cfg(not(windows))]
struct Lines;
#[cfg(not(windows))]
impl Report for Lines {
    fn step(&self, i: usize) {
        println!("== {}", STEPS[i]);
    }
    fn skip(&self, _: usize) {}
    fn status(&self, text: &str) {
        println!("{text}");
    }
    fn started(&self, _: u32) {}
    fn choose(&self, _: &str, _: &std::path::Path) -> Choice {
        Choice::Play
    }
}

/// Set for the launcher a known-bad version started after moving to a good one: the version left.
const FROM_BAD_ENV: &str = "VIPER_UPDATED_FROM_BAD";

/// A known-bad check that was put off because a game was running: done again before Play.
static BAD_CHECK_DEFERRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the known-bad check did.
#[cfg_attr(not(windows), allow(dead_code))] // the notice is shown by the Windows window only
enum BadStart {
    /// Carry on, with this notice for the player, if any.
    Continue(Option<String>),
    /// Moved to a good version and started it: exit with this code.
    Relaunched(i32),
}

/// If this launcher's version is in the signed known-bad list (`bad` in update-v1.toml), moves to
/// the newest good release for this copy's channel without a click: download, signature, self-test
/// of the new program, swap, restart. Runs before any window, so a broken page or WebView2 can't
/// stop it. Never with a game running (then before Play), never a downgrade, never offline. The only
/// update that isn't click-to-apply.
fn leave_known_bad_version(args: &[OsString]) -> BadStart {
    use viper_patch::update::{check_bad, BadStatus, Options, NO_UPDATE_ENV};
    let current = env!("CARGO_PKG_VERSION");
    if std::env::var_os(RELAUNCH_ENV).is_some() || std::env::var_os(NO_UPDATE_ENV).is_some() {
        return BadStart::Continue(None);
    }
    let dir = viper_patch::cli::program_dir();
    if viper_patch::update::offline_mode(&dir) {
        return BadStart::Continue(None);
    }
    // Bounded: a slow network never holds the launcher back (checked again before Play).
    let (tx, rx) = std::sync::mpsc::channel();
    let check_dir = dir.clone();
    std::thread::spawn(move || {
        let _ = tx.send(check_bad(&check_dir, &Options::default()));
    });
    let status = match rx.recv_timeout(std::time::Duration::from_secs(6)) {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            eprintln!("VIper: known-bad check skipped: {e}");
            return BadStart::Continue(None);
        }
        Err(_) => {
            eprintln!("VIper: known-bad check took too long; checking again before Play");
            BAD_CHECK_DEFERRED.store(true, std::sync::atomic::Ordering::Relaxed);
            return BadStart::Continue(None);
        }
    };
    match status {
        BadStatus::NotBad => BadStart::Continue(None),
        BadStatus::NoFix => {
            eprintln!("VIper: {current} is a known-bad version, and no fixed version is published yet");
            BadStart::Continue(Some(tr!("native.update.badNoFix", version = current)))
        }
        BadStatus::Fix(offer) => {
            #[cfg(windows)]
            if system::game_running() {
                eprintln!("VIper: {current} is a known-bad version; moving to {} once the game is closed", offer.version);
                BAD_CHECK_DEFERRED.store(true, std::sync::atomic::Ordering::Relaxed);
                return BadStart::Continue(None);
            }
            eprintln!("VIper: {current} is a known-bad version; moving to {}", offer.version);
            // The new launcher says what happened (inherited by the program `update` starts).
            std::env::set_var(FROM_BAD_ENV, current);
            match update(args, false, false, false) {
                Ok(Some(code)) => BadStart::Relaunched(code),
                Ok(None) => {
                    std::env::remove_var(FROM_BAD_ENV);
                    BadStart::Continue(Some(tr!("native.update.badNoFix", version = current)))
                }
                Err(e) => {
                    std::env::remove_var(FROM_BAD_ENV);
                    eprintln!("VIper: could not leave known-bad {current}: {e}");
                    BadStart::Continue(Some(tr!("native.update.badNoFix", version = current)))
                }
            }
        }
    }
}

#[cfg(windows)]
fn launcher(args: &[OsString]) -> i32 {
    let log = ui::log_to_file();
    let since = std::time::SystemTime::now();
    install_funnel::send("launcher_start", "", "");
    let code = launcher_window(args, &log, since);
    // launcher_exit (when no game was started this run) and a game_crash / launcher_fatal still on
    // its way go out before the program ends.
    install_funnel::exiting();
    code
}

#[cfg(windows)]
fn launcher_window(args: &[OsString], log: &std::path::Path, since: std::time::SystemTime) -> i32 {
    let log = log.to_path_buf();
    let mut notice = if let Some(from) = std::env::var_os(FROM_BAD_ENV) {
        std::env::remove_var(FROM_BAD_ENV);
        Some(tr!("native.update.fromBad", from = from.to_string_lossy(), to = env!("CARGO_PKG_VERSION")))
    } else {
        match leave_known_bad_version(args) {
            BadStart::Relaunched(code) => return code,
            BadStart::Continue(n) => n,
        }
    };
    let mut since = since;
    loop {
        let step_names: Vec<String> = STEP_KEYS.iter().map(|k| tr!(k)).collect();
        let step_names: Vec<&str> = step_names.iter().map(String::as_str).collect();
        let window = ui::Progress::open("VIper", &step_names, &log);
        viper_patch::fetch::set_progress_sink(Some(window.download_sink()));
        if let Some(n) = notice.take() {
            window.notice(&n);
        }
        let (code, text) = match run(args, &window) {
            // The window closed itself when the game's window came up; the game has ended now.
            Ok(0) => return 0,
            // LARP's family (LARP, LARP AMD, VODKA, Leila) ends with exit 1 when the player closes the
            // game's window: not a crash.
            Ok(code) if closed_by_player(code, &log_tail(&log)) => {
                println!("the game was closed (exit {code}: its window went away)");
                return 0;
            }
            Ok(code) => {
                install_funnel::send("game_crash", "", &format!("exit {:#x}", code as u32));
                (code, system::explain_stop(code, since, &log))
            }
            Err(e) => {
                install_funnel::send("launcher_fatal", "", e.lines().next().unwrap_or(""));
                (1, tr!("native.launch.errorDetails", error = e, log = log.display()))
            }
        };
        match window.fail(text) {
            ui::FailAction::Close => return code,
            ui::FailAction::PlayAgain => {
                since = std::time::SystemTime::now();
                continue;
            }
            ui::FailAction::Switch => {
                // The player chose the other version on the problem screen.
                return match switch_version(args) {
                    Ok(code) => code,
                    Err(e) => {
                        let _ = ui::Progress::open("VIper", &[], &log)
                            .fail(tr!("native.launch.switchFailed", error = e));
                        1
                    }
                };
            }
        }
    }
}

#[cfg(not(windows))]
fn launcher(args: &[OsString]) -> i32 {
    match run(args, &Lines) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn run(args: &[OsString], r: &dyn Report) -> Result<i32, String> {
    let ours: Vec<&OsString> = args.iter().take_while(|a| *a != "--").collect();
    let game_args: Vec<&OsString> = args.iter().skip_while(|a| *a != "--").collect();
    let mut game: Option<PathBuf> = None;
    let mut runtime: Option<PathBuf> = None;
    let mut no_mods = false;
    let mut cli_offline = false;
    let mut it = ours.into_iter();
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--no-mods") => no_mods = true,
            Some("--offline") => cli_offline = true,
            Some("--runtime") => {
                let raw = PathBuf::from(it.next().ok_or_else(|| tr!("native.launch.runtimeNeedsPath"))?);
                runtime = Some(resolve_runtime_arg(raw));
            }
            Some(s) if s.starts_with('-') => return Err(tr!("native.launch.unknownOption", option = s)),
            _ if game.is_some() => return Err(tr!("native.launch.moreThanOneGame")),
            _ => game = Some(PathBuf::from(a)),
        }
    }

    let program_dir = viper_patch::cli::program_dir();
    let was_beta = viper_patch::update::is_beta_tester(&program_dir);
    let offline_mode = viper_patch::update::offline_mode(&program_dir) || cli_offline;
    beta_logs::start_launcher_log_uploader(program_dir.clone(), offline_mode);
    r.set_beta(was_beta, &program_dir);
    r.set_upload_logs(viper_patch::update::upload_logs(&program_dir));
    i18n::init(&program_dir);
    r.set_show_console(viper_patch::update::show_console(&program_dir));
    r.set_offline_mode(offline_mode);
    r.set_custom_runtime(
        &viper_patch::update::custom_env_vars(&program_dir),
        &viper_patch::update::custom_launch_args(&program_dir),
    );
    r.set_share_saves(viper_patch::update::share_saves(&program_dir));
    r.watch_runtimes();
    // The install pass at every start, not only before a game starts here: a game the player
    // starts from their own launcher needs VIper in its runtime, the launcher's path, the startup
    // notice and the saves brought over too.
    {
        let prog = program_dir.clone();
        let extra: Vec<PathBuf> = runtime.iter().cloned().collect();
        std::thread::spawn(move || {
            match viper_patch::loader::install_everything_with(&prog, &extra, true) {
                Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
                Err(e) => eprintln!("VIper: install pass: {e}"),
            }
            after_install(&prog);
        });
    }
    #[cfg(windows)]
    {
        let (ram_gb, vram_gb, rec, rec_jobs) = system::performance_profile();
        r.set_performance(
            viper_patch::update::performance_mode(&program_dir),
            viper_patch::update::preload_jobs(&program_dir),
            ram_gb,
            vram_gb,
            rec,
            rec_jobs,
        );
    }
    #[cfg(windows)]
    let recommendation = runtime_detect::recommend_runtime(&system::system_profile());
    #[cfg(not(windows))]
    let recommendation = runtime_detect::recommend_runtime(&runtime_detect::SystemProfile::default());
    println!(
        "runtime auto-detect: {} ({})",
        recommendation.runtime.display_name(),
        recommendation.reason
    );

    let saved_runtimes = viper_patch::update::saved_runtimes(&program_dir);
    let initial_selected = viper_patch::update::selected_runtime_id(&program_dir);
    r.set_runtimes(
        initial_selected.as_deref(),
        &saved_runtimes,
        &program_dir,
        &recommendation,
    );

    let auto_play = std::env::var_os(AUTO_PLAY_ENV).is_some();
    if auto_play {
        std::env::remove_var(AUTO_PLAY_ENV);
    }
    let interactive = args.is_empty() && std::env::var_os(RELAUNCH_ENV).is_none() && !auto_play;

    // A game the player started elsewhere: the core found its executable; that is the game here
    // (no picker, no search).
    let attached = attach::ATTACHED.load(std::sync::atomic::Ordering::Acquire);
    if attached != 0 {
        // The game runs already: closing this launcher is no drop-off (no launcher_exit).
        install_funnel::game_running_elsewhere();
    }
    if attached != 0 && game.is_none() {
        match attach::game_exe(attached, std::time::Duration::from_secs(5)) {
            Some(exe) => {
                println!("attach         the game: {}", exe.display());
                install_funnel::send("game_found", "", "running");
                game = Some(exe);
            }
            None => println!("attach         the core named no game executable for process {attached}"),
        }
    }

    // Resolve and report the saved/local game executable FIRST (before any network calls)
    // so the launcher never looks like it forgot the user's game .exe while checking for updates.
    if game.is_none() {
        // Check locally first, then fall back to the last user-selected game .exe, without
        // popping up a file picker on launcher startup.
        let found = find::find_local().map(|p| (p, "auto")).or_else(|| {
            let saved = viper_patch::update::saved_game_exe(&program_dir)?;
            if saved.is_file() && find::validate_game(&saved).is_ok() {
                Some((saved, "saved"))
            } else {
                None
            }
        });
        if let Some((local, how)) = found {
            install_funnel::send("game_found", "", how);
            let local = std::path::absolute(&local).unwrap_or(local);
            let dir = local.parent().map(PathBuf::from).unwrap_or_default();
            r.set_game_dir(&dir);
            i18n::set_game_dir(&dir);
            r.step(STEP_FIND);
            r.status(&tr!("native.launch.found", path = local.display()));
            game = Some(local);
        }
    } else if let Some(ref g) = game {
        install_funnel::send("game_found", "", "auto");
        let abs = std::path::absolute(g).unwrap_or_else(|_| g.clone());
        let dir = abs.parent().map(PathBuf::from).unwrap_or_default();
        r.set_game_dir(&dir);
            i18n::set_game_dir(&dir);
        r.step(STEP_FIND);
        r.status(&tr!("native.launch.found", path = abs.display()));
        game = Some(abs);
    }

    if std::env::var_os(RELAUNCH_ENV).is_none() && !offline_mode {
        if interactive {
            // Run the update check asynchronously so Play is immediately available even on
            // slow or flaky connections.
            r.skip(STEP_UPDATE);
            r.check_update_async(&program_dir);
        } else if !auto_play {
            install_funnel::set_step(install_funnel::Step::Update);
            r.step(STEP_UPDATE);
            r.status(&tr!("native.launch.lookingForUpdate"));
            if let Some(code) = update(args, true, false, false)? {
                return Ok(code);
            }
        } else {
            r.skip(STEP_UPDATE);
        }
    } else {
        // The game restarting itself, or Offline Mode: no update check.
        r.skip(STEP_UPDATE);
    }
    r.offer_switch(switch_offer());

    // Double-clicked (no options, not a restart): Play / Quick Play / Update & Play / Update / Without mods.
    let mut quick_play = false;
    if interactive {
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut text = vec![match &game {
            Some(g) => tr!("native.launch.ready", file = g.file_name().unwrap_or_default().to_string_lossy()),
            None => tr!("native.launch.pressPlayChooseExe"),
        }];
        #[cfg(windows)]
        text.push(system::controls());
        let mods_dir_hint = game
            .as_ref()
            .and_then(|g| g.parent())
            .unwrap_or(&program_dir)
            .join("mods");
        install_funnel::set_step(install_funnel::Step::IdleReady);
        let choice = r.choose(&text.join("\n"), &mods_dir_hint);
        install_funnel::set_step(install_funnel::Step::Starting);
        match choice {
            Choice::UpdateAndPlay => {
                install_funnel::set_step(install_funnel::Step::Update);
                r.step(STEP_UPDATE);
                r.status(&tr!("native.update.installing"));
                if let Some(code) = update(args, false, true, false)? {
                    return Ok(code);
                }
            }
            Choice::UpdateOnly => {
                install_funnel::set_step(install_funnel::Step::Update);
                r.step(STEP_UPDATE);
                r.status(&tr!("native.update.installing"));
                if let Some(code) = update(args, false, false, true)? {
                    return Ok(code);
                }
                return Ok(0);
            }
            Choice::WithoutMods => no_mods = true,
            Choice::QuickPlay => quick_play = true,
            Choice::Switch => return switch_version(args),
            Choice::Play => {}
        }
        // A game the player started elsewhere is shown: Play lets it go on (it may be held at
        // its start), brings it to the front, and supervises any 3D phone surface until it exits.
        if let Some(pid) = attach::play() {
            #[cfg(windows)]
            ui::stop_live_surface();
            let viper_home = viper_patch::loader::home().unwrap_or_else(|| program_dir.clone());
            let st = viper_patch::loader::status_of(&viper_home, pid);
            let attached_game_dir = game
                .as_ref()
                .and_then(|p| p.parent().map(PathBuf::from))
                .or_else(|| {
                    st.as_ref()
                        .filter(|s| !s.game_exe.is_empty())
                        .and_then(|s| std::path::Path::new(&s.game_exe).parent().map(PathBuf::from))
                })
                .unwrap_or_else(|| program_dir.clone());
            let attached_runtime_dir = st
                .as_ref()
                .filter(|s| !s.runtime_exe.is_empty())
                .and_then(|s| std::path::Path::new(&s.runtime_exe).parent().map(PathBuf::from));
            let attached_rt_label = st
                .as_ref()
                .filter(|s| !s.runtime_exe.is_empty())
                .and_then(|s| std::path::Path::new(&s.runtime_exe).file_name())
                .map(|n| format!("attach:{}", n.to_string_lossy()))
                .unwrap_or_else(|| "attach".to_string());
            r.started(pid);
            let mut companion_link = if no_mods {
                CompanionLinkGuard::none()
            } else {
                start_companion_mp_link(&viper_home, &attached_game_dir, &program_dir)
            };
            let surface = surface_host::SurfaceSupervisor::start(
                attached_game_dir.clone(),
                program_dir.clone(),
                viper_home,
                attached_runtime_dir,
                offline_mode,
            );
            let upload_logs_enabled = !offline_mode && viper_patch::update::upload_logs(&program_dir);
            let mut beta_log_guard = beta_logs::PeriodicBetaLogs::start(
                program_dir.clone(),
                attached_game_dir.clone(),
                attached_rt_label.clone(),
                Some(pid),
                upload_logs_enabled,
            );
            let exit_code = attach::wait_exit(pid);
            surface.stop();
            companion_link.stop();
            beta_log_guard.stop();
            if beta_log_guard.is_enabled() {
                let sid = beta_log_guard.effective_session_id(Some(pid));
                if let Some(log_id) = beta_logs::upload_session_logs_for_session(
                    &program_dir,
                    &attached_game_dir,
                    &attached_rt_label,
                    exit_code,
                    Some(&sid),
                ) {
                    println!("beta logs uploaded: {log_id} (24h retention)");
                }
            }
            return Ok(0);
        }
        // A known-bad check put off at start (a game was running, or the network was slow).
        if BAD_CHECK_DEFERRED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            if let BadStart::Relaunched(code) = leave_known_bad_version(args) {
                return Ok(code);
            }
        }
        if !was_beta && viper_patch::update::is_beta_tester(&program_dir) {
            install_funnel::set_step(install_funnel::Step::Update);
            r.step(STEP_UPDATE);
            r.status(&tr!("native.launch.checkingBetaUpdates"));
            if let Some(code) = update(args, true, false, false)? {
                return Ok(code);
            }
        }
    }

    let game = match r.picked_game_exe().or(game) {
        Some(p) => p,
        None => {
            r.step(STEP_FIND);
            let mut prompt = tr!("native.launch.gameExeNotFound");
            install_funnel::set_step(install_funnel::Step::NeedGameExe);
            loop {
                let picked = r.wait_for_game(STEP_FIND, &prompt)?;
                match find::validate_game(&picked) {
                    Ok(()) => {
                        let abs = std::path::absolute(&picked).unwrap_or(picked);
                        let dir = abs.parent().map(PathBuf::from).unwrap_or_default();
                        let _ = viper_patch::update::set_saved_game_exe(&program_dir, &abs);
                        r.set_game_dir(&dir);
            i18n::set_game_dir(&dir);
                        r.status(&tr!("native.launch.found", path = abs.display()));
                        break abs;
                    }
                    Err(e) => {
                        prompt = tr!("native.launch.chooseSupportedExe", error = e);
                    }
                }
            }
        }
    };
    let game_dir = game.parent().map(PathBuf::from).unwrap_or_default();
    // VIper gets into the game through the runtime (the stub in its mods folder, or the
    // xinput1_4.dll proxy beside it; `viper_patch::loader`); the game runs from its own, untouched
    // executable. The install pass puts VIper's files where they belong for every runtime,
    // including the one started below, seeds the built-in mods and moves older mod files over.
    let viper_home = viper_patch::loader::home().ok_or_else(|| "no %LOCALAPPDATA% to keep VIper in".to_string())?;
    let mut extra_loader_exes: Vec<PathBuf> = Vec::new();
    if let Some(ref rt) = runtime {
        extra_loader_exes.push(rt.clone());
    } else if let Some(rt) = runtime_setting(&game_dir) {
        extra_loader_exes.push(rt);
    }
    if no_mods {
        r.skip(STEP_MODS);
    } else {
        install_funnel::set_step(install_funnel::Step::Patch);
        r.step(STEP_MODS);
        r.status(&tr!("native.launch.linkingMods"));
        for line in viper_patch::loader::install_everything_with(&program_dir, &extra_loader_exes, true)? {
            println!("{line}");
        }
        // Give every enabled mod a menu key, so no mod falls back to a compiled default that may
        // clash with another mod's key.
        let assigned = keybinds::ensure_auto_assigned_menu_keys(&viper_patch::mods::dir(&viper_home));
        if !assigned.is_empty() {
            let summary: Vec<String> = assigned.iter().map(|(stem, k)| format!("{stem} -> {k}")).collect();
            r.status(&tr!("native.launch.assignedMenuKeys", keys = summary.join(", ")));
        }
    }
    let exe = std::path::absolute(&game).unwrap_or(game);
    for larp in [runtime::ManagedRuntime::Larp, runtime::ManagedRuntime::LarpAmd] {
        let exe = larp.exe_path(&program_dir);
        if let Some(root) = exe.parent().and_then(std::path::Path::parent).filter(|_| exe.is_file()) {
            let _ = std::fs::create_dir_all(root.join("mods"));
        }
    }

    enum ChosenRuntime {
        Managed {
            runtime: runtime::ManagedRuntime,
            pinned_tag: Option<String>,
        },
        Victory(PathBuf),
        Custom { name: String, command: String },
    }
    install_funnel::set_step(install_funnel::Step::ChooseRuntime);
    let selected_id = viper_patch::update::selected_runtime_id(&program_dir);
    let chosen_runtime = if let Some(rt) = runtime {
        ChosenRuntime::Victory(runtime_not_launcher(rt))
    } else {
        match runtime::RuntimeSelection::parse(selected_id.as_deref()) {
            runtime::RuntimeSelection::Managed {
                runtime,
                pinned_tag,
            } => ChosenRuntime::Managed {
                runtime,
                pinned_tag,
            },
            runtime::RuntimeSelection::Saved(_) => {
                if let Some(entry) = viper_patch::update::selected_runtime(&program_dir) {
                    match entry.kind {
                        viper_patch::update::RuntimeKind::Victory { path } => {
                            ChosenRuntime::Victory(runtime_not_launcher(resolve_runtime_arg(PathBuf::from(path))))
                        }
                        viper_patch::update::RuntimeKind::Custom { command } => {
                            ChosenRuntime::Custom {
                                name: entry.name,
                                command: custom_not_launcher(&command),
                            }
                        }
                    }
                } else {
                    ChosenRuntime::Managed {
                        runtime: recommendation.runtime,
                        pinned_tag: None,
                    }
                }
            }
            runtime::RuntimeSelection::Auto => {
                if let Some(rt) = runtime_setting(&game_dir) {
                    ChosenRuntime::Victory(runtime_not_launcher(rt))
                } else {
                    ChosenRuntime::Managed {
                        runtime: recommendation.runtime,
                        pinned_tag: None,
                    }
                }
            }
        }
    };
    let active_managed = match &chosen_runtime {
        ChosenRuntime::Managed { runtime, .. } => Some(*runtime),
        _ => None,
    };

    // Keep the chosen managed runtime up to date, and fetch Microsoft's D3D12 Agility SDK on
    // Windows 10 / older Windows 11 where the inbox D3D12 stops before Shader Model 6.6.
    #[cfg(windows)]
    let managed_exe = if let ChosenRuntime::Managed {
        runtime: rt,
        ref pinned_tag,
    } = chosen_runtime
    {
        install_funnel::set_step(install_funnel::Step::DownloadRuntime);
        r.step(STEP_EMU);
        let path = emulator::ensure_version_for(
            &program_dir,
            rt,
            pinned_tag.as_deref(),
            &|msg| r.status(msg),
        )?;
        let selected_id = viper_patch::update::selected_runtime_id(&program_dir);
        r.set_runtimes(
            selected_id.as_deref(),
            &saved_runtimes,
            &program_dir,
            &recommendation,
        );
        if d3d12::needs_agility_sdk(&program_dir) {
            d3d12::ensure_agility_sdk(&program_dir, &|msg| r.status(msg))?;
        }
        // For subfolder runtimes like FoxHound, ensure D3D12\D3D12Core.dll resolves beside the exe.
        if let Some(rt_dir) = path.parent() {
            let src_core = program_dir.join("D3D12").join("D3D12Core.dll");
            let dst_core = rt_dir.join("D3D12").join("D3D12Core.dll");
            if src_core.is_file() && rt_dir != program_dir && !dst_core.is_file() {
                if let Some(p) = dst_core.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                if std::fs::hard_link(&src_core, &dst_core).is_err() {
                    let _ = std::fs::copy(&src_core, &dst_core);
                }
            }
        }
        Some(path)
    } else {
        r.skip(STEP_EMU);
        None
    };
    #[cfg(not(windows))]
    let managed_exe: Option<PathBuf> = {
        let _ = active_managed;
        r.skip(STEP_EMU);
        None
    };

    // Resolve wrapper executables (e.g. Kelvaroq.exe -> native/kelvaroq-engine.exe), patch any
    // victory.exe runtime's RETAIL_BUILD hash to match our patched game exe, and automatically
    // adapt FoxHound's profile.toml [image].blake3 when no embedded RETAIL_BUILD is present.
    let victory_source: Option<&std::path::Path> = match &chosen_runtime {
        ChosenRuntime::Victory(rt) => Some(rt.as_path()),
        ChosenRuntime::Managed { .. } => managed_exe.as_deref(),
        ChosenRuntime::Custom { .. } => None,
    };
    let mut foxhound_profile_dir: Option<PathBuf> = None;
    // VODKA, Leila, and Clancy (larp forks with launchers of their own) run with their launcher's
    // environment.
    let vodka_rt = matches!(&chosen_runtime, ChosenRuntime::Victory(rt) if vodka::is_vodka_runtime(rt));
    let leila_rt = !vodka_rt
        && matches!(&chosen_runtime, ChosenRuntime::Victory(rt) if leila::is_leila_runtime(rt));
    let clancy_rt = !vodka_rt
        && !leila_rt
        && matches!(&chosen_runtime, ChosenRuntime::Victory(rt) if is_clancy_runtime(rt));
    // Leila's downloaded launcher only carries the engine: run the one it unpacked.
    let leila_engine: Option<PathBuf> = match &chosen_runtime {
        ChosenRuntime::Victory(rt) if leila_rt => {
            let install = leila::this_install_dir();
            let engine = install.as_deref().and_then(|i| leila::engine_for(rt, i));
            Some(engine.ok_or_else(|| {
                tr!(
                    "native.launch.leilaEngineMissing",
                    path = install
                        .map(|i| i.join("engine").join("leila.exe").display().to_string())
                        .unwrap_or_else(|| "no %LOCALAPPDATA%".into())
                )
            })?)
        }
        _ => None,
    };
    let launch_victory = match victory_source {
        Some(rt) => {
            install_funnel::set_step(install_funnel::Step::Patch);
            r.step(STEP_PATCH_VICTORY);
            r.status(&tr!("native.launch.patchingRuntime"));
            let resolved = victory_patch::resolve_runtime_exe(leila_engine.as_deref().unwrap_or(rt));
            if resolved != rt {
                println!(
                    "resolved runtime wrapper {} -> {}",
                    rt.display(),
                    resolved.display()
                );
            }
            match victory_patch::prepare(&resolved, &exe, &program_dir) {
                Ok(victory_patch::Outcome::Unchanged(p)) => {
                    match foxhound_profile::prepare(&p, &exe, &program_dir) {
                        Ok(Some(foxhound_profile::ProfileOutcome::Cached(dir))) => {
                            println!("using cached adapted FoxHound profile: {}", dir.display());
                            foxhound_profile_dir = Some(dir);
                        }
                        Ok(Some(foxhound_profile::ProfileOutcome::Adapted { dir, source })) => {
                            println!(
                                "adapted FoxHound profile {} -> {}",
                                source.display(),
                                dir.display()
                            );
                            foxhound_profile_dir = Some(dir);
                        }
                        Ok(None) => {}
                        Err(e) => {
                            eprintln!("VIper: could not adapt FoxHound profile.toml: {e}");
                        }
                    }
                    Some(p)
                }
                Ok(victory_patch::Outcome::Cached(p)) => {
                    println!("using cached patched VIctory runtime: {}", p.display());
                    Some(p)
                }
                Ok(victory_patch::Outcome::Patched { path, replacements }) => {
                    println!(
                        "patched VIctory runtime ({replacements} RETAIL_BUILD occurrence(s)): {}",
                        path.display()
                    );
                    Some(path)
                }
                Err(e) => {
                    eprintln!("VIper: could not patch VIctory runtime (using original): {e}");
                    Some(resolved)
                }
            }
        }
        None => {
            r.skip(STEP_PATCH_VICTORY);
            None
        }
    };

    // Ensure Windows routes the spawned game process to the discrete GPU when an iGPU is listed
    // first by DXGI (Windows 10/11 ignores NvOptimusEnablement in some hybrid setups).
    #[cfg(windows)]
    let gpu_exe = launch_victory.clone();
    #[cfg(windows)]
    let gpu_pref_set = gpu_exe.as_deref().is_some_and(system::ensure_high_performance_gpu);

    install_funnel::set_step(install_funnel::Step::StartGame);

    r.step(STEP_START);
    let mut notes = Vec::new();
    #[cfg(windows)]
    notes.extend(system::preflight(active_managed, gpu_pref_set));
    notes.push(match &chosen_runtime {
        ChosenRuntime::Victory(rt) if vodka_rt => {
            tr!("native.launch.startingWithVodka", path = rt.display())
        }
        ChosenRuntime::Victory(rt) if leila_rt => {
            tr!("native.launch.startingWithLeila", path = rt.display())
        }
        ChosenRuntime::Victory(rt) => tr!("native.launch.startingWith", runtime = rt.display()),
        ChosenRuntime::Custom { name, .. } => tr!("native.launch.startingWith", runtime = name),
        ChosenRuntime::Managed {
            runtime: rt,
            pinned_tag: Some(tag),
        } => tr!("native.launch.startingWithVersion", runtime = rt.display_name(), version = tag),
        ChosenRuntime::Managed {
            runtime: rt,
            pinned_tag: None,
        } => tr!("native.launch.startingWith", runtime = rt.display_name()),
    });
    r.status(&notes.join("\n"));
    println!("running {}", exe.display());

    // The game runs in a process of its own: when it stops, this one is still here to say why.
    if quick_play {
        println!("quick play     skipping shader preload (using run --execute)");
    }
    // Leila always starts with `play`, as its launcher does (its `play` makes no shader preload).
    let use_victory_play = matches!(
        &chosen_runtime,
        ChosenRuntime::Victory(_) | ChosenRuntime::Managed { .. }
    ) && game_args.is_empty()
        && !vodka_rt
        && !clancy_rt
        && (leila_rt || (!quick_play && launch_victory.as_deref().is_some_and(victory_supports_play)));
    let show_console = viper_patch::update::show_console(&program_dir);
    let perf_mode = viper_patch::update::performance_mode(&program_dir);
    let configured_preload_jobs = viper_patch::update::preload_jobs(&program_dir);
    let share_saves = viper_patch::update::share_saves(&program_dir);
    let custom_env_pairs =
        viper_patch::update::parse_custom_env_vars(&viper_patch::update::custom_env_vars(&program_dir));
    let custom_args =
        viper_patch::update::parse_custom_launch_args(&viper_patch::update::custom_launch_args(&program_dir));
    if perf_mode {
        println!("performance    Series S (720p) + 30 FPS cap enabled");
    }
    // Resolve the original runtime executable path early so LARP runtimes can honor sibling
    // `options.ini` (`stream_budget` and `frame_rate`, matching `Larp/bin/launch.ps1`) and
    // auto-populate sibling `dlss`/`fsr`/`shader-replace`/`cache`/`data` env vars.
    let runtime_exe_path: Option<PathBuf> = match &chosen_runtime {
        ChosenRuntime::Victory(rt) => Some(leila_engine.clone().unwrap_or_else(|| rt.clone())),
        ChosenRuntime::Custom { command, .. } => {
            viper_patch::loader::leading_command_exe(command).map(resolve_runtime_arg)
        }
        ChosenRuntime::Managed { .. } => managed_exe.clone(),
    };
    // A VODKA build gets the command and `LARP_*` environment its own launcher would give it
    // (`vodka::plan`), instead of VIper's LarpCity defaults.
    let vodka_plan: Option<vodka::Plan> = runtime_exe_path
        .as_deref()
        .filter(|p| {
            vodka_rt
                || (matches!(chosen_runtime, ChosenRuntime::Custom { .. }) && vodka::is_vodka_runtime(p))
        })
        .and_then(|p| p.parent())
        .filter(|d| !d.as_os_str().is_empty())
        .map(vodka::plan_for);
    if let Some(ref vp) = vodka_plan {
        match vp.config_file {
            Some(ref f) => println!("runtime kind   VODKA, with its launcher's settings ({})", f.display()),
            None => println!("runtime kind   VODKA, with its launcher's defaults (no launcher-config.json)"),
        }
    }
    // Leila gets the `play` command and `LEILA_*` folders its launcher would give it
    // (`leila::plan`); a custom command naming it gets the folders.
    let leila_plan: Option<leila::Plan> = runtime_exe_path
        .as_deref()
        .filter(|p| {
            vodka_plan.is_none()
                && (leila_rt
                    || (matches!(chosen_runtime, ChosenRuntime::Custom { .. }) && leila::is_leila_runtime(p)))
        })
        .map(leila::plan_for);
    if let Some(ref lp) = leila_plan {
        match lp.config_file {
            Some(ref f) => println!("runtime kind   Leila, with its launcher's settings ({})", f.display()),
            None => println!("runtime kind   Leila, with its launcher's defaults (no config.json)"),
        }
    }
    let is_clancy = vodka_plan.is_none()
        && leila_plan.is_none()
        && (clancy_rt
            || (matches!(chosen_runtime, ChosenRuntime::Custom { .. })
                && runtime_exe_path.as_deref().is_some_and(is_clancy_runtime)));
    let clancy_data_dir: Option<PathBuf> = if is_clancy {
        runtime_exe_path
            .as_deref()
            .and_then(|p| p.parent())
            .filter(|d| !d.as_os_str().is_empty())
            .and_then(|rt_dir| {
                let root = if rt_dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin")) {
                    rt_dir.parent().unwrap_or(rt_dir)
                } else {
                    rt_dir
                };
                (root.join("Clancy Launcher.exe").is_file()
                    || root.join("data").is_dir()
                    || root.join("cache").is_dir())
                .then(|| root.join("data"))
            })
    } else {
        None
    };
    let is_larp_runtime = vodka_plan.is_none()
        && leila_plan.is_none()
        && !is_clancy
        && runtime_exe_path.as_deref().is_some_and(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("larp"))
        });
    let larp_options = if is_larp_runtime {
        runtime_exe_path
            .as_deref()
            .and_then(|p| p.parent())
            .filter(|d| !d.as_os_str().is_empty())
            .map(|rt_dir| {
                let larp_root = rt_dir.parent().unwrap_or(rt_dir);
                read_larp_options_ini(&larp_root.join("options.ini"))
            })
            .unwrap_or_default()
    } else {
        LarpOptions::default()
    };
    let larp_stream_budget_arg = larp_options
        .stream_budget
        .as_deref()
        .filter(|_| !has_cli_flag(&custom_args, "--stream-budget"));
    if let Some(budget) = larp_stream_budget_arg {
        println!("larp options   --stream-budget {budget} (from options.ini)");
    }
    // A runtime VIper has no way into (no mods folder it reads, no XInput it imports): say so,
    // instead of a game that silently starts without mods. Also ensure any newly-resolved or
    // freshly-downloaded runtime exe (e.g. a wrapper target) got the loader pass.
    if !no_mods {
        if let Some(rt) = runtime_exe_path.as_deref() {
            if rt.is_file() && !extra_loader_exes.iter().any(|p| p == rt) {
                match viper_patch::loader::install_everything_with(&program_dir, &[rt.to_path_buf()], true) {
                    Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
                    Err(e) => eprintln!("VIper: install pass for {}: {e}", rt.display()),
                }
            }
            let is_custom = matches!(chosen_runtime, ChosenRuntime::Custom { .. });
            if !(is_custom && is_shell_or_script_wrapper(rt)) {
                let known = std::fs::read(rt).ok().and_then(|b| viper_patch::loader::classify(&b)).is_some();
                if !known {
                    let name = viper_patch::loader::display_name(&rt.to_string_lossy());
                    let text = tr!("native.loader.noRoute", runtime = name);
                    println!("loader         {text} ({})", rt.display());
                    r.notice(&text);
                }
            }
        }
    }
    let mut cmd = match &chosen_runtime {
        ChosenRuntime::Victory(_) | ChosenRuntime::Managed { .. } => {
            let bin = launch_victory
                .as_deref()
                .ok_or_else(|| "running the game needs Windows; the patched file is ready".to_owned())?;
            let uses_console_series_s = clancy_rt
                || matches!(
                    active_managed,
                    Some(
                        runtime::ManagedRuntime::ReVictory
                            | runtime::ManagedRuntime::Larp
                            | runtime::ManagedRuntime::LarpAmd
                    )
                )
                || bin
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("larp"));
            let add_console_series_s =
                uses_console_series_s && perf_mode && !has_cli_flag(&custom_args, "--console");
            // Flags after `play`: Leila's launcher's, else VIper's performance mode.
            let play_flags: Vec<String> = match &leila_plan {
                Some(lp) => leila::play_flags(&lp.play_args, perf_mode, &custom_args),
                None if perf_mode => vec!["--series-s".into(), "--fps".into(), "30".into()],
                None => Vec::new(),
            };
            // Flags after `run <game> --execute`, and the title's own arguments after them.
            let (run_flags, title_args) = match &vodka_plan {
                Some(vp) => (
                    vodka_run_flags(&vp.run_flags, perf_mode, &custom_args),
                    vodka_title_args(&vp.title_args, game_args.is_empty(), &custom_args),
                ),
                None => {
                    let mut flags: Vec<String> = Vec::new();
                    if add_console_series_s {
                        flags.extend(["--console".into(), "series-s".into()]);
                    }
                    if let Some(budget) = larp_stream_budget_arg {
                        flags.extend(["--stream-budget".into(), budget.to_owned()]);
                    }
                    (flags, Vec::new())
                }
            };
            #[cfg(windows)]
            let c = if show_console {
                use std::os::windows::process::CommandExt;
                let mut inner = format!("\"{}\" ", bin.display());
                if use_victory_play {
                    let perf_flags: String = play_flags.iter().map(|f| format!("{f} ")).collect();
                    println!("runtime        {} play {}{} (console)", bin.display(), perf_flags, exe.display());
                    inner.push_str("play");
                    append_shell_args(&mut inner, &play_flags);
                    inner.push_str(&format!(" \"{}\"", exe.display()));
                } else {
                    let flags: String = run_flags.iter().map(|f| format!(" {f}")).collect();
                    println!(
                        "runtime        {} run {} --execute{} (console)",
                        bin.display(),
                        exe.display(),
                        flags,
                    );
                    inner.push_str(&format!("run \"{}\" --execute{flags}", exe.display()));
                    let title_os: Vec<OsString> = title_args.iter().map(OsString::from).collect();
                    for a in game_args.iter().copied().chain(title_os.iter()) {
                        let s = a.to_string_lossy();
                        if s.contains(' ') || s.contains('\t') {
                            inner.push_str(&format!(" \"{s}\""));
                        } else {
                            inner.push_str(&format!(" {s}"));
                        }
                    }
                }
                append_shell_args(&mut inner, &custom_args);
                let wrapped = format!(
                    "\"title VIper Console & {inner} >CON 2>&1 & echo. >CON & echo [VIper] Game exited. Press any key to close... >CON & pause >nul <CON\""
                );
                let mut c = std::process::Command::new("cmd");
                c.arg("/C").raw_arg(&wrapped);
                c.creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE
                c
            } else {
                use std::os::windows::process::CommandExt;
                let mut c = std::process::Command::new(bin);
                if use_victory_play {
                    println!("runtime        {} play {} {}", bin.display(), play_flags.join(" "), exe.display());
                    c.arg("play");
                    c.args(&play_flags);
                    c.arg(&exe);
                    c.args(&custom_args);
                    c.stdin(std::process::Stdio::null());
                } else {
                    c.arg("run").arg(&exe).arg("--execute");
                    c.args(&run_flags);
                    c.args(&game_args);
                    c.args(&title_args);
                    c.args(&custom_args);
                }
                c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                c
            };
            #[cfg(not(windows))]
            let c = {
                let _ = show_console;
                let mut c = std::process::Command::new(bin);
                if use_victory_play {
                    println!("runtime        {} play {} {}", bin.display(), play_flags.join(" "), exe.display());
                    c.arg("play");
                    c.args(&play_flags);
                    c.arg(&exe);
                    c.args(&custom_args);
                    c.stdin(std::process::Stdio::null());
                } else {
                    c.arg("run").arg(&exe).arg("--execute");
                    c.args(&run_flags);
                    c.args(&game_args);
                    c.args(&title_args);
                    c.args(&custom_args);
                }
                c
            };
            c
        }
        ChosenRuntime::Custom { command, .. } => {
            // A command that is only the runtime's program starts the way that runtime's own
            // launcher starts it (VODKA and LARP: `run <game> --execute ...`; Leila, VIctory,
            // Darner: `play ... <game>`); a command with `{exe}` or arguments of its own is the
            // player's, used as written.
            let start = match (&vodka_plan, &leila_plan) {
                (Some(vp), _) => CustomStart::Run {
                    flags: vodka_run_flags(&vp.run_flags, perf_mode, &custom_args),
                    title: vodka_title_args(&vp.title_args, true, &custom_args),
                },
                (_, Some(lp)) => CustomStart::Play {
                    flags: leila::play_flags(&lp.play_args, perf_mode, &custom_args),
                },
                _ => runtime_exe_path
                    .as_deref()
                    .and_then(|p| std::fs::read(p).ok())
                    .and_then(|b| viper_patch::loader::classify(&b))
                    .map_or(CustomStart::Append, |k| match k {
                        viper_patch::loader::Kind::Larp
                        | viper_patch::loader::Kind::Clancy
                        | viper_patch::loader::Kind::Proxy
                        | viper_patch::loader::Kind::Vodka => {
                            let mut flags = Vec::new();
                            if k == viper_patch::loader::Kind::Clancy
                                && perf_mode
                                && !has_cli_flag(&custom_args, "--console")
                            {
                                flags.extend(["--console".into(), "series-s".into()]);
                            }
                            CustomStart::Run { flags, title: Vec::new() }
                        }
                        viper_patch::loader::Kind::Victory | viper_patch::loader::Kind::Darner => {
                            CustomStart::Play { flags: Vec::new() }
                        }
                    }),
            };
            let mut expanded = custom_command_line(command, &exe.to_string_lossy(), &start);
            println!("runtime        {expanded}");
            append_shell_args(&mut expanded, &custom_args);
            #[cfg(windows)]
            let c = {
                use std::os::windows::process::CommandExt;
                // Windows `cmd /C` strips the first and last `"` whenever there are >2 quotes in
                // the command line (e.g. `"C:\Grand Theft Auto VI\...\larp.exe" ... "C:\...\exe"`),
                // so wrap in an outer pair of quotes whenever `expanded` already contains quotes.
                let wrapped = if expanded.contains('"') {
                    format!("\"{expanded}\"")
                } else {
                    expanded.clone()
                };
                let mut c = std::process::Command::new("cmd");
                c.arg("/C").raw_arg(&wrapped);
                c
            };
            #[cfg(not(windows))]
            let c = {
                let mut c = std::process::Command::new("sh");
                c.arg("-c").arg(&expanded);
                c
            };
            c
        }
    };
    cmd.current_dir(&game_dir);
    // VIctory's step-by-step messages fill gigabytes over a session: warnings and errors only,
    // unless the player asks for more (VICTORY_LOG=info).
    if std::env::var_os("VICTORY_LOG").is_none() && std::env::var_os("RUST_LOG").is_none() {
        cmd.env("VICTORY_LOG", "warn");
    }
    // Darner, VIctory, and LARP honor *_ALLOW_MODDED=1 for 1440p and upscaler patches alongside
    // RETAIL_BUILD patching.
    cmd.env("DARNER_ALLOW_MODDED", "1");
    cmd.env("VICTORY_ALLOW_MODDED", "1");
    cmd.env("LARP_ALLOW_MODDED", "1");
    // Darner loads its mods folder (VIper's stub) only with DARNER_MODS=1; without mods, the stub
    // and the proxy stay out (VIPER_OFF).
    cmd.env("DARNER_MODS", "1");
    // The core sees this game was started here: no launcher beside it, no hold until Play.
    cmd.env("VIPER_FROM_LAUNCHER", "1");
    if no_mods {
        cmd.env("VIPER_OFF", "1");
    }
    if let Some(ref profile_dir) = foxhound_profile_dir {
        cmd.env("VICTORY_TITLE_PROFILE_DIR", profile_dir);
    }
    #[cfg(windows)]
    {
        let eff_jobs = if configured_preload_jobs > 0 {
            Some(configured_preload_jobs)
        } else if perf_mode {
            Some(system::performance_profile().3)
        } else {
            None
        };
        if let Some(jobs) = eff_jobs {
            println!("preload jobs   VICTORY_PRELOAD_JOBS={jobs}");
            cmd.env("VICTORY_PRELOAD_JOBS", jobs.to_string());
        }
    }
    #[cfg(not(windows))]
    {
        if configured_preload_jobs > 0 {
            cmd.env("VICTORY_PRELOAD_JOBS", configured_preload_jobs.to_string());
        }
    }
    match &chosen_runtime {
        ChosenRuntime::Managed {
            runtime: runtime::ManagedRuntime::ReVictory,
            ..
        } => {
            runtime::apply_revictory_defaults(&mut cmd, perf_mode);
        }
        ChosenRuntime::Managed {
            runtime: runtime::ManagedRuntime::Larp | runtime::ManagedRuntime::LarpAmd,
            ..
        } => {
            if perf_mode && std::env::var_os("LARP_FRAME_RATE").is_none() {
                cmd.env("LARP_FRAME_RATE", "30");
            }
        }
        ChosenRuntime::Managed {
            runtime: runtime::ManagedRuntime::Darner | runtime::ManagedRuntime::VictoryNvidia,
            ..
        } if !use_victory_play => {
            #[cfg(windows)]
            tuned::apply(&mut cmd, &program_dir, &exe, Some(&program_dir));
            if perf_mode {
                cmd.env("VICTORY_FPS", "30");
                cmd.env("VICTORY_CONSOLE", "series_s");
            }
        }
        ChosenRuntime::Victory(rt) if !use_victory_play => {
            if is_clancy {
                if perf_mode && std::env::var_os("CLANCY_FRAME_RATE").is_none() {
                    cmd.env("CLANCY_FRAME_RATE", "30");
                }
            } else if vodka_plan.is_some()
                || leila_plan.is_some()
                || rt
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("larp"))
            {
                if perf_mode && std::env::var_os("LARP_FRAME_RATE").is_none() {
                    cmd.env("LARP_FRAME_RATE", "30");
                }
            } else {
                #[cfg(windows)]
                if foxhound_profile_dir.is_none() {
                    tuned::apply(&mut cmd, &program_dir, &exe, rt.parent());
                }
                if perf_mode {
                    cmd.env("VICTORY_FPS", "30");
                    cmd.env("VICTORY_CONSOLE", "series_s");
                }
            }
        }
        _ => {}
    }
    // Auto-populate LARP/CNF env vars (LARP_DLSS_PATH, LARP_FSR_PATH, LARP_SHADER_REPLACE,
    // LARP_CACHE_DIR, LARP_DATA_DIR, plus DLSS_PATH/DLSSG_PATH/FSR_PATH) when launching a managed
    // or custom LARP runtime (`larp.exe`) whose directory contains sibling `dlss`, `dlssg`, `fsr`,
    // or `shader-replace` folders, unless the user already set them in the environment.
    if let Some(ref rt_exe) = runtime_exe_path {
        let is_larp = is_larp_runtime;
        if let Some(rt_dir) = rt_exe.parent().filter(|d| !d.as_os_str().is_empty()) {
            // Ensure sibling DLLs next to the original runtime (e.g. `LARP\bin\*.dll`) remain
            // discoverable when launching a cached patched copy from a `.viper-rt-*` subfolder.
            if let Some(cur_path) = std::env::var_os("PATH") {
                let mut paths: Vec<PathBuf> = vec![rt_dir.to_path_buf()];
                paths.extend(std::env::split_paths(&cur_path));
                if let Ok(joined) = std::env::join_paths(paths) {
                    cmd.env("PATH", joined);
                }
            }
            let dlss_dir = rt_dir.join("dlss");
            let fsr_dir = rt_dir.join("fsr");
            let dlssg_dir = rt_dir.join("dlssg");
            let shader_replace_dir = rt_dir.join("shader-replace");
            for (env_key, candidate) in [
                ("DLSS_PATH", &dlss_dir),
                ("DLSSG_PATH", if dlssg_dir.is_dir() { &dlssg_dir } else { &dlss_dir }),
                ("FSR_PATH", &fsr_dir),
                ("LARP_DLSS_PATH", &dlss_dir),
                ("LARP_FSR_PATH", &fsr_dir),
                ("LARP_SHADER_REPLACE", &shader_replace_dir),
            ] {
                if std::env::var_os(env_key).is_none() && candidate.is_dir() {
                    cmd.env(env_key, candidate);
                }
            }
            if is_clancy {
                if perf_mode && std::env::var_os("CLANCY_FRAME_RATE").is_none() {
                    cmd.env("CLANCY_FRAME_RATE", "30");
                }
                if std::env::var_os("CLANCY_GAME_DIR").is_none() && !game_dir.as_os_str().is_empty() {
                    cmd.env("CLANCY_GAME_DIR", &game_dir);
                }
                let xess_dir = rt_dir.join("xess");
                let streamline_dir = rt_dir.join("streamline");
                for (env_key, candidate) in [
                    ("CLANCY_DLSS_PATH", &dlss_dir),
                    ("CLANCY_FSR_PATH", &fsr_dir),
                    ("CLANCY_XESS_PATH", &xess_dir),
                    ("CLANCY_STREAMLINE_DIR", &streamline_dir),
                ] {
                    if std::env::var_os(env_key).is_none() && candidate.is_dir() {
                        cmd.env(env_key, candidate);
                    }
                }
                if std::env::var_os("CLANCY_SDL_PATH").is_none() {
                    let sdl_sub = rt_dir.join("sdl");
                    if sdl_sub.join("SDL3.dll").is_file() {
                        cmd.env("CLANCY_SDL_PATH", &sdl_sub);
                    } else if rt_dir.join("SDL3.dll").is_file() {
                        cmd.env("CLANCY_SDL_PATH", rt_dir);
                    }
                }
                if let Some(ref data_dir) = clancy_data_dir {
                    if let Some(root) = data_dir.parent() {
                        if std::env::var_os("CLANCY_CACHE_DIR").is_none() {
                            let dir = root.join("cache");
                            let _ = std::fs::create_dir_all(&dir);
                            cmd.env("CLANCY_CACHE_DIR", &dir);
                        }
                    }
                    if std::env::var_os("CLANCY_DATA_DIR").is_none() {
                        let _ = std::fs::create_dir_all(data_dir);
                        cmd.env("CLANCY_DATA_DIR", data_dir);
                    }
                }
            }
            if is_larp {
                if std::env::var_os("LARP_SDL_PATH").is_none() && rt_dir.join("SDL3.dll").is_file() {
                    cmd.env("LARP_SDL_PATH", rt_dir);
                }
                if std::env::var_os("LARP_DS_TRIGGERS").is_none() {
                    cmd.env("LARP_DS_TRIGGERS", "1");
                }
                if std::env::var_os("LARP_PROMPTS").is_none() {
                    cmd.env("LARP_PROMPTS", "auto");
                }
                if !perf_mode && std::env::var_os("LARP_FRAME_RATE").is_none() {
                    if let Some(ref fps) = larp_options.frame_rate {
                        cmd.env("LARP_FRAME_RATE", fps);
                    }
                }
                // LARP's bin/launch.ps1 puts cache/ and data/ under the parent of bin/.
                let larp_root = rt_dir.parent().unwrap_or(rt_dir);
                if std::env::var_os("LARP_CACHE_DIR").is_none() {
                    let dir = larp_root.join("cache");
                    let _ = std::fs::create_dir_all(&dir);
                    cmd.env("LARP_CACHE_DIR", &dir);
                }
                if !share_saves && std::env::var_os("LARP_DATA_DIR").is_none() {
                    let dir = larp_root.join("data");
                    let _ = std::fs::create_dir_all(&dir);
                    cmd.env("LARP_DATA_DIR", &dir);
                }
            }
        }
    }
    // VODKA: its launcher's `LARP_*` set, over the generic folder guesses above (an outer value,
    // like the launcher's own pass-through, and custom env below still win).
    if let Some(ref vp) = vodka_plan {
        for (key, value) in &vp.env {
            if std::env::var_os(key).is_none() {
                cmd.env(key, value);
            }
        }
    }
    // Leila: its launcher's `LEILA_*` folders (an outer value and custom env below still win).
    if let Some(ref lp) = leila_plan {
        for (key, value) in &lp.env {
            if std::env::var_os(key).is_none() {
                cmd.env(key, value);
            }
        }
    }
    // Unified saves across all runtimes: point VIctory, Darner, and LARP at one shared folder
    // unless the user disabled sharing or explicitly set an override in env / Custom Runtime Settings.
    if share_saves {
        if let Some(shared) = saves::shared_saves_dir() {
            // Every other place saves can be, into VIper's folder (never VODKA's, Leila's, or
            // Clancy's own, nor the folders the run starting now uses).
            let own: Vec<PathBuf> = vodka_plan
                .as_ref()
                .and_then(|vp| vp.data_dir.clone())
                .into_iter()
                .chain(leila_plan.as_ref().and_then(|lp| lp.data_dir.clone()))
                .chain(clancy_data_dir.clone())
                .collect();
            saves::import_all(&program_dir, &own);
            let _ = std::fs::create_dir_all(&shared);
            println!("saves          shared ({})", shared.display());
            if let Some(ref vp) = vodka_plan {
                // VODKA keeps saves and its own `<title>\settings.ini` in one folder: VIper's
                // shared one holds LarpCity's settings, which VODKA must not run with.
                println!(
                    "saves          VODKA keeps its own ({})",
                    vp.data_dir
                        .as_deref()
                        .map(|d| d.display().to_string())
                        .unwrap_or_else(|| "the runtime's default folder".into())
                );
            }
            if let Some(ref lp) = leila_plan {
                // Leila reads `LEILA_DATA_DIR` only, and keeps its own settings.ini there.
                println!(
                    "saves          Leila keeps its own ({})",
                    lp.data_dir
                        .as_deref()
                        .map(|d| d.display().to_string())
                        .unwrap_or_else(|| "the runtime's default folder".into())
                );
            }
            if is_clancy {
                println!(
                    "saves          Clancy keeps its own ({})",
                    clancy_data_dir
                        .as_deref()
                        .map(|d| d.display().to_string())
                        .unwrap_or_else(|| "the runtime's default folder".into())
                );
            }
            for env_key in ["VICTORY_DATA_DIR", "DARNER_DATA_DIR", "LARP_DATA_DIR"] {
                if env_key == "LARP_DATA_DIR" && vodka_plan.is_some() {
                    continue;
                }
                let in_custom = custom_env_pairs
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case(env_key));
                if std::env::var_os(env_key).is_none() && !in_custom {
                    cmd.env(env_key, &shared);
                }
            }
        }
    }
    // If a mod (such as a Player Drop) shipped companion `mp-ui/mp-ui.exe` under the VIper mods
    // folder and the game folder does not have its own `mp-ui/mp-ui.exe`, expose it via
    // `MP_UI_EXE` unless already set in the environment or Custom Runtime Settings.
    if !no_mods
        && std::env::var_os("MP_UI_EXE").is_none()
        && !custom_env_pairs.iter().any(|(k, _)| k.eq_ignore_ascii_case("MP_UI_EXE"))
    {
        if let Some(mp_ui) = resolve_mp_ui_exe(&game_dir, &viper_home) {
            println!("mp-ui          MP_UI_EXE={}", mp_ui.display());
            cmd.env("MP_UI_EXE", &mp_ui);
        }
    }
    if offline_mode {
        cmd.env("VIPER_OFFLINE", "1");
    }
    // Apply user-configured custom CLI args (logged here) and environment variables last so
    // user overrides always win over launcher defaults.
    if !custom_args.is_empty() {
        println!("custom args    {}", custom_args.join(" "));
    }
    for (k, v) in &custom_env_pairs {
        println!("custom env     {k}={v}");
        cmd.env(k, v);
    }
    #[cfg(windows)]
    ui::stop_live_surface();
    let launch_runtime_dir = std::path::Path::new(cmd.get_program())
        .parent()
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty());
    let mut companion_link = if no_mods {
        CompanionLinkGuard::none()
    } else {
        start_companion_mp_link(&viper_home, &game_dir, &program_dir)
    };
    let mut child = cmd.spawn().map_err(|e| match &chosen_runtime {
        ChosenRuntime::Victory(rt) => tr!("native.launch.cannotStartRuntime", path = rt.display(), error = e),
        ChosenRuntime::Custom { name, .. } => tr!("native.launch.cannotStartCustomRuntime", name = name, error = e),
        ChosenRuntime::Managed { runtime, .. } => {
            tr!("native.launch.cannotStartManaged", runtime = runtime.display_name(), error = e)
        }
    })?;
    r.started(child.id());
    let viper_home = viper_patch::loader::home().unwrap_or_else(|| program_dir.clone());
    let surface = surface_host::SurfaceSupervisor::start(
        game_dir.clone(),
        program_dir.clone(),
        viper_home,
        launch_runtime_dir,
        offline_mode,
    );
    let rt_label = match &chosen_runtime {
        ChosenRuntime::Managed { runtime, .. } => runtime.display_name().to_string(),
        ChosenRuntime::Custom { name, .. } => format!("custom:{name}"),
        ChosenRuntime::Victory(p) => p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "victory".into()),
    };
    install_funnel::send("game_start", &rt_label, if no_mods { "no mods" } else { "" });
    let upload_logs_enabled = !offline_mode && viper_patch::update::upload_logs(&program_dir);
    let mut beta_log_guard = beta_logs::PeriodicBetaLogs::start(
        program_dir.clone(),
        game_dir.clone(),
        rt_label.clone(),
        Some(child.id()),
        upload_logs_enabled,
    );
    #[cfg(windows)]
    let watch = system::TreeWatch::start(child.id());
    let status = child.wait().map_err(|e| tr!("native.launch.lostGameProcess", error = e))?;
    // All 32 bits of the Windows process status.
    let exit_code = status.code().unwrap_or(1);
    #[cfg(windows)]
    let (final_pid, exit_code) = follow_restarts(child.id(), watch.stop(), exit_code);
    #[cfg(not(windows))]
    let final_pid = child.id();
    surface.stop();
    companion_link.stop();
    beta_log_guard.stop();
    if beta_log_guard.is_enabled() {
        let sid = beta_log_guard.effective_session_id(Some(final_pid));
        if let Some(log_id) = beta_logs::upload_session_logs_for_session(
            &program_dir,
            &game_dir,
            &rt_label,
            Some(exit_code),
            Some(&sid),
        ) {
            println!("beta logs uploaded: {log_id} (24h retention)");
        }
    }
    Ok(exit_code)
}

/// A runtime can end its process and start the game again in a new one (LARP and its forks do on
/// the title's `XLaunchNewGame`: the new `larp run` waits for the old one to end). The game is
/// then still running although the process VIper started has ended: wait for the new process
/// (and for any restart of that one) and return the final PID and exit code of the last. Without
/// this VIper took the restart for the game's end.
#[cfg(windows)]
fn follow_restarts(first: u32, mut tree: system::Tree, first_code: i32) -> (u32, i32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    };
    let (mut pid, mut code) = (first, first_code);
    for _ in 0..8 {
        let Some(next) = tree.refresh(&system::processes()).into_iter().find(|p| system::is_game_process(&p.name)) else {
            return (pid, code);
        };
        println!(
            "{} the runtime (pid {pid}) ended with {:#x} and left {} (pid {}) running: the game restarted itself; waiting for it",
            system::utc_now_text(),
            code as u32,
            next.name,
            next.pid
        );
        // SAFETY: a handle to wait on and read the exit code of, closed below.
        let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, next.pid) };
        if h.is_null() {
            return (pid, code);
        }
        let mut c = 0u32;
        unsafe {
            WaitForSingleObject(h, INFINITE);
            GetExitCodeProcess(h, &mut c);
            CloseHandle(h);
        }
        println!("{} {} (pid {}) ended with {c:#x}", system::utc_now_text(), next.name, next.pid);
        (pid, code) = (next.pid, c as i32);
    }
    (pid, code)
}

/// Parsed values from LARP's `options.ini` (`frame_rate` and `stream_budget`), matching
/// `Larp/bin/launch.ps1`.
#[derive(Debug, Default, PartialEq, Eq)]
struct LarpOptions {
    frame_rate: Option<String>,
    stream_budget: Option<String>,
}

fn read_larp_options_ini(path: &std::path::Path) -> LarpOptions {
    let Ok(text) = std::fs::read_to_string(path) else {
        return LarpOptions::default();
    };
    parse_larp_options_ini(&text)
}

fn parse_larp_options_ini(text: &str) -> LarpOptions {
    let mut out = LarpOptions::default();
    for raw in text.lines() {
        let stripped = raw.split([';', '#']).next().unwrap_or("").trim();
        let Some((k, v)) = stripped.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().to_ascii_lowercase();
        match key.as_str() {
            "frame_rate" => {
                if matches!(val.as_str(), "30" | "40" | "60") {
                    out.frame_rate = Some(val);
                }
            }
            "stream_budget" => {
                if val != "default"
                    && !val.is_empty()
                    && val.len() <= 7
                    && val.bytes().all(|b| b.is_ascii_digit())
                    && !val.starts_with('0')
                {
                    out.stream_budget = Some(val);
                }
            }
            _ => {}
        }
    }
    out
}

/// Returns `true` when `args` already contains `flag` (as a separate token or `flag=...`).
fn has_cli_flag(args: &[String], flag: &str) -> bool {
    let prefix = format!("{flag}=");
    args.iter()
        .any(|a| a.eq_ignore_ascii_case(flag) || a.to_ascii_lowercase().starts_with(&prefix))
}

/// Appends extra CLI arguments to a shell command line (`cmd /C` or `sh -c`), quoting tokens that
/// contain whitespace or quotes.
/// The line LARP's family writes when the player closes the game's window; it then exits with 1.
const WINDOW_CLOSED_LINE: &str = "game window handle is no longer valid";

/// Whether exit `code`, with `log` (the runtime's output, in the launcher log) ending as it does,
/// is the player closing the game rather than a crash.
fn closed_by_player(code: i32, log: &str) -> bool {
    code == 1 && log.contains(WINDOW_CLOSED_LINE)
}

/// The last 64 KB of the launcher log (the runtime's output goes there).
fn log_tail(log: &std::path::Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(log) else { return String::new() };
    let len = f.metadata().map_or(0, |m| m.len());
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(64 * 1024)));
    let mut b = Vec::new();
    let _ = f.read_to_end(&mut b);
    String::from_utf8_lossy(&b).into_owned()
}

/// The runtime a picked launcher program starts (e.g. VODKA's `vodka-launcher.exe` -> `vodka.exe`,
/// Clancy's `Clancy Launcher.exe` -> `bin\clancy.exe`): the launcher has no command to run a title
/// from VIper (`play` is VIctory's and Darner's), the runtime does (`run <game> --execute`).
fn runtime_not_launcher(rt: PathBuf) -> PathBuf {
    match viper_patch::loader::runtime_beside_launcher(&rt) {
        Some(r) => {
            println!("runtime        {} is a launcher: running {} instead", rt.display(), r.display());
            r
        }
        None => rt,
    }
}

/// Whether `exe` is Clancy (`clancy.exe` / `Clancy Launcher.exe`, or a binary carrying Clancy's
/// mods loader markers).
fn is_clancy_runtime(exe: &std::path::Path) -> bool {
    if exe
        .file_name()
        .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().contains("clancy"))
    {
        return true;
    }
    std::fs::read(exe)
        .ok()
        .and_then(|b| viper_patch::loader::classify(&b))
        == Some(viper_patch::loader::Kind::Clancy)
}

/// A custom command that is only a launcher program (see [`runtime_not_launcher`]) names its
/// runtime instead; any other command stays as written.
fn custom_not_launcher(command: &str) -> String {
    let t = command.trim();
    let program = t.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(t);
    if program.contains('"') || program.contains("{exe}") {
        return command.to_string();
    }
    match viper_patch::loader::runtime_beside_launcher(std::path::Path::new(program)) {
        Some(r) => format!("\"{}\"", r.display()),
        None => command.to_string(),
    }
}

/// How a custom runtime whose command is only its program is started (see [`custom_command_line`]).
#[derive(Debug, Clone, PartialEq)]
enum CustomStart {
    /// `<command> "<game>"` (a runtime VIper doesn't know).
    Append,
    /// `<command> run "<game>" --execute <flags> <title args>` (VODKA, LARP, ReVIctory).
    Run { flags: Vec<String>, title: Vec<String> },
    /// `<command> play <flags> "<game>"` (Leila, VIctory, Darner).
    Play { flags: Vec<String> },
}

/// The command line of a custom runtime for the game `exe`: `{exe}` in the command is replaced by
/// it (the player wrote the whole line); a command that is only the runtime's program (a path,
/// quoted or not, nothing after it) gets the subcommand its kind needs (`start`); any other
/// command gets the game appended, as before.
fn custom_command_line(command: &str, exe: &str, start: &CustomStart) -> String {
    if command.contains("{exe}") {
        return command.replace("{exe}", exe);
    }
    let t = command.trim();
    let bare = match t.strip_prefix('"') {
        Some(rest) => rest.find('"').is_some_and(|i| rest[i + 1..].trim().is_empty()),
        None => !t.contains(char::is_whitespace) || t.to_ascii_lowercase().ends_with(".exe"),
    };
    let quoted = |v: &[String]| {
        let mut s = String::new();
        append_shell_args(&mut s, v);
        s
    };
    // The program, quoted when its unquoted path has spaces (arguments follow it now).
    let prog = if bare && !t.starts_with('"') && t.contains(char::is_whitespace) { format!("\"{t}\"") } else { t.to_string() };
    match start {
        CustomStart::Run { flags, title } if bare => {
            format!("{prog} run \"{exe}\" --execute{}{}", quoted(flags), quoted(title))
        }
        CustomStart::Play { flags } if bare => format!("{prog} play{} \"{exe}\"", quoted(flags)),
        _ => format!("{t} \"{exe}\""),
    }
}

fn append_shell_args(buf: &mut String, args: &[String]) {
    for a in args {
        if a.is_empty() || a.chars().any(|c| c.is_whitespace() || c == '"') {
            let escaped = a.replace('"', "\\\"");
            buf.push_str(&format!(" \"{escaped}\""));
        } else {
            buf.push_str(&format!(" {a}"));
        }
    }
}

/// VODKA's `run` flags (`vodka::Plan::run_flags`), with VIper's performance mode (Series S) and the
/// player's own custom `--console` / budget flags taking precedence.
fn vodka_run_flags(flags: &[String], perf_mode: bool, custom_args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = flags.iter();
    while let (Some(flag), Some(value)) = (it.next(), it.next()) {
        if has_cli_flag(custom_args, flag) {
            continue;
        }
        let value = if flag == "--console" && perf_mode { "series-s" } else { value.as_str() };
        out.push(flag.clone());
        out.push(value.to_owned());
    }
    out
}

/// VODKA's title arguments (`-skipToIIS`), after `--` unless the game arguments already opened
/// them, and not twice when the player's custom arguments carry them.
fn vodka_title_args(title_args: &[String], game_args_empty: bool, custom_args: &[String]) -> Vec<String> {
    let args: Vec<String> = title_args
        .iter()
        .filter(|a| !custom_args.iter().any(|c| c.eq_ignore_ascii_case(a)))
        .cloned()
        .collect();
    if args.is_empty() || !game_args_empty || custom_args.iter().any(|c| c == "--") {
        return args;
    }
    std::iter::once("--".to_owned()).chain(args).collect()
}

/// Returns true when an external `victory.exe` supports the `play` subcommand (VIctory-NVIDIA's
/// player entry point, which loads `%LOCALAPPDATA%\victory\victory-settings.txt` and tuned defaults).
fn victory_supports_play(rt: &std::path::Path) -> bool {
    let mut c = std::process::Command::new(rt);
    c.arg("play")
        .arg("--help")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.status().is_ok_and(|s| s.success())
}

/// Resolves a runtime executable path passed on the CLI (`--runtime <path>`) or in settings
/// before `cmd.current_dir(&game_dir)` changes the working directory and before `vodka::plan_for`
/// reads `p.parent()`: relative paths are absolutized against the current working directory, and
/// bare names not present in cwd are looked up on `PATH`.
fn resolve_runtime_arg(raw: PathBuf) -> PathBuf {
    resolve_runtime_arg_in(raw, std::env::var_os("PATH").as_deref())
}

fn resolve_runtime_arg_in(raw: PathBuf, path_env: Option<&std::ffi::OsStr>) -> PathBuf {
    if raw.is_absolute() {
        return raw;
    }
    if raw.is_file() || raw.components().count() > 1 {
        return std::path::absolute(&raw).unwrap_or(raw);
    }
    if let Some(paths) = path_env {
        let needs_exe = cfg!(windows) && raw.extension().is_none();
        for dir in std::env::split_paths(paths) {
            let candidate = dir.join(&raw);
            if candidate.is_file() {
                return std::path::absolute(&candidate).unwrap_or(candidate);
            }
            if needs_exe {
                let mut with_ext = raw.as_os_str().to_os_string();
                with_ext.push(".exe");
                let candidate = dir.join(with_ext);
                if candidate.is_file() {
                    return std::path::absolute(&candidate).unwrap_or(candidate);
                }
            }
        }
    }
    raw
}

/// Whether the leading command token of a custom runtime is a shell or script host/file wrapper
/// (`cmd.exe /c play.cmd`, `powershell.exe -File ...`, `.bat`, `.cmd`, `.ps1`, etc.), rather than
/// the game runtime binary itself: VIper can't classify the wrapper binary, so flagging `noRoute`
/// on it produces false positives when the script starts a supported runtime like LARP or VODKA.
fn is_shell_or_script_wrapper(path: &std::path::Path) -> bool {
    let raw = path.to_string_lossy();
    let name = raw
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&raw)
        .to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "cmd"
            | "cmd.exe"
            | "powershell"
            | "powershell.exe"
            | "pwsh"
            | "pwsh.exe"
            | "wscript"
            | "wscript.exe"
            | "cscript"
            | "cscript.exe"
            | "wt"
            | "wt.exe"
            | "conhost"
            | "conhost.exe"
            | "sh"
            | "bash"
            | "bash.exe"
    ) {
        return true;
    }
    matches!(
        name.rsplit_once('.').map(|(_, ext)| ext),
        Some("bat" | "cmd" | "ps1" | "vbs" | "wsf" | "sh")
    )
}

/// Resolves a companion `mp-ui/mp-ui.exe` shipped under the VIper mods folder (or `<game>/mods`)
/// when `<game>/mp-ui/mp-ui.exe` is not already present. Returns `None` when the game folder
/// already has its own `mp-ui/mp-ui.exe` (so the mod's default path is left untouched).
fn resolve_mp_ui_exe(game_dir: &std::path::Path, viper_home: &std::path::Path) -> Option<PathBuf> {
    if game_dir.join("mp-ui").join("mp-ui.exe").is_file() {
        return None;
    }
    let home_candidate = viper_patch::mods::dir(viper_home).join("mp-ui").join("mp-ui.exe");
    if home_candidate.is_file() {
        return Some(home_candidate);
    }
    let game_mods_candidate = viper_patch::mods::dir(game_dir).join("mp-ui").join("mp-ui.exe");
    if game_mods_candidate.is_file() {
        return Some(game_mods_candidate);
    }
    None
}

/// Ordered directories searched for companion binaries (such as `mp-link.exe` / `mp-server.exe`)
/// installed alongside a mod or player drop.
fn companion_search_dirs(
    viper_home: &std::path::Path,
    game_dir: &std::path::Path,
    program_dir: &std::path::Path,
) -> Vec<PathBuf> {
    let home_mods = viper_patch::mods::dir(viper_home);
    let game_mods = viper_patch::mods::dir(game_dir);
    vec![
        home_mods.join("multiplayer"),
        home_mods,
        game_mods.join("multiplayer"),
        game_mods,
        program_dir.to_path_buf(),
    ]
}

/// Finds `name` (with `.exe` on Windows) in the first directory of `dirs` that contains it.
fn find_companion_binary(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    dirs.iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

/// Default loopback UDP port for the companion `mp-link` forwarder.
const MP_LINK_PORT: u16 = 7790;

/// Returns whether loopback UDP `127.0.0.1:<port>` is currently unbound.
fn mp_link_port_free(port: u16) -> bool {
    std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// RAII guard for a companion `mp-link` forwarder started alongside a game session.
pub(crate) struct CompanionLinkGuard(Option<std::process::Child>);

impl CompanionLinkGuard {
    pub(crate) fn none() -> Self {
        Self(None)
    }

    pub(crate) fn stop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for CompanionLinkGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts a companion `mp-link` forwarder on `127.0.0.1:7790` when installed alongside mods
/// (e.g. via a Player Drop). No-op when `mp-link` is not installed or something is already
/// listening on UDP `127.0.0.1:7790`.
pub(crate) fn start_companion_mp_link(
    viper_home: &std::path::Path,
    game_dir: &std::path::Path,
    program_dir: &std::path::Path,
) -> CompanionLinkGuard {
    let dirs = companion_search_dirs(viper_home, game_dir, program_dir);
    let Some(exe) = find_companion_binary(&dirs, "mp-link") else {
        return CompanionLinkGuard::none();
    };
    if !mp_link_port_free(MP_LINK_PORT) {
        println!(
            "mp-link        port 127.0.0.1:{MP_LINK_PORT} is already in use; assuming an existing forwarder or skipping {}",
            exe.display()
        );
        return CompanionLinkGuard::none();
    }
    let index_url = std::env::var("VIPER_MP_INDEX")
        .ok()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| account::SITE.to_string());
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["--listen", &format!("127.0.0.1:{MP_LINK_PORT}"), "--index", &index_url])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match cmd.spawn() {
        Ok(child) => {
            println!("mp-link        started {} (127.0.0.1:{MP_LINK_PORT})", exe.display());
            CompanionLinkGuard(Some(child))
        }
        Err(e) => {
            eprintln!("VIper: could not start {}: {e}", exe.display());
            CompanionLinkGuard::none()
        }
    }
}

/// `runtime = "<path>"` under `[viper]` in the game folder's viper.toml, if set.
fn runtime_setting(game_dir: &std::path::Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(game_dir.join("viper.toml")).ok()?;
    let (cfg, _) = viper_rt::config::Config::parse(&text);
    let v = cfg.get("viper.runtime")?.trim();
    (!v.is_empty()).then(|| {
        let p = PathBuf::from(v);
        let full = if p.is_absolute() { p } else { game_dir.join(p) };
        std::path::absolute(&full).unwrap_or(full)
    })
}

/// The update prompt ("Update VIper" / "Skip" / "Don't ask me again"), in the player's language.
fn ask_update(o: &viper_patch::update::Offer) -> viper_patch::update::Decision {
    let days = viper_patch::update::SNOOZE_DAYS;
    let body = if o.notes.is_empty() {
        tr!("native.update.promptBody", current = o.current, version = o.version)
    } else {
        tr!("native.update.promptBodyNotes", current = o.current, version = o.version, notes = o.notes)
    };
    viper_patch::prompt::ask_with(&viper_patch::prompt::Texts {
        title: tr!("native.update.promptTitle"),
        body,
        update: tr!("native.update.promptUpdate"),
        skip: tr!("native.update.promptSkip"),
        snooze: trn!("native.update.promptSnooze", days),
        update_now: tr!("native.update.promptUpdateNow"),
        snooze_question: trn!("native.update.promptSnoozeQuestion", days),
    })
}

/// Installs a newer signed release (and store mod updates) into the folder of this program.
/// When this program itself was replaced, runs the new one with the same arguments and returns
/// its exit code. A failed check is reported and the installed version runs, unless `must` (the
/// player pressed Update alone): then the failure is the result, so the launcher shows it instead
/// of closing as if the update had worked.
fn update(args: &[OsString], ask: bool, auto_play: bool, must: bool) -> Result<Option<i32>, String> {
    use viper_patch::update::{check_and_apply, check_and_apply_forced, Decision, Options, Outcome};
    // Capture the original exe path BEFORE `check_and_apply` renames it to `viper.previous.exe`.
    let exe = std::env::current_exe().map_err(|e| tr!("native.launch.cannotFindProgram", error = e))?;
    let dir = viper_patch::cli::program_dir();
    let opts = Options {
        ask: if ask { ask_update } else { |_| Decision::Update },
        ..Options::default()
    };
    let result = if ask {
        check_and_apply(&dir, &opts)
    } else {
        check_and_apply_forced(&dir, &opts)
    };
    match result {
        Ok(Outcome::Updated { version, restart: true }) => {
            println!("VIper {version} installed; starting it");
            // Release the single-instance mutex and spawn the new binary detached so this old
            // process exits immediately instead of staying alive and locking files.
            release_single_instance();
            let mut cmd = std::process::Command::new(&exe);
            cmd.args(args);
            cmd.env(viper_patch::update::NO_UPDATE_ENV, "1");
            if auto_play {
                cmd.env(AUTO_PLAY_ENV, "1");
            }
            cmd.spawn()
                .map_err(|e| tr!("native.update.cannotStartUpdated", error = e))?;
            Ok(Some(0))
        }
        Ok(Outcome::Updated { version, restart: false }) => {
            println!("VIper {version} installed");
            Ok(None)
        }
        Ok(Outcome::UpToDate | Outcome::Disabled | Outcome::Skipped) => Ok(None),
        Err(e) if must => Err(tr!("native.update.failed", error = e)),
        Err(e) => {
            eprintln!("VIper: no update installed: {e}");
            Ok(None)
        }
    }
}

/// The other installed version the player can switch to, if an update kept one: the line
/// offering it and the question asked first.
fn switch_offer() -> Option<(String, String)> {
    let exe = std::env::current_exe().ok()?;
    let (_, other) = viper_patch::update::previous_version(&exe)?;
    let this = env!("CARGO_PKG_VERSION");
    if other == this {
        return None;
    }
    Some(if viper_patch::signed::is_newer(this, &other) {
        (
            tr!("native.switch.goBackLink", this = this, other = other),
            tr!("native.switch.goBackConfirm", this = this, other = other),
        )
    } else {
        (
            tr!("native.switch.otherLink", other = other),
            tr!("native.switch.otherConfirm", this = this, other = other),
        )
    })
}

/// Switches to the other installed version (see `viper_patch::update::roll_back`) and runs it with
/// the same arguments, returning its exit code.
fn switch_version(args: &[OsString]) -> Result<i32, String> {
    let exe = std::env::current_exe().map_err(|e| tr!("native.launch.cannotFindProgram", error = e))?;
    let dir = viper_patch::cli::program_dir();
    let now = viper_patch::update::roll_back(&dir, &exe, env!("CARGO_PKG_VERSION"))?;
    println!("switched to VIper {now}; starting it");
    release_single_instance();
    std::process::Command::new(&exe)
        .args(args)
        // Just chosen: no update check on the way in.
        .env(viper_patch::update::NO_UPDATE_ENV, "1")
        .spawn()
        .map_err(|e| tr!("native.switch.cannotStart", version = now, error = e))?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vodka_flags_follow_its_launcher_with_viper_and_player_overrides() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let flags = s(&["--console", "series-x", "--stream-budget", "4096"]);
        assert_eq!(vodka_run_flags(&flags, false, &[]), flags);
        assert_eq!(
            vodka_run_flags(&flags, true, &[]),
            s(&["--console", "series-s", "--stream-budget", "4096"])
        );
        assert_eq!(
            vodka_run_flags(&flags, false, &s(&["--console", "series-x"])),
            s(&["--stream-budget", "4096"])
        );
        let title = s(&["-skipToIIS"]);
        assert_eq!(vodka_title_args(&title, true, &[]), s(&["--", "-skipToIIS"]));
        assert_eq!(vodka_title_args(&title, false, &[]), s(&["-skipToIIS"]));
        assert_eq!(vodka_title_args(&title, true, &s(&["--", "-skipToIIS"])), Vec::<String>::new());
        assert_eq!(vodka_title_args(&[], true, &[]), Vec::<String>::new());
    }

    #[test]
    fn parses_larp_options_ini() {
        let text = "\
; comment line
frame_rate = 30 ; inline comment
stream_budget = 2000 # 6GB card cap
";
        assert_eq!(
            parse_larp_options_ini(text),
            LarpOptions {
                frame_rate: Some("30".into()),
                stream_budget: Some("2000".into()),
            }
        );

        let default_text = "frame_rate = 60\nstream_budget = default\n";
        assert_eq!(
            parse_larp_options_ini(default_text),
            LarpOptions {
                frame_rate: Some("60".into()),
                stream_budget: None,
            }
        );
    }

    /// beta.6: a custom runtime "vodka" whose command is VODKA's program got only the game
    /// (`unrecognized subcommand`); it starts as VODKA's launcher starts it now, while a command
    /// with `{exe}` or its own arguments is used as written.
    #[test]
    fn custom_runtime_command_lines() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let game = r"C:\RAGE-Research\GTA6\game_scarlett_master.exe";
        let vodka = CustomStart::Run { flags: s(&["--console", "series-s"]), title: s(&["--", "-skipToIIS"]) };
        assert_eq!(
            custom_command_line(r#""C:\Games\Vodka 1\vodka.exe""#, game, &vodka),
            format!(r#""C:\Games\Vodka 1\vodka.exe" run "{game}" --execute --console series-s -- -skipToIIS"#)
        );
        assert_eq!(
            custom_command_line(r"C:\Vodka\vodka.exe", game, &vodka),
            format!(r#"C:\Vodka\vodka.exe run "{game}" --execute --console series-s -- -skipToIIS"#)
        );
        // The player's own line: the template, or arguments of its own.
        assert_eq!(
            custom_command_line(r#""C:\Vodka\vodka.exe" run {exe} --execute"#, game, &vodka),
            format!(r#""C:\Vodka\vodka.exe" run {game} --execute"#)
        );
        assert_eq!(
            custom_command_line(r#""C:\Vodka\vodka.exe" run"#, game, &vodka),
            format!(r#""C:\Vodka\vodka.exe" run "{game}""#)
        );
        // Leila / VIctory / Darner: play.
        let play = CustomStart::Play { flags: s(&["--series-s"]) };
        assert_eq!(custom_command_line(r"D:\Leila\Leila.exe", game, &play), format!(r#"D:\Leila\Leila.exe play --series-s "{game}""#));
        assert_eq!(
            custom_command_line(r"C:\Program Files\Vodka\vodka.exe", game, &CustomStart::Run { flags: vec![], title: vec![] }),
            format!(r#""C:\Program Files\Vodka\vodka.exe" run "{game}" --execute"#)
        );
        // A runtime VIper doesn't know: the game appended, as in 0.2.
        assert_eq!(custom_command_line(r"D:\x\other.exe", game, &CustomStart::Append), format!(r#"D:\x\other.exe "{game}""#));
    }

    /// VODKA / LARP exit 1 when the player closes the window ("game window handle is no longer
    /// valid"): closed, not a crash; exit 1 without that line, or another code with it, stays one.
    #[test]
    fn closing_the_window_is_not_a_crash() {
        let log = "…\nERROR larp_gpu::host: present: game window handle is no longer valid; exiting\n";
        assert!(closed_by_player(1, log));
        assert!(!closed_by_player(1, "ERROR something else\n"));
        assert!(!closed_by_player(0xC000_0005u32 as i32, log));
        let d = std::env::temp_dir().join(format!("viper-closed-{}", std::process::id()));
        std::fs::write(&d, format!("{}{log}", "x".repeat(100_000))).unwrap();
        assert!(closed_by_player(1, &log_tail(&d)), "found in the log's tail");
        std::fs::remove_file(&d).unwrap();
    }

    /// beta.7: `vodka-launcher.exe play <game>` (the launcher has no such command; VODKA's runtime
    /// is `vodka.exe run <game> --execute`). A picked launcher maps to the runtime beside it.
    #[test]
    fn vodka_launcher_maps_to_its_runtime() {
        let d = std::env::temp_dir().join(format!("viper-vodka-launcher-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (launcher, runtime) = (d.join("vodka-launcher.exe"), d.join("vodka.exe"));
        std::fs::write(&launcher, b"MZ").unwrap();
        assert_eq!(runtime_not_launcher(launcher.clone()), launcher, "no vodka.exe beside it: unchanged");
        std::fs::write(&runtime, b"MZ").unwrap();
        assert_eq!(runtime_not_launcher(launcher.clone()), runtime);
        let quoted = format!("\"{}\"", launcher.display());
        assert_eq!(custom_not_launcher(&quoted), format!("\"{}\"", runtime.display()));
        let own = format!("\"{}\" run {{exe}}", launcher.display());
        assert_eq!(custom_not_launcher(&own), own, "the player's own line stays");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn clancy_launcher_maps_to_bin_clancy_exe() {
        let d = std::env::temp_dir().join(format!("viper-clancy-launcher-{}", std::process::id()));
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let (launcher, runtime) = (d.join("Clancy Launcher.exe"), bin.join("clancy.exe"));
        std::fs::write(&launcher, b"MZ").unwrap();
        assert_eq!(runtime_not_launcher(launcher.clone()), launcher, "no clancy.exe yet: unchanged");
        std::fs::write(&runtime, b"MZ.. clancy::mods ..").unwrap();
        assert_eq!(runtime_not_launcher(launcher.clone()), runtime);
        assert!(is_clancy_runtime(&runtime));
        let quoted = format!("\"{}\"", launcher.display());
        assert_eq!(custom_not_launcher(&quoted), format!("\"{}\"", runtime.display()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn resolves_relative_and_path_runtime_args() {
        let d = std::env::temp_dir().join(format!("viper-rt-arg-{}", std::process::id()));
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let vodka = bin.join("vodka.exe");
        std::fs::write(&vodka, b"MZ").unwrap();

        // Relative path with a directory component gets absolutized so `parent()` and
        // `cmd.current_dir(&game_dir)` both see a full path.
        let rel = PathBuf::from("bin").join("vodka.exe");
        let resolved_rel = resolve_runtime_arg_in(rel, None);
        assert!(resolved_rel.is_absolute(), "relative path with dir should become absolute: {resolved_rel:?}");
        assert!(resolved_rel.parent().is_some_and(|p| !p.as_os_str().is_empty()));

        // Bare filename found via PATH resolves to its absolute path.
        let path_env = std::env::join_paths([&bin]).unwrap();
        let resolved_path = resolve_runtime_arg_in(PathBuf::from("vodka.exe"), Some(&path_env));
        assert_eq!(resolved_path, std::path::absolute(&vodka).unwrap());

        // Already-absolute path stays unchanged.
        let abs = std::path::absolute(&vodka).unwrap();
        assert_eq!(resolve_runtime_arg_in(abs.clone(), None), abs);

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn recognizes_shell_and_script_wrappers_for_no_route_check() {
        for wrapper in [
            r"C:\Windows\System32\cmd.exe",
            "cmd.exe",
            "cmd",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            "powershell",
            "pwsh.exe",
            "pwsh",
            r"D:\Games\GTAVI\funk-larp\play-series-s.cmd",
            r"D:\Games\launch.bat",
            r"D:\Games\launch.ps1",
        ] {
            assert!(
                is_shell_or_script_wrapper(std::path::Path::new(wrapper)),
                "expected shell/script wrapper: {wrapper}"
            );
        }
        for runtime in [
            r"C:\Games\Vodka\vodka.exe",
            r"D:\Games\LARP\bin\larp.exe",
            r"D:\Games\other-emu.exe",
            r"C:\Games\victory.exe",
        ] {
            assert!(
                !is_shell_or_script_wrapper(std::path::Path::new(runtime)),
                "expected real runtime, not wrapper: {runtime}"
            );
        }
    }

    #[test]
    fn detects_existing_cli_flags() {
        let args = vec!["--console".into(), "series-s".into(), "--stream-budget=2500".into()];
        assert!(has_cli_flag(&args, "--console"));
        assert!(has_cli_flag(&args, "--stream-budget"));
        assert!(!has_cli_flag(&args, "--fps"));
    }

    #[test]
    fn resolves_companion_mp_ui_and_mp_link_locations() {
        let root = std::env::temp_dir().join(format!("viper-mp-comp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let game = root.join("game");
        let home = root.join("home");
        let prog = root.join("prog");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&prog).unwrap();

        // Nothing installed yet -> None.
        assert_eq!(resolve_mp_ui_exe(&game, &home), None);

        // Installed under VIper home mods/mp-ui/mp-ui.exe -> resolved.
        let home_ui = viper_patch::mods::dir(&home).join("mp-ui").join("mp-ui.exe");
        std::fs::create_dir_all(home_ui.parent().unwrap()).unwrap();
        std::fs::write(&home_ui, b"MZ").unwrap();
        assert_eq!(resolve_mp_ui_exe(&game, &home), Some(home_ui.clone()));

        // If game_dir/mp-ui/mp-ui.exe exists, leave it to the game's default path (None).
        let game_ui = game.join("mp-ui").join("mp-ui.exe");
        std::fs::create_dir_all(game_ui.parent().unwrap()).unwrap();
        std::fs::write(&game_ui, b"MZ").unwrap();
        assert_eq!(resolve_mp_ui_exe(&game, &home), None);

        // Companion binary search prefers <viper_home>/mods/multiplayer over <game>/mods/multiplayer.
        let dirs = companion_search_dirs(&home, &game, &prog);
        assert_eq!(find_companion_binary(&dirs, "mp-link"), None);
        let bin_name = if cfg!(windows) { "mp-link.exe" } else { "mp-link" };
        let game_link = viper_patch::mods::dir(&game).join("multiplayer").join(bin_name);
        std::fs::create_dir_all(game_link.parent().unwrap()).unwrap();
        std::fs::write(&game_link, b"bin").unwrap();
        assert_eq!(find_companion_binary(&dirs, "mp-link"), Some(game_link));

        let home_link = viper_patch::mods::dir(&home).join("multiplayer").join(bin_name);
        std::fs::create_dir_all(home_link.parent().unwrap()).unwrap();
        std::fs::write(&home_link, b"bin").unwrap();
        assert_eq!(find_companion_binary(&dirs, "mp-link"), Some(home_link));

        // Port occupancy probe detects an already-bound loopback UDP port and frees once dropped.
        let holder = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = holder.local_addr().unwrap().port();
        assert!(!mp_link_port_free(port));
        drop(holder);
        assert!(mp_link_port_free(port));

        let _ = std::fs::remove_dir_all(&root);
    }
}
