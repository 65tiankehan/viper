//! Install funnel: when VIper was installed from the zip (install.bat wrote
//! `%LOCALAPPDATA%\VIper\install.toml`), the launcher reports how far that install got
//! (`launcher_start`, `game_found`, `game_start`, `launcher_fatal`, `game_crash`, and
//! `launcher_exit` with the step it was on when it closed before starting the game) to
//! viper-mods.com, so the zip download can be compared with how many installs reach the game. A
//! launcher without install.toml sends nothing.
//!
//! Each stage is sent at most once per launcher run, on a background thread, through curl with a
//! short timeout; nothing here ever blocks the window or the game.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const EVENT_URL: &str = "https://viper-mods.com/api/install/event";
const MAX_DETAIL: usize = 200;
const MAX_RUNTIME: usize = 40;
const MAX_VERSION: usize = 40;

/// What install.bat recorded about this install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallInfo {
    /// 32 lowercase hex digits.
    pub install_id: String,
    /// `zip-v1` for the first zip installer.
    pub source: String,
}

/// Reads `install_id` and `source` from install.toml's text. `None` when the id is missing or is
/// not 32 hex digits (then nothing is ever sent).
pub fn parse_install_toml(text: &str) -> Option<InstallInfo> {
    let mut id = None;
    let mut source = None;
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.split_once('"').map(|(inner, _)| inner))
            .unwrap_or_else(|| value.split('#').next().unwrap_or("").trim());
        match key.trim() {
            "install_id" => id = Some(value.to_ascii_lowercase()),
            "source" => source = Some(value.to_string()),
            _ => {}
        }
    }
    let id = id?;
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let source = source.filter(|s| !s.is_empty()).unwrap_or_else(|| "zip-v1".into());
    Some(InstallInfo { install_id: id, source: clip(&source, MAX_RUNTIME) })
}

/// `s` cut to at most `max` bytes on a character boundary, without control characters.
fn clip(s: &str, max: usize) -> String {
    let clean: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let clean = clean.trim();
    if clean.len() <= max {
        return clean.to_string();
    }
    let mut end = max;
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].to_string()
}

/// The JSON body for one event (contract v1).
pub fn payload(info: &InstallInfo, stage: &str, version: &str, runtime: &str, detail: &str) -> String {
    serde_json::json!({
        "v": 1,
        "install_id": info.install_id,
        "source": info.source,
        "stage": stage,
        "version": clip(version, MAX_VERSION),
        "runtime": clip(runtime, MAX_RUNTIME),
        "detail": clip(&crate::beta_logs::redact_log(detail), MAX_DETAIL),
    })
    .to_string()
}

/// `%LOCALAPPDATA%\VIper\install.toml`.
fn install_toml_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&base).join("VIper").join("install.toml"))
}

fn info() -> Option<&'static InstallInfo> {
    static INFO: OnceLock<Option<InstallInfo>> = OnceLock::new();
    INFO.get_or_init(|| {
        let text = std::fs::read_to_string(install_toml_path()?).ok()?;
        parse_install_toml(&text)
    })
    .as_ref()
}

static PENDING: AtomicUsize = AtomicUsize::new(0);

/// Where the launcher is, for `launcher_exit` when it closes before starting the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Step {
    /// The window is opening, settings and the game being looked for.
    Starting = 0,
    /// Checking for or installing a VIper update.
    Update,
    /// Waiting for the player to pick the game exe (or its folder).
    NeedGameExe,
    /// Picking the runtime to run the game with.
    ChooseRuntime,
    /// On the Play page, Play not pressed.
    IdleReady,
    /// Downloading a runtime (the detail adds MB done / MB total).
    DownloadRuntime,
    /// Linking mods into the game / patching the runtime.
    Patch,
    /// Starting the runtime with the game.
    StartGame,
}

impl Step {
    const ALL: [Step; 8] = [
        Step::Starting,
        Step::Update,
        Step::NeedGameExe,
        Step::ChooseRuntime,
        Step::IdleReady,
        Step::DownloadRuntime,
        Step::Patch,
        Step::StartGame,
    ];

    /// The name the server keys `launcher_exit` by.
    pub fn name(self) -> &'static str {
        match self {
            Step::Starting => "starting",
            Step::Update => "update",
            Step::NeedGameExe => "need_game_exe",
            Step::ChooseRuntime => "choose_runtime",
            Step::IdleReady => "idle_ready",
            Step::DownloadRuntime => "download_runtime",
            Step::Patch => "patch",
            Step::StartGame => "start_game",
        }
    }
}

static STEP: AtomicU8 = AtomicU8::new(Step::Starting as u8);
static GAME_STARTED: AtomicBool = AtomicBool::new(false);
static GAME_FOUND: AtomicBool = AtomicBool::new(false);
static EXIT_SENT: AtomicBool = AtomicBool::new(false);

/// The launcher was opened beside a game the player started elsewhere (the loader's status file
/// names it): the game is running, so the launcher closing is not a drop-off.
pub fn game_running_elsewhere() {
    GAME_STARTED.store(true, Ordering::SeqCst);
}

/// The launcher moved to `step`.
pub fn set_step(step: Step) {
    STEP.store(step as u8, Ordering::SeqCst);
}

/// The step the launcher is on.
pub fn step() -> Step {
    let v = STEP.load(Ordering::SeqCst);
    Step::ALL.into_iter().find(|s| *s as u8 == v).unwrap_or(Step::Starting)
}

/// `launcher_exit`'s detail: the step, and for a runtime download how far it got
/// (`download_runtime:<MB done>/<MB total>`, total 0 when unknown); on the Play page without a
/// game found yet, `idle_ready:no_game`.
pub fn exit_detail(step: Step, download: Option<(u64, u64)>, game_found: bool) -> String {
    const MB: u64 = 1024 * 1024;
    match (step, download) {
        (Step::DownloadRuntime, Some((done, total))) => format!("{}:{}/{}", step.name(), done / MB, total.div_ceil(MB)),
        (Step::IdleReady, _) if !game_found => format!("{}:no_game", step.name()),
        _ => step.name().to_string(),
    }
}

/// The `launcher_exit` detail to send now, or `None` when the game was started this run (the
/// launcher closing after that is not a drop-off).
fn pending_exit(download: Option<(u64, u64)>) -> Option<String> {
    if GAME_STARTED.load(Ordering::SeqCst) {
        return None;
    }
    Some(exit_detail(step(), download, GAME_FOUND.load(Ordering::SeqCst)))
}

/// The launcher is ending (window closed, Esc, close button, or the process exiting): sends
/// `launcher_exit` with the step it was on, unless a game was started this run, and waits up to
/// 4 s for what is still being sent. Safe to call more than once.
pub fn exiting() {
    if !EXIT_SENT.swap(true, Ordering::SeqCst) {
        if let Some(detail) = pending_exit(viper_patch::fetch::progress()) {
            send("launcher_exit", "", &detail);
        }
    }
    flush(Duration::from_secs(4));
}

/// Sends `stage` once per launcher run (later calls for the same stage do nothing), in the
/// background. Does nothing when this install did not come from the zip.
pub fn send(stage: &'static str, runtime: &str, detail: &str) {
    match stage {
        "game_start" => GAME_STARTED.store(true, Ordering::SeqCst),
        "game_found" => GAME_FOUND.store(true, Ordering::SeqCst),
        _ => {}
    }
    let Some(info) = info() else { return };
    static SENT: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    {
        let Ok(mut sent) = SENT.lock() else { return };
        if !sent.get_or_insert_with(HashSet::new).insert(stage) {
            return;
        }
    }
    let body = payload(info, stage, env!("CARGO_PKG_VERSION"), runtime, detail);
    PENDING.fetch_add(1, Ordering::SeqCst);
    let spawned = std::thread::Builder::new().name("install-funnel".into()).spawn(move || {
        // One try and at most one retry: the contract allows two, and none of this may linger.
        for attempt in 0..2 {
            if post(&body) {
                break;
            }
            if attempt == 0 {
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        PENDING.fetch_sub(1, Ordering::SeqCst);
    });
    if spawned.is_err() {
        PENDING.fetch_sub(1, Ordering::SeqCst);
    }
    println!("install funnel {stage}");
}

/// Waits at most `max` for events still being sent (before the launcher exits, so a
/// `launcher_fatal` or `game_crash` isn't cut off). Returns at once when none are pending.
pub fn flush(max: Duration) {
    let start = Instant::now();
    while PENDING.load(Ordering::SeqCst) > 0 && start.elapsed() < max {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One POST through curl (part of Windows 10 1803 and later). `true` on a 2xx answer.
fn post(body: &str) -> bool {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsS",
        "--max-time",
        "5",
        "-o",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "--data-binary",
        "@-",
        EVENT_URL,
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let Ok(mut child) = cmd.spawn() else { return false };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.as_bytes());
    }
    child.wait().is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn parses_install_toml_from_install_bat() {
        let text = format!(
            "\u{feff}# written by install.bat\r\ninstall_id = \"{}\"\r\nsource = \"zip-v1\"\r\ninstalled = \"2026-12-12T03:00:00Z\"\r\nzip_version = \"0.2.26-beta.8\"\r\n",
            ID.to_ascii_uppercase()
        );
        let info = parse_install_toml(&text).unwrap();
        assert_eq!(info.install_id, ID);
        assert_eq!(info.source, "zip-v1");
    }

    #[test]
    fn rejects_missing_or_malformed_ids() {
        assert_eq!(parse_install_toml("source = \"zip-v1\"\n"), None);
        assert_eq!(parse_install_toml("install_id = \"1234\"\n"), None);
        assert_eq!(parse_install_toml(&format!("install_id = \"{}zz\"\n", &ID[..30])), None);
        assert_eq!(parse_install_toml(""), None);
    }

    #[test]
    fn source_defaults_to_zip_v1() {
        let info = parse_install_toml(&format!("install_id = {ID} # bare\n")).unwrap();
        assert_eq!(info.install_id, ID);
        assert_eq!(info.source, "zip-v1");
    }

    #[test]
    fn payload_follows_the_contract() {
        let info = InstallInfo { install_id: ID.into(), source: "zip-v1".into() };
        let body = payload(&info, "game_start", "0.2.26-beta.8", "VIctory", "");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["v"], 1);
        assert_eq!(v["install_id"], ID);
        assert_eq!(v["source"], "zip-v1");
        assert_eq!(v["stage"], "game_start");
        assert_eq!(v["version"], "0.2.26-beta.8");
        assert_eq!(v["runtime"], "VIctory");
        assert_eq!(v["detail"], "");
        assert_eq!(v.as_object().unwrap().len(), 7);
    }

    #[test]
    fn exit_details_name_the_step() {
        assert_eq!(exit_detail(Step::Starting, None, false), "starting");
        assert_eq!(exit_detail(Step::Update, None, true), "update");
        assert_eq!(exit_detail(Step::NeedGameExe, None, false), "need_game_exe");
        assert_eq!(exit_detail(Step::ChooseRuntime, None, true), "choose_runtime");
        assert_eq!(exit_detail(Step::IdleReady, Some((5, 9)), true), "idle_ready", "progress only for downloads");
        assert_eq!(exit_detail(Step::IdleReady, None, false), "idle_ready:no_game");
        assert_eq!(exit_detail(Step::Patch, None, true), "patch");
        assert_eq!(exit_detail(Step::StartGame, None, true), "start_game");
        assert_eq!(exit_detail(Step::DownloadRuntime, None, true), "download_runtime");
        let mb = 1024 * 1024;
        assert_eq!(exit_detail(Step::DownloadRuntime, Some((42 * mb + 7, 150 * mb)), true), "download_runtime:42/150");
        assert_eq!(exit_detail(Step::DownloadRuntime, Some((3 * mb, 0)), true), "download_runtime:3/0");
        assert_eq!(exit_detail(Step::DownloadRuntime, Some((0, 130 * mb + 1)), true), "download_runtime:0/131");
        for s in Step::ALL {
            let d = exit_detail(s, Some((1, 2)), false);
            assert!(d.len() <= MAX_DETAIL && d.is_ascii() && !d.starts_with("after_game"));
        }
    }

    #[test]
    fn steps_round_trip_and_no_exit_after_game_start() {
        for s in Step::ALL {
            set_step(s);
            assert_eq!(step(), s);
        }
        set_step(Step::DownloadRuntime);
        assert_eq!(pending_exit(Some((10 << 20, 20 << 20))).as_deref(), Some("download_runtime:10/20"));
        send("game_found", "", "picker");
        set_step(Step::IdleReady);
        assert_eq!(pending_exit(None).as_deref(), Some("idle_ready"));
        set_step(Step::StartGame);
        assert_eq!(pending_exit(None).as_deref(), Some("start_game"));
        // No install.toml here, so nothing goes out, but the game start is still noted.
        send("game_start", "VIctory", "");
        assert_eq!(pending_exit(None), None);
        set_step(Step::IdleReady);
        assert_eq!(pending_exit(None), None, "a later Play page after the game is not a drop-off");
    }

    #[test]
    fn payload_clips_and_redacts() {
        let info = InstallInfo { install_id: ID.into(), source: "zip-v1".into() };
        let users = concat!("Use", "rs");
        let detail = format!("cannot open C:\\{users}\\Alice\\game.exe\n{}", "é".repeat(300));
        let body = payload(&info, "launcher_fatal", &"9".repeat(60), &"r".repeat(60), &detail);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        let d = v["detail"].as_str().unwrap();
        assert!(d.len() <= MAX_DETAIL);
        assert!(!d.contains("Alice"));
        assert!(!d.contains('\n'));
        assert_eq!(v["version"].as_str().unwrap().len(), MAX_VERSION);
        assert_eq!(v["runtime"].as_str().unwrap().len(), MAX_RUNTIME);
    }
}
