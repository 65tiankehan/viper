//! The launcher's window: what viper.exe shows instead of a console.
//!
//! Hosts the embedded single-file React UI (`ui/dist/index.html`) inside Windows' built-in
//! WebView2 via `wry`, with automatic fallback to plain Win32 controls if WebView2 is unavailable.
//!
//! The window runs on its own thread with its own message loop, so the work (and the game, which
//! VIctory runs in this process) stays on the main thread. The main thread talks to it by posting
//! messages; [`Progress`] wraps that.

use std::cell::RefCell;
use std::num::NonZeroIsize;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use serde::{Deserialize, Serialize};
use viper_patch::update::{Offer, RuntimeEntry, RuntimeKind};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, GetSysColor, SetBkMode, SetTextColor, COLOR_WINDOW, HDC, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_LINK_CLASS, ICC_PROGRESS_CLASS, INITCOMMONCONTROLSEX, NMHDR, NMLINK, NM_CLICK,
    NM_RETURN, PBM_SETPOS, PBM_SETRANGE32, PROGRESS_CLASSW,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForSystem, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{Rect as WryRect, WebView, WebViewBuilder};

/// Embedded single-file React launcher UI built from `crates/viper-play/ui`.
const UI_HTML: &str = include_str!("../ui/dist/index.html");
/// Where the webview loads [`UI_HTML`] from (see [`ui_page_response`]).
const UI_URL: &str = "viper://localhost/";
/// WebView2's NavigateToString limit: an inline page this large or larger loads as a blank window.
#[allow(dead_code)]
const NAVIGATE_TO_STRING_LIMIT: usize = 2 * 1024 * 1024;

/// The launcher page reported its first render (the React app's `ready` message after mounting).
static UI_READY: AtomicBool = AtomicBool::new(false);
/// True while Key Bindings is actively capturing a keypress, so pressing the current overlay
/// hotkey (e.g. `F10` or `Ctrl+R`) binds it instead of closing the overlay.
static OVERLAY_CAPTURING: AtomicBool = AtomicBool::new(false);
/// When the window started loading the page, and the last page-load event (for the reason a page
/// didn't render).
static UI_LOAD: Mutex<Option<(Instant, String)>> = Mutex::new(None);
/// Whether the window shows the WebView (false: the plain Win32 controls).
static HAS_WEBVIEW: AtomicBool = AtomicBool::new(false);
/// How long the page may take to report its first render before the window switches to the plain
/// Win32 controls (a blank window can't be used, or updated).
pub const UI_READY_TIMEOUT: Duration = Duration::from_secs(15);

fn note_page_load(event: String) {
    if let Ok(mut l) = UI_LOAD.lock() {
        let start = l.as_ref().map_or_else(Instant::now, |(t, _)| *t);
        *l = Some((start, event));
    }
}

/// Why the page hasn't reported that it rendered.
fn page_not_rendered_reason() -> String {
    match UI_LOAD.lock().ok().and_then(|l| l.clone()) {
        None => "the page never started loading".into(),
        Some((t, last)) => format!("no ready message {} ms after loading began (last page event: {last})", t.elapsed().as_millis()),
    }
}

/// The WebView2 runtime's version, for the log.
fn webview2_version() -> String {
    wry::webview_version().unwrap_or_else(|e| format!("unknown ({e})"))
}

/// The launcher page in a WebView2 child of `parent`, loaded the one way it is ever loaded
/// ([`UI_URL`] through the `viper` protocol), so `--self-test-ui` checks exactly what players get.
fn build_launcher_webview(
    parent: HWND,
    w: i32,
    h: i32,
    transparent: bool,
    context: Option<&mut wry::WebContext>,
    ipc: impl Fn(String) + 'static,
) -> Result<WebView, String> {
    let mut builder = match context {
        Some(c) => WebViewBuilder::with_web_context(c),
        None => WebViewBuilder::new(),
    };
    if transparent {
        // Ensure `html, body, #root` start transparent from frame 0 before React mounts.
        builder = builder.with_initialization_script(
            "window.__VIPER_OVERLAY__=true;if(document.documentElement)document.documentElement.classList.add('viper-overlay-mode');",
        );
    }
    note_page_load("WebView2 starting".into());
    builder
        // The page comes from a custom protocol (viper://localhost/ -> http://viper.localhost/ on
        // Windows), not inline: that goes through WebView2's NavigateToString, which refuses more
        // than 2 MB and leaves a blank window (0.2.26-beta.3's 2.2 MB bundle).
        .with_custom_protocol("viper".into(), |_id, _req| ui_page_response())
        .with_url(UI_URL)
        .with_transparent(transparent)
        .with_background_color(if transparent { (0, 0, 0, 0) } else { (10, 12, 19, 255) })
        .with_devtools(false)
        .with_bounds(WryRect {
            position: PhysicalPosition::new(0, 0).into(),
            size: PhysicalSize::new(w as u32, h as u32).into(),
        })
        .with_on_page_load_handler(|event, url| {
            let what = match event {
                wry::PageLoadEvent::Started => "started",
                wry::PageLoadEvent::Finished => "finished",
            };
            note_page_load(format!("load {what}: {url}"));
        })
        .with_ipc_handler(move |req| ipc(req.into_body()))
        // The game's folder or exe dropped onto the window: find the game there. Every drop is
        // taken (never let the page navigate to a dropped file).
        .with_drag_drop_handler({
            let parent = parent as isize;
            move |event| {
                if let wry::DragDropEvent::Drop { paths, .. } = event {
                    if let Some(p) = paths.into_iter().next() {
                        post_msg(parent as HWND, Msg::Dropped(p));
                    }
                }
                true
            }
        })
        .build_as_child(&ParentHwnd(parent))
        .map_err(|e| format!("WebView2 could not start: {e}"))
}

/// Whether an IPC body is the page's `ready` message (sent once after its first render).
fn is_ready_message(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .is_some_and(|v| v.get("type").and_then(|t| t.as_str()) == Some("ready"))
}

/// `viper.exe --self-test-ui`: opens the real launcher page in a WebView2 window off-screen, the way
/// the launcher does, and waits for the page's ready message. Ok with a line to print, or why the
/// page didn't render. Uses its own WebView2 profile in a temporary folder and never touches the
/// player's game or settings (the page's other messages are ignored).
pub fn self_test_ui(timeout: Duration) -> Result<String, String> {
    init_com_sta();
    let data = std::env::temp_dir().join(format!("viper-self-test-ui-{}", std::process::id()));
    let mut context = wry::WebContext::new(Some(data.clone()));
    let result = (|| -> Result<String, String> {
        // SAFETY: a plain hidden-from-view window owned by this thread.
        let hwnd = unsafe {
            let instance = GetModuleHandleW(null());
            let class = wide("VIperSelfTestUi");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(DefWindowProcW),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class.as_ptr(),
                hIconSm: null_mut(),
            };
            RegisterClassExW(&wc);
            let title = wide("VIper self-test");
            // Off-screen and never activated, but shown, so WebView2 composes and runs the page.
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), title.as_ptr(), WS_POPUP, -32000, -32000, 1060, 700, null_mut(), null_mut(), instance, null());
            if hwnd.is_null() {
                return Err("could not create the test window".into());
            }
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd
        };
        let ready = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = ready.clone();
        let started = Instant::now();
        let webview = build_launcher_webview(hwnd, 1060, 700, false, Some(&mut context), move |body| {
            if is_ready_message(&body) {
                seen.set(true);
            }
        });
        let webview = match webview {
            Ok(w) => w,
            Err(e) => {
                unsafe { DestroyWindow(hwnd) };
                return Err(format!("{e} (WebView2 runtime {})", webview2_version()));
            }
        };
        // Pump messages until the page says it rendered, or the time is up.
        while !ready.get() && started.elapsed() < timeout {
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let rendered = ready.get();
        let reason = page_not_rendered_reason();
        drop(webview);
        unsafe { DestroyWindow(hwnd) };
        if rendered {
            Ok(format!(
                "viper self-test-ui ok {} (page rendered in {} ms, {} byte page, WebView2 {})",
                env!("CARGO_PKG_VERSION"),
                started.elapsed().as_millis(),
                UI_HTML.len(),
                webview2_version()
            ))
        } else {
            Err(format!("the launcher page did not render within {} s: {reason} (WebView2 {})", timeout.as_secs(), webview2_version()))
        }
    })();
    drop(context);
    let _ = std::fs::remove_dir_all(&data);
    result
}

/// The launcher page, served for every request on the `viper` protocol (the bundle is a single file).
fn ui_page_response() -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    wry::http::Response::builder()
        .status(200)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(std::borrow::Cow::Borrowed(UI_HTML.as_bytes()))
        .expect("static response")
}

/// Default Mod Marketplace catalog URL (fallback if signed store-v1.toml is unavailable).
const MARKETPLACE_JSON_URL: &str = "https://viper-mods.com/mods.json";
/// Mod Suggestions upload endpoint (uploads under "Suggestion" tag, hidden from users).
const SUGGESTIONS_URL: &str = "https://viper-mods.com/suggestions";

/// A step's state, shown before its name.
#[derive(Clone, Copy, PartialEq)]
enum State {
    Todo,
    Now,
    Waiting,
    Done,
    Skipped,
    Failed,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Todo => "todo",
            State::Now => "now",
            State::Waiting => "waiting",
            State::Done => "done",
            State::Skipped => "skipped",
            State::Failed => "failed",
        }
    }
}

enum Msg {
    /// A short notice for the player (a toast; the status line in the plain window).
    Notice(String),
    Step(usize),
    Skip(usize),
    Status(String),
    /// How far a big download got: `(received, total if known)`, `None` when it ended.
    Download(Option<(u64, Option<u64>)>),
    /// The game is starting in this process: close once its window shows (or after a while).
    Ready(u32),
    Fail(String),
    /// Offer Play / Update & Play / Without mods; waits until the user clicks (never autoplays).
    Choose(String, Sender<Choice>),
    /// Pause at `step` in yellow "waiting" state until the player picks the game .exe.
    NeedGame(usize, String, Sender<PathBuf>),
    /// The game exe, found from what the player picked, pasted or dropped (the exe, its folder,
    /// or a file in it; see [`spawn_game_resolve`]).
    GameExePicked(PathBuf, viper_patch::find::Resolved),
    /// No usable game exe at what the player gave: (what they gave, why).
    GameNotFound(PathBuf, String),
    /// A file or folder dropped onto the launcher window.
    Dropped(PathBuf),
    /// Detected game folder so Marketplace & Installed Mods can inspect `mods/`.
    GameDir(PathBuf),
    /// The other installed version the player can switch to (`None`: there is none).
    Switch(Option<Switch>),
    /// An available VIper update to display with a large "Update & Play" + smaller "Play" button.
    UpdateAvailable(Option<Offer>),
    /// Saved VIctory / custom runtimes, selected id, program dir, and auto-detected recommendation.
    Runtimes(
        Option<String>,
        Vec<RuntimeEntry>,
        PathBuf,
        crate::runtime_detect::RuntimeRecommendation,
    ),
    /// Background fetch of upstream release tags for a managed runtime finished.
    RuntimeReleasesLoaded(crate::runtime::ManagedRuntime, Vec<crate::emulator::VictoryRelease>),
    /// Initial state of the "Become Beta Tester" toggle and the VIper folder where it is saved.
    Beta(bool, PathBuf),
    /// Initial state of the "Autosend Crash Reports & Logs" toggle.
    UploadLogs(bool),
    /// Initial state of the "Show Console" toggle.
    ShowConsole(bool),
    /// Initial state of the "Offline Mode" toggle.
    OfflineMode(bool),
    /// Initial state of Performance Mode & detected hardware summary.
    Performance {
        enabled: bool,
        preload_jobs: u32,
        ram_gb: Option<u64>,
        vram_gb: Option<u64>,
        recommended: bool,
        recommended_jobs: u32,
    },
    /// Initial custom runtime env vars and extra CLI launch args.
    CustomRuntime { env_vars: String, launch_args: String },
    /// Initial state of the "Share Saves Across Runtimes" toggle.
    ShareSaves(bool),
    /// The "Your runtimes" page and the game running now with VIper in it (`viper_patch::loader`).
    YourRuntimes {
        list: Option<Vec<viper_patch::loader::RuntimeView>>,
        running: Option<viper_patch::loader::StatusFile>,
        saves_import: Option<crate::saves::ImportReport>,
    },
    /// Background save-folder scan finished.
    SavesScanned {
        active_path: Option<String>,
        sources: Vec<crate::saves::DetectedSaveSource>,
    },
    /// Background save import finished.
    ImportSavesDone {
        toast: String,
        active_path: Option<String>,
        sources: Vec<crate::saves::DetectedSaveSource>,
    },
    /// Background store refresh finished.
    StoreLoaded(Result<Vec<UiStoreMod>, String>),
    /// Background store action (install / remove / upgrade) finished.
    StoreActionDone(Option<String>),
    /// Background shader cache clear finished.
    ClearShadersDone(String),
    /// Manual shader baking launched/finished.
    BakeShadersDone(String),
    /// Background mod suggestion upload finished.
    SuggestionDone(Result<String, String>),
    /// My Mods: the developer account (`/api/dev/me`) loaded.
    DevLoaded(Result<serde_json::Value, String>),
    /// Sign in / create account finished: the account and its session token.
    AccountSignedIn(Result<(crate::account::Account, String), String>),
    /// The account, the paid mods and the ones it owns, read again (`account_sync`).
    AccountSynced(AccountSync),
    /// A targeted player drop install or dismiss finished.
    PlayerDropDone(Result<String, String>),
    /// My Mods: an edit / withdraw finished (toast); the account is reloaded after.
    DevActionDone(Result<String, String>),
    /// Background update check after toggling "Become Beta Tester" finished.
    BetaCheckDone { enabled: bool, result: Result<Option<Offer>, String> },
    /// Native file picker returned a selected path for a UI field.
    FilePicked { target: String, path: String },
    /// Async reply to a sandboxed mod UI RPC (`listFiles` / `readFile` / `importFile`).
    ModReply { req_id: String, ok: bool, payload_json: String },
    /// Background VISE check / install / update finished.
    ViseUpdated { latest: Option<String>, toast: Option<String> },
    /// JSON action posted by the React UI via `window.ipc.postMessage`.
    Ipc(String),
    /// In-game overlay: root key (`F10`, `Ctrl+R`, `Cmd+R`) pressed in game.
    OverlayToggle(String),
    /// In-game overlay: named pipe connection state to `viper_core.dll`.
    OverlayConnected(bool),
    /// In-game overlay: initial welcome handshake from `viper_core.dll`.
    OverlayWelcome {
        mods_count: usize,
        mods: Vec<crate::core_ipc::LiveModInfo>,
    },
    /// In-game overlay: hot-reload `apply_changes` result from `viper_core.dll`.
    OverlayApplyResult(crate::core_ipc::ApplyResult),
    /// In-game overlay: refreshed live mods snapshot from `viper_core.dll`.
    OverlayModsList {
        mods_count: usize,
        mods: Vec<crate::core_ipc::LiveModInfo>,
    },
}

/// Switching to the other installed version (the one an update replaced, or the one left).
pub struct Switch {
    /// The line offering it; the part in `<a>...</a>` is the link.
    pub link: String,
    /// Asked (Yes/No) before switching.
    pub confirm: String,
}

/// What the player picked before the game starts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Choice {
    Play,
    QuickPlay,
    UpdateAndPlay,
    UpdateOnly,
    WithoutMods,
    /// Switch to the other installed version and start that one.
    Switch,
}

/// What the player picked on the post-crash / failure screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FailAction {
    Close,
    PlayAgain,
    Switch,
}

/// Posted to the window with a boxed [`Msg`] in `lParam`.
const WM_VIPER: u32 = WM_APP + 1;
const TIMER_GAME_WINDOW: usize = 1;
/// The launcher page's first-render deadline ([`UI_READY_TIMEOUT`]).
const TIMER_UI_READY: usize = 2;
/// In-game overlay sync timer (follows game window, badge visibility, game exit, overlay root key).
const TIMER_OVERLAY_SYNC: usize = 3;
const ID_CLOSE: usize = 100;
const ID_LOG: usize = 101;
const ID_PLAY: usize = 102;
const ID_NO_MODS: usize = 103;
const ID_MODS_FOLDER: usize = 104;
const ID_CREDIT: usize = 105;
const ID_SWITCH: usize = 106;
const ID_BETA: usize = 107;
/// "Update to vX" in the plain window: installs the offered launcher update (click-to-apply).
const ID_UPDATE: usize = 108;
/// Allowed external links opened from the launcher.
const AX_URL: &str = "https://github.com/LooperSalty/AnyXboxX";
const VICTORY_NVIDIA_URL: &str = "https://github.com/trustno1-coder/VIctory-NVIDIA";
const VICTORY_URL: &str = "https://github.com/Marvisak/VIctory";
const REPO_URL: &str = "https://gitlab.com/viper-mods-group/viper";
const DISCORD_URL: &str = "https://discord.gg/4hbkVNgXy";

/// Checks whether a URL from the UI is safe to hand to `explorer.exe`.
fn is_safe_open_url(url: &str) -> bool {
    let trimmed = url.trim();
    (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && !trimmed.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"' || c == '\'')
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiDownload {
    done: u64,
    total: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiStep<'a> {
    name: &'a str,
    state: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiSwitchOffer {
    prefix: String,
    link: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiUpdateAvailable<'a> {
    version: &'a str,
    notes: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiRuntimeItem<'a> {
    id: &'a str,
    name: &'a str,
    kind: &'static str,
    value: &'a str,
    version: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiManagedRuntimeInfo<'a> {
    id: &'static str,
    name: &'static str,
    description: String,
    legacy: bool,
    experimental: bool,
    installed_version: Option<&'a str>,
    releases: &'a [crate::emulator::VictoryRelease],
    supports_shader_tools: bool,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UiAuthor {
    name: String,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    socials: std::collections::BTreeMap<String, String>,
}

impl<'de> Deserialize<'de> for UiAuthor {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawAuthor {
            Name(String),
            Obj {
                name: String,
                #[serde(default)]
                socials: std::collections::BTreeMap<String, String>,
            },
        }
        match RawAuthor::deserialize(deserializer)? {
            RawAuthor::Name(name) => Ok(UiAuthor {
                name,
                socials: std::collections::BTreeMap::new(),
            }),
            RawAuthor::Obj { name, socials } => Ok(UiAuthor { name, socials }),
        }
    }
}

/// An extra file a marketplace mod ships (3D models, textures), installed under `mods/`.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiStoreAsset {
    /// Path relative to the mods folder, e.g. `models/duck.glb`.
    path: String,
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiStoreMod {
    id: String,
    name: String,
    version: String,
    author: UiAuthor,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    authors: Vec<UiAuthor>,
    description: String,
    file: String,
    size: u64,
    #[serde(default)]
    url: String,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    ui_url: Option<String>,
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    source: String,
    #[serde(default)]
    closed_source: bool,
    #[serde(default)]
    license: String,
    #[serde(default)]
    min_viper_version: Option<String>,
    /// Mod framework: `"viper"` (default), `"vise"` (`.asi` / `.luau` / `.zip`), or `"external"`.
    #[serde(default = "default_viper_framework")]
    framework: String,
    /// Developer download/repository link for `"external"` catalog entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external_url: Option<String>,
    /// Compatible launchers/runtimes (e.g. `["larp", "vodka", "victory"]`), primarily for `"external"` mods.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runtimes: Vec<String>,
    /// Downloads so far (the marketplace counts them; the catalog comes most downloaded first).
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    assets: Vec<UiStoreAsset>,
    #[serde(default)]
    installed: Option<String>,
    #[serde(default = "default_true")]
    compatible: bool,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    maintenance_notes: Option<String>,
    #[serde(default)]
    warning: Option<String>,
    /// The id of the catalog mod that replaces this one. Superseded mods are hidden from the
    /// marketplace; an installed one is offered a migration to its successor.
    #[serde(default)]
    superseded_by: Option<String>,
    /// A stand-in for a mod the signed store index lists as replaced (`[[replaced]]`): migrating
    /// it goes through `viper_patch::store::migrate`, which only touches the store's own builds.
    #[serde(skip)]
    from_index: bool,
    /// A newer test build for players who opted into beta versions of this mod (`beta` in
    /// mods.json, `beta = { ... }` in the signed index). Launchers before it ignore the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    beta: Option<UiBuild>,
    /// The stable build, kept while the beta one stands in for it ([`apply_channels`]).
    #[serde(skip)]
    stable: Option<UiBuild>,
    /// The beta build stands in: version, url, sha256 and size are the beta's.
    #[serde(default)]
    on_beta: bool,
}

fn default_true() -> bool {
    true
}

fn default_viper_framework() -> String {
    "viper".into()
}

/// One build of a store mod: the stable release or the beta ([`UiStoreMod::beta`]).
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiBuild {
    version: String,
    url: String,
    sha256: String,
    size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ui_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min_viper_version: Option<String>,
}

impl UiStoreMod {
    fn is_vise(&self) -> bool {
        self.framework.eq_ignore_ascii_case("vise")
    }

    fn is_external(&self) -> bool {
        self.framework.eq_ignore_ascii_case("external")
    }

    /// The version of its stable release (the catalog's, also while the beta stands in).
    fn stable_version(&self) -> &str {
        self.stable.as_ref().map_or(&self.version, |b| &b.version)
    }

    /// Its beta build, when one newer than the stable release is listed.
    fn live_beta(&self) -> Option<&UiBuild> {
        self.beta.as_ref().filter(|b| {
            viper_patch::signed::is_newer(&b.version, self.stable_version())
                && !b.url.is_empty()
                && b.sha256.len() == 64
                && b.size > 0
        })
    }
}

/// Puts each catalog mod on its update channel (`viper_patch::rollback::Prefs`): for a mod the
/// player gets beta versions of, a newer beta build stands in for the stable release (its version,
/// download, hash and size; its page and minimum VIper when it has its own), so everything after
/// this (installed versions, update badges, Update, Update all) works on that build. Stable
/// players never see the beta's version. Can run again on the same list (a changed choice).
fn apply_channels(mods: &mut [UiStoreMod], prefs: &viper_patch::rollback::Prefs) {
    for m in mods.iter_mut() {
        if let Some(st) = m.stable.take() {
            m.version = st.version;
            m.url = st.url;
            m.sha256 = st.sha256;
            m.size = st.size;
            m.ui_url = st.ui_url;
            m.min_viper_version = st.min_viper_version;
        }
        m.on_beta = false;
        if !prefs.wants_beta(&m.id) || m.superseded_by.is_some() {
            continue;
        }
        let Some(b) = m.live_beta().cloned() else { continue };
        m.stable = Some(UiBuild {
            version: std::mem::replace(&mut m.version, b.version),
            url: std::mem::replace(&mut m.url, b.url),
            sha256: std::mem::replace(&mut m.sha256, b.sha256),
            size: std::mem::replace(&mut m.size, b.size),
            ui_url: m.ui_url.clone(),
            min_viper_version: m.min_viper_version.clone(),
        });
        if b.ui_url.is_some() {
            m.ui_url = b.ui_url;
        }
        if b.min_viper_version.is_some() {
            m.min_viper_version = b.min_viper_version;
        }
        m.on_beta = true;
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UiInstalledMod {
    name: String,
    display_name: String,
    file: String,
    size: u64,
    enabled: bool,
    store_id: Option<String>,
    store_version: Option<String>,
    latest_version: Option<String>,
    has_update: bool,
    /// Set when the catalog says this mod was replaced by another one (`supersededBy`).
    replaced_by: Option<UiReplacement>,
    /// Not a VIper mod at all (a LARP mod, an ASI host): the patcher leaves it out of the game.
    native: bool,
    config_text: String,
    custom_ui_html: Option<String>,
    /// The version the player rolled back to: no updates until they unpin it or pick Update.
    pinned: Option<String>,
    /// Kept earlier builds it can roll back to (newest first; not the one installed).
    rollback: Vec<UiBackup>,
    /// The player gets beta versions of this mod.
    beta_opt_in: bool,
    /// The store's beta version, when one newer than the stable release is listed.
    beta_version: Option<String>,
    /// Kept builds of mods the store merged into this one (their DLL is gone): they can be put back.
    retired: Vec<UiRetired>,
    /// Mod framework: `"viper"` or `"vise"`.
    framework: String,
    /// For VISE mods: `"asi"`, `"luau"`, or `"zip"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    vise_kind: Option<String>,
    /// Optional thumbnail URL matched from the catalog (for the 2:1 horizontal mod card).
    #[serde(skip_serializing_if = "Option::is_none")]
    thumbnail_url: Option<String>,
    /// Bindable buttons declared via `viper::buttons!` (`VIPER_BUTTONS` PE export).
    #[serde(default)]
    buttons: Vec<crate::keybinds::ModButtonSpec>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UiBackup {
    version: String,
    sha256: String,
    /// Milliseconds since 1970.
    saved: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UiRetired {
    file: String,
    name: String,
    version: String,
    sha256: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UiReplacement {
    id: String,
    name: String,
    version: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiState<'a> {
    version: &'static str,
    steps: Vec<UiStep<'a>>,
    progress: usize,
    status: &'a str,
    /// A big download running now (bytes received, total when known).
    download: Option<UiDownload>,
    choosing: bool,
    waiting_for_game: bool,
    failed: bool,
    update_available: Option<UiUpdateAvailable<'a>>,
    selected_runtime: Option<&'a str>,
    default_victory_version: Option<&'a str>,
    victory_releases: &'a [crate::emulator::VictoryRelease],
    managed_runtimes: Vec<UiManagedRuntimeInfo<'a>>,
    runtime_recommendation: Option<&'a crate::runtime_detect::RuntimeRecommendation>,
    runtimes: Vec<UiRuntimeItem<'a>>,
    beta_enabled: bool,
    upload_logs: bool,
    show_console: bool,
    offline_mode: bool,
    /// The UI language picked ("auto" or a code), the one Windows reports, and the one shown.
    language: String,
    detected_language: &'static str,
    resolved_language: &'static str,
    /// The game's own language: "off", "auto", "match" or a game code (`i18n/game_languages.json`).
    game_language: String,
    favorite_mods: &'a [String],
    /// Beta versions for every mod without its own choice (`viper_patch::rollback::Prefs`).
    beta_mods_default: bool,
    performance_mode: bool,
    preload_jobs: u32,
    ram_gb: Option<u64>,
    vram_gb: Option<u64>,
    perf_recommended: bool,
    perf_recommended_jobs: u32,
    has_settings_backup: bool,
    custom_env_vars: &'a str,
    custom_launch_args: &'a str,
    share_saves: bool,
    your_runtimes: &'a [viper_patch::loader::RuntimeView],
    running: Option<&'a viper_patch::loader::StatusFile>,
    launched_by_viper: bool,
    /// The game this launcher shows, which the player started without `viper.exe` (`attach`).
    attached_pid: Option<u32>,
    /// What the last import brought into VIper's save folder.
    saves_import: Option<&'a crate::saves::ImportReport>,
    active_saves_path: Option<&'a str>,
    detected_saves: &'a [crate::saves::DetectedSaveSource],
    beta_visible: bool,
    switch_offer: Option<UiSwitchOffer>,
    game_dir: Option<String>,
    store_mods: &'a [UiStoreMod],
    store_loading: bool,
    store_error: Option<&'a str>,
    store_busy_id: Option<&'a str>,
    installed_mods: &'a [UiInstalledMod],
    suggestion_submitting: bool,
    suggestion_result: Option<&'a str>,
    suggestion_error: Option<&'a str>,
    dev_signed_in: bool,
    dev_loading: bool,
    dev_busy: bool,
    dev_error: Option<&'a str>,
    dev_account: Option<&'a serde_json::Value>,
    /// The token, only while the developer asked to see it (to move it to another PC).
    dev_token_shown: Option<&'a str>,
    /// The viper-mods.com player account (never its token).
    account: UiAccount<'a>,
    /// Paid store mods and the ones the account owns.
    purchases: UiPurchases<'a>,
    /// Targeted private builds / unlisted pre-releases assigned to this signed-in account.
    player_drops: &'a [crate::account::PlayerDrop],
    player_drop_busy_id: Option<&'a str>,
    toast: Option<&'a str>,
    /// Why the last path the player gave has no game exe (shown under the path field).
    game_find_error: Option<&'a str>,
    /// A path the player gave is being searched for the game.
    game_finding: bool,
    /// Running as the in-game transparent overlay (`viper.exe --overlay`).
    overlay_mode: bool,
    /// Whether the in-game overlay panel is currently open over the game.
    overlay_open: bool,
    /// Whether the overlay host is connected to `viper_core.dll` over the named pipe.
    overlay_connected: bool,
    /// User-configured primary hotkey for the in-game VIper overlay (`"F10"`, `"Ctrl+Shift+O"`, or `"none"`).
    overlay_hotkey: &'a str,
    /// User-configured reserved keys blocked from manual binding and auto-assign (default `["F1"]`).
    reserved_keys: &'a [String],
    /// Pending changes waiting for the player to click "Apply Changes" (hot reload).
    pending_changes: &'a [String],
    /// Whether an "Apply Changes" hot-reload pass is currently running in `viper_core.dll`.
    applying_changes: bool,
    /// Outcome of the most recent "Apply Changes" hot-reload pass.
    apply_result: Option<&'a crate::core_ipc::ApplyResult>,
    /// Currently loaded live mods reported by `viper_core.dll`.
    live_mods: &'a [crate::core_ipc::LiveModInfo],
    /// Managed VISE runtime status & external-VISE detection (e.g. VODKA).
    vise: &'a viper_patch::vise::ViseStatus,
    vise_busy: bool,
    /// Per-mod keypress interception & emulation rules (`key_remaps.toml`).
    key_remaps: &'a [crate::keybinds::KeyRemapRule],
    /// Saved mod & keybinding profiles (`profiles.json`).
    profiles: &'a [crate::profiles::ModProfile],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiAccount<'a> {
    signed_in: bool,
    username: Option<&'a str>,
    loading: bool,
    busy: bool,
    error: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UiPurchases<'a> {
    paid: &'a [crate::account::PaidMod],
    owned: &'a [String],
    loading: bool,
    error: Option<&'a str>,
}

/// What [`spawn_account_sync`] read: the purchase catalog, and with a session its account and
/// owned mods (`Ok(None)`: the session is no longer valid).
struct AccountSync {
    catalog: Result<Vec<crate::account::PaidMod>, String>,
    me: Option<Result<Option<crate::account::Account>, String>>,
    owned: Option<Result<Option<Vec<String>>, String>>,
    drops: Option<Result<Option<Vec<crate::account::PlayerDrop>>, String>>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum IpcAction {
    AccountRefresh,
    AccountSignIn { username: String, password: String },
    AccountSignUp { username: String, password: String, repeat_password: String },
    AccountSignOut,
    PurchasesRefresh,
    BuyMod { id: String },
    InstallPlayerDrop { id: String },
    DismissPlayerDrop { id: String },
    Ready,
    Play,
    QuickPlay,
    ClearShaders,
    BakeShaders,
    UpdateAndPlay,
    UpdateOnly,
    NoMods,
    ModsFolder,
    ToggleBeta { enabled: bool },
    ToggleUploadLogs { enabled: bool },
    ToggleConsole { enabled: bool },
    ToggleOffline { enabled: bool },
    SetLanguage { code: String },
    SetGameLanguage { code: String },
    TogglePerformance { enabled: bool },
    SetPreloadJobs { jobs: u32 },
    SetCustomRuntime { env_vars: String, launch_args: String },
    SetShareSaves { enabled: bool },
    SetRuntimeEnabled { id: String, enabled: bool },
    FindRuntimeFolder,
    OpenSavesFolder,
    ScanSaves,
    ImportSaves { source_path: String },
    BrowseImportSaves,
    RestoreSettings,
    SelectRuntime { id: Option<String> },
    FetchRuntimeReleases { runtime: String },
    AddRuntime { kind: String, name: String, value: String },
    RemoveRuntime { id: String },
    SetFavoriteMods { ids: Vec<String> },
    BrowseVictory,
    PickFile { target: String },
    PickGameExe,
    /// The folder picker, for the game's folder.
    PickGameFolder,
    /// A path the player pasted or typed: the game exe, its folder, or a file in it.
    GamePath { path: String },
    Switch,
    PlayAgain,
    /// Structured UI layout / modal / JS-error diagnostic from the WebView2 page.
    UiDiag {
        event: String,
        detail: String,
        #[serde(default)]
        anomaly: bool,
    },
    OpenLog,
    Close,
    OpenUrl { url: String },
    StoreRefresh,
    StoreInstall { id: String },
    StoreRemove { id: String },
    /// Replace an installed superseded mod with its successor.
    StoreMigrate { id: String },
    StoreUpgradeAll,
    /// Put back a kept build of an installed mod (`file`) and pin it.
    ModRollback { file: String, sha256: String },
    /// Let a rolled-back mod update again.
    ModUnpin { file: String },
    /// Beta versions of store mod `id` on or off.
    StoreSetBeta { id: String, enabled: bool },
    /// Beta versions for every mod without its own choice.
    StoreSetBetaDefault { enabled: bool },
    ModsRefresh,
    ModToggle { name: String, enabled: bool },
    ModUninstall { name: String },
    ModSaveConfig { name: String, config: String },
    ModSetKeybind { name: String, action: String, binding: String },
    ModResetKeybind { name: String, action: String },
    /// Rebinds the primary in-game VIper overlay hotkey (`"F10"`, `"Ctrl+Shift+O"`, or `"none"`).
    SetOverlayHotkey { binding: String },
    /// Toggles a key/chord in or out of `%LOCALAPPDATA%\VIper\reserved_keys.txt`.
    ToggleReservedKey { key: String },
    /// Resets `%LOCALAPPDATA%\VIper\reserved_keys.txt` back to the default `["F1"]`.
    ResetReservedKeys,
    /// Suppresses the 16 ms overlay root-key toggle while Key Bindings is actively capturing a key.
    SetKeyCapturing { active: bool },
    AutoAssignKeybinds,
    ModListFiles { req_id: String, subdir: String },
    ModReadFile { req_id: String, path: String },
    ModImportFile { req_id: String, subdir: String },
    SubmitSuggestion {
        name: String,
        version: String,
        description: String,
        author_name: String,
        /// Private contact for moderators (required by the server; may be omitted only for a
        /// new version of a mod that already has one on file).
        #[serde(default)]
        discord_username: String,
        #[serde(default)]
        author_github: String,
        #[serde(default)]
        author_discord: String,
        #[serde(default)]
        author_x: String,
        #[serde(default)]
        author_website: String,
        #[serde(default)]
        video_url: String,
        #[serde(default)]
        source: String,
        #[serde(default)]
        closed_source: bool,
        dll_path: String,
        #[serde(default)]
        ui_path: String,
        #[serde(default)]
        thumbnail_path: String,
        /// A new version of this live mod (My Mods); empty for a new mod.
        #[serde(default)]
        updates_mod_id: String,
        /// `"viper"` (default) or `"vise"`.
        #[serde(default = "default_viper_framework")]
        framework: String,
    },
    ViseUpdate,
    ViseSetAlwaysLoad { enabled: bool },
    ViseToggleBundled { file: String, enabled: bool },
    ViseOpenFolder,
    DevRefresh,
    DevSignIn { token: String },
    DevSignOut,
    DevShowToken { show: bool },
    DevEdit {
        id: String,
        name: String,
        description: String,
        #[serde(default)]
        author_name: String,
        #[serde(default)]
        source: String,
        #[serde(default)]
        closed_source: bool,
        #[serde(default)]
        license: String,
        #[serde(default)]
        thumbnail_path: String,
    },
    DevWithdraw { id: String },
    DevDismissRejected { id: String },
    /// In-game overlay: hot-reload pending mod / config / keybind changes via `viper_core.dll`.
    ApplyChanges,
    /// In-game overlay: hide the overlay and return focus/controls to the game.
    CloseOverlay,
    /// In-game overlay: device-pixel rectangle of the centered modal card (for the rounded DWM blur backdrop).
    OverlayRect { x: i32, y: i32, w: i32, h: i32, radius: i32 },
    /// Per-mod keypress emulation/remap rules (`key_remaps.toml`).
    KeyRemapSave {
        #[serde(default)]
        id: Option<String>,
        mod_name: String,
        trigger: String,
        emulate: String,
        #[serde(default)]
        label: String,
    },
    KeyRemapDelete { id: String },
    /// Mod & keybinding profiles (`profiles.json`).
    ProfileCreate { name: String },
    ProfileSave { id: String },
    ProfileLoad { id: String },
    ProfileDelete { id: String },
}

/// Fallback Win32 child controls (used only if WebView2 fails to initialize).
struct Win32Fallback {
    step_labels: Vec<(HWND, HWND)>,
    status: HWND,
    bar: HWND,
    close: HWND,
    open_log: HWND,
    play: HWND,
    no_mods: HWND,
    mods_folder: HWND,
    beta: HWND,
    switch: HWND,
    /// "Runtime: ..." under the buttons: the runtime this launcher starts.
    credit: HWND,
    /// "Update to vX" (click-to-apply), shown while a newer launcher is offered.
    update: HWND,
}

struct Shared {
    steps: Vec<(String, State)>,
    status_text: String,
    download: Option<(u64, Option<u64>)>,
    fallback: Option<Win32Fallback>,
    /// The VIper folder where settings (beta, runtimes) are saved.
    program_dir: Option<PathBuf>,
    beta_enabled: bool,
    upload_logs: bool,
    show_console: bool,
    offline_mode: bool,
    favorite_mods: Vec<String>,
    performance_mode: bool,
    preload_jobs: u32,
    ram_gb: Option<u64>,
    vram_gb: Option<u64>,
    perf_recommended: bool,
    perf_recommended_jobs: u32,
    has_settings_backup: bool,
    custom_env_vars: String,
    custom_launch_args: String,
    share_saves: bool,
    your_runtimes: Vec<viper_patch::loader::RuntimeView>,
    saves_import: Option<crate::saves::ImportReport>,
    running: Option<viper_patch::loader::StatusFile>,
    active_saves_path: Option<String>,
    detected_saves: Vec<crate::saves::DetectedSaveSource>,
    selected_runtime: Option<String>,
    default_victory_version: Option<String>,
    victory_releases: Vec<crate::emulator::VictoryRelease>,
    managed_versions: std::collections::HashMap<crate::runtime::ManagedRuntime, String>,
    managed_releases: std::collections::HashMap<crate::runtime::ManagedRuntime, Vec<crate::emulator::VictoryRelease>>,
    managed_releases_fetched: std::collections::HashSet<crate::runtime::ManagedRuntime>,
    runtime_recommendation: Option<crate::runtime_detect::RuntimeRecommendation>,
    runtimes: Vec<RuntimeEntry>,
    runtime_versions: std::collections::HashMap<String, String>,
    update_available: Option<Offer>,
    switch_offer: Option<Switch>,
    /// The player chose to switch from the problem screen.
    switch_chosen: bool,
    /// The player chose "Play Again" from the problem screen.
    play_again_chosen: bool,
    /// While the choices are up: who gets the answer (waits indefinitely until clicked).
    choosing: Option<Sender<Choice>>,
    /// While waiting at "Finding your game": who gets the chosen `.exe` path.
    waiting_for_game: Option<Sender<PathBuf>>,
    /// Game `.exe` picked by the user via the drawer before pressing Play.
    selected_game_exe: Option<PathBuf>,
    /// The game folder & mods folder.
    game_dir: Option<PathBuf>,
    mods_dir: Option<PathBuf>,
    store_mods: Vec<UiStoreMod>,
    store_loading: bool,
    store_error: Option<String>,
    store_busy_id: Option<String>,
    installed_mods: Vec<UiInstalledMod>,
    suggestion_submitting: bool,
    suggestion_result: Option<String>,
    suggestion_error: Option<String>,
    /// The marketplace developer token (Windows Credential Manager), never sent to the UI unasked.
    dev_token: Option<String>,
    dev_loading: bool,
    dev_busy: bool,
    dev_error: Option<String>,
    dev_account: Option<serde_json::Value>,
    dev_token_shown: bool,
    /// The player's session token (Windows Credential Manager), never sent to the UI.
    account_token: Option<String>,
    account: Option<crate::account::Account>,
    account_loading: bool,
    account_busy: bool,
    account_error: Option<String>,
    paid_mods: Vec<crate::account::PaidMod>,
    owned_mods: Vec<String>,
    purchases_loading: bool,
    purchases_error: Option<String>,
    player_drops: Vec<crate::account::PlayerDrop>,
    player_drop_busy_id: Option<String>,
    toast: Option<String>,
    game_find_error: Option<String>,
    game_finding: bool,
    vise: viper_patch::vise::ViseStatus,
    vise_busy: bool,
    vise_latest_version: Option<String>,
    failed: bool,
    ready_since: Option<Instant>,
    /// The game's process, whose window closes this one.
    game_pid: u32,
    /// Seconds after Play of the last "no game window yet" note in the log (0: none yet).
    game_wait_noted: u64,
    /// The game's process and every process it started, followed while it starts (it can restart
    /// itself into a new process).
    game_tree: crate::system::Tree,
    /// Told when the window is gone.
    closed: Option<Sender<()>>,
    log: PathBuf,
    overlay_mode: bool,
    overlay_open: bool,
    overlay_connected: bool,
    overlay_hotkey: String,
    reserved_keys: Vec<String>,
    pending_changes: Vec<String>,
    applying_changes: bool,
    apply_result: Option<crate::core_ipc::ApplyResult>,
    live_mods: Vec<crate::core_ipc::LiveModInfo>,
    key_remaps: Vec<crate::keybinds::KeyRemapRule>,
    profiles: Vec<crate::profiles::ModProfile>,
}

// SAFETY: the handles are only used on the window's thread; the rest is plain data.
unsafe impl Send for Shared {}

impl Shared {
    /// A window's state before anything is known.
    fn blank(steps: Vec<(String, State)>, fallback: Option<Win32Fallback>, log: PathBuf, closed: Sender<()>) -> Shared {
        Shared {
            steps,
            status_text: String::new(),
            download: None,
            fallback,
            program_dir: None,
            beta_enabled: false,
            upload_logs: false,
            show_console: false,
            offline_mode: false,
            performance_mode: false,
            favorite_mods: Vec::new(),
            preload_jobs: 0,
            ram_gb: None,
            vram_gb: None,
            perf_recommended: false,
            perf_recommended_jobs: 4,
            has_settings_backup: false,
            custom_env_vars: String::new(),
            custom_launch_args: String::new(),
            share_saves: true,
            your_runtimes: Vec::new(),
            saves_import: None,
            running: None,
            active_saves_path: crate::saves::shared_saves_dir().map(|p| p.display().to_string()),
            detected_saves: Vec::new(),
            selected_runtime: None,
            default_victory_version: None,
            victory_releases: Vec::new(),
            managed_versions: std::collections::HashMap::new(),
            managed_releases: std::collections::HashMap::new(),
            managed_releases_fetched: std::collections::HashSet::new(),
            runtime_recommendation: None,
            runtimes: Vec::new(),
            runtime_versions: std::collections::HashMap::new(),
            update_available: None,
            switch_offer: None,
            switch_chosen: false,
            play_again_chosen: false,
            choosing: None,
            waiting_for_game: None,
            selected_game_exe: None,
            game_dir: None,
            mods_dir: None,
            store_mods: Vec::new(),
            store_loading: false,
            store_error: None,
            store_busy_id: None,
            installed_mods: Vec::new(),
            suggestion_submitting: false,
            suggestion_result: None,
            suggestion_error: None,
            dev_token: crate::dev_account::load_token(),
            dev_loading: false,
            dev_busy: false,
            dev_error: None,
            dev_account: None,
            dev_token_shown: false,
            account_token: crate::account::load_token(),
            account: None,
            account_loading: false,
            account_busy: false,
            account_error: None,
            paid_mods: Vec::new(),
            owned_mods: Vec::new(),
            purchases_loading: false,
            purchases_error: None,
            player_drops: Vec::new(),
            player_drop_busy_id: None,
            toast: None,
            game_find_error: None,
            game_finding: false,
            vise: viper_patch::vise::status(&mods_base(), &[], None, false),
            vise_busy: false,
            vise_latest_version: None,
            failed: false,
            ready_since: None,
            game_pid: 0,
            game_wait_noted: 0,
            game_tree: crate::system::Tree::default(),
            closed: Some(closed),
            log,
            overlay_mode: false,
            overlay_open: false,
            overlay_connected: false,
            overlay_hotkey: viper_patch::update::overlay_hotkey(&viper_patch::cli::program_dir()),
            reserved_keys: viper_patch::update::reserved_keys_in(&mods_base()),
            pending_changes: Vec::new(),
            applying_changes: false,
            apply_result: None,
            live_mods: Vec::new(),
            key_remaps: crate::keybinds::load_key_remaps(&mods_base()),
            profiles: crate::profiles::load_profiles(&mods_base()),
        }
    }

    /// Takes over from the previous window's state everything that outlives a window: the game
    /// folder and its mods, the store catalog, runtimes and every setting. Per-window parts (steps,
    /// status, fallback controls, waiting senders, the game's pid, problem text) stay fresh. The
    /// installed mods are scanned again, since the game run may have changed the mods folder.
    fn keep_from(&mut self, old: Shared) {
        self.program_dir = old.program_dir;
        self.beta_enabled = old.beta_enabled;
        self.upload_logs = old.upload_logs;
        self.show_console = old.show_console;
        self.offline_mode = old.offline_mode;
        self.performance_mode = old.performance_mode;
        self.favorite_mods = old.favorite_mods;
        self.preload_jobs = old.preload_jobs;
        self.ram_gb = old.ram_gb;
        self.vram_gb = old.vram_gb;
        self.perf_recommended = old.perf_recommended;
        self.perf_recommended_jobs = old.perf_recommended_jobs;
        self.has_settings_backup = old.has_settings_backup;
        self.custom_env_vars = old.custom_env_vars;
        self.custom_launch_args = old.custom_launch_args;
        self.share_saves = old.share_saves;
        self.your_runtimes = old.your_runtimes;
        self.running = old.running;
        self.active_saves_path = old.active_saves_path;
        self.detected_saves = old.detected_saves;
        self.selected_runtime = old.selected_runtime;
        self.default_victory_version = old.default_victory_version;
        self.victory_releases = old.victory_releases;
        self.managed_versions = old.managed_versions;
        self.managed_releases = old.managed_releases;
        self.managed_releases_fetched = old.managed_releases_fetched;
        self.runtime_recommendation = old.runtime_recommendation;
        self.runtimes = old.runtimes;
        self.runtime_versions = old.runtime_versions;
        self.update_available = old.update_available;
        self.selected_game_exe = old.selected_game_exe;
        self.game_dir = old.game_dir;
        self.mods_dir = old.mods_dir;
        self.store_mods = old.store_mods;
        self.store_error = old.store_error;
        self.dev_account = old.dev_account;
        self.account = old.account;
        self.paid_mods = old.paid_mods;
        self.owned_mods = old.owned_mods;
        self.player_drops = old.player_drops;
        self.vise_latest_version = old.vise_latest_version;
        self.overlay_hotkey = old.overlay_hotkey;
        self.reserved_keys = viper_patch::update::reserved_keys_in(&mods_base());
        refresh_vise_in_state(self);
        // Play may have seeded a built-in since the catalog was read: work out what is installed now.
        if let Some(dir) = Some(mods_base()) {
            mark_installed(&dir, &mut self.store_mods);
        }
        self.installed_mods = match &Some(mods_base()) {
            Some(dir) => scan_installed_mods(dir, &self.store_mods),
            None => old.installed_mods,
        };
    }
}


static STATE: OnceLock<Mutex<Shared>> = OnceLock::new();

struct OverlayHostState {
    game_pid: u32,
    game_proc: Option<windows_sys::Win32::Foundation::HANDLE>,
    game_hwnd: HWND,
    backdrop: HWND,
    panel_rect: Option<(i32, i32, i32, i32, i32)>,
    badge: Option<crate::overlay::win::BadgeWindow>,
    core_ipc: crate::core_ipc::CoreIpc,
    open: bool,
    root_key: viper_loader::RootKeyDetector,
    started: Instant,
    last_rect: RECT,
    esc_was_down: bool,
    mods_count: usize,
    log: Option<std::fs::File>,
}

fn overlay_log(host: &mut OverlayHostState, msg: &str) {
    use std::io::Write;
    if let Some(f) = host.log.as_mut() {
        let _ = writeln!(f, "[{:>8} ms] {msg}", host.started.elapsed().as_millis());
        let _ = f.flush();
    }
}

thread_local! {
    static WEBVIEW: RefCell<Option<WebView>> = const { RefCell::new(None) };
    static WEB_CONTEXT: RefCell<Option<wry::WebContext>> = const { RefCell::new(None) };
    static OVERLAY_HOST: RefCell<Option<OverlayHostState>> = const { RefCell::new(None) };
}

/// Marks a pending live change in overlay mode so the "Apply Changes" button appears.
/// Exposed as `pub(crate)` so sibling features (e.g. VISE mod toggles/installs) can use the same
/// hot-reload queue.
fn mark_pending_change(s: &mut Shared, label: impl Into<String>) {
    if !s.overlay_mode {
        return;
    }
    let label = label.into();
    if s.pending_changes.last().map(String::as_str) != Some(label.as_str()) {
        s.pending_changes.push(label);
    }
    s.apply_result = None;
}

/// What painting and re-entrant window messages need, kept outside the `STATE` lock so COM STA
/// message pumping during WebView2 calls can never self-deadlock on `STATE`.
static PAINT_BG: AtomicIsize = AtomicIsize::new(0);
static PAINT_STATUS: AtomicIsize = AtomicIsize::new(0);
static PAINT_FAILED: AtomicBool = AtomicBool::new(false);
static WINDOW_DPI: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(96);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn state() -> std::sync::MutexGuard<'static, Shared> {
    STATE.get().expect("window state").lock().unwrap_or_else(|e| e.into_inner())
}

struct ParentHwnd(HWND);

impl HasWindowHandle for ParentHwnd {
    fn window_handle(&self) -> Result<WindowHandle<'_>, raw_window_handle::HandleError> {
        let nz = NonZeroIsize::new(self.0 as isize).ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = Win32WindowHandle::new(nz);
        // SAFETY: `self.0` is a live HWND owned by this thread for the duration of the call.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

/// Asks Windows 10/11 DWM to draw a dark titlebar for `hwnd`. Fails harmlessly on older builds.
fn enable_dark_titlebar(hwnd: HWND) {
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: HWND,
            attr: u32,
            value: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    let dark: i32 = 1;
    // SAFETY: valid HWND and 4-byte BOOL attribute value.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            size_of::<i32>() as u32,
        );
    }
}

/// Initializes STA COM on the current thread (required by WebView2).
fn init_com_sta() {
    #[link(name = "ole32")]
    extern "system" {
        fn OleInitialize(reserved: *mut std::ffi::c_void) -> i32;
    }
    // SAFETY: plain STA COM initialization on our dedicated UI thread.
    unsafe {
        let _ = OleInitialize(null_mut());
    }
}

/// Splits `"Trouble with VIper 0.2.0? <a>Go back to VIper 0.1.5</a>"` into `(prefix, link)`.
fn split_switch_link(s: &str) -> UiSwitchOffer {
    if let (Some(a), Some(b)) = (s.find("<a>"), s.find("</a>")) {
        if a + 3 <= b {
            return UiSwitchOffer {
                prefix: s[..a].trim().to_owned(),
                link: s[a + 3..b].trim().to_owned(),
            };
        }
    }
    UiSwitchOffer {
        prefix: String::new(),
        link: s.to_owned(),
    }
}

const MARKETPLACE_STATE_FILE: &str = ".viper-marketplace.json";

#[derive(Clone, Default, Serialize, Deserialize)]
struct MarketplaceRecord {
    file: String,
    name: String,
    version: String,
    sha256: String,
    /// Asset files installed with the mod (paths relative to the mods folder).
    #[serde(default)]
    assets: Vec<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct MarketplaceState {
    #[serde(default)]
    installed: std::collections::BTreeMap<String, MarketplaceRecord>,
}

impl MarketplaceState {
    fn load(mods_dir: &Path) -> Self {
        std::fs::read_to_string(mods_dir.join(MARKETPLACE_STATE_FILE))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }
    fn save(&self, mods_dir: &Path) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = viper_patch::fetch::write_atomic(&mods_dir.join(MARKETPLACE_STATE_FILE), text.as_bytes());
        }
    }
}

fn file_sha256_hex(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| viper_patch::signed::sha256_hex(&b))
}

/// The version of the copy of DLL `file` the player uses, as this launcher's records know it (by
/// its SHA-256: the marketplace record, the signed store's, VIper's own built-in copy), else "".
/// Labels a build kept for rollback.
fn installed_version_label(game_dir: &Path, file: &str) -> String {
    let Some(sha) = viper_patch::rollback::player_copy(game_dir, file).and_then(|p| file_sha256_hex(&p)) else {
        return String::new();
    };
    let mods_dir = viper_patch::mods::dir(game_dir);
    let mp = MarketplaceState::load(&mods_dir);
    // Exact SHA-256 matches (marketplace or signed store) always win over hashless legacy records,
    // so an old empty-hash record in `.viper-marketplace.json` can never shadow a newer install.
    mp.installed
        .values()
        .find(|r| r.file.eq_ignore_ascii_case(file) && r.sha256.eq_ignore_ascii_case(&sha))
        .map(|r| r.version.clone())
        .or_else(|| {
            viper_patch::store::State::load(game_dir).ok().and_then(|st| {
                st.installed
                    .values()
                    .find(|i| i.file.eq_ignore_ascii_case(file) && i.sha256.eq_ignore_ascii_case(&sha))
                    .map(|i| i.version.clone())
            })
        })
        .or_else(|| viper_patch::mods::built_in_version(game_dir, file))
        .or_else(|| {
            mp.installed
                .values()
                .find(|r| r.file.eq_ignore_ascii_case(file) && r.sha256.is_empty())
                .map(|r| r.version.clone())
        })
        .unwrap_or_default()
}

/// Keeps `mods/.viper-marketplace.json` in sync after a signed-store install or upgrade, so stale
/// version/hash entries from earlier installs never keep showing an old version or "Update" badge.
fn sync_marketplace_from_store(game_dir: &Path, id: &str, name_hint: Option<&str>) {
    let Ok(st) = viper_patch::store::State::load(game_dir) else {
        return;
    };
    let Some(inst) = st.installed.get(id) else {
        return;
    };
    let mods_dir = viper_patch::mods::dir(game_dir);
    let mut mp = MarketplaceState::load(&mods_dir);
    let prev = mp.installed.get(id).cloned();
    if let Some(ref p) = prev {
        remove_renamed_mod_file(&mods_dir, &p.file, &inst.file);
    }
    let name = name_hint
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| prev.as_ref().map(|p| p.name.clone()).filter(|s| !s.is_empty()))
        .unwrap_or_else(|| default_display_name(mod_stem(&inst.file)));
    let assets = prev.map(|p| p.assets).unwrap_or_default();
    mp.installed.insert(
        id.to_string(),
        MarketplaceRecord {
            file: inst.file.clone(),
            name,
            version: inst.version.clone(),
            sha256: inst.sha256.clone(),
            assets,
        },
    );
    mp.save(&mods_dir);
}

/// Cleans `mods/.viper-marketplace.json`, `.ui.html`, and assets after `store::remove` removes a mod.
fn forget_marketplace_record(game_dir: &Path, id: &str, file_hint: Option<&str>) {
    let mods_dir = viper_patch::mods::dir(game_dir);
    let mut mp = MarketplaceState::load(&mods_dir);
    let removed_rec = mp.installed.remove(id);
    if let Some(ref rec) = removed_rec {
        remove_mod_assets(&mods_dir, &rec.assets);
        let _ = std::fs::remove_file(mods_dir.join(format!("{}.ui.html", mod_stem(&rec.file))));
    }
    if let Some(file) = file_hint.filter(|f| is_safe_mod_file(f)) {
        let _ = std::fs::remove_file(mods_dir.join(format!("{}.ui.html", mod_stem(file))));
        mp.installed.retain(|_, r| !r.file.eq_ignore_ascii_case(file));
    }
    mp.save(&mods_dir);
}

/// Rolls DLL `file` back to its kept build `sha256` (`viper_patch::rollback::restore`: checked
/// against its recorded SHA-256, the current build kept, settings untouched, pinned) and brings
/// this launcher's marketplace record along. A build of a mod the store merged into another one
/// comes back as that mod again, and the mod that took it over is turned off so the two don't
/// fight over the same game state. Returns the message for the player.
fn rollback_mod(game_dir: &Path, file: &str, sha256: &str, catalog: &[UiStoreMod]) -> Result<String, String> {
    if !is_safe_mod_file(file) {
        return Err(tr!("native.mods.invalidFileName", file = file));
    }
    let current = installed_version_label(game_dir, file);
    let b = viper_patch::rollback::restore(game_dir, file, sha256, &current)?;
    let mods_dir = viper_patch::mods::dir(game_dir);
    let mut st = MarketplaceState::load(&mods_dir);
    let id = st
        .installed
        .iter()
        .find(|(_, r)| r.file.eq_ignore_ascii_case(file))
        .map(|(id, _)| id.clone())
        .or_else(|| (!b.id.is_empty()).then(|| b.id.clone()));
    let name = catalog
        .iter()
        .find(|m| m.file.eq_ignore_ascii_case(file))
        .map(|m| m.name.clone())
        .unwrap_or_else(|| default_display_name(mod_stem(file)));
    if let Some(id) = id {
        let rec = st.installed.entry(id).or_insert_with(|| MarketplaceRecord {
            file: file.to_string(),
            name: name.clone(),
            version: String::new(),
            sha256: String::new(),
            assets: Vec::new(),
        });
        rec.version = b.version.clone();
        rec.sha256 = b.sha256.clone();
        st.save(&mods_dir);
    }
    let mut turned_off = None;
    if !b.replaced_by.is_empty() {
        if let Some(succ) = catalog.iter().find(|m| m.id == b.replaced_by && is_safe_mod_file(&m.file)) {
            let on = mods_dir.join(&succ.file);
            if on.is_file() && std::fs::rename(&on, mods_dir.join(format!("{}.disabled", succ.file))).is_ok() {
                turned_off = Some(succ.name.clone());
            }
        }
    }
    Ok(match turned_off {
        Some(successor) => tr!("native.mods.rolledBackSuccessorOff", name = name, version = b.version, successor = successor),
        None => tr!("native.mods.rolledBack", name = name, version = b.version),
    })
}

/// `message` (a whole translated sentence about the failed file operation), with the advice for a
/// folder Windows won't let VIper write to when that's why it failed.
fn io_failed(message: String, err: &std::io::Error) -> String {
    if viper_patch::fetch::is_permission_denied(err) {
        tr!("native.io.permissionDenied", message = message)
    } else {
        message
    }
}

fn default_display_name(stem: &str) -> String {
    if stem.eq_ignore_ascii_case("viper_trainer") {
        "Default Mod".to_string()
    } else if stem.eq_ignore_ascii_case("viper_model_replacement") {
        "Model Swapper".to_string()
    } else {
        stem.to_string()
    }
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title>")? + "<title>".len();
    let end = start + lower[start..].find("</title>")?;
    let title = decode_html_entities(html[start..end].trim());
    if title.is_empty() || title.len() > 64 {
        None
    } else {
        Some(title)
    }
}

/// Decodes the character references a page `<title>` uses (`&amp;`, `&lt;`, `&#39;`, `&#x2019;`,
/// ...), so "Keyboard &amp; Mouse Settings" reads "Keyboard & Mouse Settings". Unknown ones stay.
fn decode_html_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.find(';').filter(|&j| j <= 10).and_then(|j| {
            let name = &rest[1..j];
            let ch = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => name
                    .strip_prefix("#x")
                    .or_else(|| name.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            };
            ch.map(|c| (c, j))
        });
        match decoded {
            Some((c, j)) => {
                out.push(c);
                rest = &rest[j + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn safe_mods_subpath(mods_dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = mods_dir.to_path_buf();
    for seg in rel.replace('\\', "/").split('/') {
        let seg = seg.trim();
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains(':') || seg.contains('\0') {
            return None;
        }
        out.push(seg);
    }
    Some(out)
}

fn base64_encode(bytes: &[u8]) -> String {
    const TAB: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TAB[((n >> 18) & 63) as usize] as char);
        out.push(TAB[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TAB[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TAB[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Scans `game_dir/mods` for enabled (`.dll`) and disabled (`.dll.disabled`) mods, their TOML
/// configs, version info against the Marketplace catalog, and optional custom UI HTML.
fn scan_installed_mods(game_dir: &Path, store_mods: &[UiStoreMod]) -> Vec<UiInstalledMod> {
    let mods_dir = viper_patch::mods::dir(game_dir);
    let _ = crate::keybinds::ensure_auto_assigned_menu_keys(&mods_dir);
    let store_state = viper_patch::store::State::load(game_dir).unwrap_or_default();
    let mp_state = MarketplaceState::load(&mods_dir);
    let prefs = viper_patch::rollback::Prefs::load(game_dir);
    let kept = viper_patch::rollback::list_all(game_dir);
    let Ok(entries) = std::fs::read_dir(&mods_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let lower = file_name.to_ascii_lowercase();
        let (enabled, dll_name) = if lower.ends_with(".dll") {
            (true, file_name.clone())
        } else if let Some(stripped) = lower.strip_suffix(".disabled") {
            if !stripped.ends_with(".dll") {
                continue;
            }
            let dll_name = file_name[..file_name.len() - ".disabled".len()].to_string();
            // `x.dll` and `x.dll.disabled` side by side: one mod, the enabled copy wins (the next
            // update removes the stale one). Listing both showed the mod twice under one name.
            if mods_dir.join(&dll_name).is_file() {
                continue;
            }
            (false, dll_name)
        } else {
            continue;
        };
        let stem = dll_name
            .strip_suffix(".dll")
            .or_else(|| dll_name.strip_suffix(".DLL"))
            .unwrap_or(&dll_name)
            .to_string();
        let size = entry.metadata().map_or(0, |m| m.len());
        let dll_bytes = std::fs::read(&path).ok();
        let native = dll_bytes.as_deref().is_some_and(viper_patch::mods::is_native_dll);
        let buttons = if native {
            Vec::new()
        } else {
            dll_bytes
                .as_deref()
                .map(crate::keybinds::read_mod_buttons_from_bytes)
                .unwrap_or_default()
        };
        let config_text = std::fs::read_to_string(mods_dir.join(format!("{stem}.toml"))).unwrap_or_default();
        let custom_ui_html = std::fs::read_to_string(mods_dir.join(format!("{stem}.ui.html")))
            .or_else(|_| std::fs::read_to_string(mods_dir.join(&stem).join("ui.html")))
            .ok();
        let current_sha = file_sha256_hex(&path);
        let mp_match = mp_state
            .installed
            .iter()
            .find(|(_, r)| r.file.eq_ignore_ascii_case(&dll_name));
        let store_match = store_state
            .installed
            .iter()
            .find(|(_, i)| i.file.eq_ignore_ascii_case(&dll_name));
        // VIper's own K&M copy is not the store's K&M fork, which shares the file name (see
        // `fetch_store_mods`): unless the fork was installed, don't pair the two.
        let builtin_kbm = dll_name.eq_ignore_ascii_case(viper_patch::mods::BUILT_IN_KBM_FILE)
            && mp_match.is_none()
            && store_match.is_none()
            && viper_patch::mods::built_in_version(game_dir, &dll_name).is_some();
        let catalog_match = store_mods
            .iter()
            .find(|m| m.file.eq_ignore_ascii_case(&dll_name))
            .filter(|m| !builtin_kbm || m.installed.is_some());

        let store_id = catalog_match
            .map(|m| m.id.clone())
            .or_else(|| mp_match.map(|(id, _)| id.clone()))
            .or_else(|| store_match.map(|(id, _)| id.clone()));
        let display_name = catalog_match
            .map(|m| m.name.clone())
            .or_else(|| mp_match.map(|(_, r)| r.name.clone()).filter(|n| !n.is_empty()))
            .or_else(|| custom_ui_html.as_deref().and_then(extract_html_title))
            .unwrap_or_else(|| default_display_name(&stem));
        let latest_version = catalog_match.map(|m| m.version.clone());
        let mp_hash_ver = mp_match
            .filter(|(_, r)| current_sha.as_deref().is_some_and(|h| !r.sha256.is_empty() && r.sha256.eq_ignore_ascii_case(h)))
            .map(|(_, r)| r.version.clone());
        let store_hash_ver = store_match
            .filter(|(_, i)| current_sha.as_deref().is_some_and(|h| !i.sha256.is_empty() && i.sha256.eq_ignore_ascii_case(h)))
            .map(|(_, i)| i.version.clone());
        let installed_version = catalog_match
            .and_then(|m| m.installed.clone())
            .or(mp_hash_ver)
            .or(store_hash_ver)
            .or_else(|| store_match.map(|(_, i)| i.version.clone()))
            .or_else(|| mp_match.map(|(_, r)| r.version.clone()))
            .or_else(|| builtin_kbm.then(|| viper_patch::mods::built_in_version(game_dir, &dll_name)).flatten());
        let replaced_by = catalog_match.and_then(|c| catalog_successor(store_mods, c)).map(|n| UiReplacement {
            id: n.id.clone(),
            name: n.name.clone(),
            version: n.version.clone(),
        });
        let pinned = prefs.pin(&dll_name).map(|p| p.version.clone());
        // Rolled back: no update offered until the player unpins it or picks Update.
        let has_update = pinned.is_none()
            && (replaced_by.is_some()
                || match (catalog_match, installed_version.as_deref()) {
                    (Some(c), Some(inst)) => viper_patch::signed::wants_update(inst, &c.version) && c.compatible,
                    _ => false,
                });
        let latest_version = replaced_by.as_ref().map(|r| r.version.clone()).or(latest_version);
        let rollback = kept
            .iter()
            .filter(|b| b.file.eq_ignore_ascii_case(&dll_name))
            .filter(|b| !current_sha.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&b.sha256)))
            .map(|b| UiBackup {
                version: b.version.clone(),
                sha256: b.sha256.clone(),
                saved: b.saved,
            })
            .collect();
        let beta_opt_in = store_id.as_deref().is_some_and(|id| prefs.wants_beta(id));
        let beta_version = catalog_match.and_then(|c| c.live_beta()).map(|b| b.version.clone());
        let retired = store_id
            .as_deref()
            .map(|id| {
                kept.iter()
                    .filter(|b| b.replaced_by == id && viper_patch::rollback::player_copy(game_dir, &b.file).is_none())
                    .map(|b| UiRetired {
                        file: b.file.clone(),
                        name: store_mods
                            .iter()
                            .find(|m| m.file.eq_ignore_ascii_case(&b.file))
                            .map(|m| m.name.clone())
                            .unwrap_or_else(|| default_display_name(mod_stem(&b.file))),
                        version: b.version.clone(),
                        sha256: b.sha256.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        out.push(UiInstalledMod {
            name: stem,
            display_name,
            file: dll_name,
            size,
            enabled,
            store_id,
            store_version: installed_version,
            latest_version,
            has_update,
            replaced_by,
            native,
            config_text,
            custom_ui_html,
            pinned,
            rollback,
            beta_opt_in,
            beta_version,
            retired,
            framework: "viper".into(),
            vise_kind: None,
            thumbnail_url: catalog_match.and_then(|c| c.thumbnail_url.clone()),
            buttons,
        });
    }

    // Also include VISE mods (`.asi`, `.luau`, `.zip`) managed under `<home>\vise\`.
    for vm in viper_patch::vise::scan_mods(game_dir) {
        let catalog_match = store_mods.iter().find(|m| {
            m.is_vise()
                && (vm.id.as_deref().is_some_and(|id| id == m.id)
                    || m.file.eq_ignore_ascii_case(&vm.file))
        });
        let store_id = catalog_match.map(|m| m.id.clone()).or(vm.id.clone());
        let display_name = catalog_match
            .map(|m| m.name.clone())
            .unwrap_or_else(|| default_display_name(mod_stem(&vm.file)));
        let latest_version = catalog_match.map(|m| m.version.clone());
        let installed_version = catalog_match
            .and_then(|m| m.installed.clone())
            .or(vm.version.clone());
        let has_update = match (catalog_match, installed_version.as_deref()) {
            (Some(c), Some(inst)) => viper_patch::signed::wants_update(inst, &c.version) && c.compatible,
            _ => false,
        };
        let key = store_id.as_deref().unwrap_or(&vm.file);
        out.push(UiInstalledMod {
            name: format!("vise:{key}"),
            display_name,
            file: vm.file,
            size: vm.size,
            enabled: vm.enabled,
            store_id,
            store_version: installed_version,
            latest_version,
            has_update,
            replaced_by: None,
            native: false,
            config_text: String::new(),
            custom_ui_html: None,
            pinned: None,
            rollback: Vec::new(),
            beta_opt_in: false,
            beta_version: None,
            retired: Vec::new(),
            framework: "vise".into(),
            vise_kind: Some(vm.kind.as_str().into()),
            thumbnail_url: catalog_match.and_then(|c| c.thumbnail_url.clone()),
            buttons: Vec::new(),
        });
    }

    out.sort_by(|a, b| a.display_name.to_ascii_lowercase().cmp(&b.display_name.to_ascii_lowercase()));
    out
}

fn mod_stem(file: &str) -> &str {
    for ext in [".dll", ".DLL", ".asi", ".ASI", ".luau", ".LUAU", ".zip", ".ZIP"] {
        if let Some(s) = file.strip_suffix(ext) {
            return s;
        }
    }
    file
}

fn is_safe_mod_file(file: &str) -> bool {
    !file.is_empty()
        && !file.contains('/')
        && !file.contains('\\')
        && !file.contains("..")
        && file.to_ascii_lowercase().ends_with(".dll")
}

/// Asset types a marketplace mod may ship next to its DLL (never code).
const ASSET_EXTS: &[&str] = &["glb", "tex", "png", "jpg", "jpeg", "json", "txt", "bin"];
/// Largest single asset accepted.
const MAX_ASSET: u64 = 64 << 20;

fn asset_path_ok(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    !rel.trim().is_empty()
        && !rel.starts_with('/')
        && !rel.starts_with('\\')
        && !rel.contains("..")
        && !rel.contains(':')
        && lower.rsplit_once('.').is_some_and(|(_, ext)| ASSET_EXTS.contains(&ext))
}

/// Downloads `m`'s assets into `mods_dir` (skipping files already there with the right SHA-256).
/// Returns their relative paths.
fn install_mod_assets(mods_dir: &Path, m: &UiStoreMod) -> Result<Vec<String>, String> {
    let mut done = Vec::new();
    for a in &m.assets {
        if !asset_path_ok(&a.path) || a.url.is_empty() || a.sha256.is_empty() || a.size > MAX_ASSET {
            return Err(tr!("native.mods.invalidAsset", name = m.name, path = a.path));
        }
        let dest = safe_mods_subpath(mods_dir, &a.path).ok_or_else(|| tr!("native.mods.invalidAssetPath", path = a.path))?;
        let have = file_sha256_hex(&dest).is_some_and(|h| h.eq_ignore_ascii_case(&a.sha256));
        if !have {
            let data = get_mod_file(&a.url, &a.path, a.size, &a.sha256)?;
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| io_failed(tr!("native.io.cannotCreate", path = parent.display(), error = e), &e))?;
            }
            viper_patch::fetch::write_atomic(&dest, &data)?;
        }
        done.push(a.path.clone());
    }
    Ok(done)
}

/// Removes asset files recorded for a marketplace mod or targeted player drop.
fn remove_mod_assets(mods_dir: &Path, assets: &[String]) {
    for rel in assets {
        if asset_path_ok(rel) || crate::account::is_safe_asset_rel_path(rel) {
            if let Some(p) = safe_mods_subpath(mods_dir, rel) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

/// Removes a previous marketplace DLL (and its UI) when a mod's file name changed between versions.
fn remove_renamed_mod_file(mods_dir: &Path, old_file: &str, new_file: &str) {
    if old_file.eq_ignore_ascii_case(new_file) || !is_safe_mod_file(old_file) {
        return;
    }
    let _ = std::fs::remove_file(mods_dir.join(old_file));
    let _ = std::fs::remove_file(mods_dir.join(format!("{old_file}.disabled")));
    let _ = std::fs::remove_file(mods_dir.join(format!("{}.ui.html", mod_stem(old_file))));
}

/// Writes a store mod's DLL over the copy the player uses: the enabled `file` when there is one,
/// else a disabled `file.disabled`, which stays disabled. A second copy under the other name is an
/// older install and is removed. Returns the path written.
fn place_mod_file(mods_dir: &Path, file: &str, data: &[u8]) -> Result<PathBuf, String> {
    let on = mods_dir.join(file);
    let off = mods_dir.join(format!("{file}.disabled"));
    let (dest, other) = if !on.exists() && off.exists() { (off, on) } else { (on, off) };
    viper_patch::fetch::write_atomic(&dest, data)?;
    if other.exists() {
        let _ = std::fs::remove_file(&other);
    }
    Ok(dest)
}

/// Install / Update of store mod `id`: the signed store index first (`store`), else the
/// marketplace catalog (`marketplace`). The index comes from a mirror that can lag the catalog
/// (it once still listed a mod's previous version for hours), so when the index's version is
/// older than the catalog's `cached` one the catalog build is installed as well: an Update click
/// ends on the version the launcher compares against, and its badge clears.
fn install_store_mod(
    id: &str,
    cached: Option<&UiStoreMod>,
    store: impl FnOnce() -> Result<String, String>,
    marketplace: impl FnOnce() -> Result<String, String>,
) -> String {
    match store() {
        Ok(v) => match cached.filter(|c| {
            !c.url.is_empty() && !c.sha256.is_empty() && viper_patch::signed::wants_update(&v, &c.version)
        }) {
            Some(_) => match marketplace() {
                Ok(msg) => msg,
                Err(e) => tr!("native.store.installedPartial", id = id, version = v, failedVersion = cached.map_or("", |c| c.version.as_str()), error = e),
            },
            None => tr!("native.store.installedId", id = id),
        },
        Err(store_err) => match marketplace() {
            Ok(msg) => msg,
            Err(cf_err) => tr!("native.store.installFailed", error = cf_err, storeError = store_err),
        },
    }
}

/// Downloads a mod file (DLL or asset, `name`) that must be `size` bytes with SHA-256 `sha256`:
/// from `url`, or from its mirrors when `url`'s host can't be reached (see `viper_patch::mirror`).
fn get_mod_file(url: &str, name: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    let mirrors = viper_patch::mirror::mod_file_mirrors(name, sha256);
    viper_patch::mirror::first_of(url, &mirrors, viper_patch::mirror::falls_back, |u| {
        viper_patch::fetch::get_checked(u, size, sha256)
    })
}

/// The marketplace catalog (`mods.json`). When viper-mods.com can't be reached (some internet
/// providers reset the TLS handshake with it), the mods come from the signed store index on its
/// mirrors instead ([`catalog_from_index`]).
fn fetch_cloudflare_catalog() -> Result<Vec<UiStoreMod>, String> {
    #[derive(Deserialize)]
    struct CfCatalog {
        #[serde(default)]
        mods: Vec<UiStoreMod>,
    }
    let bytes = match viper_patch::fetch::get(MARKETPLACE_JSON_URL, 1 << 20) {
        Ok(b) => b,
        Err(e) if viper_patch::mirror::falls_back(&e) => {
            return match viper_patch::store::fetch_published_index_unrecorded() {
                Ok(index) => {
                    eprintln!("VIper: {}; showing the store from the signed index on the mirrors", viper_patch::mirror::explain(MARKETPLACE_JSON_URL, e));
                    Ok(catalog_from_index(&index))
                }
                Err(index_err) => Err(tr!(
                    "native.store.catalogAndIndexFailed",
                    error = viper_patch::mirror::explain(MARKETPLACE_JSON_URL, e),
                    indexError = index_err
                )),
            };
        }
        Err(e) => return Err(e),
    };
    let catalog: CfCatalog =
        serde_json::from_slice(&bytes).map_err(|e| tr!("native.store.badCatalog", error = e))?;
    Ok(catalog.mods)
}

/// The catalog as the signed store index gives it (no thumbnails, tags, assets or download
/// counts, which only `mods.json` has). Mods built for another VIper ABI are marked incompatible.
fn catalog_from_index(index: &viper_patch::signed::StoreIndex) -> Vec<UiStoreMod> {
    index
        .mods
        .iter()
        .chain(index.vise_mods.iter())
        .filter(|m| !index.revoked.iter().any(|r| r.sha256.eq_ignore_ascii_case(&m.sha256)))
        .filter_map(|m| {
            let v = serde_json::json!({
                "id": m.id, "name": m.name, "version": m.version, "author": {"name": m.author},
                "description": m.description, "file": m.file, "size": m.size, "url": m.url,
                "sha256": m.sha256, "source": m.source, "license": m.license,
                "framework": m.framework,
                "compatible": viper_patch::store::runs_here(m),
                "beta": m.beta.as_ref().filter(|b| b.abi.is_none_or(|a| a == m.abi)).map(|b| serde_json::json!({
                    "version": b.version, "url": b.url, "sha256": b.sha256, "size": b.size,
                })),
            });
            serde_json::from_value::<UiStoreMod>(v).ok()
        })
        .collect()
}

fn install_mod_ui(mods_dir: &Path, file: &str, ui_url: Option<&str>) {
    let Some(url) = ui_url.map(str::trim).filter(|u| !u.is_empty()) else {
        return;
    };
    match viper_patch::fetch::get(url, 1 << 20) {
        Ok(bytes) => {
            let ui_dest = mods_dir.join(format!("{}.ui.html", mod_stem(file)));
            if let Err(e) = viper_patch::fetch::write_atomic(&ui_dest, &bytes) {
                eprintln!("VIper: could not write {}: {e}", ui_dest.display());
            }
        }
        Err(e) => {
            eprintln!("VIper: could not download UI from {url}: {e}");
        }
    }
}

/// The DLL of store mod `m`: a paid mod's through the account (`account::download_mod`, never a
/// mirror), any other from its public URL or the mirrors. Either way checked against `m`'s size and
/// SHA-256.
fn get_store_dll(m: &UiStoreMod, paid: bool) -> Result<Vec<u8>, String> {
    if paid {
        crate::account::download_mod(&m.id, &m.version, m.size, &m.sha256)
    } else {
        get_mod_file(&m.url, &m.file, m.size, &m.sha256)
    }
}

/// Fetches the latest catalog entry for `id` (applying the player's beta-channel prefs), falling
/// back to `cached` only when the network fetch fails.
fn fresh_catalog_mod(game_dir: &Path, id: &str, cached: Option<UiStoreMod>) -> Result<UiStoreMod, String> {
    match fetch_cloudflare_catalog() {
        Ok(mut list) => {
            apply_channels(&mut list, &viper_patch::rollback::Prefs::load(game_dir));
            if let Some(m) = list.into_iter().find(|m| m.id == id) {
                return Ok(m);
            }
            cached.ok_or_else(|| tr!("native.store.noSuchMod", id = id))
        }
        Err(e) => cached.ok_or(e),
    }
}

fn install_from_cloudflare(game_dir: &Path, id: &str, cached: Option<UiStoreMod>) -> Result<String, String> {
    let paid = crate::account::is_paid(id);
    // A paid mod has no public URL to download from: its SHA-256 is enough.
    let has_download = |m: &UiStoreMod| !m.sha256.is_empty() && (paid || !m.url.is_empty());
    // Always fetch the live catalog first so Update/Reinstall never installs a stale cached build.
    let m = fresh_catalog_mod(game_dir, id, cached)?;
    let validate_mod = |m: &UiStoreMod| -> Result<(), String> {
        if m.is_external() {
            return Err("This mod doesn't support VIper yet. Install it directly from developer.".into());
        }
        if m.is_vise() {
            viper_patch::signed::check_vise_mod_file(&m.file)
                .map_err(|_| tr!("native.mods.invalidFileName", file = m.file))?;
        } else if !is_safe_mod_file(&m.file) {
            return Err(tr!("native.mods.invalidFileName", file = m.file));
        }
        if let Some(min_v) = m.min_viper_version.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if viper_patch::signed::is_newer(min_v, env!("CARGO_PKG_VERSION")) {
                return Err(tr!(
                    "native.store.needsNewerViper",
                    name = m.name,
                    minVersion = min_v,
                    version = env!("CARGO_PKG_VERSION")
                ));
            }
        }
        if !has_download(m) {
            return Err(tr!("native.store.missingDownload", id = id));
        }
        Ok(())
    };
    validate_mod(&m)?;
    let data = get_store_dll(&m, paid)?;
    if m.is_vise() {
        let exts = detect_external_vise_for_home(game_dir);
        if viper_patch::vise::installed_version(game_dir).is_none() {
            // Auto-install built-in VISE on first VISE mod install so everyone with VIper can run it.
            let _ = viper_patch::vise::install_or_update(game_dir, &exts, false);
        }
        viper_patch::vise::install_store_mod(game_dir, &m.id, &m.version, &m.file, &data, &exts)?;
        return Ok(tr!("native.store.installed", name = m.name, version = m.version));
    }
    let mods_dir = viper_patch::mods::dir(game_dir);
    // Assets first: the DLL only goes in once everything it needs is there.
    let assets = install_mod_assets(&mods_dir, &m)?;
    let prev = installed_version_label(game_dir, &m.file);
    viper_patch::rollback::keep_before_replace(
        game_dir,
        &m.file,
        &m.sha256,
        viper_patch::rollback::Label { version: &prev, id: &m.id, replaced_by: "" },
        |l| eprintln!("{l}"),
    );
    place_mod_file(&mods_dir, &m.file, &data)?;
    install_mod_ui(&mods_dir, &m.file, m.ui_url.as_deref());
    let mut mp_state = MarketplaceState::load(&mods_dir);
    if let Some(prev) = mp_state.installed.get(&m.id) {
        remove_renamed_mod_file(&mods_dir, &prev.file, &m.file);
        let stale: Vec<String> = prev.assets.iter().filter(|a| !assets.contains(a)).cloned().collect();
        remove_mod_assets(&mods_dir, &stale);
    }
    mp_state.installed.insert(
        m.id.clone(),
        MarketplaceRecord {
            file: m.file.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            sha256: m.sha256.clone(),
            assets,
        },
    );
    mp_state.save(&mods_dir);
    let _ = viper_patch::store::record_installed(game_dir, &m.id, &m.file, &m.version, &m.sha256);
    Ok(tr!("native.store.installed", name = m.name, version = m.version))
}

fn remove_from_cloudflare(game_dir: &Path, id: &str, cached: Option<UiStoreMod>) -> Result<String, String> {
    let m = match cached {
        Some(m) if !m.file.is_empty() => m,
        _ => fetch_cloudflare_catalog()?
            .into_iter()
            .find(|m| m.id == id)
            .ok_or_else(|| tr!("native.store.noSuchMod", id = id))?,
    };
    if m.is_vise() {
        let exts = detect_external_vise_for_home(game_dir);
        viper_patch::vise::remove_mod(game_dir, &m.id, &exts)?;
        return Ok(tr!("native.store.removed", name = m.name));
    }
    if !is_safe_mod_file(&m.file) {
        return Err(tr!("native.mods.invalidFileName", file = m.file));
    }
    let mods_dir = viper_patch::mods::dir(game_dir);
    let active = mods_dir.join(&m.file);
    let disabled = mods_dir.join(format!("{}.disabled", m.file));
    let mut removed = false;
    for p in [&active, &disabled] {
        match std::fs::remove_file(p) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_failed(tr!("native.io.cannotDelete", path = p.display(), error = e), &e)),
        }
    }
    let ui_path = mods_dir.join(format!("{}.ui.html", mod_stem(&m.file)));
    let _ = std::fs::remove_file(&ui_path);
    let mut mp_state = MarketplaceState::load(&mods_dir);
    if let Some(rec) = mp_state.installed.remove(id) {
        remove_mod_assets(&mods_dir, &rec.assets);
    }
    mp_state.save(&mods_dir);
    let _ = viper_patch::store::forget_installed(game_dir, id, &m.file);
    if !removed {
        return Err(tr!("native.store.notInstalled", id = id));
    }
    Ok(tr!("native.store.removed", name = m.name))
}

/// `(id, sha256)` of every mod this launcher's marketplace records say it installed: those copies
/// count as the store's when the store replaces a mod.
fn marketplace_installs(game_dir: &Path) -> Vec<(String, String)> {
    MarketplaceState::load(&viper_patch::mods::dir(game_dir))
        .installed
        .into_iter()
        .map(|(id, r)| (id, r.sha256))
        .collect()
}

/// Swaps installed mods the signed store index lists as replaced for the mods that took them over
/// (`viper_patch::store::check_replaced`: installs the replacement, keeps on/off state and hotkeys,
/// removes the old store DLL, never a user's own build), then drops this launcher's records of the
/// ones swapped. Returns the index's replaced list (empty when it can't be read: nothing changes,
/// and it is tried again next time). The player is told through `viper_patch::store::take_notices`.
pub(crate) fn apply_store_replacements(game_dir: &Path) -> Vec<viper_patch::signed::Replaced> {
    let also = marketplace_installs(game_dir);
    match viper_patch::store::check_replaced(game_dir, &also, |l| println!("{l}")) {
        Ok(list) => {
            forget_replaced_records(game_dir, &list);
            list
        }
        Err(e) => {
            eprintln!("VIper: replaced mods not checked: {e}");
            Vec::new()
        }
    }
}

/// Drops the marketplace records (and assets no other mod uses) of replaced mods that are gone.
fn forget_replaced_records(game_dir: &Path, list: &[viper_patch::signed::Replaced]) {
    let mods_dir = viper_patch::mods::dir(game_dir);
    let mut st = MarketplaceState::load(&mods_dir);
    let mut changed = false;
    for r in list {
        if mods_dir.join(&r.file).exists() || mods_dir.join(format!("{}.disabled", r.file)).exists() {
            continue;
        }
        if let Some(rec) = st.installed.remove(&r.id) {
            let keep: Vec<String> = st.installed.values().flat_map(|x| x.assets.clone()).collect();
            let stale: Vec<String> = rec.assets.into_iter().filter(|a| !keep.contains(a)).collect();
            remove_mod_assets(&mods_dir, &stale);
            changed = true;
        }
    }
    if changed {
        st.save(&mods_dir);
    }
}

/// Puts in the settings page of a replacement the store installed (the signed index carries no
/// page), when the catalog has one and it isn't there yet.
fn install_missing_successor_uis(game_dir: &Path, catalog: &[UiStoreMod], list: &[viper_patch::signed::Replaced]) {
    let mods_dir = viper_patch::mods::dir(game_dir);
    for r in list {
        let Some(m) = catalog.iter().find(|m| m.id == r.replaced_by) else { continue };
        let installed = mods_dir.join(&m.file).is_file() || mods_dir.join(format!("{}.disabled", m.file)).is_file();
        if installed && !mods_dir.join(format!("{}.ui.html", mod_stem(&m.file))).exists() {
            install_mod_ui(&mods_dir, &m.file, m.ui_url.as_deref());
        }
    }
}

/// Adds a hidden stand-in catalog entry for every replaced mod the catalog no longer lists, so a
/// copy left in place (a user's own build, or a replacement that couldn't be installed yet) shows
/// "Replaced by ..." in the installed list.
fn add_replaced_stubs(catalog: &mut Vec<UiStoreMod>, list: &[viper_patch::signed::Replaced]) {
    for r in list {
        if catalog.iter().any(|m| m.id == r.id || m.file.eq_ignore_ascii_case(&r.file)) {
            continue;
        }
        let v = serde_json::json!({
            "id": r.id, "name": if r.name.trim().is_empty() { &r.id } else { &r.name },
            "version": "", "author": {"name": ""}, "description": r.reason, "file": r.file, "size": 0,
            "supersededBy": r.replaced_by,
        });
        if let Ok(mut m) = serde_json::from_value::<UiStoreMod>(v) {
            m.from_index = true;
            catalog.push(m);
        }
    }
}

/// Migrates catalog mod `id` to its successor: through the signed store for a mod the index lists
/// as replaced, else the catalog's `supersededBy` path.
fn migrate_any(game_dir: &Path, id: &str, catalog: &[UiStoreMod]) -> Result<String, String> {
    let Some(stub) = catalog.iter().find(|m| m.id == id && m.from_index) else {
        return migrate_from_cloudflare(game_dir, id, catalog);
    };
    let msg = viper_patch::store::migrate(game_dir, id, &marketplace_installs(game_dir), |l| println!("{l}"))?;
    let done = [viper_patch::signed::Replaced {
        id: stub.id.clone(),
        name: stub.name.clone(),
        file: stub.file.clone(),
        replaced_by: stub.superseded_by.clone().unwrap_or_default(),
        sha256s: Vec::new(),
        reason: String::new(),
        keys: Default::default(),
    }];
    forget_replaced_records(game_dir, &done);
    install_missing_successor_uis(game_dir, catalog, &done);
    Ok(msg)
}

/// The catalog entry that replaces `m` (its `supersededBy`), if the catalog has it.
fn catalog_successor<'a>(catalog: &'a [UiStoreMod], m: &UiStoreMod) -> Option<&'a UiStoreMod> {
    let id = m.superseded_by.as_deref().map(str::trim).filter(|id| !id.is_empty() && *id != m.id)?;
    catalog.iter().find(|x| x.id == id && x.superseded_by.is_none())
}

/// The folder a mod keeps its own files in (`mods/<package>/`, see `viper::storage`): the Cargo
/// package name, which is the DLL stem with `_` back to `-`.
fn mod_package_dir(mods_dir: &Path, file: &str) -> PathBuf {
    mods_dir.join(mod_stem(file).replace('_', "-"))
}

/// Copies `from` to `to` unless `to` already exists (or `from` doesn't).
fn copy_if_absent(from: &Path, to: &Path) -> Result<bool, String> {
    if to.exists() || !from.is_file() {
        return Ok(false);
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io_failed(tr!("native.io.cannotCreate", path = parent.display(), error = e), &e))?;
    }
    std::fs::copy(from, to).map_err(|e| io_failed(tr!("native.io.cannotCopy", path = from.display(), error = e), &e))?;
    Ok(true)
}

/// Moves an installed mod `old` to the mod that supersedes it, `new`.
///
/// If `new` is not installed yet: the old mod's settings (`mods/<old_stem>.toml` and its saved
/// `mods/<old-package>/settings.toml`) are copied to the new mod's names where it has none, then
/// `install` puts the new mod in, and it is disabled again if the old one was disabled. Then the
/// old DLL, its UI, its assets (those the new mod doesn't also use) and its marketplace record
/// are removed. The old settings files stay where they are.
fn migrate_superseded(
    game_dir: &Path,
    old: &UiStoreMod,
    new: &UiStoreMod,
    install: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    if !is_safe_mod_file(&old.file) {
        return Err(tr!("native.mods.invalidFileName", file = old.file));
    }
    if !is_safe_mod_file(&new.file) {
        return Err(tr!("native.mods.invalidFileName", file = new.file));
    }
    if old.file.eq_ignore_ascii_case(&new.file) {
        return Err(tr!("native.store.sameFile", old = old.name, new = new.name));
    }
    let mods_dir = viper_patch::mods::dir(game_dir);
    let old_active = mods_dir.join(&old.file);
    let old_disabled = mods_dir.join(format!("{}.disabled", old.file));
    let old_was_disabled = !old_active.is_file() && old_disabled.is_file();
    let new_active = mods_dir.join(&new.file);
    let new_installed = new_active.is_file() || mods_dir.join(format!("{}.disabled", new.file)).is_file();

    // Hotkeys the new mod doesn't bind yet come along under the same action names (never
    // overwriting one it has), also when it was already installed.
    let carry_keys = || {
        if let Err(e) = viper_patch::store::carry_keys(
            &mods_dir.join(format!("{}.toml", mod_stem(&old.file))),
            &mods_dir.join(format!("{}.toml", mod_stem(&new.file))),
            &Default::default(),
        ) {
            eprintln!("VIper: {e}");
        }
    };
    let msg = if new_installed {
        carry_keys();
        tr!("native.store.removedAlreadyInstalled", old = old.name, new = new.name)
    } else {
        copy_if_absent(
            &mods_dir.join(format!("{}.toml", mod_stem(&old.file))),
            &mods_dir.join(format!("{}.toml", mod_stem(&new.file))),
        )?;
        copy_if_absent(
            &mod_package_dir(&mods_dir, &old.file).join("settings.toml"),
            &mod_package_dir(&mods_dir, &new.file).join("settings.toml"),
        )?;
        install()?;
        carry_keys();
        if old_was_disabled && new_active.is_file() {
            let disabled = mods_dir.join(format!("{}.disabled", new.file));
            std::fs::rename(&new_active, &disabled)
                .map_err(|e| io_failed(tr!("native.io.cannotDisable", path = new_active.display(), error = e), &e))?;
        }
        tr!("native.store.replaced", old = old.name, new = new.name, version = new.version)
    };

    // Kept for rollback (Roll back on the new mod's page puts it back).
    let old_version = installed_version_label(game_dir, &old.file);
    if let Err(e) = viper_patch::rollback::keep(
        game_dir,
        &old.file,
        viper_patch::rollback::Label { version: &old_version, id: &old.id, replaced_by: &new.id },
    ) {
        eprintln!("VIper: could not keep {} for rollback: {e}", old.name);
    }
    let _ = viper_patch::rollback::unpin(game_dir, &old.file);
    for p in [&old_active, &old_disabled] {
        match std::fs::remove_file(p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_failed(tr!("native.io.cannotDelete", path = p.display(), error = e), &e)),
        }
    }
    let _ = std::fs::remove_file(mods_dir.join(format!("{}.ui.html", mod_stem(&old.file))));
    let mut mp_state = MarketplaceState::load(&mods_dir);
    let keep: Vec<String> = mp_state.installed.get(&new.id).map(|r| r.assets.clone()).unwrap_or_default();
    if let Some(rec) = mp_state.installed.remove(&old.id) {
        let stale: Vec<String> = rec.assets.into_iter().filter(|a| !keep.contains(a)).collect();
        remove_mod_assets(&mods_dir, &stale);
    }
    mp_state.installed.retain(|_, r| !r.file.eq_ignore_ascii_case(&old.file));
    mp_state.save(&mods_dir);
    // A record in the older signed store, if the mod came from there.
    let _ = viper_patch::store::remove(game_dir, &old.id);
    Ok(msg)
}

/// [`migrate_superseded`] for the catalog mod `old_id`, installing its successor from the marketplace.
fn migrate_from_cloudflare(game_dir: &Path, old_id: &str, catalog: &[UiStoreMod]) -> Result<String, String> {
    let old = catalog
        .iter()
        .find(|m| m.id == old_id)
        .ok_or_else(|| tr!("native.store.noSuchMod", id = old_id))?;
    let new = catalog_successor(catalog, old)
        .ok_or_else(|| tr!("native.store.noReplacement", name = old.name))?;
    migrate_superseded(game_dir, old, new, || install_from_cloudflare(game_dir, &new.id, Some(new.clone())))
}

/// Fetches the Mod Marketplace catalog directly from the Marketplace JSON endpoint
/// (tracking per-mod versions & SHA-256 against `game_dir/mods` when `game_dir` is known).
fn fetch_store_mods(game_dir: Option<&Path>) -> Result<Vec<UiStoreMod>, String> {
    let mut mods = fetch_cloudflare_catalog()?;
    let Some(game_dir) = game_dir else {
        for m in &mut mods {
            if let Some(min_v) = m.min_viper_version.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if viper_patch::signed::is_newer(min_v, env!("CARGO_PKG_VERSION")) {
                    m.compatible = false;
                }
            }
        }
        return Ok(mods);
    };
    apply_channels(&mut mods, &viper_patch::rollback::Prefs::load(game_dir));
    mark_installed(game_dir, &mut mods);
    Ok(mods)
}

/// Works out, from the mods folder as it is now, which version of each catalog mod is installed
/// (`installed`) and whether this launcher can run it (`compatible`). Cheap (no network): run again
/// whenever the folder may have changed (Play seeding a built-in, Refresh, a new window) so a
/// cached catalog never shows a stale installed version.
fn mark_installed(game_dir: &Path, mods: &mut [UiStoreMod]) {
    let mods_dir = viper_patch::mods::dir(game_dir);
    let mp_state = MarketplaceState::load(&mods_dir);
    let store_state = viper_patch::store::State::load(game_dir).unwrap_or_default();
    let vise_state = viper_patch::vise::StoreState::load(game_dir);
    for m in mods.iter_mut() {
        m.installed = None;
        if let Some(min_v) = m.min_viper_version.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if viper_patch::signed::is_newer(min_v, env!("CARGO_PKG_VERSION")) {
                m.compatible = false;
            }
        }
        if m.is_external() {
            continue;
        }
        if m.is_vise() {
            if let Some(inst) = vise_state.installed.get(&m.id) {
                if !m.sha256.is_empty() && inst.sha256.eq_ignore_ascii_case(&m.sha256) {
                    m.installed = Some(m.version.clone());
                } else if inst.version != m.version {
                    m.installed = Some(inst.version.clone());
                } else {
                    m.installed = Some(format!("{}-old", inst.version));
                }
            }
            continue;
        }
        let active = mods_dir.join(&m.file);
        let disabled = mods_dir.join(format!("{}.disabled", m.file));
        let disk_path = if active.is_file() {
            Some(active)
        } else if disabled.is_file() {
            Some(disabled)
        } else {
            None
        };
        if let Some(p) = disk_path {
            let disk_sha = file_sha256_hex(&p);
            let same_hash = disk_sha
                .as_deref()
                .is_some_and(|h| !m.sha256.is_empty() && h.eq_ignore_ascii_case(&m.sha256));
            if same_hash {
                m.installed = Some(m.version.clone());
            } else if m.file.eq_ignore_ascii_case(viper_patch::mods::BUILT_IN_KBM_FILE)
                && !mp_state.installed.get(&m.id).is_some_and(|r| {
                    disk_sha.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&r.sha256))
                })
                && !store_state.installed.get(&m.id).is_some_and(|i| {
                    disk_sha.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&i.sha256))
                })
                && viper_patch::mods::built_in_version(game_dir, &m.file).is_some()
            {
                // The store's `viper_kbm.dll` is a separate fork that shares the file name. VIper's
                // own K&M copy is not an installed copy of it, so it is not offered as its update.
                m.installed = None;
            } else if let Some(v) = viper_patch::mods::built_in_version(game_dir, &m.file).filter(|v| {
                // Same version from this file's own Marketplace record: republished in place, so
                // fall through to `-old` below. Otherwise it is VIper's own (bundled) copy.
                let from_record = mp_state.installed.get(&m.id).is_some_and(|r| {
                    disk_sha.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&r.sha256))
                });
                *v != m.version || !from_record
            }) {
                // VIper's own copy of a built-in mod (e.g. the trainer bundled with this launcher).
                m.installed = Some(v);
            } else if let Some(ver) = mp_state
                .installed
                .get(&m.id)
                .filter(|r| disk_sha.as_deref().is_some_and(|h| !r.sha256.is_empty() && h.eq_ignore_ascii_case(&r.sha256)))
                .map(|r| &r.version)
                .or_else(|| {
                    store_state
                        .installed
                        .get(&m.id)
                        .filter(|i| disk_sha.as_deref().is_some_and(|h| !i.sha256.is_empty() && h.eq_ignore_ascii_case(&i.sha256)))
                        .map(|i| &i.version)
                })
                .or_else(|| mp_state.installed.get(&m.id).map(|r| &r.version))
                .or_else(|| store_state.installed.get(&m.id).map(|i| &i.version))
            {
                if ver != &m.version {
                    m.installed = Some(ver.clone());
                } else {
                    m.installed = Some(format!("{ver}-old"));
                }
            } else {
                m.installed = Some("outdated".to_string());
            }
        }
    }
}

fn detect_external_vise_for_home(home: &Path) -> Vec<viper_patch::vise::ExternalVise> {
    let mut extra: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(s) = STATE.get().map(|m| m.lock().unwrap_or_else(|e| e.into_inner())).ok_or(()) {
        return external_vise_from_state(&s, home);
    }
    // Fallback if STATE is not initialized yet.
    if let Some(cfg) = crate::vodka::this_launcher_base(home).map(|b| b.join("launcher-config.json")) {
        if let Some(exe) = viper_patch::loader::vodka_launcher_config_exe(&cfg) {
            if let Some(dir) = exe.parent() {
                extra.push(("VODKA".into(), dir.to_path_buf()));
            }
        }
    }
    let cands = viper_patch::vise::candidate_runtime_dirs(home, &extra);
    viper_patch::vise::detect_external_vise(home, &cands)
}

fn external_vise_from_state(s: &Shared, home: &Path) -> Vec<viper_patch::vise::ExternalVise> {
    let mut extra: Vec<(String, PathBuf)> = Vec::new();
    for rt in &s.your_runtimes {
        let p = PathBuf::from(&rt.place);
        if p.is_file() {
            if let Some(dir) = p.parent() {
                extra.push((rt.name.clone(), dir.to_path_buf()));
            }
        } else if p.is_dir() {
            // For VODKA/LARP mods folder `<rt>/mods`, also check parent `<rt>`.
            if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("mods")) {
                if let Some(parent) = p.parent() {
                    extra.push((rt.name.clone(), parent.to_path_buf()));
                }
            }
            extra.push((rt.name.clone(), p));
        }
    }
    for rt in &s.runtimes {
        let raw = match &rt.kind {
            RuntimeKind::Victory { path } => path.as_str(),
            RuntimeKind::Custom { command } => command.trim().trim_matches('"'),
        };
        let p = PathBuf::from(raw);
        if let Some(dir) = p.parent().filter(|d| d.is_dir()) {
            extra.push((rt.name.clone(), dir.to_path_buf()));
        }
    }
    if let Some(ref run) = s.running {
        if !run.runtime_exe.is_empty() {
            if let Some(dir) = Path::new(&run.runtime_exe).parent() {
                let label = Path::new(&run.runtime_exe)
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Runtime")
                    .to_string();
                extra.push((label, dir.to_path_buf()));
            }
        }
    }
    let cands = viper_patch::vise::candidate_runtime_dirs(home, &extra);
    viper_patch::vise::detect_external_vise(home, &cands)
}

fn refresh_vise_in_state(s: &mut Shared) {
    let home = mods_base();
    let exts = external_vise_from_state(s, &home);
    viper_patch::vise::sync_all_external(&home, &exts);
    viper_patch::vise::refresh_boot_marker(&home);
    let running_external = s
        .running
        .as_ref()
        .is_some_and(|r| r.live && r.vise_state.as_deref() == Some("external"));
    s.vise = viper_patch::vise::status(&home, &exts, s.vise_latest_version.clone(), running_external);
}

fn spawn_vise_sync(hwnd: HWND, force: bool) {
    let (home, exts) = {
        let mut s = state();
        if s.vise_busy {
            return;
        }
        s.vise_busy = true;
        let home = mods_base();
        let exts = external_vise_from_state(&s, &home);
        (home, exts)
    };
    redraw_state();
    let hwnd_raw = hwnd as isize;
    std::thread::spawn(move || {
        let auto = viper_patch::vise::Settings::load(&home).auto_update;
        let (latest, toast) = if force || auto {
            match viper_patch::vise::install_or_update(&home, &exts, force) {
                Ok((ver, updated)) => {
                    let msg = if updated {
                        Some(format!("VISE v{ver} installed and ready"))
                    } else if force {
                        Some(format!("VISE v{ver} is up to date"))
                    } else {
                        None
                    };
                    (Some(ver), msg)
                }
                Err(e) => {
                    let msg = force.then(|| format!("VISE update failed: {e}"));
                    (None, msg)
                }
            }
        } else {
            match viper_patch::vise::fetch_latest_release() {
                Ok(r) => (Some(r.version), None),
                Err(_) => (None, None),
            }
        };
        post_msg(hwnd_raw as HWND, Msg::ViseUpdated { latest, toast });
    });
}

/// Fetches the store version of the built-in F4 trainer (`default-mod`) when it is newer than VIper's
/// own copy in the mods folder, without waiting for an Update click: the copy bundled with the
/// launcher must not hold players back from a store release. The built-in K&M mod is never
/// auto-updated. A player's own build or a disabled copy is never touched (see `viper_patch::mods::wants_built_in_store_update`). Each
/// `id@version` is tried once per session, so a failing download cannot loop.
fn auto_update_built_ins(hwnd: HWND, game_dir: &Path, catalog: &[UiStoreMod]) {
    static TRIED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let due: Vec<UiStoreMod> = catalog
        .iter()
        .filter(|m| m.compatible && m.superseded_by.is_none() && !m.url.is_empty() && !m.sha256.is_empty())
        .filter(|m| viper_patch::mods::wants_built_in_store_update(game_dir, &m.file, &m.version))
        .filter(|m| viper_patch::rollback::pinned(game_dir, &m.file).is_none())
        .filter(|m| {
            let key = format!("{}@{}", m.id, m.version);
            let mut tried = TRIED.lock().unwrap_or_else(|e| e.into_inner());
            if tried.contains(&key) {
                false
            } else {
                tried.push(key);
                true
            }
        })
        .cloned()
        .collect();
    if due.is_empty() {
        return;
    }
    let dir = game_dir.to_path_buf();
    let hwnd_raw = hwnd as isize;
    std::thread::spawn(move || {
        let mut done = Vec::new();
        let mut err = None;
        for m in &due {
            match install_from_cloudflare(&dir, &m.id, Some(m.clone())) {
                Ok(msg) => done.push(msg),
                Err(e) => err = Some(tr!("native.store.couldNotUpdate", name = m.name, error = e)),
            }
        }
        let toast = err.or_else(|| (!done.is_empty()).then(|| done.join(", ")));
        post_msg(hwnd_raw as HWND, Msg::StoreActionDone(toast));
    });
}

/// The launcher window, seen from the main thread.
pub struct Progress {
    hwnd: isize,
    closed: Receiver<()>,
}

impl Progress {
    /// Opens the window with these steps. `log` is where the details go ("Open log").
    pub fn open(title: &str, steps: &[&str], log: &Path) -> Progress {
        let (ready_tx, ready_rx) = channel();
        let (closed_tx, closed_rx) = channel();
        let title = title.to_owned();
        let steps: Vec<(String, State)> = steps.iter().map(|s| ((*s).to_owned(), State::Todo)).collect();
        let log = log.to_owned();
        std::thread::spawn(move || window_thread(&title, steps, log, ready_tx, closed_tx));
        let hwnd = ready_rx.recv().unwrap_or(0);
        viper_patch::owner::set(hwnd);
        Progress { hwnd, closed: closed_rx }
    }

    /// Starts the in-game overlay host silently beside `game_pid`: shows the top-right
    /// discoverability pill until the first menu open, lazily creates transparent WebView2 on
    /// `F10` / `Ctrl+R`, and exits cleanly when the game process ends.
    pub fn open_overlay(title: &str, game_pid: u32, initial_mods_count: usize, log: &Path) -> Progress {
        let (ready_tx, ready_rx) = channel();
        let (closed_tx, closed_rx) = channel();
        let title = title.to_owned();
        let log = log.to_owned();
        std::thread::spawn(move || {
            overlay_window_thread(&title, game_pid, initial_mods_count, log, ready_tx, closed_tx)
        });
        let hwnd = ready_rx.recv().unwrap_or(0);
        viper_patch::owner::set(hwnd);
        Progress { hwnd, closed: closed_rx }
    }

    fn post(&self, m: Msg) {
        if self.hwnd != 0 {
            post_msg(self.hwnd as HWND, m);
        }
    }

    /// Marks the earlier steps done and step `i` as the current one.
    pub fn step(&self, i: usize) {
        self.post(Msg::Step(i));
    }

    /// Marks step `i` as not needed this time.
    pub fn skip(&self, i: usize) {
        self.post(Msg::Skip(i));
    }

    /// The line under the progress bar.
    pub fn status(&self, text: impl Into<String>) {
        self.post(Msg::Status(text.into()));
    }

    /// Where [`viper_patch::fetch`] reports big downloads, shown as a bar under the status line.
    pub fn download_sink(&self) -> std::sync::Arc<viper_patch::fetch::ProgressSink> {
        let hwnd = self.hwnd;
        std::sync::Arc::new(move |d| {
            if hwnd != 0 {
                post_msg(hwnd as HWND, Msg::Download(d));
            }
        })
    }

    /// The game is starting in process `pid`: the window closes once the game's window shows.
    pub fn ready(&self, pid: u32) {
        self.post(Msg::Ready(pid));
    }

    /// Offers Play / Update & Play / Without mods / Mods folder and waits until the player clicks.
    pub fn choose(&self, text: &str, mods_dir: &Path) -> Choice {
        state().mods_dir = Some(mods_dir.to_owned());
        let (tx, rx) = channel();
        self.post(Msg::Choose(text.to_owned(), tx));
        rx.recv().unwrap_or(Choice::Play)
    }

    /// Marks `step` as waiting (yellow) and waits until the player picks the game `.exe` file.
    pub fn wait_for_game(&self, step: usize, status: &str) -> Option<PathBuf> {
        let (tx, rx) = channel();
        self.post(Msg::NeedGame(step, status.to_owned(), tx));
        rx.recv().ok()
    }

    /// Returns a validated game `.exe` picked from the drawer before pressing Play, if any.
    pub fn picked_game_exe(&self) -> Option<PathBuf> {
        state().selected_game_exe.clone()
    }

    /// Waits until the window closes (used by overlay mode to live as long as the game process).
    pub fn wait_closed(&self) {
        let _ = self.closed.recv();
    }

    /// Sets the detected game folder so the Marketplace and Installed Mods tabs can inspect `mods/`.
    pub fn set_game_dir(&self, dir: &Path) {
        self.post(Msg::GameDir(dir.to_owned()));
    }

    /// Offers switching to the other installed version, with the choices and on a problem.
    pub fn offer_switch(&self, offer: Option<Switch>) {
        self.post(Msg::Switch(offer));
    }

    /// Shows a short notice to the player.
    pub fn notice(&self, text: &str) {
        self.post(Msg::Notice(text.to_string()));
    }

    /// Shows an available update in the launcher UI ("Update & Play" + smaller "Play").
    pub fn set_update_available(&self, offer: Option<Offer>) {
        self.post(Msg::UpdateAvailable(offer));
    }

    /// Sets the saved VIctory / custom runtimes, currently selected runtime id, and hardware recommendation.
    pub fn set_runtimes(
        &self,
        selected: Option<&str>,
        saved: &[RuntimeEntry],
        dir: &Path,
        recommendation: crate::runtime_detect::RuntimeRecommendation,
    ) {
        self.post(Msg::Runtimes(
            selected.map(str::to_owned),
            saved.to_vec(),
            dir.to_owned(),
            recommendation,
        ));
    }

    /// Shows the "Become Beta Tester" toggle with its current state, persisted in `dir`.
    pub fn set_beta(&self, enabled: bool, dir: &Path) {
        self.post(Msg::Beta(enabled, dir.to_owned()));
    }
    /// Shows the "Autosend Crash Reports & Logs" toggle with its current state.
    pub fn set_upload_logs(&self, enabled: bool) {
        self.post(Msg::UploadLogs(enabled));
    }
    /// Shows the "Show Console" toggle with its current state.
    pub fn set_show_console(&self, enabled: bool) {
        self.post(Msg::ShowConsole(enabled));
    }
    /// Shows the "Offline Mode" toggle with its current state.
    pub fn set_offline_mode(&self, enabled: bool) {
        self.post(Msg::OfflineMode(enabled));
    }
    /// Runs the VIper update check on a background thread so Play is never blocked on startup.
    pub fn check_update_async(&self, dir: &Path) {
        let hwnd_raw = self.hwnd;
        if hwnd_raw == 0 {
            return;
        }
        let dir = dir.to_owned();
        std::thread::spawn(move || {
            let opts = viper_patch::update::Options::default();
            match viper_patch::update::check_offer(&dir, &opts) {
                Ok(Some(offer)) => {
                    println!("update available: {} -> {}", offer.current, offer.version);
                    post_msg(hwnd_raw as HWND, Msg::UpdateAvailable(Some(offer)));
                }
                Ok(None) => {}
                Err(e) => eprintln!("VIper: update check skipped: {e}"),
            }
        });
    }
    /// Initializes Performance Mode state and detected hardware summary in the UI.
    pub fn set_performance(
        &self,
        enabled: bool,
        preload_jobs: u32,
        ram_gb: Option<u64>,
        vram_gb: Option<u64>,
        recommended: bool,
        recommended_jobs: u32,
    ) {
        self.post(Msg::Performance {
            enabled,
            preload_jobs,
            ram_gb,
            vram_gb,
            recommended,
            recommended_jobs,
        });
    }
    /// Initializes custom runtime env vars and extra CLI launch args in the UI.
    pub fn set_custom_runtime(&self, env_vars: &str, launch_args: &str) {
        self.post(Msg::CustomRuntime {
            env_vars: env_vars.to_owned(),
            launch_args: launch_args.to_owned(),
        });
    }
    /// Initializes unified saves state in the UI.
    pub fn set_share_saves(&self, enabled: bool) {
        self.post(Msg::ShareSaves(enabled));
    }
    /// Keeps the "Your runtimes" page and the "Running from ..." line current: the running game
    /// every 3 s (its status file), the runtimes every 30 s.
    pub fn watch_runtimes(&self) {
        let hwnd = self.hwnd;
        if hwnd == 0 {
            return;
        }
        std::thread::spawn(move || {
            let mut n = 0u32;
            loop {
                // SAFETY: plain window-validity check so old watchers exit when a window closes.
                if unsafe { IsWindow(hwnd as HWND) } == 0 {
                    break;
                }
                post_runtimes(hwnd as HWND, n % 10 == 0);
                n += 1;
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
        });
    }

    /// Shows the problem and waits until the window is closed. If this window is gone already
    /// (it closes when the game's window shows), a new one shows the problem, with the same offer
    /// to switch versions. Returns what the player chose (`Close`, `PlayAgain`, or `Switch`).
    pub fn fail(self, text: impl Into<String>) -> FailAction {
        let text = text.into();
        // SAFETY: a plain query.
        if self.hwnd == 0 || unsafe { IsWindow(self.hwnd as HWND) } == 0 {
            let (log, offer) = {
                let mut s = state();
                (s.log.clone(), s.switch_offer.take())
            };
            let again = Progress::open("VIper", &[], &log);
            again.post(Msg::Switch(offer));
            again.post(Msg::Fail(text));
            let _ = again.closed.recv();
            let s = state();
            return if s.switch_chosen {
                FailAction::Switch
            } else if s.play_again_chosen {
                FailAction::PlayAgain
            } else {
                FailAction::Close
            };
        }
        self.post(Msg::Fail(text));
        let _ = self.closed.recv();
        let s = state();
        if s.switch_chosen {
            FailAction::Switch
        } else if s.play_again_chosen {
            FailAction::PlayAgain
        } else {
            FailAction::Close
        }
    }
}

/// The folder the mods folder is in: the VIper folder (`%LOCALAPPDATA%\\VIper`) since 0.3, whatever
/// runtime runs the game. The store, the installed-mods list, key bindings and rollback all work
/// on it; the game folder is only for starting the game (and its saves).
fn mods_base() -> PathBuf {
    viper_patch::loader::home().unwrap_or_else(|| PathBuf::from("."))
}

struct LiveSession {
    pid: u32,
    surface: crate::surface_host::SurfaceSupervisor,
    link: crate::CompanionLinkGuard,
    beta_logs: crate::beta_logs::PeriodicBetaLogs,
    program_dir: PathBuf,
    game_dir: PathBuf,
    runtime_label: String,
}

impl LiveSession {
    fn stop_without_final_upload(mut self) {
        self.surface.stop();
        self.link.stop();
        self.beta_logs.stop();
    }

    fn finish_after_game_exit(mut self) {
        self.surface.stop();
        self.link.stop();
        if self.beta_logs.is_enabled() {
            std::thread::spawn(move || {
                self.beta_logs.stop();
                let sid = self.beta_logs.effective_session_id(Some(self.pid));
                if let Some(log_id) = crate::beta_logs::upload_session_logs_for_session(
                    &self.program_dir,
                    &self.game_dir,
                    &self.runtime_label,
                    None,
                    Some(&sid),
                ) {
                    println!("beta logs uploaded: {log_id} (24h retention)");
                }
            });
        } else {
            self.beta_logs.stop();
        }
    }

    /// Runs synchronously after the launcher window was closed while a game is still running:
    /// keeps 3D phone surface, companion `mp-link`, and post-exit crash/log upload alive until
    /// `self.pid` closes, then uploads the final exit bundle and returns.
    fn wait_in_background_until_game_exit(mut self) {
        let exit_code = crate::attach::wait_exit(self.pid);
        self.surface.stop();
        self.link.stop();
        self.beta_logs.stop();
        if self.beta_logs.is_enabled() {
            let sid = self.beta_logs.effective_session_id(Some(self.pid));
            if let Some(log_id) = crate::beta_logs::upload_session_logs_for_session(
                &self.program_dir,
                &self.game_dir,
                &self.runtime_label,
                exit_code,
                Some(&sid),
            ) {
                println!("beta logs uploaded: {log_id} (24h retention)");
            }
        }
    }
}

/// Background 3D phone surface supervisor, companion `mp-link` forwarder, and periodic beta log
/// uploader when the launcher GUI stays open beside a live game (e.g. VODKA/Clancy or `--attach`).
static LIVE_SURFACE: Mutex<Option<LiveSession>> = Mutex::new(None);

/// Stops any background 3D phone surface supervisor, companion `mp-link`, and periodic beta log
/// uploader owned by the launcher GUI.
pub fn stop_live_surface() {
    if let Some(live) = LIVE_SURFACE.lock().unwrap_or_else(|e| e.into_inner()).take() {
        live.stop_without_final_upload();
    }
}

/// Ensures a background 3D phone surface supervisor, companion `mp-link`, and periodic beta log
/// uploader are running while `running` names a live game, and tears them down as soon as the
/// game exits (uploading a final beta log snapshot on exit when enabled).
fn sync_live_surface(
    running: Option<&viper_patch::loader::StatusFile>,
    fallback_game_dir: Option<&Path>,
    offline_mode: bool,
) {
    let live = running.filter(|st| st.live);
    let mut slot = LIVE_SURFACE.lock().unwrap_or_else(|e| e.into_inner());
    match live {
        Some(st) => {
            if slot.as_ref().is_some_and(|s| s.pid == st.pid) {
                return;
            }
            if let Some(old) = slot.take() {
                old.finish_after_game_exit();
            }
            let program_dir = viper_patch::cli::program_dir();
            let viper_home = viper_patch::loader::home().unwrap_or_else(|| program_dir.clone());
            let game_dir = Path::new(&st.game_exe)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(PathBuf::from)
                .or_else(|| fallback_game_dir.map(PathBuf::from))
                .unwrap_or_else(|| program_dir.clone());
            let runtime_dir = Path::new(&st.runtime_exe)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(PathBuf::from);
            let runtime_label = Path::new(&st.runtime_exe)
                .file_name()
                .filter(|n| !n.is_empty())
                .map(|n| format!("live:{}", n.to_string_lossy()))
                .unwrap_or_else(|| "live".to_string());
            let link = crate::start_companion_mp_link(&viper_home, &game_dir, &program_dir);
            let surface = crate::surface_host::SurfaceSupervisor::start(
                game_dir.clone(),
                program_dir.clone(),
                viper_home,
                runtime_dir,
                offline_mode,
            );
            let upload_logs_enabled = !offline_mode && viper_patch::update::upload_logs(&program_dir);
            let beta_logs = crate::beta_logs::PeriodicBetaLogs::start(
                program_dir.clone(),
                game_dir.clone(),
                runtime_label.clone(),
                Some(st.pid),
                upload_logs_enabled,
            );
            *slot = Some(LiveSession {
                pid: st.pid,
                surface,
                link,
                beta_logs,
                program_dir,
                game_dir,
                runtime_label,
            });
        }
        None => {
            if let Some(old) = slot.take() {
                old.finish_after_game_exit();
            }
        }
    }
}

/// Logs a deduplicated, path-free summary of discovered runtimes and proxy conflicts to
/// `launcher.log` so Beta Tester uploads immediately surface `other-xinput` or `find-folder` cases.
fn log_runtime_diag(list: &[viper_patch::loader::RuntimeView]) {
    static LAST_SUMMARY: OnceLock<Mutex<String>> = OnceLock::new();
    let mut parts = Vec::with_capacity(list.len());
    let mut has_proxy_conflict = false;
    for r in list {
        let route = match r.route {
            viper_patch::loader::Route::Proxy => "proxy",
            viper_patch::loader::Route::DarnerMods => "darner-mods",
            viper_patch::loader::Route::ModsFolder => "mods-folder",
        };
        let note = r.note.as_deref().unwrap_or("-");
        if note == "other-xinput" {
            has_proxy_conflict = true;
        }
        parts.push(format!(
            "{}(route={route},found={},inst={},en={},note={note})",
            r.name, r.found, r.installed, r.enabled
        ));
    }
    let summary = parts.join(" ");
    let slot = LAST_SUMMARY.get_or_init(|| Mutex::new(String::new()));
    let mut prev = slot.lock().unwrap_or_else(|e| e.into_inner());
    if *prev == summary {
        return;
    }
    *prev = summary.clone();
    drop(prev);
    eprintln!("[runtime-diag] count={} {summary}", list.len());
    if has_proxy_conflict {
        crate::beta_logs::trigger_launcher_log_upload_async(
            viper_patch::cli::program_dir(),
            "launcher-proxy-conflict",
        );
    }
}

/// Reads the running game's status (and, with `list`, every runtime) and posts it to the window.
fn post_runtimes(hwnd: HWND, list: bool) {
    let Some(home) = viper_patch::loader::home() else { return };
    let running = viper_patch::loader::running(&home);
    let list = list.then(|| viper_patch::loader::plan(&viper_patch::cli::program_dir(), &home, &viper_patch::loader::Folders::here()));
    let saves_import = crate::saves::last_import(&home);
    post_msg(hwnd, Msg::YourRuntimes { list, running, saves_import });
}

fn post_msg(hwnd: HWND, m: Msg) {
    let p = Box::into_raw(Box::new(m));
    // SAFETY: the window's procedure takes the box back; if posting fails, we do.
    if unsafe { PostMessageW(hwnd, WM_VIPER, 0, p as LPARAM) } == 0 {
        drop(unsafe { Box::from_raw(p) });
    }
}

fn overlay_window_thread(
    title: &str,
    game_pid: u32,
    initial_mods_count: usize,
    log: PathBuf,
    ready: Sender<isize>,
    closed: Sender<()>,
) {
    use crate::core_ipc::{CoreEvent, CoreIpc};
    use crate::overlay::win::{
        find_game_window, make_transparent, open_game_process, set_blur, BadgeWindow,
    };

    init_com_sta();
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem().max(96) as i32;
        WINDOW_DPI.store(dpi, Ordering::Relaxed);
        let instance = GetModuleHandleW(null());

        // Main transparent overlay class (identical to mp-ui's MpUiOverlay: style=0, null brush,
        // per-pixel DWM alpha via make_transparent).
        let class = wide("VIperInGameOverlay");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);

        // Frosted blur-behind backdrop window (exact mp-ui pattern: WS_EX_LAYERED + LWA_ALPHA 255
        // + ACCENT_ENABLE_BLURBEHIND, sized & rounded strictly behind the centered modal panel).
        let bd_class = wide("VIperOverlayBackdrop");
        let bd_wc = WNDCLASSEXW {
            lpfnWndProc: Some(DefWindowProcW),
            lpszClassName: bd_class.as_ptr(),
            hInstance: instance,
            ..wc
        };
        RegisterClassExW(&bd_wc);

        let title_w = wide(title);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            title_w.as_ptr(),
            WS_POPUP,
            0,
            0,
            1280,
            720,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        make_transparent(hwnd);

        let backdrop = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            bd_class.as_ptr(),
            wide("VIper Backdrop").as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if !backdrop.is_null() {
            // Opaque as a layered window (alpha 255): what shows is DWM's blur of the game.
            // Hardware-rounded corners + DWMWA_COLOR_NONE eliminate the square edge on Windows 11.
            SetLayeredWindowAttributes(backdrop, 0, 255, LWA_ALPHA);
            crate::overlay::win::round_backdrop_corners(backdrop);
            let _ = set_blur(backdrop, true);
        }

        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log)
            .ok();

        let mut fresh = Shared::blank(Vec::new(), None, log, closed);
        fresh.overlay_mode = true;
        fresh.overlay_open = false;
        fresh.game_pid = game_pid;
        PAINT_FAILED.store(false, Ordering::Relaxed);
        HAS_WEBVIEW.store(false, Ordering::Relaxed);
        UI_READY.store(false, Ordering::Relaxed);
        if let Err(m) = STATE.set(Mutex::new(fresh)) {
            let fresh = m.into_inner().unwrap_or_else(|e| e.into_inner());
            let mut s = state();
            let old = std::mem::replace(&mut *s, fresh);
            s.keep_from(old);
            s.overlay_mode = true;
            s.overlay_open = false;
            s.game_pid = game_pid;
        }

        let hwnd_raw = hwnd as isize;
        let core_ipc = CoreIpc::start(game_pid, move |ev| match ev {
            CoreEvent::Connected(ok) => post_msg(hwnd_raw as HWND, Msg::OverlayConnected(ok)),
            CoreEvent::Welcome { mods_count, mods, .. } => {
                post_msg(hwnd_raw as HWND, Msg::OverlayWelcome { mods_count, mods });
            }
            CoreEvent::ToggleOverlay { key } => {
                post_msg(hwnd_raw as HWND, Msg::OverlayToggle(key));
            }
            CoreEvent::ApplyResult(res) => {
                post_msg(hwnd_raw as HWND, Msg::OverlayApplyResult(res));
            }
            CoreEvent::ModsList { mods_count, mods } => {
                post_msg(hwnd_raw as HWND, Msg::OverlayModsList { mods_count, mods });
            }
        });
        core_ipc.set_overlay_state(false, 0, hwnd as u64);

        let overlay_hotkey = viper_patch::update::overlay_hotkey(&viper_patch::cli::program_dir());
        let badge = BadgeWindow::new(crate::overlay::badge_text(initial_mods_count, &overlay_hotkey), dpi);
        let game_proc = open_game_process(game_pid);
        let game_hwnd = find_game_window(game_pid);

        let mut host_state = OverlayHostState {
            game_pid,
            game_proc,
            game_hwnd,
            backdrop,
            panel_rect: None,
            badge,
            core_ipc,
            open: false,
            root_key: viper_loader::RootKeyDetector::with_primary(crate::keybinds::overlay_chord(&overlay_hotkey)),
            started: Instant::now(),
            last_rect: RECT { left: 0, top: 0, right: 0, bottom: 0 },
            esc_was_down: false,
            mods_count: initial_mods_count,
            log: log_file,
        };
        overlay_log(
            &mut host_state,
            &format!(
                "overlay up: game_pid={game_pid} hwnd={:#x} backdrop={:#x} mods={initial_mods_count}",
                hwnd as usize, backdrop as usize
            ),
        );

        // Give the in-game overlay its own WebView2 user data folder so running `--overlay`
        // alongside (or right before) desktop `viper.exe` never contends on the default WebView2
        // profile lock or mixes transparent/opaque environment options.
        let overlay_wv_dir = viper_patch::loader::home()
            .unwrap_or_else(std::env::temp_dir)
            .join("webview-overlay");
        let _ = std::fs::create_dir_all(&overlay_wv_dir);
        let mut overlay_ctx = wry::WebContext::new(Some(overlay_wv_dir));

        // Pre-warm the transparent WebView2 right at startup on the hidden HWND (exact mp-ui
        // pattern): zero black flash on first F10 / Ctrl+R, instant modal open even on loading screens.
        match build_launcher_webview(hwnd, 1280, 720, true, Some(&mut overlay_ctx), move |body| {
            post_msg(hwnd_raw as HWND, Msg::Ipc(body));
        }) {
            Ok(wv) => {
                overlay_log(&mut host_state, &format!("WebView2 created (runtime {})", webview2_version()));
                WEBVIEW.with(|slot| *slot.borrow_mut() = Some(wv));
                WEB_CONTEXT.with(|slot| *slot.borrow_mut() = Some(overlay_ctx));
                HAS_WEBVIEW.store(true, Ordering::Relaxed);
            }
            Err(e) => {
                overlay_log(&mut host_state, &format!("WebView2 init failed: {e}"));
                HAS_WEBVIEW.store(false, Ordering::Relaxed);
            }
        }

        OVERLAY_HOST.with(|slot| {
            *slot.borrow_mut() = Some(host_state);
        });

        // 16 ms tick (matches mp-ui's TICK_MS = 16): smooth window tracking + instant F10/Ctrl+R
        // detection in splash screens, loading screens, menus, and low-FPS in-game scenes.
        SetTimer(hwnd, TIMER_OVERLAY_SYNC, 16, None);
        let _ = ready.send(hwnd as isize);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Cleanup overlay resources.
        OVERLAY_HOST.with(|slot| {
            if let Some(mut host) = slot.borrow_mut().take() {
                host.core_ipc.stop();
                if let Some(mut b) = host.badge.take() {
                    b.dismiss_forever();
                }
                if !host.backdrop.is_null() {
                    DestroyWindow(host.backdrop);
                }
                if let Some(h) = host.game_proc.take() {
                    crate::overlay::win::close_handle(h);
                }
            }
        });
        if let Some(tx) = state().closed.take() {
            let _ = tx.send(());
        }
    }
}

fn overlay_target_rect(host: &OverlayHostState) -> RECT {
    if let Some(r) = crate::overlay::win::game_client_rect(host.game_hwnd) {
        return r;
    }
    let mut r = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as *mut _, 0);
    }
    r
}

/// Puts the rounded DWM blur backdrop strictly behind the centered modal panel.
/// Inset by 1 px so the DWM blur surface can never protrude past the rounded CSS border.
fn overlay_place_backdrop(hwnd: HWND, host: &OverlayHostState) {
    let Some((x, y, w, h, radius)) = host.panel_rect.filter(|_| host.open) else {
        return;
    };
    if host.backdrop.is_null() || w <= 4 || h <= 4 {
        return;
    }
    let inset = 1;
    let bx = host.last_rect.left + x + inset;
    let by = host.last_rect.top + y + inset;
    let bw = (w - inset * 2).max(1);
    let bh = (h - inset * 2).max(1);
    let br = (radius - inset).max(0);
    // SAFETY: our windows; the region belongs to the window once set (Windows 10 fallback).
    unsafe {
        SetWindowPos(
            host.backdrop,
            hwnd,
            bx,
            by,
            bw,
            bh,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let rgn = windows_sys::Win32::Graphics::Gdi::CreateRoundRectRgn(
            0,
            0,
            bw + 1,
            bh + 1,
            br * 2,
            br * 2,
        );
        windows_sys::Win32::Graphics::Gdi::SetWindowRgn(host.backdrop, rgn, 1);
    }
}

fn overlay_place(hwnd: HWND, host: &mut OverlayHostState, r: RECT) {
    let changed = r.left != host.last_rect.left
        || r.top != host.last_rect.top
        || r.right != host.last_rect.right
        || r.bottom != host.last_rect.bottom;
    host.last_rect = r;
    let w = (r.right - r.left).max(320);
    let h = (r.bottom - r.top).max(240);
    unsafe {
        SetWindowPos(hwnd, HWND_TOPMOST, r.left, r.top, w, h, SWP_NOACTIVATE);
    }
    if changed {
        overlay_place_backdrop(hwnd, host);
        let wv = WEBVIEW.with(|slot| slot.borrow_mut().take());
        if let Some(wv) = wv {
            let _ = wv.set_bounds(WryRect {
                position: PhysicalPosition::new(0, 0).into(),
                size: PhysicalSize::new(w as u32, h as u32).into(),
            });
            WEBVIEW.with(|slot| *slot.borrow_mut() = Some(wv));
        }
    }
}

fn overlay_set_open(hwnd: HWND, want_open: bool) {
    let mut restore_game: HWND = null_mut();

    let changed = OVERLAY_HOST.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(host) = guard.as_mut() else { return false };
        if host.open == want_open {
            return false;
        }
        host.open = want_open;

        if want_open {
            // Permanently dismiss the top-right discoverability badge on the very first open.
            if let Some(badge) = host.badge.as_mut() {
                badge.dismiss_forever();
            }
            if host.game_hwnd.is_null() || unsafe { IsWindow(host.game_hwnd) == 0 } {
                host.game_hwnd = crate::overlay::win::find_game_window(host.game_pid);
            }
            let r = overlay_target_rect(host);
            overlay_place(hwnd, host, r);
            host.esc_was_down = true;
            overlay_log(
                host,
                &format!(
                    "show overlay at {}x{}+{}+{} (ui_ready={})",
                    r.right - r.left,
                    r.bottom - r.top,
                    r.left,
                    r.top,
                    UI_READY.load(Ordering::Relaxed)
                ),
            );
            host.core_ipc.set_overlay_state(true, 1, hwnd as u64);
        } else {
            OVERLAY_CAPTURING.store(false, Ordering::Relaxed);
            overlay_log(host, "hide overlay");
            host.panel_rect = None;
            host.core_ipc.set_overlay_state(false, 0, hwnd as u64);
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
                if !host.backdrop.is_null() {
                    ShowWindow(host.backdrop, SW_HIDE);
                }
            }
            restore_game = host.game_hwnd;
        }
        true
    });

    if !changed {
        return;
    }

    {
        let mut s = state();
        s.overlay_open = want_open;
    }
    redraw_state();

    if want_open {
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let fg = GetForegroundWindow();
            if !fg.is_null() && fg != hwnd {
                let fg_tid = GetWindowThreadProcessId(fg, null_mut());
                let cur_tid = windows_sys::Win32::System::Threading::GetCurrentThreadId();
                if fg_tid != 0 && fg_tid != cur_tid {
                    windows_sys::Win32::System::Threading::AttachThreadInput(cur_tid, fg_tid, 1);
                    SetForegroundWindow(hwnd);
                    windows_sys::Win32::System::Threading::AttachThreadInput(cur_tid, fg_tid, 0);
                } else {
                    SetForegroundWindow(hwnd);
                }
            } else {
                SetForegroundWindow(hwnd);
            }
            windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor(null());
        }
        let r = OVERLAY_HOST.with(|slot| slot.borrow().as_ref().map(|h| h.last_rect));
        if let Some(r) = r {
            let w = (r.right - r.left).max(320) as u32;
            let h = (r.bottom - r.top).max(240) as u32;
            let wv = WEBVIEW.with(|slot| slot.borrow_mut().take());
            if let Some(wv) = wv {
                let _ = wv.set_bounds(WryRect {
                    position: PhysicalPosition::new(0, 0).into(),
                    size: PhysicalSize::new(w, h).into(),
                });
                let _ = wv.focus();
                WEBVIEW.with(|slot| *slot.borrow_mut() = Some(wv));
            }
        }
        return;
    } else if !restore_game.is_null() {
        unsafe { SetForegroundWindow(restore_game) };
    }
}

fn overlay_sync_tick(hwnd: HWND) {
    let mut should_quit = false;
    let mut toggle_to: Option<bool> = None;

    OVERLAY_HOST.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(host) = guard.as_mut() else { return };

        if !crate::overlay::win::game_alive(host.game_proc) {
            overlay_log(host, "game exited; quitting overlay");
            should_quit = true;
            return;
        }

        if host.game_hwnd.is_null() || unsafe { IsWindow(host.game_hwnd) == 0 } {
            host.game_hwnd = crate::overlay::win::find_game_window(host.game_pid);
            if !host.game_hwnd.is_null() {
                overlay_log(host, &format!("found game window {:#x}", host.game_hwnd as usize));
            }
        }

        let game_rect = crate::overlay::win::game_client_rect(host.game_hwnd);
        let game_fg = crate::overlay::win::game_is_foreground(host.game_pid);
        let fg = unsafe { GetForegroundWindow() };
        let my_fg = fg == hwnd || (!fg.is_null() && unsafe { GetAncestor(fg, GA_ROOT) } == hwnd);
        let dpi = WINDOW_DPI.load(Ordering::Relaxed).max(96);

        if let Some(badge) = host.badge.as_mut() {
            badge.sync(game_rect, game_fg, host.open, dpi);
        }

        // Single unified 16 ms root-key poller (F10, Ctrl+R, Cmd+R) active whenever either the
        // game window OR our overlay has focus — works on splash screens, loading screens, pause
        // menus, and in-game with zero double-toggle races.
        let now = host.started.elapsed().as_millis() as u64;
        if (game_fg || my_fg) && !OVERLAY_CAPTURING.load(Ordering::Relaxed) {
            let down = |vk: u8| {
                (unsafe {
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk as i32)
                } as u16)
                    & 0x8000
                    != 0
            };
            if let Some(key) = host.root_key.poll(now, down) {
                overlay_log(
                    host,
                    &format!("root key {} -> open={}", key.as_str(), !host.open),
                );
                toggle_to = Some(!host.open);
            }
            if host.open && my_fg {
                // Fallback Escape if WebView hasn't loaded yet.
                let esc = down(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE as u8);
                if esc && !host.esc_was_down && !UI_READY.load(Ordering::Relaxed) {
                    toggle_to = Some(false);
                }
                host.esc_was_down = esc;
            } else {
                host.esc_was_down = false;
            }
        } else {
            let _ = host.root_key.poll(now, |_| false);
            host.esc_was_down = false;
        }

        if host.open && toggle_to.is_none() {
            match game_rect {
                Some(r) => overlay_place(hwnd, host, r),
                None => toggle_to = Some(false),
            }
        }
    });

    if should_quit {
        unsafe {
            KillTimer(hwnd, TIMER_OVERLAY_SYNC);
            DestroyWindow(hwnd);
        }
    } else if let Some(want) = toggle_to {
        overlay_set_open(hwnd, want);
    }
}

fn overlay_hide_for_external(hwnd: HWND) {
    if state().overlay_mode {
        overlay_set_open(hwnd, false);
    }
}

fn window_thread(title: &str, steps: Vec<(String, State)>, log: PathBuf, ready: Sender<isize>, closed: Sender<()>) {
    init_com_sta();
    // SAFETY: plain Win32 calls on this thread's own window.
    unsafe {
        // Sharp text on high-DPI screens, for this thread's window only (the game is left alone).
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem().max(96) as i32;
        WINDOW_DPI.store(dpi, Ordering::Relaxed);
        let px = |v: i32| v * dpi / 96;

        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PROGRESS_CLASS | ICC_LINK_CLASS,
        };
        InitCommonControlsEx(&icc);
        let instance = GetModuleHandleW(null());
        let class = wide("VIperLauncher");
        let dark_bg = CreateSolidBrush(0x0013_0C0A); // #0a0c13 (BGR)
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: dark_bg,
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);

        let w = px(1060);
        // Always use the full launcher height (even when reopening after a crash with no steps)
        // so the sidebar and hero card stay full-sized instead of shrinking to the 560px min height.
        let h_client = px(700);
        let style = WS_OVERLAPPEDWINDOW;
        let mut r = RECT { left: 0, top: 0, right: w, bottom: h_client };
        AdjustWindowRectEx(&mut r, style, 0, 0);
        let (ww, wh) = (r.right - r.left, r.bottom - r.top);
        let x = ((GetSystemMetrics(SM_CXSCREEN) - ww) / 2).max(0);
        let y = ((GetSystemMetrics(SM_CYSCREEN) - wh) / 2).max(0);
        let title_w = wide(title);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title_w.as_ptr(),
            style,
            x,
            y,
            ww,
            wh,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        enable_dark_titlebar(hwnd);

        // Try hosting the React UI in WebView2; fall back to plain Win32 controls if unavailable.
        let hwnd_raw = hwnd as isize;
        UI_READY.store(false, Ordering::Relaxed);
        let webview = build_launcher_webview(hwnd, w, h_client, false, None, move |body| {
            post_msg(hwnd_raw as HWND, Msg::Ipc(body));
        });
        let fallback = match webview {
            Ok(wv) => {
                WEBVIEW.with(|slot| *slot.borrow_mut() = Some(wv));
                // The page must say it rendered, or the window switches to the plain controls.
                SetTimer(hwnd, TIMER_UI_READY, UI_READY_TIMEOUT.as_millis() as u32, None);
                None
            }
            Err(e) => {
                eprintln!("VIper: {e} (WebView2 runtime {}); showing the plain window", webview2_version());
                crate::beta_logs::trigger_launcher_log_upload_async(
                    viper_patch::cli::program_dir(),
                    "launcher-webview-fallback",
                );
                Some(build_win32_fallback(hwnd, instance, steps.len() as i32, px))
            }
        };

        HAS_WEBVIEW.store(fallback.is_none(), Ordering::Relaxed);
        let fresh = Shared::blank(steps, fallback, log, closed);
        PAINT_FAILED.store(false, Ordering::Relaxed);
        if let Err(m) = STATE.set(Mutex::new(fresh)) {
            // A second window (the problem screen after the game stopped): keep what the first one
            // knew (game folder, mods, runtimes, settings), or it shows "Select game exe" and no mods.
            let fresh = m.into_inner().unwrap_or_else(|e| e.into_inner());
            let mut s = state();
            let old = std::mem::replace(&mut *s, fresh);
            s.keep_from(old);
        }
        redraw_state();
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
        let _ = ready.send(hwnd as isize);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // Never feed WebView2 messages through IsDialogMessageW: walking cross-process
            // Chromium child HWNDs for WS_TABSTOP can hang the UI thread.
            if HAS_WEBVIEW.load(Ordering::Relaxed) || IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if let Some(tx) = state().closed.take() {
            let _ = tx.send(());
        }
    }
}

/// The page didn't report its first render in time: say so in launcher.log, send the logs (Beta
/// Testers), and switch the window to the plain Win32 controls, which work (and can update) without
/// the page.
fn page_did_not_render(hwnd: HWND) {
    let reason = page_not_rendered_reason();
    eprintln!("launcher page did not render: {reason} (WebView2 {}); switching to the plain window", webview2_version());
    let (program_dir, game_dir, steps) = {
        let s = state();
        (s.program_dir.clone(), s.game_dir.clone(), s.steps.len() as i32)
    };
    if let Some(dir) = program_dir.filter(|d| viper_patch::update::upload_logs(d)) {
        let game = game_dir.unwrap_or_else(|| dir.clone());
        std::thread::spawn(move || {
            if let Some(id) = crate::beta_logs::upload_session_logs(&dir, &game, "launcher page (did not render)", -2) {
                println!("launcher page failure sent with the beta logs: {id}");
            }
        });
    }
    // Drop the WebView (its window goes with it) and build the plain controls in its place.
    WEBVIEW.with(|slot| drop(slot.borrow_mut().take()));
    HAS_WEBVIEW.store(false, Ordering::Relaxed);
    let dpi = WINDOW_DPI.load(Ordering::Relaxed).max(96);
    let px = move |v: i32| v * dpi / 96;
    // SAFETY: our own window, on its thread.
    let fb = unsafe { build_win32_fallback(hwnd, GetModuleHandleW(null()), steps, px) };
    state().fallback = Some(fb);
    redraw_state();
    unsafe { windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 1) };
}

unsafe fn build_win32_fallback(
    hwnd: HWND,
    instance: windows_sys::Win32::Foundation::HMODULE,
    n: i32,
    px: impl Fn(i32) -> i32,
) -> Win32Fallback {
    let bg_color = GetSysColor(COLOR_WINDOW);
    let bg = CreateSolidBrush(bg_color);
    let (w, inner) = (px(480), px(432));
    let steps_top = px(76);
    let bar_top = steps_top + n * px(28) + px(10);
    let status_top = bar_top + px(26);
    let buttons_top = status_top + px(64);
    let beta_top = buttons_top + px(40);
    let switch_top = beta_top + px(28);
    let credit_top = switch_top + px(28);
    let update_top = credit_top + px(28);
    let h_client = update_top + px(38);
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut r = RECT { left: 0, top: 0, right: w, bottom: h_client };
    AdjustWindowRectEx(&mut r, style, 0, 0);
    SetWindowPos(hwnd, null_mut(), 0, 0, r.right - r.left, r.bottom - r.top, SWP_NOMOVE | SWP_NOZORDER);

    let face = wide("Segoe UI");
    let font = |size: i32, weight: i32| CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
    let (big, normal) = (font(22, 600), font(15, 400));
    let child = |class: *const u16, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: usize, f| {
        let t = wide(text);
        let c = CreateWindowExW(
            0,
            class,
            t.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            hwnd,
            id as HMENU,
            instance,
            null(),
        );
        SendMessageW(c, WM_SETFONT, f as WPARAM, 1);
        c
    };
    let static_class = wide("STATIC");
    let button_class = wide("BUTTON");
    child(static_class.as_ptr(), "VIper", 0, px(24), px(16), inner, px(32), 0, big);
    child(static_class.as_ptr(), &tr!("native.fallback.title"), 0, px(24), px(46), inner, px(22), 0, normal);
    let step_labels: Vec<(HWND, HWND)> = (0..n)
        .map(|i| {
            let y = steps_top + i * px(28);
            let mark = child(static_class.as_ptr(), "", 0x80, px(24), y, px(24), px(24), 0, normal);
            let name = child(static_class.as_ptr(), "", 0x80, px(52), y, inner - px(28), px(24), 0, normal);
            (mark, name)
        })
        .collect();
    let bar = child(PROGRESS_CLASSW, "", 0, px(24), bar_top, inner, px(14), 0, normal);
    SendMessageW(bar, PBM_SETRANGE32, 0, 100);
    let status = child(static_class.as_ptr(), "", 0x80, px(24), status_top, inner, px(58), 0, normal);
    let open_log = child(button_class.as_ptr(), &tr!("native.fallback.openLog"), BS_PUSHBUTTON as u32, w - px(24) - px(212), buttons_top, px(100), px(30), ID_LOG, normal);
    let close = child(button_class.as_ptr(), &tr!("native.fallback.close"), BS_DEFPUSHBUTTON as u32, w - px(24) - px(100), buttons_top, px(100), px(30), ID_CLOSE, normal);
    let play = child(button_class.as_ptr(), &tr!("native.fallback.play"), BS_DEFPUSHBUTTON as u32, w - px(24) - px(120), buttons_top, px(120), px(30), ID_PLAY, normal);
    let no_mods = child(button_class.as_ptr(), &tr!("native.fallback.withoutMods"), BS_PUSHBUTTON as u32, w - px(24) - px(252), buttons_top, px(120), px(30), ID_NO_MODS, normal);
    let mods_folder = child(button_class.as_ptr(), &tr!("native.fallback.modsFolder"), BS_PUSHBUTTON as u32, px(24), buttons_top, px(110), px(30), ID_MODS_FOLDER, normal);
    let beta = child(
        button_class.as_ptr(),
        &tr!("native.fallback.becomeBetaTester"),
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
        px(24),
        beta_top,
        inner,
        px(22),
        ID_BETA,
        normal,
    );
    let link_class = wide("SysLink");
    let switch = child(link_class.as_ptr(), "", 0, px(24), switch_top, inner, px(20), ID_SWITCH, normal);
    let credit = child(
        link_class.as_ptr(),
        // Filled in by `redraw_state` right after (the state doesn't exist yet on the first window).
        &tr!("native.fallback.runtime", runtime = tr!("native.fallback.runtimeAuto")),
        0,
        px(24),
        credit_top,
        inner,
        px(20),
        ID_CREDIT,
        normal,
    );
    // "Update to vX": shown when a newer launcher is offered, so this plain window can always
    // update itself (a launcher whose page can't render must never strand anyone).
    let update = child(button_class.as_ptr(), &tr!("native.fallback.update", version = ""), BS_PUSHBUTTON as u32, px(24), update_top, inner, px(30), ID_UPDATE, normal);
    for b in [open_log, close, play, no_mods, mods_folder, beta, switch, update] {
        ShowWindow(b, SW_HIDE);
    }
    PAINT_BG.store(bg as isize, Ordering::Relaxed);
    PAINT_STATUS.store(status as isize, Ordering::Relaxed);
    Win32Fallback {
        step_labels,
        status,
        bar,
        close,
        open_log,
        play,
        no_mods,
        mods_folder,
        beta,
        switch,
        credit,
        update,
    }
}

/// Whether the Become Beta Tester toggle shows: while launching, and in the window a problem opens
/// (which has no steps: it used to hide the toggle there).
fn beta_visible(s: &Shared) -> bool {
    s.program_dir.is_some() && (s.failed || (!s.steps.is_empty() && s.ready_since.is_none()))
}

/// The fallback window's "Runtime: ..." line: the chosen runtime by name, or "Auto · <name>" for
/// the one Auto starts on this PC (the same choice the Runtime Picker shows), never a fixed text.
fn runtime_credit(s: &Shared) -> String {
    tr!("native.fallback.runtime", runtime = runtime_credit_label(s.selected_runtime.as_deref(), &s.runtimes, s.runtime_recommendation.as_ref().map(|r| r.runtime)))
}

fn runtime_credit_label(
    selected: Option<&str>,
    custom: &[viper_patch::update::RuntimeEntry],
    auto: Option<crate::runtime::ManagedRuntime>,
) -> String {
    match selected {
        Some(id) => crate::runtime::ManagedRuntime::from_id(id)
            .map(|m| m.display_name().to_string())
            .or_else(|| custom.iter().find(|r| r.id == id).map(|r| r.name.clone()))
            .unwrap_or_else(|| id.to_string()),
        None => match auto {
            Some(m) => tr!("native.fallback.runtimeAutoWith", runtime = m.display_name()),
            None => tr!("native.fallback.runtimeAuto"),
        },
    }
}

/// Pushes the current state to the React WebView (or updates Win32 fallback controls).
///
/// IMPORTANT: Never hold `STATE` while calling `wv.evaluate_script`, because WebView2's COM STA
/// cross-process call pumps Win32 messages on this thread and can re-enter `wnd_proc`, which would
/// self-deadlock on the non-reentrant `Mutex`.
fn redraw_state() {
    // Never hold `WEBVIEW` borrow across `evaluate_script`: WebView2 pumps messages inside it
    // (exact pattern from mp-ui).
    let wv = WEBVIEW.with(|slot| slot.borrow_mut().take());
    if let Some(wv) = wv {
        let script = {
            let mut s = state();
            let script = build_ui_script(&s);
            // Once the page has signaled ready, deliver each toast once so a subsequent state
            // refresh never resurrects a timed-out or dismissed toast.
            if script.is_some() && UI_READY.load(Ordering::Relaxed) {
                s.toast = None;
            }
            script
        };
        if let Some(script) = script {
            let _ = wv.evaluate_script(&script);
        }
        WEBVIEW.with(|slot| *slot.borrow_mut() = Some(wv));
        return;
    }

    let s = state();
    redraw_win32_fallback(&s);
}

fn detect_runtime_versions(runtimes: &[RuntimeEntry]) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for r in runtimes {
        if let RuntimeKind::Victory { path } = &r.kind {
            if let Some(ver) = crate::emulator::detect_exe_version(Path::new(path)) {
                out.insert(r.id.clone(), ver);
            }
        }
    }
    out
}

fn build_ui_script(s: &Shared) -> Option<String> {
    let n = s.steps.len().max(1);
    let done = s
        .steps
        .iter()
        .filter(|(_, st)| matches!(st, State::Done | State::Skipped))
        .count();
    let pos = if s.ready_since.is_some() { 100 } else { done * 100 / n };

    let ui_state = UiState {
        version: env!("CARGO_PKG_VERSION"),
        steps: s
            .steps
            .iter()
            .map(|(name, st)| UiStep {
                name: name.as_str(),
                state: st.as_str(),
            })
            .collect(),
        progress: pos,
        status: s.status_text.as_str(),
        download: s.download.map(|(done, total)| UiDownload { done, total }),
        choosing: s.choosing.is_some(),
        waiting_for_game: s.waiting_for_game.is_some(),
        failed: s.failed,
        update_available: s.update_available.as_ref().map(|u| UiUpdateAvailable {
            version: u.version.as_str(),
            notes: u.notes.as_str(),
        }),
        selected_runtime: s.selected_runtime.as_deref(),
        default_victory_version: s.default_victory_version.as_deref(),
        victory_releases: &s.victory_releases,
        managed_runtimes: crate::runtime::ManagedRuntime::ALL
            .iter()
            .map(|&rt| {
                let spec = rt.spec();
                UiManagedRuntimeInfo {
                    id: spec.id,
                    name: spec.display_name,
                    description: rt.short_desc(),
                    legacy: spec.legacy,
                    experimental: spec.experimental,
                    installed_version: s.managed_versions.get(&rt).map(String::as_str),
                    releases: s
                        .managed_releases
                        .get(&rt)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                    supports_shader_tools: spec.supports_shader_tools,
                }
            })
            .collect(),
        runtime_recommendation: s.runtime_recommendation.as_ref(),
        runtimes: s
            .runtimes
            .iter()
            .map(|r| match &r.kind {
                RuntimeKind::Victory { path } => UiRuntimeItem {
                    id: r.id.as_str(),
                    name: r.name.as_str(),
                    kind: "victory",
                    value: path.as_str(),
                    version: s.runtime_versions.get(&r.id).map(String::as_str),
                },
                RuntimeKind::Custom { command } => UiRuntimeItem {
                    id: r.id.as_str(),
                    name: r.name.as_str(),
                    kind: "custom",
                    value: command.as_str(),
                    version: None,
                },
            })
            .collect(),
        beta_enabled: s.beta_enabled,
        upload_logs: s.upload_logs,
        show_console: s.show_console,
        language: crate::i18n::choice(),
        detected_language: crate::i18n::detected().code,
        resolved_language: crate::i18n::current().code,
        game_language: crate::i18n::game_choice(),
        offline_mode: s.offline_mode,
        performance_mode: s.performance_mode,
        favorite_mods: &s.favorite_mods,
        beta_mods_default: Some(mods_base())
            .as_deref()
            .is_some_and(|d| viper_patch::rollback::Prefs::load(d).beta_default),
        preload_jobs: s.preload_jobs,
        ram_gb: s.ram_gb,
        vram_gb: s.vram_gb,
        perf_recommended: s.perf_recommended,
        perf_recommended_jobs: s.perf_recommended_jobs,
        has_settings_backup: s.has_settings_backup,
        custom_env_vars: &s.custom_env_vars,
        custom_launch_args: &s.custom_launch_args,
        share_saves: s.share_saves,
        your_runtimes: &s.your_runtimes,
        running: s.running.as_ref(),
        launched_by_viper: s.program_dir.is_some() && crate::attach::ATTACHED.load(Ordering::Acquire) == 0,
        attached_pid: Some(crate::attach::ATTACHED.load(Ordering::Acquire)).filter(|&p| p != 0),
        saves_import: s.saves_import.as_ref(),
        active_saves_path: s.active_saves_path.as_deref(),
        detected_saves: &s.detected_saves,
        beta_visible: beta_visible(&s),
        switch_offer: s.switch_offer.as_ref().map(|o| split_switch_link(&o.link)),
        game_dir: s.game_dir.as_ref().map(|p| p.display().to_string()),
        store_mods: &s.store_mods,
        store_loading: s.store_loading,
        store_error: s.store_error.as_deref(),
        store_busy_id: s.store_busy_id.as_deref(),
        installed_mods: &s.installed_mods,
        suggestion_submitting: s.suggestion_submitting,
        suggestion_result: s.suggestion_result.as_deref(),
        suggestion_error: s.suggestion_error.as_deref(),
        dev_signed_in: s.dev_token.is_some(),
        dev_loading: s.dev_loading,
        dev_busy: s.dev_busy,
        dev_error: s.dev_error.as_deref(),
        dev_account: s.dev_account.as_ref(),
        dev_token_shown: s.dev_token.as_deref().filter(|_| s.dev_token_shown),
        account: UiAccount {
            signed_in: s.account_token.is_some(),
            username: s.account.as_ref().map(|a| a.username.as_str()),
            loading: s.account_loading,
            busy: s.account_busy,
            error: s.account_error.as_deref(),
        },
        purchases: UiPurchases {
            paid: &s.paid_mods,
            owned: &s.owned_mods,
            loading: s.purchases_loading,
            error: s.purchases_error.as_deref(),
        },
        player_drops: &s.player_drops,
        player_drop_busy_id: s.player_drop_busy_id.as_deref(),
        toast: s.toast.as_deref(),
        game_find_error: s.game_find_error.as_deref(),
        game_finding: s.game_finding,
        overlay_mode: s.overlay_mode,
        overlay_open: s.overlay_open,
        overlay_connected: s.overlay_connected,
        overlay_hotkey: &s.overlay_hotkey,
        reserved_keys: &s.reserved_keys,
        pending_changes: &s.pending_changes,
        applying_changes: s.applying_changes,
        apply_result: s.apply_result.as_ref(),
        live_mods: &s.live_mods,
        vise: &s.vise,
        vise_busy: s.vise_busy,
        key_remaps: &s.key_remaps,
        profiles: &s.profiles,
    };
    serde_json::to_string(&ui_state)
        .ok()
        .map(|json| format!("window.__VIPER_STATE__={json};window.__viperUpdate&&window.__viperUpdate({json});"))
}

fn redraw_win32_fallback(s: &Shared) {
    let n = s.steps.len().max(1);
    let done = s
        .steps
        .iter()
        .filter(|(_, st)| matches!(st, State::Done | State::Skipped))
        .count();
    let pos = if s.ready_since.is_some() { 100 } else { done * 100 / n };

    let Some(fb) = &s.fallback else {
        return;
    };
    for ((name, st), &(mark_label, name_label)) in s.steps.iter().zip(&fb.step_labels) {
        let mark = match st {
            State::Todo => "\u{25CB}",
            State::Now => "\u{25B6}",
            State::Waiting => "!",
            State::Done => "\u{2714}",
            State::Skipped => "\u{2013}",
            State::Failed => "\u{2716}",
        };
        let (mark, name) = (wide(mark), wide(name));
        // SAFETY: live child windows of ours.
        unsafe {
            SetWindowTextW(mark_label, mark.as_ptr());
            SetWindowTextW(name_label, name.as_ptr());
        }
    }
    // SAFETY: as above.
    unsafe {
        SendMessageW(fb.bar, PBM_SETPOS, pos, 0);
        let status_w = wide(&s.status_text);
        SetWindowTextW(fb.status, status_w.as_ptr());
        let show = if s.failed { SW_SHOW } else { SW_HIDE };
        ShowWindow(fb.close, show);
        ShowWindow(fb.open_log, show);
        let choose = if s.choosing.is_some() { SW_SHOW } else { SW_HIDE };
        for b in [fb.play, fb.no_mods, fb.mods_folder] {
            ShowWindow(b, choose);
        }
        ShowWindow(fb.beta, if beta_visible(s) { SW_SHOW } else { SW_HIDE });
        let credit = wide(&runtime_credit(s));
        SetWindowTextW(fb.credit, credit.as_ptr());
        SendMessageW(fb.beta, BM_SETCHECK, usize::from(s.beta_enabled), 0);
        let switch = s.switch_offer.is_some() && (s.choosing.is_some() || s.failed);
        ShowWindow(fb.switch, if switch { SW_SHOW } else { SW_HIDE });
        let play = wide(&if s.update_available.is_some() { tr!("native.fallback.updateAndPlay") } else { tr!("native.fallback.play") });
        SetWindowTextW(fb.play, play.as_ptr());
        match (&s.update_available, s.choosing.is_some()) {
            (Some(u), true) => {
                let text = wide(&tr!("native.fallback.update", version = u.version));
                SetWindowTextW(fb.update, text.as_ptr());
                ShowWindow(fb.update, SW_SHOW);
            }
            _ => {
                ShowWindow(fb.update, SW_HIDE);
            }
        }
    }
}

/// After this long without a game window the launcher says so (and logs it), then logs again
/// every [`GAME_WINDOW_NOTE_EVERY`] seconds.
const GAME_WINDOW_NOTE_AFTER: u64 = 120;
const GAME_WINDOW_NOTE_EVERY: u64 = 30;

/// The runtime's executable name, for the player (`larp.exe`): the game or runtime process in
/// the tree (the one behind `cmd /C` or a restart), else the process VIper started, else "The game".
fn runtime_name(pid: u32, all: &[crate::system::Proc], tree: &[crate::system::Proc]) -> String {
    tree.iter()
        .find(|p| crate::system::is_game_process(&p.name))
        .or_else(|| all.iter().find(|p| p.pid == pid))
        .map_or_else(|| "The game".to_owned(), |p| p.name.clone())
}

/// A line in launcher.log while the game shows no window: which processes the runtime is (it may
/// have ended and restarted itself), so a log of a run that never showed the game says why.
fn note_no_game_window(pid: u32, all: &[crate::system::Proc], tree: &[crate::system::Proc], waited: u64) {
    let me = all.iter().find(|p| p.pid == pid).map_or_else(|| format!("{pid} (ended)"), |p| format!("{pid} {}", p.name));
    let started: Vec<String> = tree.iter().map(|p| format!("{} {} (from {})", p.pid, p.name, p.parent)).collect();
    println!(
        "{} no game window yet, {waited} s after start: runtime {me}{}",
        crate::system::utc_now_text(),
        if started.is_empty() { String::new() } else { format!("; started by it: {}", started.join(", ")) }
    );
}

/// The visible top-level window of process `pid` (the game's), if it shows one.
pub(crate) fn game_window(pid: u32) -> Option<HWND> {
    struct Find {
        pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> i32 {
        let f = unsafe { &mut *(l as *mut Find) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == f.pid && unsafe { IsWindowVisible(hwnd) } != 0 && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null() {
            f.found = hwnd;
            return 0;
        }
        1
    }
    unsafe {
        let mut find = Find { pid, found: null_mut() };
        EnumWindows(Some(each), &mut find as *mut Find as LPARAM);
        (!find.found.is_null()).then_some(find.found)
    }
}

fn spawn_file_picker(hwnd: HWND, target: String) {
    let all = tr!("native.picker.allFiles");
    let (title, filter, def_ext) = match target.as_str() {
        "suggestion_dll" => (
            tr!("native.picker.selectModDll"),
            format!("{}\0*.dll\0{all}\0*.*\0\0", tr!("native.picker.modDll")),
            "dll",
        ),
        "suggestion_vise" => (
            "Select VISE Mod (.asi, .luau, or .zip)".into(),
            format!("VISE Mods (*.asi;*.luau;*.zip)\0*.asi;*.luau;*.zip\0{all}\0*.*\0\0"),
            "asi",
        ),
        "suggestion_ui" => (
            tr!("native.picker.selectModUi"),
            format!("{}\0*.html;*.htm\0{all}\0*.*\0\0", tr!("native.picker.htmlFiles")),
            "html",
        ),
        "suggestion_thumb" | "dev_thumb" => (
            tr!("native.picker.selectThumbnail"),
            format!("{}\0*.png;*.jpg;*.jpeg;*.webp\0{all}\0*.*\0\0", tr!("native.picker.images")),
            "png",
        ),
        "victory_exe" => (
            tr!("native.picker.selectVictoryExe"),
            format!("{}\0*.exe\0{all}\0*.*\0\0", tr!("native.picker.executable")),
            "exe",
        ),
        _ => (
            tr!("native.picker.selectFile"),
            format!("{all}\0*.*\0\0"),
            "",
        ),
    };
    let hwnd_raw = hwnd as isize;
    std::thread::spawn(move || {
        if let Some(path) = pick_native_file(&title, &filter, def_ext) {
            post_msg(
                hwnd_raw as HWND,
                Msg::FilePicked {
                    target,
                    path: path.display().to_string(),
                },
            );
        }
    });
}

/// Finds the game exe from what the player picked, pasted or dropped (the exe, the game's folder,
/// or any file or folder in it), off the window's thread, then tells the window.
fn spawn_game_resolve(hwnd: HWND, input: PathBuf) {
    let hwnd_raw = hwnd as isize;
    {
        let mut s = state();
        s.game_finding = true;
        s.game_find_error = None;
    }
    redraw_state();
    std::thread::spawn(move || {
        let skip: Vec<PathBuf> = [viper_patch::cli::program_dir().join("runtimes")].into();
        println!("looking for the game from {}", input.display());
        let m = match viper_patch::find::resolve_game(&input, &skip) {
            Ok((exe, how)) => {
                println!("  found {} ({how:?})", exe.display());
                Msg::GameExePicked(exe, how)
            }
            Err(e) => {
                println!("  not found: {e}");
                Msg::GameNotFound(input, e)
            }
        };
        post_msg(hwnd_raw as HWND, m);
    });
}

/// The folder picker (the modern one, where a folder path can be pasted into the Folder box).
fn pick_folder_dialog(title: &str) -> Option<PathBuf> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };
    // SAFETY: COM calls on this (picker) thread, in a single-threaded apartment as the dialog wants.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from(title));
        // No owner: a cross-thread owner window can deadlock the dialog's modal loop.
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.filter(|p| !p.is_empty()).map(PathBuf::from)
    }
}

fn pick_native_file(title: &str, filter_double_null: &str, def_ext: &str) -> Option<PathBuf> {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct OpenFileNameW {
        struct_size: u32,
        owner: *mut c_void,
        instance: *mut c_void,
        filter: *const u16,
        custom_filter: *mut u16,
        max_cust_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        def_ext: *const u16,
        cust_data: isize,
        hook: *const c_void,
        template_name: *const u16,
        reserved_ptr: *mut c_void,
        reserved: u32,
        flags_ex: u32,
    }

    const OFN_HIDEREADONLY: u32 = 0x4;
    const OFN_NOCHANGEDIR: u32 = 0x8;
    const OFN_PATHMUSTEXIST: u32 = 0x800;
    const OFN_FILEMUSTEXIST: u32 = 0x1000;
    const OFN_DONTADDTORECENT: u32 = 0x0200_0000;
    const OFN_EXPLORER: u32 = 0x8_0000;

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
    }

    let filter: Vec<u16> = filter_double_null.encode_utf16().collect();
    let title_w = wide(title);
    let def_ext_w = (!def_ext.is_empty()).then(|| wide(def_ext));
    let mut file = vec![0u16; 32 * 1024];
    let mut ofn = OpenFileNameW {
        struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        owner: null_mut(),
        instance: null_mut(),
        filter: filter.as_ptr(),
        custom_filter: null_mut(),
        max_cust_filter: 0,
        filter_index: 1,
        file: file.as_mut_ptr(),
        max_file: file.len() as u32,
        file_title: null_mut(),
        max_file_title: 0,
        initial_dir: null(),
        title: title_w.as_ptr(),
        flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT,
        file_offset: 0,
        file_extension: 0,
        def_ext: def_ext_w.as_ref().map_or(null(), |d| d.as_ptr()),
        cust_data: 0,
        hook: null(),
        template_name: null(),
        reserved_ptr: null_mut(),
        reserved: 0,
        flags_ex: 0,
    };
    unsafe {
        CoInitializeEx(null_mut(), 0x2);
        if GetOpenFileNameW(&mut ofn) == 0 {
            return None;
        }
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(OsString::from_wide(&file[..len]).into())
}

fn pick_native_folder(title: &str) -> Option<PathBuf> {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct BrowseInfoW {
        hwnd_owner: *mut c_void,
        pidl_root: *const c_void,
        psz_display_name: *mut u16,
        lpsz_title: *const u16,
        ul_flags: u32,
        lpfn: *const c_void,
        lparam: isize,
        i_image: i32,
    }

    const BIF_RETURNONLYFSDIRS: u32 = 0x0001;
    const BIF_NEWDIALOGSTYLE: u32 = 0x0040;

    #[link(name = "shell32")]
    extern "system" {
        fn SHBrowseForFolderW(lpbi: *mut BrowseInfoW) -> *mut c_void;
        fn SHGetPathFromIDListW(pidl: *const c_void, psz_path: *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
        fn CoTaskMemFree(pv: *mut c_void);
    }

    let title_w = wide(title);
    let mut display_name = vec![0u16; 260];
    let mut bi = BrowseInfoW {
        hwnd_owner: null_mut(),
        pidl_root: null(),
        psz_display_name: display_name.as_mut_ptr(),
        lpsz_title: title_w.as_ptr(),
        ul_flags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: null(),
        lparam: 0,
        i_image: 0,
    };
    unsafe {
        CoInitializeEx(null_mut(), 0x2);
        let pidl = SHBrowseForFolderW(&mut bi);
        if pidl.is_null() {
            return None;
        }
        let mut path_buf = vec![0u16; 32 * 1024];
        let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
        CoTaskMemFree(pidl);
        if ok == 0 {
            return None;
        }
        let len = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
        if len == 0 {
            return None;
        }
        Some(OsString::from_wide(&path_buf[..len]).into())
    }
}

fn compute_saves_snapshot(
    share_saves: bool,
    selected_runtime: Option<&str>,
    runtimes: &[RuntimeEntry],
    game_dir: Option<&Path>,
    program_dir: Option<&Path>,
) -> (Option<String>, Vec<crate::saves::DetectedSaveSource>) {
    let fallback_dir = PathBuf::from(".");
    let prog = program_dir.unwrap_or(&fallback_dir);
    let active = crate::saves::active_saves_dir(share_saves, selected_runtime, runtimes, game_dir, prog);
    let sources = crate::saves::scan_save_sources(active.as_deref(), runtimes, game_dir, prog);
    (active.map(|p| p.display().to_string()), sources)
}

fn refresh_saves_in_state(s: &mut Shared) {
    let (active_path, sources) = compute_saves_snapshot(
        s.share_saves,
        s.selected_runtime.as_deref(),
        &s.runtimes,
        s.game_dir.as_deref(),
        s.program_dir.as_deref(),
    );
    s.active_saves_path = active_path;
    s.detected_saves = sources;
}

fn spawn_store_refresh(hwnd: HWND, game_dir: Option<PathBuf>) {
    let hwnd_raw = hwnd as isize;
    std::thread::spawn(move || {
        // Mods the store replaced are swapped first, so the list shows what is really installed.
        let replaced = game_dir.as_deref().map(apply_store_replacements).unwrap_or_default();
        let res = fetch_store_mods(game_dir.as_deref()).map(|mut mods| {
            if let Some(dir) = game_dir.as_deref() {
                install_missing_successor_uis(dir, &mods, &replaced);
            }
            add_replaced_stubs(&mut mods, &replaced);
            mods
        });
        post_msg(hwnd_raw as HWND, Msg::StoreLoaded(res));
    });
}

/// Loads the developer account for My Mods in the background.
fn spawn_dev_refresh(hwnd: HWND, token: String) {
    let hwnd_raw = hwnd as isize;
    std::thread::spawn(move || {
        let res = crate::dev_account::call("GET", &format!("{}/me", crate::dev_account::API), &token, &[]);
        post_msg(hwnd_raw as HWND, Msg::DevLoaded(res));
    });
}

/// Reads the purchase catalog and, with a session, the account and the mods it owns (background).
fn spawn_account_sync(hwnd: HWND) {
    let token = {
        let mut s = state();
        s.purchases_loading = true;
        s.account_loading = s.account_token.is_some();
        s.account_token.clone()
    };
    redraw_state();
    let hwnd_raw = hwnd as isize;
    std::thread::spawn(move || {
        let catalog = crate::account::fetch_catalog();
        let me = token.as_deref().map(crate::account::me);
        let owned = match (&me, token.as_deref()) {
            (Some(Ok(Some(_))), Some(t)) => Some(crate::account::fetch_owned(t)),
            _ => None,
        };
        let drops = match (&me, token.as_deref()) {
            (Some(Ok(Some(_))), Some(t)) => Some(crate::account::fetch_player_drops(t)),
            _ => None,
        };
        post_msg(hwnd_raw as HWND, Msg::AccountSynced(AccountSync { catalog, me, owned, drops }));
    });
}

/// Signs in (`repeat`: `None`) or creates an account (background).
fn spawn_account_sign_in(hwnd: HWND, username: String, password: String, repeat: Option<String>) {
    {
        let mut s = state();
        if s.account_busy {
            return;
        }
        s.account_busy = true;
        s.account_error = None;
    }
    redraw_state();
    let hwnd_raw = hwnd as isize;
    std::thread::spawn(move || {
        let username = username.trim().to_string();
        let res = match &repeat {
            Some(r) => crate::account::sign_up(&username, &password, r),
            None => crate::account::sign_in(&username, &password),
        }
        .and_then(|(a, t)| crate::account::save_token(&t).map(|()| (a, t)));
        post_msg(hwnd_raw as HWND, Msg::AccountSignedIn(res));
    });
}

/// Forgets the session here (the server is told in the background; the token goes either way).
fn drop_account_session(s: &mut Shared) -> Option<String> {
    crate::account::clear_token();
    s.account = None;
    s.owned_mods.clear();
    s.player_drops.clear();
    s.player_drop_busy_id = None;
    s.account_token.take()
}

/// Downloads and installs a targeted player drop / private pre-release (plus any optional
/// companion assets) with SHA-256 verification and automatic backup of any existing DLL for
/// 1-click rollback.
fn install_player_drop(game_dir: &Path, drop: &crate::account::PlayerDrop) -> Result<String, String> {
    if !is_safe_mod_file(&drop.file) {
        return Err(format!("Refusing unsafe mod filename: {}", drop.file));
    }
    for a in &drop.assets {
        if !crate::account::is_safe_asset_rel_path(&a.path) {
            return Err(format!("Refusing unsafe companion asset path: {}", a.path));
        }
    }
    let mods_dir = viper_patch::mods::dir(game_dir);
    std::fs::create_dir_all(&mods_dir)
        .map_err(|e| io_failed(tr!("native.io.cannotCreate", path = mods_dir.display(), error = e), &e))?;
    let data = crate::account::download_player_drop(&drop.id, drop.size, &drop.sha256)?;
    // Companion assets first: the DLL only goes in once every asset is downloaded, verified, and
    // atomically written under `mods_dir`.
    let installed_assets = crate::account::install_player_drop_assets_with(&mods_dir, &drop.assets, |a| {
        crate::account::download_player_drop_asset(&drop.id, &a.path, a.size, &a.sha256)
    })?;
    let prev = installed_version_label(game_dir, &drop.file);
    viper_patch::rollback::keep_before_replace(
        game_dir,
        &drop.file,
        &drop.sha256,
        viper_patch::rollback::Label {
            version: &prev,
            id: &drop.mod_id,
            replaced_by: "",
        },
        |_| {},
    );
    place_mod_file(&mods_dir, &drop.file, &data)?;
    if drop.has_ui {
        if let Ok(ui_bytes) = crate::account::download_player_drop_ui(&drop.id) {
            let ui_path = mods_dir.join(format!("{}.ui.html", mod_stem(&drop.file)));
            let _ = viper_patch::fetch::write_atomic(&ui_path, &ui_bytes);
        }
    }
    let mut st = MarketplaceState::load(&mods_dir);
    let prev_assets = st
        .installed
        .get(&drop.mod_id)
        .map(|r| r.assets.clone())
        .unwrap_or_default();
    let final_assets = if installed_assets.is_empty() {
        prev_assets
    } else {
        let stale: Vec<String> = prev_assets
            .into_iter()
            .filter(|old| !installed_assets.iter().any(|cur| cur.eq_ignore_ascii_case(old)))
            .collect();
        remove_mod_assets(&mods_dir, &stale);
        installed_assets
    };
    let label = if drop.name.is_empty() { drop.mod_id.as_str() } else { drop.name.as_str() };
    let asset_count = drop.assets.len();
    st.installed.insert(
        drop.mod_id.clone(),
        MarketplaceRecord {
            file: drop.file.clone(),
            name: label.to_string(),
            version: drop.version.clone(),
            sha256: drop.sha256.clone(),
            assets: final_assets,
        },
    );
    st.save(&mods_dir);
    if asset_count > 0 {
        Ok(format!(
            "Installed {label} v{} (+{asset_count} companion asset{}, previous version backed up)",
            drop.version,
            if asset_count == 1 { "" } else { "s" }
        ))
    } else {
        Ok(format!("Installed {label} v{} (previous version backed up)", drop.version))
    }
}

/// Starts a My Mods action with the saved token; `f` runs in the background and gives the toast.
fn spawn_dev_action(hwnd: HWND, f: impl FnOnce(&str) -> Result<String, String> + Send + 'static) {
    let token = {
        let mut s = state();
        let Some(t) = s.dev_token.clone() else { return };
        s.dev_busy = true;
        t
    };
    redraw_state();
    let hwnd_raw = hwnd as isize;
    std::thread::spawn(move || post_msg(hwnd_raw as HWND, Msg::DevActionDone(f(&token))));
}

/// Saves a changed beta choice and puts the cached catalog on the new channels (no download: the
/// next Update or Update all fetches the build).
fn set_channel(save: impl FnOnce(&Path) -> Result<(), String>) {
    {
        let mut s = state();
        if let Some(dir) = Some(mods_base()) {
            if let Err(e) = save(&dir) {
                s.toast = Some(tr!("native.mods.saveBetaChoiceFailed", error = e));
            }
            let mut catalog = std::mem::take(&mut s.store_mods);
            apply_channels(&mut catalog, &viper_patch::rollback::Prefs::load(&dir));
            mark_installed(&dir, &mut catalog);
            s.store_mods = catalog;
            s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
        }
    }
    redraw_state();
}

fn handle_ipc(hwnd: HWND, body: &str) {
    let Ok(action) = serde_json::from_str::<IpcAction>(body) else {
        return;
    };
    match action {
        IpcAction::Ready => {
            if !UI_READY.swap(true, Ordering::Relaxed) {
                let ms = UI_LOAD.lock().ok().and_then(|l| l.as_ref().map(|(t, _)| t.elapsed().as_millis())).unwrap_or(0);
                println!("launcher page rendered in {ms} ms (WebView2 {})", webview2_version());
                OVERLAY_HOST.with(|slot| {
                    if let Some(host) = slot.borrow_mut().as_mut() {
                        overlay_log(host, &format!("page ready in {ms} ms"));
                    }
                });
                unsafe { KillTimer(hwnd, TIMER_UI_READY) };
            }
            let (sync, start_vise) = {
                let mut s = state();
                refresh_vise_in_state(&mut s);
                let sync = s.account_token.is_some() && s.account.is_none() && !s.account_loading;
                let start_vise = !s.offline_mode && !s.vise_busy && s.vise_latest_version.is_none();
                (sync, start_vise)
            };
            redraw_state();
            if sync {
                spawn_account_sync(hwnd);
            }
            if start_vise {
                spawn_vise_sync(hwnd, false);
            }
        }
        IpcAction::AccountRefresh | IpcAction::PurchasesRefresh => spawn_account_sync(hwnd),
        IpcAction::AccountSignIn { username, password } => spawn_account_sign_in(hwnd, username, password, None),
        IpcAction::AccountSignUp { username, password, repeat_password } => {
            spawn_account_sign_in(hwnd, username, password, Some(repeat_password))
        }
        IpcAction::AccountSignOut => {
            let token = {
                let mut s = state();
                let t = drop_account_session(&mut s);
                s.account_error = None;
                s.toast = Some(tr!("native.account.signedOut"));
                t
            };
            redraw_state();
            if let Some(t) = token {
                std::thread::spawn(move || crate::account::sign_out(&t));
            }
        }
        IpcAction::BuyMod { id } => {
            let link = {
                let mut s = state();
                let entry = crate::account::find_paid(&s.paid_mods, &id).cloned();
                match (entry, s.account.as_ref().map(|a| a.username.clone())) {
                    (None, _) => None,
                    (Some(_), None) => {
                        s.toast = Some(tr!("native.account.signInToBuy"));
                        None
                    }
                    (Some(p), Some(user)) => {
                        let link = crate::account::purchase_link(&p.purchase_url, &user);
                        if crate::account::openable(&link) {
                            s.toast = Some(tr!("native.account.buyOpened"));
                            Some(link)
                        } else {
                            s.toast = Some(tr!("native.account.noStorePage"));
                            None
                        }
                    }
                }
            };
            redraw_state();
            if let Some(link) = link {
                overlay_hide_for_external(hwnd);
                let _ = std::process::Command::new("explorer.exe").arg(link).spawn();
            }
        }
        IpcAction::InstallPlayerDrop { id } => {
            let drop_item = {
                let mut s = state();
                if s.player_drop_busy_id.is_some() {
                    return;
                }
                let Some(d) = s.player_drops.iter().find(|d| d.id == id).cloned() else {
                    return;
                };
                s.player_drop_busy_id = Some(id);
                d
            };
            redraw_state();
            let base = mods_base();
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let res = install_player_drop(&base, &drop_item);
                post_msg(hwnd_raw as HWND, Msg::PlayerDropDone(res));
            });
        }
        IpcAction::DismissPlayerDrop { id } => {
            let token = {
                let mut s = state();
                if s.player_drop_busy_id.is_some() {
                    return;
                }
                let Some(t) = s.account_token.clone() else {
                    return;
                };
                s.player_drop_busy_id = Some(id.clone());
                t
            };
            redraw_state();
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let res = crate::account::dismiss_player_drop(&token, &id)
                    .map(|()| "Dismissed private build.".to_string());
                post_msg(hwnd_raw as HWND, Msg::PlayerDropDone(res));
            });
        }
        IpcAction::Play
        | IpcAction::QuickPlay
        | IpcAction::UpdateAndPlay
        | IpcAction::UpdateOnly
        | IpcAction::NoMods => {
            let choice = match action {
                IpcAction::Play => Choice::Play,
                IpcAction::QuickPlay => Choice::QuickPlay,
                IpcAction::UpdateAndPlay => Choice::UpdateAndPlay,
                IpcAction::UpdateOnly => Choice::UpdateOnly,
                IpcAction::NoMods => Choice::WithoutMods,
                _ => unreachable!(),
            };
            {
                let mut s = state();
                if let Some(tx) = s.choosing.take() {
                    let _ = tx.send(choice);
                }
            }
            redraw_state();
        }
        IpcAction::ClearShaders => {
            let (program_dir, selected_victory) = {
                let mut s = state();
                s.toast = Some(tr!("native.shaders.clearing"));
                let sel = resolve_active_shader_exe(&s);
                (s.program_dir.clone(), sel)
            };
            redraw_state();
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let msg = clear_victory_shaders(program_dir.as_deref(), selected_victory.as_deref());
                post_msg(hwnd_raw as HWND, Msg::ClearShadersDone(msg));
            });
        }
        IpcAction::BakeShaders => {
            let (program_dir, selected_victory, game_dir, preload_jobs) = {
                let mut s = state();
                s.toast = Some(tr!("native.shaders.startingBaker"));
                let sel = resolve_active_shader_exe(&s);
                (s.program_dir.clone(), sel, s.game_dir.clone(), s.preload_jobs)
            };
            redraw_state();
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let msg = bake_victory_shaders(
                    program_dir.as_deref(),
                    selected_victory.as_deref(),
                    game_dir.as_deref(),
                    Some(preload_jobs),
                );
                post_msg(hwnd_raw as HWND, Msg::BakeShadersDone(msg));
            });
        }
        IpcAction::ModsFolder => {
            if let Some(dir) = state().mods_dir.clone() {
                overlay_hide_for_external(hwnd);
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
            }
        }
        IpcAction::ToggleBeta { enabled } => {
            let dir = {
                let mut s = state();
                s.beta_enabled = enabled;
                if enabled {
                    s.toast = Some(tr!("native.update.checkingBeta"));
                }
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                match viper_patch::update::set_beta_tester(&dir, enabled) {
                    Ok(()) => println!("beta tester: {}", if enabled { "on" } else { "off" }),
                    Err(e) => eprintln!("VIper: could not save beta tester setting: {e}"),
                }
                let hwnd_raw = hwnd as isize;
                std::thread::spawn(move || {
                    let opts = viper_patch::update::Options {
                        current_version: env!("CARGO_PKG_VERSION").into(),
                        ..Default::default()
                    };
                    let result = viper_patch::update::check_offer_now(&dir, &opts);
                    post_msg(hwnd_raw as HWND, Msg::BetaCheckDone { enabled, result });
                });
            }
        }
        IpcAction::ToggleUploadLogs { enabled } => {
            let dir = {
                let mut s = state();
                s.upload_logs = enabled;
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                match viper_patch::update::set_upload_logs(&dir, enabled) {
                    Ok(()) => println!("autosend crash reports & logs: {}", if enabled { "on" } else { "off" }),
                    Err(e) => eprintln!("VIper: could not save crash report upload setting: {e}"),
                }
            }
        }
        IpcAction::ToggleConsole { enabled } => {
            let dir = {
                let mut s = state();
                s.show_console = enabled;
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                match viper_patch::update::set_show_console(&dir, enabled) {
                    Ok(()) => println!("show console: {}", if enabled { "on" } else { "off" }),
                    Err(e) => eprintln!("VIper: could not save show console setting: {e}"),
                }
            }
        }
        IpcAction::SetLanguage { code } => {
            let dir = state().program_dir.clone();
            match crate::i18n::choose(dir.as_deref(), &code) {
                Ok(l) => println!("language: {} ({})", crate::i18n::choice(), l.code),
                Err(e) => eprintln!("VIper: could not save the language: {e}"),
            }
            redraw_state();
        }
        IpcAction::SetGameLanguage { code } => {
            let dir = state().program_dir.clone();
            match crate::i18n::choose_game(dir.as_deref(), &code) {
                Ok(g) => {
                    println!("game language: {} ({})", crate::i18n::game_choice(), g.unwrap_or("the game's own"));
                    let mut s = state();
                    mark_pending_change(&mut s, format!("Game language: {}", g.unwrap_or("game default")));
                }
                Err(e) => eprintln!("VIper: could not save the game language: {e}"),
            }
            redraw_state();
        }
        IpcAction::ToggleOffline { enabled } => {
            let dir = {
                let mut s = state();
                s.offline_mode = enabled;
                s.toast = Some(if enabled {
                    tr!("native.settings.offlineOn")
                } else {
                    tr!("native.settings.offlineOff")
                });
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                match viper_patch::update::set_offline_mode(&dir, enabled) {
                    Ok(()) => println!("offline mode: {}", if enabled { "on" } else { "off" }),
                    Err(e) => eprintln!("VIper: could not save offline mode setting: {e}"),
                }
            }
        }
        IpcAction::TogglePerformance { enabled } => {
            let backed_up = if enabled { backup_victory_settings() } else { false };
            let dir = {
                let mut s = state();
                s.performance_mode = enabled;
                if backed_up || victory_settings_backup_path().is_some_and(|p| p.is_file()) {
                    s.has_settings_backup = true;
                }
                s.toast = Some(if enabled {
                    tr!("native.settings.performanceOn")
                } else {
                    tr!("native.settings.performanceOff")
                });
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                if let Err(e) = viper_patch::update::set_performance_mode(&dir, enabled) {
                    eprintln!("VIper: could not save performance mode: {e}");
                }
            }
        }
        IpcAction::SetPreloadJobs { jobs } => {
            let clamped = jobs.min(16);
            let dir = {
                let mut s = state();
                s.preload_jobs = clamped;
                s.toast = Some(if clamped == 0 {
                    tr!("native.settings.preloadAuto")
                } else {
                    tr!("native.settings.preloadCapped", count = clamped)
                });
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                if let Err(e) = viper_patch::update::set_preload_jobs(&dir, clamped) {
                    eprintln!("VIper: could not save preload jobs: {e}");
                }
            }
        }
        IpcAction::SetFavoriteMods { ids } => {
            let dir = {
                let mut s = state();
                s.favorite_mods = ids.clone();
                s.program_dir.clone()
            };
            if let Some(dir) = dir {
                if let Err(e) = viper_patch::update::set_favorite_mods(&dir, &ids) {
                    eprintln!("VIper: could not save favorites: {e}");
                }
            }
        }
        IpcAction::SetCustomRuntime { env_vars, launch_args } => {
            let dir = {
                let mut s = state();
                s.custom_env_vars = env_vars.clone();
                s.custom_launch_args = launch_args.clone();
                s.toast = Some(
                    if env_vars.trim().is_empty() && launch_args.trim().is_empty() {
                        tr!("native.settings.customRuntimeCleared")
                    } else {
                        tr!("native.settings.customRuntimeSaved")
                    },
                );
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                if let Err(e) = viper_patch::update::set_custom_env_vars(&dir, &env_vars) {
                    eprintln!("VIper: could not save custom env vars: {e}");
                }
                if let Err(e) = viper_patch::update::set_custom_launch_args(&dir, &launch_args) {
                    eprintln!("VIper: could not save custom launch args: {e}");
                }
            }
        }
        IpcAction::SetShareSaves { enabled } => {
            let dir = {
                let mut s = state();
                s.share_saves = enabled;
                refresh_saves_in_state(&mut s);
                s.toast = Some(if enabled {
                    tr!("native.saves.sharedOn")
                } else {
                    tr!("native.saves.sharedOff")
                });
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                if let Err(e) = viper_patch::update::set_share_saves(&dir, enabled) {
                    eprintln!("VIper: could not save share_saves setting: {e}");
                }
            }
        }
        IpcAction::SetRuntimeEnabled { id, enabled } => {
            let program = viper_patch::cli::program_dir();
            let h = hwnd as isize;
            std::thread::spawn(move || {
                let toast = match viper_patch::loader::set_enabled(&program, &id, enabled) {
                    Ok(_) => tr!(if enabled { "native.runtimes.on" } else { "native.runtimes.off" }),
                    Err(e) => e,
                };
                post_runtimes(h as HWND, true);
                post_msg(h as HWND, Msg::StoreActionDone(Some(toast)));
            });
        }
        IpcAction::FindRuntimeFolder => {
            let program = viper_patch::cli::program_dir();
            let h = hwnd as isize;
            std::thread::spawn(move || {
                let Some(exe) = pick_native_file(&tr!("native.runtimes.findTitle"), "Programs (*.exe)\0*.exe\0\0", "exe") else { return };
                let toast = match viper_patch::loader::add_exe(&program, &exe) {
                    Ok(_) => tr!("native.runtimes.added", runtime = viper_patch::loader::display_name(&exe.to_string_lossy())),
                    Err(e) => e,
                };
                post_runtimes(h as HWND, true);
                post_msg(h as HWND, Msg::StoreActionDone(Some(toast)));
            });
        }
        IpcAction::OpenSavesFolder => {
            let active = {
                let s = state();
                let fallback_dir = PathBuf::from(".");
                let prog = s.program_dir.as_deref().unwrap_or(&fallback_dir);
                crate::saves::active_saves_dir(
                    s.share_saves,
                    s.selected_runtime.as_deref(),
                    &s.runtimes,
                    s.game_dir.as_deref(),
                    prog,
                )
            };
            if let Some(dir) = active {
                if let Err(e) = crate::saves::open_folder(&dir) {
                    state().toast = Some(tr!("native.saves.openFailed", error = e));
                    redraw_state();
                }
            } else {
                state().toast = Some(tr!("native.saves.noActiveFolder"));
                redraw_state();
            }
        }
        IpcAction::ScanSaves => {
            let (share, selected, runtimes, game_dir, program_dir) = {
                let s = state();
                (
                    s.share_saves,
                    s.selected_runtime.clone(),
                    s.runtimes.clone(),
                    s.game_dir.clone(),
                    s.program_dir.clone(),
                )
            };
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let (active_path, sources) = compute_saves_snapshot(
                    share,
                    selected.as_deref(),
                    &runtimes,
                    game_dir.as_deref(),
                    program_dir.as_deref(),
                );
                post_msg(hwnd_raw as HWND, Msg::SavesScanned { active_path, sources });
            });
        }
        IpcAction::ImportSaves { source_path } => {
            let (share, selected, runtimes, game_dir, program_dir) = {
                let mut s = state();
                s.toast = Some(tr!("native.saves.importing"));
                (
                    s.share_saves,
                    s.selected_runtime.clone(),
                    s.runtimes.clone(),
                    s.game_dir.clone(),
                    s.program_dir.clone(),
                )
            };
            redraw_state();
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let fallback_dir = PathBuf::from(".");
                let prog = program_dir.as_deref().unwrap_or(&fallback_dir);
                let dst = crate::saves::active_saves_dir(
                    share,
                    selected.as_deref(),
                    &runtimes,
                    game_dir.as_deref(),
                    prog,
                );
                let toast = match dst {
                    Some(dst_dir) => match crate::saves::import_saves_from(Path::new(&source_path), &dst_dir) {
                        Ok(summary) => match {
                            crate::saves::conflict_settled(Path::new(&source_path));
                            summary.backup_path
                        } {
                            Some(b) => trn!("native.saves.importedWithBackup", summary.files_copied, backup = b.display()),
                            None => trn!("native.saves.imported", summary.files_copied),
                        },
                        Err(e) => tr!("native.saves.importFailed", error = e),
                    },
                    None => tr!("native.saves.noActiveFolder"),
                };
                let (active_path, sources) = compute_saves_snapshot(
                    share,
                    selected.as_deref(),
                    &runtimes,
                    game_dir.as_deref(),
                    program_dir.as_deref(),
                );
                post_msg(
                    hwnd_raw as HWND,
                    Msg::ImportSavesDone {
                        toast,
                        active_path,
                        sources,
                    },
                );
            });
        }
        IpcAction::BrowseImportSaves => {
            let (share, selected, runtimes, game_dir, program_dir) = {
                let s = state();
                (
                    s.share_saves,
                    s.selected_runtime.clone(),
                    s.runtimes.clone(),
                    s.game_dir.clone(),
                    s.program_dir.clone(),
                )
            };
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let Some(picked) = pick_native_folder(&tr!("native.picker.selectSaveFolder")) else {
                    return;
                };
                let fallback_dir = PathBuf::from(".");
                let prog = program_dir.as_deref().unwrap_or(&fallback_dir);
                let dst = crate::saves::active_saves_dir(
                    share,
                    selected.as_deref(),
                    &runtimes,
                    game_dir.as_deref(),
                    prog,
                );
                let toast = match dst {
                    Some(dst_dir) => match crate::saves::import_saves_from(&picked, &dst_dir) {
                        Ok(summary) => match summary.backup_path {
                            Some(b) => trn!("native.saves.importedWithBackup", summary.files_copied, backup = b.display()),
                            None => trn!("native.saves.imported", summary.files_copied),
                        },
                        Err(e) => tr!("native.saves.importFailed", error = e),
                    },
                    None => tr!("native.saves.noActiveFolder"),
                };
                let (active_path, sources) = compute_saves_snapshot(
                    share,
                    selected.as_deref(),
                    &runtimes,
                    game_dir.as_deref(),
                    program_dir.as_deref(),
                );
                post_msg(
                    hwnd_raw as HWND,
                    Msg::ImportSavesDone {
                        toast,
                        active_path,
                        sources,
                    },
                );
            });
        }
        IpcAction::RestoreSettings => {
            let restored_file = restore_victory_settings();
            let dir = {
                let mut s = state();
                s.performance_mode = false;
                s.preload_jobs = 0;
                s.has_settings_backup = victory_settings_backup_path().is_some_and(|p| p.is_file());
                s.toast = Some(if restored_file {
                    tr!("native.settings.restoredVictorySettings")
                } else {
                    tr!("native.settings.resetPerformance")
                });
                s.program_dir.clone()
            };
            redraw_state();
            if let Some(dir) = dir {
                let _ = viper_patch::update::set_performance_mode(&dir, false);
                let _ = viper_patch::update::set_preload_jobs(&dir, 0);
            }
        }
        IpcAction::SelectRuntime { id } => {
            let (dir, fetch_rt) = {
                let mut s = state();
                let normalized = match id.as_deref() {
                    None | Some("") | Some(viper_patch::update::AUTO_RUNTIME_ID) => None,
                    Some(other) => Some(other.to_string()),
                };
                s.selected_runtime = normalized.clone();
                refresh_saves_in_state(&mut s);
                let rec = s
                    .runtime_recommendation
                    .as_ref()
                    .map(|r| r.runtime)
                    .unwrap_or(crate::runtime::ManagedRuntime::Darner);
                let fetch_rt = crate::runtime::RuntimeSelection::parse(normalized.as_deref())
                    .resolve_managed(rec)
                    .map(|(rt, _)| rt)
                    .filter(|rt| s.managed_releases_fetched.insert(*rt));
                (s.program_dir.clone(), fetch_rt)
            };
            redraw_state();
            if let Some(dir) = dir {
                if let Err(e) = viper_patch::update::select_runtime(&dir, id.as_deref()) {
                    eprintln!("VIper: could not save runtime selection: {e}");
                }
                if let Some(rt) = fetch_rt {
                    let hwnd_raw = hwnd as isize;
                    std::thread::spawn(move || {
                        let releases = crate::emulator::fetch_releases_for(&dir, rt);
                        post_msg(hwnd_raw as HWND, Msg::RuntimeReleasesLoaded(rt, releases));
                    });
                }
            }
        }
        IpcAction::FetchRuntimeReleases { runtime } => {
            if let Some(rt) = crate::runtime::ManagedRuntime::from_id(&runtime) {
                let dir = {
                    let mut s = state();
                    if s.managed_releases_fetched.insert(rt) {
                        s.program_dir.clone()
                    } else {
                        None
                    }
                };
                if let Some(dir) = dir {
                    let hwnd_raw = hwnd as isize;
                    std::thread::spawn(move || {
                        let releases = crate::emulator::fetch_releases_for(&dir, rt);
                        post_msg(hwnd_raw as HWND, Msg::RuntimeReleasesLoaded(rt, releases));
                    });
                }
            }
        }
        IpcAction::AddRuntime { kind, name, value } => {
            let dir = state().program_dir.clone();
            if let Some(dir) = dir {
                let rt_kind = if kind == "custom" {
                    RuntimeKind::Custom { command: value }
                } else {
                    RuntimeKind::Victory { path: value }
                };
                match viper_patch::update::add_runtime(&dir, &name, rt_kind) {
                    Ok(entry) => {
                        {
                            let mut s = state();
                            s.runtimes = viper_patch::update::saved_runtimes(&dir);
                            s.runtime_versions = detect_runtime_versions(&s.runtimes);
                            s.selected_runtime = Some(entry.id);
                            refresh_saves_in_state(&mut s);
                            s.toast = Some(tr!("native.runtime.added", name = entry.name));
                        }
                        redraw_state();
                    }
                    Err(e) => {
                        {
                            let mut s = state();
                            s.toast = Some(tr!("native.runtime.addFailed", error = e));
                        }
                        redraw_state();
                    }
                }
            }
        }
        IpcAction::RemoveRuntime { id } => {
            let dir = state().program_dir.clone();
            if let Some(dir) = dir {
                match viper_patch::update::remove_runtime(&dir, &id) {
                    Ok(removed) => {
                        {
                            let mut s = state();
                            s.runtimes = viper_patch::update::saved_runtimes(&dir);
                            s.runtime_versions = detect_runtime_versions(&s.runtimes);
                            if s.selected_runtime.as_deref() == Some(id.as_str()) {
                                s.selected_runtime = None;
                            }
                            refresh_saves_in_state(&mut s);
                            s.toast = Some(tr!("native.runtime.removed", name = removed.name));
                        }
                        redraw_state();
                    }
                    Err(e) => {
                        {
                            let mut s = state();
                            s.toast = Some(tr!("native.runtime.removeFailed", error = e));
                        }
                        redraw_state();
                    }
                }
            }
        }
        IpcAction::BrowseVictory => {
            spawn_file_picker(hwnd, "victory_exe".into());
        }
        IpcAction::PickFile { target } => {
            spawn_file_picker(hwnd, target);
        }
        IpcAction::PickGameExe => {
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                if let Some(path) = pick_native_file(
                    &tr!("native.picker.selectGameExe"),
                    &format!("{}\0*.exe\0\0", tr!("native.picker.gameExecutable")),
                    "exe",
                ) {
                    spawn_game_resolve(hwnd_raw as HWND, path);
                }
            });
        }
        IpcAction::PickGameFolder => {
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                if let Some(path) = pick_folder_dialog(&tr!("native.picker.selectGameFolder")) {
                    spawn_game_resolve(hwnd_raw as HWND, path);
                }
            });
        }
        IpcAction::GamePath { path } => {
            let path = viper_patch::find::clean_input(&path);
            if !path.as_os_str().is_empty() {
                spawn_game_resolve(hwnd, path);
            }
        }
        IpcAction::Switch => switch_clicked(hwnd),
        IpcAction::PlayAgain => {
            eprintln!("[crash-screen] action=play_again");
            crate::beta_logs::trigger_launcher_log_upload_async(
                viper_patch::cli::program_dir(),
                "launcher-play-again",
            );
            state().play_again_chosen = true;
            unsafe {
                DestroyWindow(hwnd);
            }
        }
        IpcAction::UiDiag { event, detail, anomaly } => {
            let clean_event: String = event
                .chars()
                .filter(|c| !c.is_control())
                .take(40)
                .collect();
            let clean_detail: String = detail
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(400)
                .collect();
            eprintln!(
                "[ui-diag] {clean_event} anomaly={anomaly} {clean_detail}"
            );
            if anomaly {
                crate::beta_logs::trigger_launcher_log_upload_async(
                    viper_patch::cli::program_dir(),
                    "launcher-ui-anomaly",
                );
            }
        }
        IpcAction::OpenLog => {
            let log = state().log.clone();
            let _ = std::process::Command::new("notepad.exe").arg(log).spawn();
        }
        IpcAction::Close => unsafe {
            DestroyWindow(hwnd);
        },
        IpcAction::OpenUrl { url } => {
            if is_safe_open_url(&url) {
                overlay_hide_for_external(hwnd);
                let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
            }
        }
        IpcAction::StoreRefresh => {
            let game_dir = {
                let mut s = state();
                s.store_loading = true;
                s.store_error = None;
                Some(mods_base())
            };
            redraw_state();
            spawn_store_refresh(hwnd, game_dir);
            spawn_account_sync(hwnd);
        }
        IpcAction::StoreInstall { id } => {
            let (game_dir, cached) = {
                let mut s = state();
                s.store_busy_id = Some(id.clone());
                let cached = s.store_mods.iter().find(|m| m.id == id).cloned();
                (Some(mods_base()), cached)
            };
            redraw_state();
            if let Some(dir) = game_dir {
                let hwnd_raw = hwnd as isize;
                std::thread::spawn(move || {
                    // Refresh the catalog entry so Update/Install compares against the live version,
                    // never a stale in-memory cache from when the launcher was opened.
                    let latest = fresh_catalog_mod(&dir, &id, cached.clone()).ok().or(cached);
                    // Update picked by hand: a rollback's pin is over.
                    if let Some(m) = latest.as_ref().filter(|m| is_safe_mod_file(&m.file)) {
                        let _ = viper_patch::rollback::unpin(&dir, &m.file);
                    }
                    // A paid mod only downloads through the account, never the index's public URL.
                    let msg = if crate::account::is_paid(&id) {
                        install_from_cloudflare(&dir, &id, latest.clone()).unwrap_or_else(|e| tr!("native.account.installFailed", error = e))
                    } else { install_store_mod(
                        &id,
                        latest.as_ref(),
                        || {
                            let v = viper_patch::store::install(&dir, &id, |l| println!("{l}"))?;
                            sync_marketplace_from_store(&dir, &id, latest.as_ref().map(|m| m.name.as_str()));
                            if let Some(m) = latest.as_ref() {
                                install_mod_ui(&viper_patch::mods::dir(&dir), &m.file, m.ui_url.as_deref());
                            }
                            Ok(v)
                        },
                        || install_from_cloudflare(&dir, &id, latest.clone()),
                    ) };
                    post_msg(hwnd_raw as HWND, Msg::StoreActionDone(Some(msg)));
                });
            }
        }
        IpcAction::StoreRemove { id } => {
            let (game_dir, cached) = {
                let mut s = state();
                s.store_busy_id = Some(id.clone());
                let cached = s.store_mods.iter().find(|m| m.id == id).cloned();
                (Some(mods_base()), cached)
            };
            redraw_state();
            if let Some(dir) = game_dir {
                let hwnd_raw = hwnd as isize;
                std::thread::spawn(move || {
                    let msg = match viper_patch::store::remove(&dir, &id) {
                        Ok(_) => {
                            forget_marketplace_record(&dir, &id, cached.as_ref().map(|m| m.file.as_str()));
                            Some(tr!("native.store.removedId", id = id))
                        }
                        Err(store_err) => match remove_from_cloudflare(&dir, &id, cached) {
                            Ok(ok_msg) => Some(ok_msg),
                            Err(cf_err) => Some(tr!("native.store.removeFailed", error = cf_err, storeError = store_err)),
                        },
                    };
                    post_msg(hwnd_raw as HWND, Msg::StoreActionDone(msg));
                });
            }
        }
        IpcAction::StoreMigrate { id } => {
            let (game_dir, cached_mods) = {
                let mut s = state();
                s.store_busy_id = Some(id.clone());
                (Some(mods_base()), s.store_mods.clone())
            };
            redraw_state();
            if let Some(dir) = game_dir {
                let hwnd_raw = hwnd as isize;
                std::thread::spawn(move || {
                    let catalog = if cached_mods.is_empty() {
                        fetch_store_mods(Some(&dir)).unwrap_or_default()
                    } else {
                        cached_mods
                    };
                    // Migrate picked by hand: a rollback's pin on the old mod is over.
                    if let Some(m) = catalog.iter().find(|m| m.id == id && is_safe_mod_file(&m.file)) {
                        let _ = viper_patch::rollback::unpin(&dir, &m.file);
                    }
                    let msg = match migrate_any(&dir, &id, &catalog) {
                        Ok(m) => m,
                        Err(e) => tr!("native.store.migrationFailed", error = e),
                    };
                    post_msg(hwnd_raw as HWND, Msg::StoreActionDone(Some(msg)));
                });
            }
        }
        IpcAction::StoreUpgradeAll => {
            let (game_dir, cached_mods) = {
                let mut s = state();
                s.store_loading = true;
                (Some(mods_base()), s.store_mods.clone())
            };
            redraw_state();
            if let Some(dir) = game_dir {
                let hwnd_raw = hwnd as isize;
                std::thread::spawn(move || {
                    let mut updated = 0usize;
                    if let Ok(n) = viper_patch::store::upgrade_all(&dir, |l| println!("{l}")) {
                        for id in &n {
                            let name_hint = cached_mods.iter().find(|m| m.id == *id).map(|m| m.name.as_str());
                            sync_marketplace_from_store(&dir, id, name_hint);
                        }
                        updated += n.len();
                    }
                    let mods = fetch_store_mods(Some(&dir)).unwrap_or(cached_mods);
                    let mut last_err = None;
                    let prefs = viper_patch::rollback::Prefs::load(&dir);
                    for m in &mods {
                        if prefs.pin(&m.file).is_some() {
                            continue;
                        }
                        if m.installed.is_some() && catalog_successor(&mods, m).is_some() {
                            match migrate_any(&dir, &m.id, &mods) {
                                Ok(_) => updated += 1,
                                Err(e) => last_err = Some(e),
                            }
                            continue;
                        }
                        if m.compatible && m.installed.as_deref().is_some_and(|v| viper_patch::signed::wants_update(v, &m.version)) {
                            match install_from_cloudflare(&dir, &m.id, Some(m.clone())) {
                                Ok(_) => updated += 1,
                                Err(e) => last_err = Some(e),
                            }
                        }
                    }
                    let msg = if let Some(e) = last_err {
                        Some(trn!("native.store.updatedWithError", updated, error = e))
                    } else if updated == 0 {
                        Some(tr!("native.store.allUpToDate"))
                    } else {
                        Some(trn!("native.store.updated", updated))
                    };
                    post_msg(hwnd_raw as HWND, Msg::StoreActionDone(msg));
                });
            }
        }
        IpcAction::ModRollback { file, sha256 } => {
            let (game_dir, catalog) = {
                let mut s = state();
                s.store_busy_id = Some(file.clone());
                (Some(mods_base()), s.store_mods.clone())
            };
            redraw_state();
            if let Some(dir) = game_dir {
                let hwnd_raw = hwnd as isize;
                std::thread::spawn(move || {
                    let msg = rollback_mod(&dir, &file, &sha256, &catalog).unwrap_or_else(|e| tr!("native.mods.rollbackFailed", error = e));
                    post_msg(hwnd_raw as HWND, Msg::StoreActionDone(Some(msg)));
                });
            }
        }
        IpcAction::ModUnpin { file } => {
            {
                let mut s = state();
                if let Some(dir) = Some(mods_base()) {
                    s.toast = Some(match viper_patch::rollback::unpin(&dir, &file) {
                        Ok(_) => tr!("native.mods.unpinned", name = default_display_name(mod_stem(&file))),
                        Err(e) => tr!("native.mods.unpinFailed", file = file, error = e),
                    });
                    s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                }
            }
            redraw_state();
        }
        IpcAction::StoreSetBeta { id, enabled } => {
            set_channel(|dir| viper_patch::rollback::set_beta(dir, &id, enabled));
        }
        IpcAction::StoreSetBetaDefault { enabled } => {
            set_channel(|dir| viper_patch::rollback::set_beta_default(dir, enabled));
        }
        IpcAction::ModsRefresh => {
            let changed = {
                let mut s = state();
                if let Some(dir) = Some(mods_base()) {
                    let mut catalog = std::mem::take(&mut s.store_mods);
                    mark_installed(&dir, &mut catalog);
                    s.store_mods = catalog;
                    s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                    true
                } else {
                    false
                }
            };
            if changed {
                redraw_state();
            }
        }
        IpcAction::ModToggle { name, enabled } => {
            let changed = {
                let mut s = state();
                if let Some(dir) = Some(mods_base()) {
                    if let Some(vise_key) = name.strip_prefix("vise:") {
                        let exts = external_vise_from_state(&s, &dir);
                        match viper_patch::vise::set_mod_enabled(&dir, vise_key, enabled, &exts) {
                            Ok(()) => {
                                let label = default_display_name(mod_stem(vise_key));
                                mark_pending_change(
                                    &mut s,
                                    if enabled {
                                        format!("Enabled {label} (VISE)")
                                    } else {
                                        format!("Disabled {label} (VISE)")
                                    },
                                );
                            }
                            Err(e) => s.toast = Some(e),
                        }
                        refresh_vise_in_state(&mut s);
                        s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                        true
                    } else {
                        let mods_dir = viper_patch::mods::dir(&dir);
                        let active = mods_dir.join(format!("{name}.dll"));
                        let disabled = mods_dir.join(format!("{name}.dll.disabled"));
                        let res = if enabled {
                            std::fs::rename(&disabled, &active)
                        } else {
                            std::fs::rename(&active, &disabled)
                        };
                        if let Err(e) = res {
                            let target = if enabled { &active } else { &disabled };
                            s.toast = Some(io_failed(
                                tr!("native.mods.toggleFailed", name = name, path = target.display(), error = e),
                                &e,
                            ));
                        } else {
                            let label = default_display_name(&name);
                            mark_pending_change(
                                &mut s,
                                if enabled { format!("Enabled {label}") } else { format!("Disabled {label}") },
                            );
                        }
                        s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                        true
                    }
                } else {
                    false
                }
            };
            if changed {
                redraw_state();
            }
        }
        IpcAction::ModUninstall { name } => {
            let changed = {
                let mut s = state();
                if let Some(dir) = Some(mods_base()) {
                    if let Some(vise_key) = name.strip_prefix("vise:") {
                        let exts = external_vise_from_state(&s, &dir);
                        match viper_patch::vise::remove_mod(&dir, vise_key, &exts) {
                            Ok(()) => {
                                let label = default_display_name(mod_stem(vise_key));
                                s.toast = Some(tr!("native.mods.uninstalled", name = label));
                                mark_pending_change(&mut s, format!("Uninstalled {label} (VISE)"));
                                let mut catalog = std::mem::take(&mut s.store_mods);
                                mark_installed(&dir, &mut catalog);
                                s.store_mods = catalog;
                            }
                            Err(e) => s.toast = Some(e),
                        }
                        refresh_vise_in_state(&mut s);
                        s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                        true
                    } else {
                        let mods_dir = viper_patch::mods::dir(&dir);
                        let dll_name = format!("{name}.dll");
                        let active = mods_dir.join(&dll_name);
                        let disabled = mods_dir.join(format!("{name}.dll.disabled"));
                        let ui_path = mods_dir.join(format!("{name}.ui.html"));
                        let _ = std::fs::remove_file(&active);
                        let _ = std::fs::remove_file(&disabled);
                        let _ = std::fs::remove_file(&ui_path);
                        let _ = viper_patch::rollback::unpin(&dir, &dll_name);
                        let mut mp_state = MarketplaceState::load(&mods_dir);
                        for r in mp_state.installed.values().filter(|r| r.file.eq_ignore_ascii_case(&dll_name)) {
                            remove_mod_assets(&mods_dir, &r.assets);
                        }
                        mp_state.installed.retain(|_, r| !r.file.eq_ignore_ascii_case(&dll_name));
                        mp_state.save(&mods_dir);
                        if let Some(id) = s
                            .store_mods
                            .iter()
                            .find(|m| m.file.eq_ignore_ascii_case(&dll_name))
                            .map(|m| m.id.clone())
                        {
                            let _ = viper_patch::store::remove(&dir, &id);
                        }
                        for m in &mut s.store_mods {
                            if m.file.eq_ignore_ascii_case(&dll_name) {
                                m.installed = None;
                            }
                        }
                        s.toast = Some(tr!("native.mods.uninstalled", name = default_display_name(&name)));
                        mark_pending_change(&mut s, format!("Uninstalled {}", default_display_name(&name)));
                        s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                        true
                    }
                } else {
                    false
                }
            };
            if changed {
                redraw_state();
            }
        }
        IpcAction::ModSaveConfig { name, config } => {
            let changed = {
                let mut s = state();
                if let Some(dir) = Some(mods_base()) {
                    let mods_dir = viper_patch::mods::dir(&dir);
                    let _ = std::fs::create_dir_all(&mods_dir);
                    let path = mods_dir.join(format!("{name}.toml"));
                    match std::fs::write(&path, config.as_bytes()) {
                        Ok(()) => {
                            s.toast = Some(tr!("native.mods.configSaved", file = format!("mods/{name}.toml")));
                            mark_pending_change(&mut s, format!("Config saved: {}", default_display_name(&name)));
                        }
                        Err(e) => s.toast = Some(io_failed(tr!("native.mods.saveConfigFailed", path = path.display(), error = e), &e)),
                    }
                    s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                    true
                } else {
                    false
                }
            };
            if changed {
                redraw_state();
            }
        }
        IpcAction::ModSetKeybind { name, action, binding } => {
            let changed = {
                let mut s = state();
                if let Some(dir) = Some(mods_base()) {
                    let mods_dir = viper_patch::mods::dir(&dir);
                    match crate::keybinds::set_mod_key_binding(&mods_dir, &name, &action, &binding) {
                        Ok(norm) => {
                            let label = default_display_name(&name);
                            if norm == "none" {
                                s.toast = Some(tr!("native.keys.unbound", name = label, action = action));
                            } else {
                                s.toast = Some(tr!("native.keys.bound", name = label, action = action, key = norm));
                            }
                            mark_pending_change(&mut s, format!("Keybind updated: {label}"));
                        }
                        Err(e) => s.toast = Some(e),
                    }
                    s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                    true
                } else {
                    false
                }
            };
            if changed {
                redraw_state();
            }
        }
        IpcAction::ModResetKeybind { name, action } => {
            let changed = {
                let mut s = state();
                if let Some(dir) = Some(mods_base()) {
                    let mods_dir = viper_patch::mods::dir(&dir);
                    match crate::keybinds::reset_mod_key_binding(&mods_dir, &name, &action) {
                        Ok(norm) => {
                            let label = default_display_name(&name);
                            if norm == "none" {
                                s.toast = Some(tr!("native.keys.resetUnbound", name = label, action = action));
                            } else {
                                s.toast = Some(tr!("native.keys.reset", name = label, action = action, key = norm));
                            }
                            mark_pending_change(&mut s, format!("Keybind reset: {label}"));
                        }
                        Err(e) => s.toast = Some(e),
                    }
                    s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                    true
                } else {
                    false
                }
            };
            if changed {
                redraw_state();
            }
        }
        IpcAction::SetKeyCapturing { active } => {
            OVERLAY_CAPTURING.store(active, Ordering::Relaxed);
        }
        IpcAction::SetOverlayHotkey { binding } => {
            let prog = {
                let s = state();
                s.program_dir.clone().unwrap_or_else(viper_patch::cli::program_dir)
            };
            let result = viper_patch::update::set_overlay_hotkey(&prog, &binding);
            {
                let mut s = state();
                match result {
                    Ok(norm) => {
                        s.overlay_hotkey = norm.clone();
                        let chord = crate::keybinds::overlay_chord(&norm);
                        let dpi = WINDOW_DPI.load(Ordering::Relaxed).max(96);
                        OVERLAY_HOST.with(|slot| {
                            if let Some(host) = slot.borrow_mut().as_mut() {
                                host.root_key.set_primary(chord);
                                let mods_count = host.mods_count;
                                if let Some(badge) = host.badge.as_mut() {
                                    badge.set_text(crate::overlay::badge_text(mods_count, &norm), dpi);
                                }
                            }
                        });
                        if norm == "none" {
                            s.toast = Some("VIper Overlay primary hotkey unbound (Ctrl+R still opens it)".into());
                        } else {
                            s.toast = Some(format!("VIper Overlay bound to {norm}"));
                        }
                    }
                    Err(e) => s.toast = Some(e),
                }
            }
            redraw_state();
        }
        IpcAction::ToggleReservedKey { key } => {
            let home = mods_base();
            let result = viper_patch::update::toggle_reserved_key_in(&home, &key);
            {
                let mut s = state();
                match result {
                    Ok((norm, now_reserved, list)) => {
                        s.reserved_keys = list;
                        if now_reserved {
                            s.toast = Some(format!("Reserved {norm} (blocked from binding & auto-assign)"));
                        } else if norm == "F1" {
                            s.toast = Some("Un-reserved F1 (now bindable)".into());
                        } else {
                            s.toast = Some(format!("Un-reserved {norm} (now bindable)"));
                        }
                    }
                    Err(e) => s.toast = Some(e),
                }
            }
            redraw_state();
        }
        IpcAction::ResetReservedKeys => {
            let home = mods_base();
            let result = viper_patch::update::reset_reserved_keys_in(&home);
            {
                let mut s = state();
                match result {
                    Ok(list) => {
                        s.reserved_keys = list;
                        s.toast = Some("Reserved keys reset to default (F1)".into());
                    }
                    Err(e) => s.toast = Some(e),
                }
            }
            redraw_state();
        }
        IpcAction::AutoAssignKeybinds => {
            let changed = {
                let mut s = state();
                if let Some(dir) = Some(mods_base()) {
                    let mods_dir = viper_patch::mods::dir(&dir);
                    let assigned = crate::keybinds::ensure_auto_assigned_menu_keys(&mods_dir);
                    if assigned.is_empty() {
                        s.toast = Some(tr!("native.keys.allAssigned"));
                    } else {
                        let summary: Vec<String> = assigned
                            .iter()
                            .map(|(stem, k)| format!("{} -> {k}", default_display_name(stem)))
                            .collect();
                        s.toast = Some(tr!("native.keys.autoAssigned", list = summary.join(", ")));
                        mark_pending_change(&mut s, "Auto-assigned key bindings");
                    }
                    s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                    true
                } else {
                    false
                }
            };
            if changed {
                redraw_state();
            }
        }
        IpcAction::ModListFiles { req_id, subdir } => {
            let game_dir = Some(mods_base());
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let res: Result<Vec<String>, String> = (|| {
                    let dir = game_dir.ok_or_else(|| "game directory not set".to_string())?;
                    let mods_dir = viper_patch::mods::dir(&dir);
                    let target = safe_mods_subpath(&mods_dir, &subdir)
                        .ok_or_else(|| "invalid path".to_string())?;
                    let mut names = Vec::new();
                    if let Ok(entries) = std::fs::read_dir(&target) {
                        for e in entries.flatten() {
                            if e.path().is_file() {
                                names.push(e.file_name().to_string_lossy().into_owned());
                            }
                        }
                    }
                    names.sort();
                    Ok(names)
                })();
                let (ok, payload_json) = match res {
                    Ok(v) => (true, serde_json::to_string(&v).unwrap_or_else(|_| "[]".into())),
                    Err(e) => (false, serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".into())),
                };
                post_msg(hwnd_raw as HWND, Msg::ModReply { req_id, ok, payload_json });
            });
        }
        IpcAction::ModReadFile { req_id, path } => {
            let game_dir = Some(mods_base());
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                const MAX_READ: u64 = 24 * 1024 * 1024;
                let res: Result<String, String> = (|| {
                    let dir = game_dir.ok_or_else(|| "game directory not set".to_string())?;
                    let mods_dir = viper_patch::mods::dir(&dir);
                    let target = safe_mods_subpath(&mods_dir, &path)
                        .ok_or_else(|| "invalid path".to_string())?;
                    let meta = std::fs::metadata(&target).map_err(|e| e.to_string())?;
                    if !meta.is_file() || meta.len() > MAX_READ {
                        return Err("file missing or too large".into());
                    }
                    let bytes = std::fs::read(&target).map_err(|e| e.to_string())?;
                    Ok(base64_encode(&bytes))
                })();
                let (ok, payload_json) = match res {
                    Ok(b64) => (true, serde_json::to_string(&b64).unwrap_or_else(|_| "\"\"".into())),
                    Err(e) => (false, serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".into())),
                };
                post_msg(hwnd_raw as HWND, Msg::ModReply { req_id, ok, payload_json });
            });
        }
        IpcAction::ModImportFile { req_id, subdir } => {
            let game_dir = Some(mods_base());
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let res: Result<Option<String>, String> = (|| {
                    let dir = game_dir.ok_or_else(|| "game directory not set".to_string())?;
                    let mods_dir = viper_patch::mods::dir(&dir);
                    let dest_dir = safe_mods_subpath(&mods_dir, &subdir)
                        .ok_or_else(|| "invalid path".to_string())?;
                    let Some(src) = pick_native_file(
                        &tr!("native.picker.importModel"),
                        &format!("{}\0*.glb\0{}\0*.*\0\0", tr!("native.picker.gltfBinary"), tr!("native.picker.allFiles")),
                        "glb",
                    ) else {
                        return Ok(None);
                    };
                    let fname = src
                        .file_name()
                        .ok_or_else(|| "invalid file name".to_string())?
                        .to_string_lossy()
                        .into_owned();
                    let _ = std::fs::create_dir_all(&dest_dir);
                    let dest_file = dest_dir.join(&fname);
                    std::fs::copy(&src, &dest_file)
                        .map_err(|e| viper_patch::fetch::format_io_error("cannot write", &dest_file, &e))?;
                    Ok(Some(fname))
                })();
                let (ok, payload_json) = match res {
                    Ok(v) => (true, serde_json::to_string(&v).unwrap_or_else(|_| "null".into())),
                    Err(e) => (false, serde_json::to_string(&e).unwrap_or_else(|_| "\"error\"".into())),
                };
                post_msg(hwnd_raw as HWND, Msg::ModReply { req_id, ok, payload_json });
            });
        }
        IpcAction::DevRefresh => {
            let token = {
                let mut s = state();
                let t = s.dev_token.clone();
                s.dev_loading = t.is_some();
                t
            };
            redraw_state();
            if let Some(t) = token {
                spawn_dev_refresh(hwnd, t);
            }
        }
        IpcAction::DevSignIn { token } => {
            let token = token.trim().to_string();
            match crate::dev_account::save_token(&token) {
                Ok(()) => {
                    {
                        let mut s = state();
                        s.dev_token = Some(token.clone());
                        s.dev_account = None;
                        s.dev_error = None;
                        s.dev_loading = true;
                    }
                    redraw_state();
                    spawn_dev_refresh(hwnd, token);
                }
                Err(e) => {
                    state().dev_error = Some(e);
                    redraw_state();
                }
            }
        }
        IpcAction::DevSignOut => {
            crate::dev_account::clear_token();
            {
                let mut s = state();
                s.dev_token = None;
                s.dev_account = None;
                s.dev_error = None;
                s.dev_token_shown = false;
                s.toast = Some(tr!("native.dev.signedOut"));
            }
            redraw_state();
        }
        IpcAction::DevShowToken { show } => {
            state().dev_token_shown = show;
            redraw_state();
        }
        IpcAction::DevEdit { id, name, description, author_name, source, closed_source, license, thumbnail_path } => {
            spawn_dev_action(hwnd, move |token| {
                use crate::dev_account::Field;
                let mut form = vec![
                    Field::Text("name", name.trim().into()),
                    Field::Text("description", description.trim().into()),
                    Field::Text("source", if closed_source { String::new() } else { source.trim().into() }),
                    Field::Text("closedSource", if closed_source { "true" } else { "false" }.into()),
                    Field::Text("license", license.trim().into()),
                ];
                if !author_name.trim().is_empty() {
                    form.push(Field::Text("authorName", author_name.trim().into()));
                }
                if !thumbnail_path.trim().is_empty() {
                    form.push(Field::File("thumbnail", PathBuf::from(thumbnail_path.trim())));
                }
                let url = format!("{}/mods/{}", crate::dev_account::API, crate::dev_account::url_component(&id));
                crate::dev_account::call("POST", &url, token, &form)?;
                Ok(tr!("native.dev.saved", name = name.trim()))
            });
        }
        IpcAction::DevWithdraw { id } => {
            spawn_dev_action(hwnd, move |token| {
                let url = format!("{}/suggestions/{}", crate::dev_account::API, crate::dev_account::url_component(&id));
                crate::dev_account::call("DELETE", &url, token, &[])?;
                Ok(tr!("native.dev.withdrawn"))
            });
        }
        IpcAction::DevDismissRejected { id } => {
            spawn_dev_action(hwnd, move |token| {
                let url = format!("{}/rejected/{}", crate::dev_account::API, crate::dev_account::url_component(&id));
                crate::dev_account::call("DELETE", &url, token, &[])?;
                Ok(tr!("native.dev.rejectionDismissed"))
            });
        }
        IpcAction::SubmitSuggestion {
            name,
            version,
            description,
            author_name,
            discord_username,
            author_github,
            author_discord,
            author_x,
            author_website,
            video_url,
            source,
            closed_source,
            dll_path,
            ui_path,
            thumbnail_path,
            updates_mod_id,
            framework,
        } => {
            let dev_token = {
                let mut s = state();
                s.suggestion_submitting = true;
                s.suggestion_result = None;
                s.suggestion_error = None;
                s.dev_token.clone()
            };
            redraw_state();
            let hwnd_raw = hwnd as isize;
            std::thread::spawn(move || {
                let res = (|| -> Result<String, String> {
                    let dll = PathBuf::from(dll_path.trim());
                    if !dll.is_file() {
                        return Err(tr!("native.dev.dllNotFound", path = dll.display()));
                    }
                    let mut socials = std::collections::BTreeMap::new();
                    if !author_github.trim().is_empty() {
                        socials.insert("github", author_github.trim());
                    }
                    if !author_discord.trim().is_empty() {
                        socials.insert("discord", author_discord.trim());
                    }
                    if !author_x.trim().is_empty() {
                        socials.insert("x", author_x.trim());
                    }
                    if !author_website.trim().is_empty() {
                        socials.insert("website", author_website.trim());
                    }
                    let socials_json = serde_json::to_string(&socials).unwrap_or_else(|_| "{}".into());
                    use crate::dev_account::Field;
                    let mut form = vec![
                        Field::Text("name", name.trim().into()),
                        Field::Text("version", version.trim().into()),
                        Field::Text("description", description.trim().into()),
                        Field::Text("authorName", author_name.trim().into()),
                        Field::Text("authorSocials", socials_json),
                        Field::Text("closedSource", if closed_source { "true" } else { "false" }.into()),
                        Field::Text(
                            "framework",
                            if framework.eq_ignore_ascii_case("vise") { "vise" } else { "viper" }.into(),
                        ),
                        Field::File("dll", dll),
                    ];
                    let effective_source = if closed_source { String::new() } else { source };
                    for (k, v) in [
                        ("discordUsername", &discord_username),
                        ("videoUrl", &video_url),
                        ("source", &effective_source),
                        ("updatesModId", &updates_mod_id),
                    ] {
                        if !v.trim().is_empty() {
                            form.push(Field::Text(k, v.trim().into()));
                        }
                    }
                    for (k, v) in [("ui", &ui_path), ("thumbnail", &thumbnail_path)] {
                        if !v.trim().is_empty() {
                            form.push(Field::File(k, PathBuf::from(v.trim())));
                        }
                    }
                    // Without a token the server creates a developer account and returns its token.
                    let v = crate::dev_account::call("POST", SUGGESTIONS_URL, dev_token.as_deref().unwrap_or(""), &form)
                        .map_err(|e| tr!("native.dev.uploadFailed", error = e))?;
                    if let Some(token) = v.get("devToken").and_then(|t| t.as_str()) {
                        crate::dev_account::save_token(token)?;
                    }
                    Ok(if updates_mod_id.trim().is_empty() {
                        tr!("native.dev.uploadedNewMod", name = name.trim())
                    } else {
                        tr!("native.dev.uploadedNewVersion", name = name.trim())
                    })
                })();
                post_msg(hwnd_raw as HWND, Msg::SuggestionDone(res));
            });
        }
        IpcAction::ApplyChanges => {
            {
                let mut s = state();
                if !s.overlay_mode || s.applying_changes {
                    return;
                }
                // Mirror updated VISE mods into external VISE / VODKA and refresh `.viper-boot`
                // before `viper_core.dll` runs live apply / lazy VISE bootstrap.
                refresh_vise_in_state(&mut s);
                s.applying_changes = true;
                s.apply_result = None;
            }
            redraw_state();
            OVERLAY_HOST.with(|slot| {
                if let Some(host) = slot.borrow().as_ref() {
                    host.core_ipc.apply_changes();
                }
            });
        }
        IpcAction::CloseOverlay => {
            overlay_set_open(hwnd, false);
        }
        IpcAction::OverlayRect { x, y, w, h, radius } => {
            OVERLAY_HOST.with(|slot| {
                if let Some(host) = slot.borrow_mut().as_mut() {
                    host.panel_rect = Some((x, y, w, h, radius));
                    overlay_place_backdrop(hwnd, host);
                }
            });
        }
        IpcAction::ViseUpdate => {
            spawn_vise_sync(hwnd, true);
        }
        IpcAction::ViseSetAlwaysLoad { enabled } => {
            {
                let mut s = state();
                let dir = mods_base();
                let mut settings = viper_patch::vise::Settings::load(&dir);
                settings.always_load = enabled;
                match settings.save(&dir) {
                    Ok(()) => mark_pending_change(
                        &mut s,
                        if enabled {
                            "Enabled Always load VISE"
                        } else {
                            "Disabled Always load VISE"
                        },
                    ),
                    Err(e) => s.toast = Some(e),
                }
                refresh_vise_in_state(&mut s);
            }
            redraw_state();
        }
        IpcAction::ViseToggleBundled { file, enabled } => {
            {
                let mut s = state();
                let dir = mods_base();
                match viper_patch::vise::set_bundled_plugin_enabled(&dir, &file, enabled) {
                    Ok(()) => mark_pending_change(
                        &mut s,
                        if enabled {
                            format!("Enabled VISE plugin: {file}")
                        } else {
                            format!("Disabled VISE plugin: {file}")
                        },
                    ),
                    Err(e) => s.toast = Some(e),
                }
                refresh_vise_in_state(&mut s);
            }
            redraw_state();
        }
        IpcAction::ViseOpenFolder => {
            if state().overlay_mode {
                overlay_set_open(hwnd, false);
            }
            let dir = viper_patch::vise::root_dir(&mods_base());
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
        }
        IpcAction::KeyRemapSave { id, mod_name, trigger, emulate, label } => {
            {
                let mut s = state();
                let home = mods_base();
                match crate::keybinds::upsert_key_remap(&home, id, mod_name.clone(), trigger.clone(), emulate.clone(), label) {
                    Ok(rules) => {
                        s.key_remaps = rules;
                        s.toast = Some(format!("Remapped {trigger} -> {emulate} for {mod_name}"));
                        mark_pending_change(&mut s, format!("Key remap: {trigger} -> {emulate} ({mod_name})"));
                    }
                    Err(e) => s.toast = Some(e),
                }
            }
            redraw_state();
        }
        IpcAction::KeyRemapDelete { id } => {
            {
                let mut s = state();
                let home = mods_base();
                match crate::keybinds::delete_key_remap(&home, &id) {
                    Ok(rules) => {
                        s.key_remaps = rules;
                        s.toast = Some("Removed key remap.".to_string());
                        mark_pending_change(&mut s, "Removed key remap");
                    }
                    Err(e) => s.toast = Some(e),
                }
            }
            redraw_state();
        }
        IpcAction::ProfileCreate { name } => {
            {
                let mut s = state();
                let home = mods_base();
                let mods_dir = viper_patch::mods::dir(&home);
                match crate::profiles::create_profile(&mods_dir, &home, &name) {
                    Ok((p, list)) => {
                        s.profiles = list;
                        s.toast = Some(format!("Saved profile \"{}\".", p.name));
                    }
                    Err(e) => s.toast = Some(e),
                }
            }
            redraw_state();
        }
        IpcAction::ProfileSave { id } => {
            {
                let mut s = state();
                let home = mods_base();
                let mods_dir = viper_patch::mods::dir(&home);
                match crate::profiles::overwrite_profile(&mods_dir, &home, &id) {
                    Ok((p, list)) => {
                        s.profiles = list;
                        s.toast = Some(format!("Updated profile \"{}\".", p.name));
                    }
                    Err(e) => s.toast = Some(e),
                }
            }
            redraw_state();
        }
        IpcAction::ProfileLoad { id } => {
            {
                let mut s = state();
                let home = mods_base();
                let mods_dir = viper_patch::mods::dir(&home);
                let found = s.profiles.iter().find(|p| p.id == id).cloned();
                match found {
                    Some(p) => {
                        let ext = s.vise.external_active.clone();
                        match crate::profiles::apply_profile(&p, &mods_dir, &home, &ext) {
                            Ok(_) => {
                                s.installed_mods = scan_installed_mods(&home, &s.store_mods);
                                s.key_remaps = crate::keybinds::load_key_remaps(&home);
                                refresh_vise_in_state(&mut s);
                                s.toast = Some(format!("Loaded profile \"{}\".", p.name));
                                mark_pending_change(&mut s, format!("Loaded profile: {}", p.name));
                            }
                            Err(e) => s.toast = Some(e),
                        }
                    }
                    None => s.toast = Some("Profile not found.".to_string()),
                }
            }
            redraw_state();
        }
        IpcAction::ProfileDelete { id } => {
            {
                let mut s = state();
                let home = mods_base();
                match crate::profiles::delete_profile(&home, &id) {
                    Ok(list) => {
                        s.profiles = list;
                        s.toast = Some("Deleted profile.".to_string());
                    }
                    Err(e) => s.toast = Some(e),
                }
            }
            redraw_state();
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if STATE.get().is_none() {
        return unsafe { DefWindowProcW(hwnd, msg, w, l) };
    }
    match msg {
        WM_GETMINMAXINFO => {
            let dpi = WINDOW_DPI.load(Ordering::Relaxed);
            let px = |v: i32| v * dpi / 96;
            let info = unsafe { &mut *(l as *mut MINMAXINFO) };
            info.ptMinTrackSize.x = px(820);
            info.ptMinTrackSize.y = px(560);
            0
        }
        // `viper.exe --attach <pid>` found this launcher open: show that game here.
        0x004A /* WM_COPYDATA */ => {
            #[repr(C)]
            struct CopyData {
                data: usize,
                len: u32,
                ptr: *const u8,
            }
            let cd = unsafe { &*(l as *const CopyData) };
            if cd.ptr.is_null() || cd.len > 64 {
                return 0;
            }
            let bytes = unsafe { std::slice::from_raw_parts(cd.ptr, cd.len as usize) };
            let Some(pid) = crate::attach::pid_from_copydata(bytes) else { return 0 };
            crate::attach::attach(pid);
            unsafe {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
            post_runtimes(hwnd, true);
            // That game's folder is the game folder from now on (mods, saves, beta logs).
            let h = hwnd as isize;
            std::thread::spawn(move || {
                if let Some(dir) = crate::attach::game_exe(pid, std::time::Duration::from_secs(5)).and_then(|e| e.parent().map(PathBuf::from)) {
                    crate::i18n::set_game_dir(&dir);
                    post_msg(h as HWND, Msg::GameDir(dir));
                }
            });
            1
        }
        WM_VIPER => {
            let m = *unsafe { Box::from_raw(l as *mut Msg) };
            if let Msg::Ipc(body) = m {
                handle_ipc(hwnd, &body);
                return 0;
            }
            if let Msg::Dropped(path) = m {
                // Only while the game is still to be found: a drop never replaces a game.
                let wanted = {
                    let s = state();
                    s.waiting_for_game.is_some() || s.game_dir.is_none()
                };
                if wanted {
                    spawn_game_resolve(hwnd, path);
                }
                return 0;
            }
            if let Msg::FilePicked { target, path } = m {
                WEBVIEW.with(|slot| {
                    if let Some(wv) = slot.borrow().as_ref() {
                        if let (Ok(t), Ok(p)) = (serde_json::to_string(&target), serde_json::to_string(&path)) {
                            let script = format!("window.__viperFilePicked&&window.__viperFilePicked({t},{p});");
                            let _ = wv.evaluate_script(&script);
                        }
                    }
                });
                return 0;
            }
            if let Msg::ModReply { req_id, ok, payload_json } = m {
                WEBVIEW.with(|slot| {
                    if let Some(wv) = slot.borrow().as_ref() {
                        if let Ok(id_js) = serde_json::to_string(&req_id) {
                            let script = format!(
                                "window.__viperModReply&&window.__viperModReply({id_js},{ok},{payload_json});"
                            );
                            let _ = wv.evaluate_script(&script);
                        }
                    }
                });
                return 0;
            }
            let mut s = state();
            match m {
                Msg::Step(i) => {
                    for (j, (_, st)) in s.steps.iter_mut().enumerate() {
                        if j < i && *st != State::Skipped {
                            *st = State::Done;
                        } else if j == i {
                            *st = State::Now;
                        }
                    }
                }
                Msg::Skip(i) => {
                    if let Some((_, st)) = s.steps.get_mut(i) {
                        *st = State::Skipped;
                    }
                }
                Msg::Status(t) => {
                    s.status_text = t;
                }
                Msg::Download(d) => {
                    s.download = d;
                }
                Msg::Choose(text, reply) => {
                    for (_, st) in s.steps.iter_mut() {
                        if *st == State::Now {
                            *st = State::Done;
                        }
                    }
                    s.status_text = text;
                    s.choosing = Some(reply);
                }
                Msg::NeedGame(step_idx, text, reply) => {
                    for (j, (_, st)) in s.steps.iter_mut().enumerate() {
                        if j < step_idx && *st != State::Skipped {
                            *st = State::Done;
                        } else if j == step_idx {
                            *st = State::Waiting;
                        }
                    }
                    s.status_text = text;
                    s.waiting_for_game = Some(reply);
                }
                Msg::GameNotFound(input, e) => {
                    s.game_finding = false;
                    let text = tr!("native.game.notFoundIn", path = input.display());
                    s.game_find_error = Some(format!("{text}\n{e}"));
                    s.toast = Some(text.clone());
                    if s.waiting_for_game.is_some() {
                        s.status_text = text;
                    }
                }
                Msg::GameExePicked(path, how) => {
                    s.game_finding = false;
                    s.game_find_error = None;
                    crate::install_funnel::send(
                        "game_found",
                        "",
                        match how {
                            viper_patch::find::Resolved::Exe => "picker",
                            viper_patch::find::Resolved::Folder => "folder",
                        },
                    );
                    if let Some(tx) = s.waiting_for_game.take() {
                        let _ = tx.send(path);
                    } else {
                        // Checked by the resolver already.
                        let abs = std::path::absolute(&path).unwrap_or(path);
                        let dir = abs.parent().map(PathBuf::from).unwrap_or_default();
                        if let Some(ref pdir) = s.program_dir {
                            let _ = viper_patch::update::set_saved_game_exe(pdir, &abs);
                        }
                        s.selected_game_exe = Some(abs.clone());
                        s.mods_dir = Some(viper_patch::mods::dir(&mods_base()));
                        s.game_dir = Some(dir.clone());
                        s.installed_mods = scan_installed_mods(&mods_base(), &s.store_mods);
                        refresh_saves_in_state(&mut s);
                        for (j, (_, st)) in s.steps.iter_mut().enumerate() {
                            if j <= 1 && *st != State::Skipped {
                                *st = State::Done;
                            }
                        }
                        let file = abs.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        s.status_text = tr!("native.game.ready", file = file);
                        s.toast = Some(tr!("native.game.selected", file = file));
                        if !s.store_loading {
                            s.store_loading = true;
                            spawn_store_refresh(hwnd, Some(mods_base()));
                        }
                    }
                }
                Msg::GameDir(dir) => {
                    s.installed_mods = scan_installed_mods(&mods_base(), &s.store_mods);
                    s.mods_dir = Some(viper_patch::mods::dir(&mods_base()));
                    s.game_dir = Some(dir.clone());
                    refresh_saves_in_state(&mut s);
                    if s.store_mods.is_empty() && !s.store_loading {
                        s.store_loading = true;
                        spawn_store_refresh(hwnd, Some(mods_base()));
                    }
                }
                Msg::Switch(offer) => {
                    if let Some(fb) = &s.fallback {
                        let t = wide(offer.as_ref().map_or("", |o| o.link.as_str()));
                        unsafe { SetWindowTextW(fb.switch, t.as_ptr()) };
                    }
                    s.switch_offer = offer;
                }
                Msg::UpdateAvailable(offer) => {
                    s.update_available = offer;
                }
                Msg::Notice(text) => {
                    if s.fallback.is_some() {
                        s.status_text = text.clone();
                    }
                    s.toast = Some(text);
                }
                Msg::Runtimes(selected, saved, dir, recommendation) => {
                    s.default_victory_version = crate::emulator::installed_version(&dir);
                    s.runtime_versions = detect_runtime_versions(&saved);
                    for &rt in &crate::runtime::ManagedRuntime::ALL {
                        if let Some(v) = crate::emulator::installed_version_for(&dir, rt) {
                            s.managed_versions.insert(rt, v);
                        } else {
                            s.managed_versions.remove(&rt);
                        }
                        if !s.managed_releases.contains_key(&rt) {
                            let cached = crate::emulator::cached_releases_for(&dir, rt);
                            if !cached.is_empty() {
                                if rt == crate::runtime::ManagedRuntime::VictoryNvidia {
                                    s.victory_releases = cached.clone();
                                }
                                s.managed_releases.insert(rt, cached);
                            }
                        }
                    }
                    let active_rt = crate::runtime::RuntimeSelection::parse(selected.as_deref())
                        .resolve_managed(recommendation.runtime)
                        .map(|(rt, _)| rt)
                        .unwrap_or(recommendation.runtime);
                    if s.managed_releases_fetched.insert(active_rt) {
                        let hwnd_raw = hwnd as isize;
                        let fetch_dir = dir.clone();
                        std::thread::spawn(move || {
                            let releases = crate::emulator::fetch_releases_for(&fetch_dir, active_rt);
                            post_msg(
                                hwnd_raw as HWND,
                                Msg::RuntimeReleasesLoaded(active_rt, releases),
                            );
                        });
                    }
                    s.runtime_recommendation = Some(recommendation);
                    s.favorite_mods = viper_patch::update::favorite_mods(&dir);
                    s.program_dir = Some(dir);
                    s.selected_runtime = selected;
                    s.runtimes = saved;
                    refresh_saves_in_state(&mut s);
                }
                Msg::RuntimeReleasesLoaded(rt, releases) => {
                    if !releases.is_empty() {
                        if rt == crate::runtime::ManagedRuntime::VictoryNvidia {
                            s.victory_releases = releases.clone();
                        }
                        s.managed_releases.insert(rt, releases);
                    }
                }
                Msg::Beta(enabled, dir) => {
                    s.favorite_mods = viper_patch::update::favorite_mods(&dir);
                    s.program_dir = Some(dir);
                    s.beta_enabled = enabled;
                }
                Msg::UploadLogs(enabled) => {
                    s.upload_logs = enabled;
                }
                Msg::ShowConsole(enabled) => {
                    s.show_console = enabled;
                }
                Msg::OfflineMode(enabled) => {
                    s.offline_mode = enabled;
                }
                Msg::Performance {
                    enabled,
                    preload_jobs,
                    ram_gb,
                    vram_gb,
                    recommended,
                    recommended_jobs,
                } => {
                    s.performance_mode = enabled;
                    s.preload_jobs = preload_jobs;
                    s.ram_gb = ram_gb;
                    s.vram_gb = vram_gb;
                    s.perf_recommended = recommended;
                    s.perf_recommended_jobs = recommended_jobs;
                    s.has_settings_backup =
                        victory_settings_backup_path().is_some_and(|p| p.is_file());
                }
                Msg::CustomRuntime { env_vars, launch_args } => {
                    s.custom_env_vars = env_vars;
                    s.custom_launch_args = launch_args;
                }
                Msg::ShareSaves(enabled) => {
                    s.share_saves = enabled;
                    refresh_saves_in_state(&mut s);
                }
                Msg::YourRuntimes { list, running, saves_import } => {
                    if let Some(l) = list {
                        log_runtime_diag(&l);
                        s.your_runtimes = l;
                    }
                    // Only supervise an externally launched game when this desktop launcher is
                    // idle; `--overlay`, `Play`, and `--attach` already own their own
                    // `SurfaceSupervisor` + `mp-link` guards.
                    if !s.overlay_mode && s.game_pid == 0 {
                        sync_live_surface(running.as_ref(), s.game_dir.as_deref(), s.offline_mode);
                    }
                    s.running = running;
                    s.saves_import = saves_import;
                    refresh_vise_in_state(&mut s);
                }
                Msg::SavesScanned { active_path, sources } => {
                    s.active_saves_path = active_path;
                    s.detected_saves = sources;
                }
                Msg::ImportSavesDone { toast, active_path, sources } => {
                    s.active_saves_path = active_path;
                    s.detected_saves = sources;
                    s.toast = Some(toast);
                }
                Msg::StoreLoaded(res) => {
                    s.store_loading = false;
                    match res {
                        Ok(mods) => {
                            s.store_mods = mods;
                            s.store_error = None;
                            if let Some(dir) = Some(mods_base()) {
                                s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                                auto_update_built_ins(hwnd, &dir, &s.store_mods);
                                // Told once: "Partner Slap is now part of Partner Interactions: ..."
                                let notices = viper_patch::store::take_notices(&dir);
                                if !notices.is_empty() {
                                    s.toast = Some(notices.iter().map(|n| n.message.as_str()).collect::<Vec<_>>().join("\n"));
                                }
                            }
                        }
                        Err(e) => s.store_error = Some(e),
                    }
                }
                Msg::StoreActionDone(toast) => {
                    s.store_busy_id = None;
                    s.store_loading = false;
                    if let Some(ref t) = toast {
                        mark_pending_change(&mut s, t.clone());
                    }
                    s.toast = toast;
                    if let Some(dir) = Some(mods_base()) {
                        let mut catalog = std::mem::take(&mut s.store_mods);
                        mark_installed(&dir, &mut catalog);
                        s.store_mods = catalog;
                        s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                        refresh_vise_in_state(&mut s);
                        s.store_loading = true;
                        spawn_store_refresh(hwnd, Some(dir));
                    }
                }
                Msg::ViseUpdated { latest, toast } => {
                    s.vise_busy = false;
                    if let Some(v) = latest {
                        s.vise_latest_version = Some(v);
                    }
                    if let Some(t) = toast {
                        s.toast = Some(t);
                    }
                    let dir = mods_base();
                    refresh_vise_in_state(&mut s);
                    s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                }
                Msg::ClearShadersDone(toast) | Msg::BakeShadersDone(toast) => {
                    s.toast = Some(toast);
                }
                Msg::AccountSignedIn(res) => {
                    s.account_busy = false;
                    match res {
                        Ok((account, token)) => {
                            s.toast = Some(tr!("native.account.signedIn", name = account.username));
                            s.account = Some(account);
                            s.account_token = Some(token);
                            s.account_error = None;
                            drop(s);
                            spawn_account_sync(hwnd);
                            redraw_state();
                            return 0;
                        }
                        Err(e) => s.account_error = Some(e),
                    }
                }
                Msg::AccountSynced(AccountSync { catalog, me, owned, drops }) => {
                    s.purchases_loading = false;
                    s.account_loading = false;
                    s.purchases_error = None;
                    match catalog {
                        Ok(list) => s.paid_mods = list,
                        Err(e) => s.purchases_error = Some(e),
                    }
                    let mut expired = false;
                    match me {
                        Some(Ok(Some(a))) => {
                            s.account = Some(a);
                            s.account_error = None;
                        }
                        Some(Ok(None)) => expired = true,
                        Some(Err(e)) => s.account_error = Some(e),
                        None => {}
                    }
                    match owned {
                        Some(Ok(Some(ids))) => s.owned_mods = ids,
                        Some(Ok(None)) => expired = true,
                        Some(Err(e)) => s.purchases_error = Some(e),
                        None => {}
                    }
                    match drops {
                        Some(Ok(Some(list))) => s.player_drops = list,
                        Some(Ok(None)) => expired = true,
                        Some(Err(_)) => {}
                        None => {
                            if s.account_token.is_none() {
                                s.player_drops.clear();
                            }
                        }
                    }
                    // Only a session this sync was about: one signed in meanwhile stays.
                    if expired && s.account_token.is_some() {
                        drop_account_session(&mut s);
                        s.toast = Some(tr!("native.account.sessionExpired"));
                    }
                }
                Msg::PlayerDropDone(res) => {
                    s.player_drop_busy_id = None;
                    match res {
                        Ok(msg) => s.toast = Some(msg),
                        Err(e) => s.toast = Some(e),
                    }
                    let dir = mods_base();
                    mark_installed(&dir, &mut s.store_mods);
                    s.installed_mods = scan_installed_mods(&dir, &s.store_mods);
                    drop(s);
                    spawn_account_sync(hwnd);
                    redraw_state();
                    return 0;
                }
                Msg::DevLoaded(res) => {
                    s.dev_loading = false;
                    match res {
                        Ok(v) => {
                            s.dev_account = Some(v);
                            s.dev_error = None;
                        }
                        Err(e) => s.dev_error = Some(e),
                    }
                }
                Msg::DevActionDone(res) => {
                    s.dev_busy = false;
                    match res {
                        Ok(msg) => s.toast = Some(msg),
                        Err(e) => {
                            s.dev_error = Some(e.clone());
                            s.toast = Some(e);
                        }
                    }
                    if let Some(t) = s.dev_token.clone() {
                        s.dev_loading = true;
                        spawn_dev_refresh(hwnd, t);
                    }
                    if let Some(dir) = Some(mods_base()) {
                        s.store_loading = true;
                        spawn_store_refresh(hwnd, Some(dir));
                    }
                }
                Msg::SuggestionDone(res) => {
                    // A first upload saved a new developer token: My Mods is signed in from now on.
                    if s.dev_token.is_none() {
                        s.dev_token = crate::dev_account::load_token();
                    }
                    if let Some(t) = s.dev_token.clone() {
                        s.dev_loading = true;
                        spawn_dev_refresh(hwnd, t);
                    }
                    s.suggestion_submitting = false;
                    match res {
                        Ok(msg) => {
                            s.suggestion_result = Some(msg.clone());
                            s.suggestion_error = None;
                            s.toast = Some(msg);
                        }
                        Err(err) => {
                            s.suggestion_error = Some(err.clone());
                            s.suggestion_result = None;
                            s.toast = Some(err);
                        }
                    }
                }
                Msg::BetaCheckDone { enabled, result } => match result {
                    Ok(Some(offer)) => {
                        let v = offer.version.clone();
                        s.update_available = Some(offer);
                        s.toast = Some(if enabled {
                            tr!("native.update.betaAvailable", version = v)
                        } else {
                            tr!("native.update.available", version = v)
                        });
                    }
                    Ok(None) => {
                        s.update_available = None;
                        s.toast = Some(if enabled {
                            tr!("native.update.betaLatest")
                        } else {
                            tr!("native.update.betaDisabled")
                        });
                    }
                    Err(e) => {
                        s.toast = Some(tr!("native.update.betaCheckFailed", error = e));
                    }
                },
                Msg::Ready(pid) => {
                    s.game_pid = pid;
                    unsafe { AllowSetForegroundWindow(pid) };
                    for (_, st) in s.steps.iter_mut() {
                        if *st != State::Skipped {
                            *st = State::Done;
                        }
                    }
                    s.ready_since = Some(Instant::now());
                    s.game_wait_noted = 0;
                    s.game_tree = crate::system::Tree::new(pid);
                    unsafe { SetTimer(hwnd, TIMER_GAME_WINDOW, 250, None) };
                }
                Msg::Fail(t) => {
                    eprintln!(
                        "[crash-screen] shown overlay={} steps={}",
                        s.overlay_mode,
                        s.steps.len()
                    );
                    crate::beta_logs::trigger_launcher_log_upload_async(
                        viper_patch::cli::program_dir(),
                        "launcher-crash-screen",
                    );
                    s.failed = true;
                    s.status_text = t;
                    PAINT_FAILED.store(true, Ordering::Relaxed);
                    s.ready_since = None;
                    for (_, st) in s.steps.iter_mut() {
                        if *st == State::Now {
                            *st = State::Failed;
                        }
                    }
                    drop(s);
                    unsafe {
                        KillTimer(hwnd, TIMER_GAME_WINDOW);
                        ShowWindow(hwnd, SW_SHOW);
                        SetForegroundWindow(hwnd);
                    }
                    redraw_state();
                    return 0;
                }
                Msg::OverlayToggle(_key) => {
                    drop(s);
                    let currently_open = OVERLAY_HOST.with(|slot| slot.borrow().as_ref().is_some_and(|h| h.open));
                    overlay_set_open(hwnd, !currently_open);
                    return 0;
                }
                Msg::OverlayConnected(ok) => {
                    s.overlay_connected = ok;
                }
                Msg::OverlayWelcome { mods_count, mods } => {
                    s.overlay_connected = true;
                    s.live_mods = mods;
                    let dpi = WINDOW_DPI.load(Ordering::Relaxed).max(96);
                    let hk = s.overlay_hotkey.clone();
                    OVERLAY_HOST.with(|slot| {
                        if let Some(host) = slot.borrow_mut().as_mut() {
                            host.mods_count = mods_count;
                            if let Some(badge) = host.badge.as_mut() {
                                badge.set_text(crate::overlay::badge_text(mods_count, &hk), dpi);
                            }
                        }
                    });
                }
                Msg::OverlayModsList { mods_count, mods } => {
                    s.live_mods = mods;
                    OVERLAY_HOST.with(|slot| {
                        if let Some(host) = slot.borrow_mut().as_mut() {
                            host.mods_count = mods_count;
                        }
                    });
                }
                Msg::OverlayApplyResult(res) => {
                    s.applying_changes = false;
                    let mut parts: Vec<String> = Vec::new();
                    if !res.loaded.is_empty() {
                        parts.push(format!("{} loaded", res.loaded.len()));
                    }
                    if !res.reloaded.is_empty() {
                        parts.push(format!("{} reloaded", res.reloaded.len()));
                    }
                    if !res.config_reloaded.is_empty() {
                        parts.push(format!("{} config updated", res.config_reloaded.len()));
                    }
                    if !res.unloaded.is_empty() {
                        parts.push(format!("{} unloaded", res.unloaded.len()));
                    }
                    if !res.failed.is_empty() {
                        parts.push(format!("{} failed", res.failed.len()));
                    }
                    let summary = if parts.is_empty() {
                        "No live mod changes needed.".to_string()
                    } else {
                        format!("Hot reload complete: {}.", parts.join(", "))
                    };
                    OVERLAY_HOST.with(|slot| {
                        if let Some(host) = slot.borrow_mut().as_mut() {
                            overlay_log(host, &summary);
                        }
                    });
                    s.toast = Some(summary);
                    if res.ok {
                        s.pending_changes.clear();
                    }
                    s.live_mods = res.mods.clone();
                    s.apply_result = Some(res);
                }
                Msg::FilePicked { .. } | Msg::ModReply { .. } | Msg::Ipc(_) | Msg::Dropped(_) => unreachable!(),
            }
            drop(s);
            redraw_state();
            0
        }
        WM_SIZE => {
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if unsafe { GetClientRect(hwnd, &mut rc) } != 0 {
                let cw = (rc.right - rc.left).max(0) as u32;
                let ch = (rc.bottom - rc.top).max(0) as u32;
                WEBVIEW.with(|slot| {
                    if let Some(wv) = slot.borrow().as_ref() {
                        let _ = wv.set_bounds(WryRect {
                            position: PhysicalPosition::new(0, 0).into(),
                            size: PhysicalSize::new(cw, ch).into(),
                        });
                    }
                });
            }
            0
        }
        WM_TIMER if w == TIMER_OVERLAY_SYNC => {
            overlay_sync_tick(hwnd);
            0
        }
        WM_TIMER if w == TIMER_UI_READY => {
            unsafe { KillTimer(hwnd, TIMER_UI_READY) };
            if !UI_READY.load(Ordering::Relaxed) {
                page_did_not_render(hwnd);
            }
            0
        }
        WM_TIMER if w == TIMER_GAME_WINDOW => {
            let all = crate::system::processes();
            let (since, pid, noted, tree) = {
                let mut s = state();
                let tree = s.game_tree.refresh(&all);
                (s.ready_since, s.game_pid, s.game_wait_noted, tree)
            };
            // Closes only once the game shows a window: its own, or one of a process the runtime
            // started (a console, or the copy it restarted itself into). Until 0.2.26 this window
            // also closed after 120 s without one, so a runtime stuck before its window looked
            // like "Launching, then nothing" with VIper still running unseen.
            let game = game_window(pid).or_else(|| tree.iter().find_map(|p| game_window(p.pid)));
            if let Some(g) = game {
                unsafe {
                    SetForegroundWindow(g);
                    KillTimer(hwnd, TIMER_GAME_WINDOW);
                    DestroyWindow(hwnd);
                }
            } else if let Some(waited) = since.map(|t| t.elapsed().as_secs()) {
                if waited >= GAME_WINDOW_NOTE_AFTER && waited >= noted + GAME_WINDOW_NOTE_EVERY {
                    note_no_game_window(pid, &all, &tree, waited);
                    let mut s = state();
                    s.game_wait_noted = waited;
                    if noted == 0 {
                        s.status_text = tr!(
                            "native.launch.noGameWindow",
                            seconds = waited,
                            runtime = runtime_name(pid, &all, &tree)
                        );
                        drop(s);
                        redraw_state();
                    }
                }
            }
            0
        }
        WM_NOTIFY => {
            let hdr = unsafe { &*(l as *const NMHDR) };
            if hdr.idFrom == ID_SWITCH && (hdr.code == NM_CLICK || hdr.code == NM_RETURN) {
                switch_clicked(hwnd);
            } else if hdr.idFrom == ID_CREDIT && (hdr.code == NM_CLICK || hdr.code == NM_RETURN) {
                let link = unsafe { &*(l as *const NMLINK) };
                let len = link.item.szUrl.iter().position(|&c| c == 0).unwrap_or(0);
                let url = String::from_utf16_lossy(&link.item.szUrl[..len]);
                if matches!(url.as_str(), AX_URL | VICTORY_NVIDIA_URL | VICTORY_URL) {
                    let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
                }
            }
            0
        }
        WM_COMMAND => {
            match w & 0xFFFF {
                ID_UPDATE => {
                    {
                        let mut s = state();
                        if s.update_available.is_some() {
                            if let Some(tx) = s.choosing.take() {
                                let _ = tx.send(Choice::UpdateOnly);
                            }
                        }
                    }
                    redraw_state();
                }
                id @ (ID_PLAY | ID_NO_MODS) => {
                    {
                        let mut s = state();
                        let choice = if id == ID_NO_MODS {
                            Choice::WithoutMods
                        } else if s.update_available.is_some() {
                            Choice::UpdateAndPlay
                        } else {
                            Choice::Play
                        };
                        if let Some(tx) = s.choosing.take() {
                            let _ = tx.send(choice);
                        }
                    }
                    redraw_state();
                }
                ID_MODS_FOLDER => {
                    if let Some(dir) = state().mods_dir.clone() {
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
                    }
                }
                ID_BETA => {
                    let (beta_hwnd, dir) = {
                        let s = state();
                        (s.fallback.as_ref().map(|f| f.beta), s.program_dir.clone())
                    };
                    if let (Some(beta_hwnd), Some(dir)) = (beta_hwnd, dir) {
                        let checked = unsafe { SendMessageW(beta_hwnd, BM_GETCHECK, 0, 0) } == 1;
                        state().beta_enabled = checked;
                        match viper_patch::update::set_beta_tester(&dir, checked) {
                            Ok(()) => println!("beta tester: {}", if checked { "on" } else { "off" }),
                            Err(e) => eprintln!("VIper: could not save beta tester setting: {e}"),
                        }
                    }
                }
                ID_CLOSE => unsafe {
                    DestroyWindow(hwnd);
                },
                ID_LOG => {
                    let log = state().log.clone();
                    let _ = std::process::Command::new("notepad.exe").arg(log).spawn();
                }
                _ => {}
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = w as HDC;
            unsafe {
                SetBkMode(hdc, TRANSPARENT as i32);
                if PAINT_FAILED.load(Ordering::Relaxed) && l as isize == PAINT_STATUS.load(Ordering::Relaxed) {
                    SetTextColor(hdc, 0x0000_20C0);
                }
            }
            PAINT_BG.load(Ordering::Relaxed) as LRESULT
        }
        WM_CLOSE => {
            if state().overlay_mode {
                overlay_set_open(hwnd, false);
                return 0;
            }
            // If an externally launched game is currently running beside this launcher, close and
            // destroy the window immediately (so reopening viper.exe works cleanly), release any
            // held title, and stay silently in the background until that game exits so phone
            // surfaces, companion mp-link, and the final exit/crash beta log upload still run.
            let active_live = if PAINT_FAILED.load(Ordering::Relaxed) {
                None
            } else {
                LIVE_SURFACE.lock().unwrap_or_else(|e| e.into_inner()).take()
            };
            if let Some(live) = active_live {
                crate::attach::let_go();
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                unsafe { DestroyWindow(hwnd) };
                live.wait_in_background_until_game_exit();
                std::process::exit(0);
            }
            let attached_pid = if PAINT_FAILED.load(Ordering::Relaxed) {
                0
            } else {
                crate::attach::ATTACHED.load(Ordering::Acquire)
            };
            if attached_pid != 0 {
                let (offline_mode, fallback_game_dir) = {
                    let s = state();
                    (s.offline_mode, s.game_dir.clone())
                };
                let program_dir = viper_patch::cli::program_dir();
                if !offline_mode && viper_patch::update::upload_logs(&program_dir) {
                    crate::attach::let_go();
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                    unsafe { DestroyWindow(hwnd) };
                    let viper_home = viper_patch::loader::home().unwrap_or_else(|| program_dir.clone());
                    let st = viper_patch::loader::status_of(&viper_home, attached_pid);
                    let game_dir = st
                        .as_ref()
                        .filter(|s| !s.game_exe.is_empty())
                        .and_then(|s| Path::new(&s.game_exe).parent().map(PathBuf::from))
                        .or(fallback_game_dir)
                        .unwrap_or_else(|| program_dir.clone());
                    let rt_label = st
                        .as_ref()
                        .filter(|s| !s.runtime_exe.is_empty())
                        .and_then(|s| Path::new(&s.runtime_exe).file_name())
                        .map(|n| format!("attach:{}", n.to_string_lossy()))
                        .unwrap_or_else(|| "attach".to_string());
                    let exit_code = crate::attach::wait_exit(attached_pid);
                    let sid = crate::beta_logs::core_session_id(attached_pid);
                    if let Some(log_id) = crate::beta_logs::upload_session_logs_for_session(
                        &program_dir,
                        &game_dir,
                        &rt_label,
                        exit_code,
                        sid.as_deref(),
                    ) {
                        println!("beta logs uploaded: {log_id} (24h retention)");
                    }
                    std::process::exit(0);
                }
            }
            stop_live_surface();
            if PAINT_FAILED.load(Ordering::Relaxed) {
                unsafe { DestroyWindow(hwnd) };
            } else {
                // Closed by the player: say where the launcher was (if no game was started), with
                // the window already gone so closing feels immediate.
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                crate::install_funnel::exiting();
                std::process::exit(1);
            }
            0
        }
        WM_DESTROY => {
            stop_live_surface();
            WEBVIEW.with(|slot| {
                slot.borrow_mut().take();
            });
            WEB_CONTEXT.with(|slot| {
                slot.borrow_mut().take();
            });
            viper_patch::owner::set(0);
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

/// The switch link was clicked: asks, then switches (from the choices or from a problem).
fn switch_clicked(hwnd: HWND) {
    let Some(confirm) = state().switch_offer.as_ref().map(|o| o.confirm.clone()) else {
        return;
    };
    let (text, caption) = (wide(&confirm), wide("VIper"));
    let yes = unsafe { MessageBoxW(hwnd, text.as_ptr(), caption.as_ptr(), MB_YESNO | MB_ICONQUESTION) } == IDYES;
    if !yes {
        return;
    }
    {
        let mut s = state();
        if let Some(tx) = s.choosing.take() {
            let _ = tx.send(Choice::Switch);
        } else {
            s.switch_chosen = true;
        }
    }
    unsafe {
        DestroyWindow(hwnd);
    }
}

/// Where the launcher's (and VIctory's) messages go when there is no console: a log file in
/// `%LOCALAPPDATA%\VIper`, started afresh each time. The two runs before it are kept as
/// `launcher.prev.log` and `launcher.prev2.log`: a launcher started again (by the player, or by a
/// runtime) must never wipe the log of a run that went wrong (0.2.26: a player's failed launch
/// left a log with nothing but its first line). A runtime still writing to the old file keeps
/// writing to it under its new name. Returns its path.
pub fn log_to_file() -> PathBuf {
    use std::io::Write;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("VIper");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("launcher.log");
    rotate_logs(&dir);
    if let Ok(mut file) = std::fs::File::create(&path) {
        let _ = writeln!(file, "{}", log_header());
        let _ = file.flush();
        let h = file.as_raw_handle();
        unsafe {
            // Mark inheritable so child runtimes (Darner/LARP/VIctory) can write to launcher.log.
            SetHandleInformation(h as _, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            SetStdHandle(STD_OUTPUT_HANDLE, h as _);
            SetStdHandle(STD_ERROR_HANDLE, h as _);
        }
        std::mem::forget(file);
    }
    path
}

/// `launcher.log` -> `launcher.prev.log` -> `launcher.prev2.log` (the oldest dropped). Rust opens
/// files with delete sharing, so a log a running runtime still holds can be renamed too.
fn rotate_logs(dir: &Path) {
    let names = ["launcher.prev2.log", "launcher.prev.log", "launcher.log"];
    for pair in names.windows(2) {
        let (older, newer) = (dir.join(pair[0]), dir.join(pair[1]));
        if newer.is_file() {
            let _ = std::fs::remove_file(&older);
            let _ = std::fs::rename(&newer, &older);
        }
    }
}

/// The log's first line: version, when, this process, the one that started it and the command
/// line, so two runs (or a launcher started by something else) can be told apart.
fn log_header() -> String {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let relaunched = std::env::var_os("VICTORY_RELAUNCHED_FROM")
        .map(|v| format!(", relaunched from {}", v.to_string_lossy()))
        .unwrap_or_default();
    format!(
        "VIper {} launcher log started {} (pid {}, parent {}{}{}{})",
        env!("CARGO_PKG_VERSION"),
        crate::system::utc_now_text(),
        std::process::id(),
        crate::system::parent_pid(std::process::id()).map_or_else(|| "?".to_owned(), |p| p.to_string()),
        if args.is_empty() { String::new() } else { format!(", args {}", args.join(" ")) },
        relaunched,
        if crate::system::game_running() { ", a game or runtime is already running" } else { "" },
    )
}

/// For command-line use (`viper store ...`, `--help`): print into the console it was started
/// from, if any.
pub fn attach_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

fn resolve_active_shader_exe(s: &Shared) -> Option<PathBuf> {
    let rec = s
        .runtime_recommendation
        .as_ref()
        .map(|r| r.runtime)
        .unwrap_or(crate::runtime::ManagedRuntime::Darner);
    match crate::runtime::RuntimeSelection::parse(s.selected_runtime.as_deref()) {
        crate::runtime::RuntimeSelection::Saved(id) => {
            s.runtimes.iter().find(|r| r.id == id).and_then(|r| match &r.kind {
                RuntimeKind::Victory { path } => {
                    let p = PathBuf::from(path);
                    Some(viper_patch::loader::runtime_beside_launcher(&p).unwrap_or(p))
                }
                RuntimeKind::Custom { command } => {
                    let p = viper_patch::loader::leading_command_exe(command)?;
                    let p = viper_patch::loader::runtime_beside_launcher(&p).unwrap_or(p);
                    if !p.is_file() {
                        return None;
                    }
                    let recognized = crate::vodka::is_vodka_runtime(&p)
                        || std::fs::read(&p)
                            .ok()
                            .and_then(|b| viper_patch::loader::classify(&b))
                            .is_some();
                    recognized.then_some(p)
                }
            })
        }
        other => {
            let (rt, _) = other.resolve_managed(rec)?;
            s.program_dir.as_deref().map(|dir| rt.exe_path(dir))
        }
    }
}

fn apply_vodka_shader_env(
    cmd: &mut std::process::Command,
    rt_dir: Option<&Path>,
    vodka_plan: &crate::vodka::Plan,
    custom_env: &[(String, String)],
) {
    if let Some(dir) = rt_dir.filter(|d| !d.as_os_str().is_empty()) {
        if let Some(cur_path) = std::env::var_os("PATH") {
            let mut paths: Vec<PathBuf> = vec![dir.to_path_buf()];
            paths.extend(std::env::split_paths(&cur_path));
            if let Ok(joined) = std::env::join_paths(paths) {
                cmd.env("PATH", joined);
            }
        }
    }
    for (key, value) in &vodka_plan.env {
        if std::env::var_os(key).is_none() {
            cmd.env(key, value);
        }
    }
    for (k, v) in custom_env {
        cmd.env(k, v);
    }
}

/// Opens a console to precompile shaders/pipelines for the selected runtime:
/// VODKA uses `vodka.exe prepare-shaders "<game_dir>" --pipelines` with VODKA's `LARP_*`
/// launcher environment (`vodka::plan_for`), while VIctory/Darner use `preload "<target>"`.
fn bake_victory_shaders(
    program_dir: Option<&Path>,
    selected_victory: Option<&Path>,
    game_dir: Option<&Path>,
    preload_jobs: Option<u32>,
) -> String {
    use std::os::windows::process::CommandExt;
    let Some(game_dir) = game_dir.filter(|p| p.is_dir()) else {
        return tr!("native.shaders.pickGameFirst");
    };
    let candidate = selected_victory
        .map(|p| viper_patch::loader::runtime_beside_launcher(p).unwrap_or_else(|| p.to_path_buf()))
        .filter(|p| p.is_file())
        .or_else(|| {
            program_dir
                .map(|d| d.join(crate::emulator::EXE_NAME))
                .filter(|p| p.is_file())
        });
    let Some(exe) = candidate else {
        return tr!("native.shaders.victoryNotFound");
    };
    let exe = std::path::absolute(&exe).unwrap_or(exe);
    let is_vodka = crate::vodka::is_vodka_runtime(&exe);

    let inner = crate::vodka::bake_shaders_inner_cmd(&exe, game_dir, is_vodka);
    let cmdline = format!(
        "\"{inner} >CON 2>&1 & echo. & echo Shader baking finished. Press any key to close... & pause >nul <CON\""
    );
    let mut cmd = std::process::Command::new("cmd.exe");
    cmd.raw_arg("/C")
        .raw_arg(&cmdline)
        .current_dir(game_dir)
        .creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE
    if is_vodka {
        let rt_dir = exe.parent().filter(|d| !d.as_os_str().is_empty());
        let custom_env = program_dir
            .map(|d| viper_patch::update::parse_custom_env_vars(&viper_patch::update::custom_env_vars(d)))
            .unwrap_or_default();
        if let Some(dir) = rt_dir {
            let plan = crate::vodka::plan_for(dir);
            apply_vodka_shader_env(&mut cmd, Some(dir), &plan, &custom_env);
        } else {
            for (k, v) in &custom_env {
                cmd.env(k, v);
            }
        }
    } else if let Some(jobs) = preload_jobs.filter(|&j| j > 0) {
        cmd.env("VICTORY_PRELOAD_JOBS", jobs.to_string());
    }
    match cmd.spawn() {
        Ok(_) => tr!("native.shaders.bakerOpened"),
        Err(e) => tr!("native.shaders.bakerFailed", error = e),
    }
}

/// Clears compiled shader and pipeline cache while preserving saves, settings, logs,
/// and `known-pipelines.bin`. Uses `<exe> clear-shaders` when available, with a safe
/// filesystem fallback for VODKA's `LARP_CACHE_DIR` / `%LOCALAPPDATA%\larp\cache` or
/// `%LOCALAPPDATA%\victory\cache`.
fn clear_victory_shaders(program_dir: Option<&Path>, selected_victory: Option<&Path>) -> String {
    use std::os::windows::process::CommandExt;
    let candidate = selected_victory
        .map(|p| viper_patch::loader::runtime_beside_launcher(p).unwrap_or_else(|| p.to_path_buf()))
        .filter(|p| p.is_file())
        .or_else(|| {
            program_dir
                .map(|d| d.join(crate::emulator::EXE_NAME))
                .filter(|p| p.is_file())
        })
        .map(|p| std::path::absolute(&p).unwrap_or(p));
    let is_vodka = candidate.as_deref().is_some_and(crate::vodka::is_vodka_runtime);
    let vodka_rt_dir = candidate
        .as_deref()
        .filter(|_| is_vodka)
        .and_then(|p| p.parent())
        .filter(|d| !d.as_os_str().is_empty());
    let vodka_plan = vodka_rt_dir.map(crate::vodka::plan_for);
    let custom_env = program_dir
        .map(|d| viper_patch::update::parse_custom_env_vars(&viper_patch::update::custom_env_vars(d)))
        .unwrap_or_default();

    if let Some(ref exe) = candidate {
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("clear-shaders")
            .stdin(std::process::Stdio::null())
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        if let Some(ref plan) = vodka_plan {
            apply_vodka_shader_env(&mut cmd, vodka_rt_dir, plan, &custom_env);
        }
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(line) = text.lines().rev().find(|l| !l.trim().is_empty()) {
                    return tr!("native.shaders.clearedWith", details = line.trim());
                }
                return tr!("native.shaders.cleared");
            }
        }
    }

    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let cache = if is_vodka {
        let Some(dir) = crate::vodka::cache_dir_for(
            vodka_rt_dir,
            vodka_plan.as_ref(),
            &custom_env,
            local.as_deref(),
        ) else {
            return tr!("native.shaders.noCacheDir");
        };
        dir
    } else {
        let Some(local) = local else {
            return tr!("native.shaders.noCacheDir");
        };
        local.join("victory").join("cache")
    };
    if !cache.is_dir() {
        return tr!("native.shaders.alreadyEmpty");
    }

    let mut freed: u64 = 0;
    let mut removed: u64 = 0;
    let shaders_dir = cache.join("shaders");
    if shaders_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&shaders_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        if std::fs::remove_file(&p).is_ok() {
                            freed += meta.len();
                            removed += 1;
                        }
                    } else if meta.is_dir() && std::fs::remove_dir_all(&p).is_ok() {
                        removed += 1;
                    }
                }
            }
        }
    }
    let pipelines_dir = cache.join("pipelines");
    if pipelines_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&pipelines_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_lc = name.to_string_lossy().to_ascii_lowercase();
                if name_lc.starts_with("known-pipelines") {
                    continue;
                }
                let p = entry.path();
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() && std::fs::remove_file(&p).is_ok() {
                        freed += meta.len();
                        removed += 1;
                    } else if meta.is_dir() && std::fs::remove_dir_all(&p).is_ok() {
                        removed += 1;
                    }
                }
            }
        }
    }
    if removed == 0 {
        tr!("native.shaders.alreadyEmpty")
    } else {
        let mb = freed as f64 / (1024.0 * 1024.0);
        tr!("native.shaders.clearedFreed", megabytes = format!("{mb:.1}"))
    }
}

fn victory_settings_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|b| PathBuf::from(b).join("victory").join("victory-settings.txt"))
}

fn victory_settings_backup_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|b| PathBuf::from(b).join("victory").join("victory-settings.viper-backup.txt"))
}

fn backup_victory_settings() -> bool {
    let (Some(src), Some(dst)) = (victory_settings_path(), victory_settings_backup_path()) else {
        return false;
    };
    if !src.is_file() || dst.is_file() {
        return false;
    }
    std::fs::copy(&src, &dst).is_ok()
}

fn restore_victory_settings() -> bool {
    let (Some(dst), Some(src)) = (victory_settings_path(), victory_settings_backup_path()) else {
        return false;
    };
    if !src.is_file() {
        return false;
    }
    if std::fs::copy(&src, &dst).is_ok() {
        let _ = std::fs::remove_file(&src);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod supersede_tests {

    /// With viper-mods.com blocked, the Marketplace lists the signed index's mods (from its
    /// mirrors): revoked builds left out, mods for another ABI marked incompatible.
    #[test]
    fn the_signed_index_stands_in_for_the_catalog() {
        let m = |id: &str, abi: u32, sha: char| viper_patch::signed::StoreMod {
            id: id.into(),
            name: id.to_uppercase(),
            version: "1.0.0".into(),
            author: "a".into(),
            description: "d".into(),
            file: format!("viper_{id}.dll"),
            url: format!("https://viper-mods.com/mods/viper_{id}.dll"),
            sha256: sha.to_string().repeat(64),
            size: 3,
            abi,
            framework: "viper".into(),
            source: String::new(),
            license: String::new(),
            beta: None,
        };
        let here = viper_patch::store::runs_here(&m("x", 0, '1'));
        let abi_here = if here { 0 } else { 2 };
        let index = viper_patch::signed::StoreIndex {
            kind: "viper-store".into(),
            format: 1,
            expires: 0,
            serial: 1,
            mods: vec![m("ok", abi_here, '1'), m("old", abi_here + 99, '2'), m("bad", abi_here, '3')],
            vise_mods: Vec::new(),
            revoked: vec![viper_patch::signed::Revoked { sha256: "3".repeat(64), reason: "r".into() }],
            replaced: Vec::new(),
        };
        let list = catalog_from_index(&index);
        assert_eq!(list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["ok", "old"]);
        assert!(list[0].compatible && !list[1].compatible);
        assert_eq!(list[0].author.name, "a");
        assert_eq!(list[0].sha256, "1".repeat(64));
    }

    /// The custom-runtime × button sends `{"type":"remove_runtime","id":...}`; it must reach
    /// `IpcAction::RemoveRuntime`, whose handler removes the saved runtime (persisted in
    /// update-state, see `viper_patch::update::remove_runtime`) and resets a removed selection.
    #[test]
    fn remove_runtime_ipc_removes_and_persists() {
        let action: IpcAction = serde_json::from_str(r#"{"type":"remove_runtime","id":"custom-1"}"#).unwrap();
        let IpcAction::RemoveRuntime { id } = action else { panic!("not RemoveRuntime") };
        assert_eq!(id, "custom-1");

        let dir = std::env::temp_dir().join(format!("viper-rmrt-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let rt = viper_patch::update::add_runtime(&dir, "My LARP", viper_patch::update::RuntimeKind::Custom { command: "larp.exe run".into() }).unwrap();
        viper_patch::update::select_runtime(&dir, Some(&rt.id)).unwrap();
        viper_patch::update::remove_runtime(&dir, &rt.id).unwrap();
        // A fresh read of the state file (a launcher restart) no longer has it, and Auto is selected.
        assert!(viper_patch::update::saved_runtimes(&dir).iter().all(|r| r.id != rt.id));
        assert_eq!(viper_patch::update::selected_runtime(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Marketplace favorites live in the launcher's state (the page is `about:blank`, where
    /// localStorage throws): `{"type":"set_favorite_mods","ids":[...]}` saves them, and a restart
    /// reads them back.
    #[test]
    fn favorite_mods_ipc_saves_and_reloads() {
        let action: IpcAction = serde_json::from_str(r#"{"type":"set_favorite_mods","ids":["vicefy","weather-fix","vicefy"," "]}"#).unwrap();
        let IpcAction::SetFavoriteMods { ids } = action else { panic!("not SetFavoriteMods") };
        let dir = std::env::temp_dir().join(format!("viper-favs-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        viper_patch::update::set_favorite_mods(&dir, &ids).unwrap();
        assert_eq!(viper_patch::update::favorite_mods(&dir), vec!["vicefy".to_string(), "weather-fix".to_string()]);
        viper_patch::update::set_favorite_mods(&dir, &[]).unwrap();
        assert!(viper_patch::update::favorite_mods(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_titles_decode_character_references() {
        assert_eq!(extract_html_title("<title>Keyboard &amp; Mouse Settings</title>").as_deref(), Some("Keyboard & Mouse Settings"));
        assert_eq!(decode_html_entities("Tom&#39;s &#x2019;mod&#8217; &unknown; & done"), "Tom's \u{2019}mod\u{2019} &unknown; & done");
    }

    #[test]
    fn runtime_credit_names_what_starts() {
        use crate::runtime::ManagedRuntime;
        assert_eq!(runtime_credit_label(None, &[], Some(ManagedRuntime::ReVictory)), format!("Auto · {}", ManagedRuntime::ReVictory.display_name()));
        assert_eq!(runtime_credit_label(Some("darner"), &[], Some(ManagedRuntime::ReVictory)), ManagedRuntime::Darner.display_name());
        let custom = vec![viper_patch::update::RuntimeEntry {
            id: "custom-1".into(),
            name: "My LARP".into(),
            kind: viper_patch::update::RuntimeKind::Custom { command: "larp.exe".into() },
        }];
        assert_eq!(runtime_credit_label(Some("custom-1"), &custom, None), "My LARP");
        assert_eq!(runtime_credit_label(None, &[], None), "Auto");
    }

    #[test]
    fn problem_window_keeps_the_game_folder_mods_and_settings() {
        // The launcher window closes when the game's window shows; a problem after that opens a
        // second window, which used to start blank ("Select game exe", no mods, no key bindings).
        let dir = std::env::temp_dir().join(format!("viper-keep-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("mods"));
        let (tx1, _rx1) = channel();
        let mut old = Shared::blank(vec![("Find".into(), State::Done)], None, dir.join("a.log"), tx1);
        old.game_dir = Some(dir.clone());
        old.mods_dir = Some(dir.join("mods"));
        old.program_dir = Some(dir.clone());
        old.beta_enabled = true;
        old.selected_runtime = Some("victory".into());
        old.custom_launch_args = "--fps 60".into();
        old.game_pid = 1234;
        old.failed = true;
        let (tx2, _rx2) = channel();
        let mut fresh = Shared::blank(Vec::new(), None, dir.join("b.log"), tx2);
        fresh.keep_from(old);
        assert_eq!(fresh.game_dir.as_deref(), Some(dir.as_path()));
        assert_eq!(fresh.mods_dir, Some(dir.join("mods")));
        assert_eq!(fresh.program_dir.as_deref(), Some(dir.as_path()));
        assert!(fresh.beta_enabled);
        assert_eq!(fresh.selected_runtime.as_deref(), Some("victory"));
        assert_eq!(fresh.custom_launch_args, "--fps 60");
        // Per-window parts stay the new window's own.
        assert!(fresh.steps.is_empty());
        assert_eq!(fresh.game_pid, 0);
        assert!(!fresh.failed);
        assert_eq!(fresh.log, dir.join("b.log"));
        assert!(fresh.closed.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    fn tmp_game(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("viper-supersede-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(viper_patch::mods::dir(&dir)).unwrap();
        dir
    }

    fn catalog_mod(id: &str, name: &str, file: &str, superseded_by: Option<&str>) -> UiStoreMod {
        let mut v = serde_json::json!({
            "id": id, "name": name, "version": "1.0.0", "author": {"name": "t"},
            "description": "", "file": file, "size": 0,
        });
        if let Some(s) = superseded_by {
            v["supersededBy"] = serde_json::json!(s);
        }
        serde_json::from_value(v).unwrap()
    }

    fn pair() -> (UiStoreMod, UiStoreMod) {
        (
            catalog_mod("character-swap", "Character Swap", "viper_character_swap.dll", Some("model-replacement")),
            catalog_mod("model-replacement", "Model Replacement", "viper_model_replacement.dll", None),
        )
    }

    /// Stands in for the download: writes the new DLL and its marketplace record.
    fn fake_install(game: &Path, m: &UiStoreMod, assets: &[&str]) -> Result<String, String> {
        let mods = viper_patch::mods::dir(game);
        std::fs::write(mods.join(&m.file), b"new").unwrap();
        let mut st = MarketplaceState::load(&mods);
        st.installed.insert(
            m.id.clone(),
            MarketplaceRecord {
                file: m.file.clone(),
                name: m.name.clone(),
                version: m.version.clone(),
                assets: assets.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
        );
        st.save(&mods);
        Ok(String::new())
    }

    fn record_old(mods: &Path, old: &UiStoreMod, assets: &[&str]) {
        let mut st = MarketplaceState::load(mods);
        st.installed.insert(
            old.id.clone(),
            MarketplaceRecord {
                file: old.file.clone(),
                name: old.name.clone(),
                version: "0.2.11".into(),
                assets: assets.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
        );
        st.save(mods);
    }

    #[test]
    fn catalog_field_is_optional_and_unknown_fields_are_ignored() {
        let m: UiStoreMod = serde_json::from_value(serde_json::json!({
            "id": "a", "name": "A", "version": "1", "author": {"name": "x"}, "description": "",
            "file": "a.dll", "size": 1, "someFutureField": [1, 2, 3],
        }))
        .unwrap();
        assert!(m.superseded_by.is_none());
        let (old, new) = pair();
        let catalog = vec![old.clone(), new];
        assert_eq!(catalog_successor(&catalog, &old).map(|m| m.id.as_str()), Some("model-replacement"));
        // A successor missing from the catalog, or pointing at itself, is no successor.
        let lone = vec![old.clone()];
        assert!(catalog_successor(&lone, &old).is_none());
        let selfish = catalog_mod("x", "X", "x.dll", Some("x"));
        assert!(catalog_successor(std::slice::from_ref(&selfish), &selfish).is_none());
    }

    #[test]
    fn migrates_config_enabled_state_and_removes_old_files() {
        let game = tmp_game("enabled");
        let mods = viper_patch::mods::dir(&game);
        let (old, new) = pair();
        std::fs::write(mods.join("viper_character_swap.dll"), b"old").unwrap();
        std::fs::write(mods.join("viper_character_swap.ui.html"), b"<html>").unwrap();
        std::fs::write(mods.join("viper_character_swap.toml"), "[keys]\nmenu = \"F6\"\n[mod]\nto = \"lucia\"\n").unwrap();
        std::fs::create_dir_all(mods.join("viper-character-swap")).unwrap();
        std::fs::write(mods.join("viper-character-swap/settings.toml"), "[mod]\nenabled = true\n").unwrap();
        std::fs::create_dir_all(mods.join("models")).unwrap();
        std::fs::write(mods.join("models/only_old.glb"), b"x").unwrap();
        std::fs::write(mods.join("models/shared.glb"), b"x").unwrap();
        record_old(&mods, &old, &["models/only_old.glb", "models/shared.glb"]);

        let msg = migrate_superseded(&game, &old, &new, || fake_install(&game, &new, &["models/shared.glb"])).unwrap();
        assert!(msg.contains("Model Replacement"), "{msg}");

        assert!(mods.join("viper_model_replacement.dll").is_file());
        assert_eq!(
            std::fs::read_to_string(mods.join("viper_model_replacement.toml")).unwrap(),
            "[keys]\nmenu = \"F6\"\n[mod]\nto = \"lucia\"\n"
        );
        assert_eq!(
            std::fs::read_to_string(mods.join("viper-model-replacement/settings.toml")).unwrap(),
            "[mod]\nenabled = true\n"
        );
        assert!(!mods.join("viper_character_swap.dll").exists());
        assert!(!mods.join("viper_character_swap.ui.html").exists());
        assert!(!mods.join("models/only_old.glb").exists());
        assert!(mods.join("models/shared.glb").exists(), "an asset the new mod uses stays");
        let st = MarketplaceState::load(&mods);
        assert!(!st.installed.contains_key("character-swap"));
        assert!(st.installed.contains_key("model-replacement"));
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn keeps_disabled_state_and_existing_new_config() {
        let game = tmp_game("disabled");
        let mods = viper_patch::mods::dir(&game);
        let (old, new) = pair();
        std::fs::write(mods.join("viper_character_swap.dll.disabled"), b"old").unwrap();
        std::fs::write(mods.join("viper_character_swap.toml"), "[mod]\nto = \"old\"\n").unwrap();
        std::fs::write(mods.join("viper_model_replacement.toml"), "[mod]\nto = \"mine\"\n").unwrap();
        record_old(&mods, &old, &[]);

        migrate_superseded(&game, &old, &new, || fake_install(&game, &new, &[])).unwrap();

        assert!(!mods.join("viper_model_replacement.dll").exists());
        assert!(mods.join("viper_model_replacement.dll.disabled").is_file());
        assert!(!mods.join("viper_character_swap.dll.disabled").exists());
        assert_eq!(
            std::fs::read_to_string(mods.join("viper_model_replacement.toml")).unwrap(),
            "[mod]\nto = \"mine\"\n",
            "an existing config of the new mod is never overwritten"
        );
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn both_installed_only_removes_the_old_one() {
        let game = tmp_game("both");
        let mods = viper_patch::mods::dir(&game);
        let (old, new) = pair();
        std::fs::write(mods.join("viper_character_swap.dll"), b"old").unwrap();
        std::fs::write(mods.join("viper_character_swap.toml"), "[mod]\nto = \"old\"\n").unwrap();
        std::fs::write(mods.join("viper_model_replacement.dll.disabled"), b"new").unwrap();
        record_old(&mods, &old, &[]);

        let mut installed = false;
        migrate_superseded(&game, &old, &new, || {
            installed = true;
            Ok(String::new())
        })
        .unwrap();

        assert!(!installed, "nothing is downloaded when the successor is already there");
        assert!(!mods.join("viper_character_swap.dll").exists());
        assert!(mods.join("viper_model_replacement.dll.disabled").is_file(), "its state is left alone");
        assert!(!mods.join("viper_model_replacement.toml").exists(), "no config copied");
        assert!(!MarketplaceState::load(&mods).installed.contains_key("character-swap"));
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn failed_install_keeps_the_old_mod() {
        let game = tmp_game("fail");
        let mods = viper_patch::mods::dir(&game);
        let (old, new) = pair();
        std::fs::write(mods.join("viper_character_swap.dll"), b"old").unwrap();
        record_old(&mods, &old, &[]);

        assert!(migrate_superseded(&game, &old, &new, || Err("offline".into())).is_err());
        assert!(mods.join("viper_character_swap.dll").is_file());
        assert!(MarketplaceState::load(&mods).installed.contains_key("character-swap"));
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn installed_list_shows_the_replacement_as_an_update() {
        let game = tmp_game("scan");
        let mods = viper_patch::mods::dir(&game);
        let (old, new) = pair();
        std::fs::write(mods.join("viper_character_swap.dll"), b"old").unwrap();
        let list = scan_installed_mods(&game, &[old, new]);
        let m = list.iter().find(|m| m.file == "viper_character_swap.dll").unwrap();
        assert!(m.has_update);
        assert_eq!(m.replaced_by.as_ref().map(|r| r.id.as_str()), Some("model-replacement"));
        assert_eq!(m.latest_version.as_deref(), Some("1.0.0"));
        let _ = std::fs::remove_dir_all(&game);
    }

    fn listed_mod(id: &str, file: &str, version: &str, dll: &[u8]) -> UiStoreMod {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": "Collectibles Highlighter", "version": version, "author": {"name": "t"},
            "description": "", "file": file, "size": dll.len(), "url": "https://example.invalid/x.dll",
            "sha256": viper_patch::signed::sha256_hex(dll),
        }))
        .unwrap()
    }

    /// The reported folder: the store mod on (an older build) and a second, disabled copy.
    fn two_copies(name: &str) -> (PathBuf, PathBuf, UiStoreMod) {
        let game = tmp_game(name);
        let mods = viper_patch::mods::dir(&game);
        std::fs::write(mods.join("viper_collectibles_highlighter.dll"), b"0.2.4 build").unwrap();
        std::fs::write(mods.join("viper_collectibles_highlighter.dll.disabled"), b"0.2.3 build").unwrap();
        let mut st = MarketplaceState::load(&mods);
        st.installed.insert(
            "collectibles-highlighter".into(),
            MarketplaceRecord {
                file: "viper_collectibles_highlighter.dll".into(),
                name: "Collectibles Highlighter".into(),
                version: "0.2.4".into(),
                sha256: viper_patch::signed::sha256_hex(b"0.2.4 build"),
                ..Default::default()
            },
        );
        st.save(&mods);
        let m = listed_mod("collectibles-highlighter", "viper_collectibles_highlighter.dll", "0.2.5", b"0.2.5 build");
        (game, mods, m)
    }

    fn listing(game: &Path, m: &UiStoreMod) -> Vec<UiInstalledMod> {
        let mut catalog = vec![m.clone()];
        mark_installed(game, &mut catalog);
        scan_installed_mods(game, &catalog)
    }

    #[test]
    fn an_enabled_and_a_disabled_copy_are_listed_once() {
        let (game, _mods, m) = two_copies("dup-list");
        let list = listing(&game, &m);
        assert_eq!(list.len(), 1, "one mod, one row");
        assert!(list[0].enabled, "the enabled copy wins");
        assert!(list[0].has_update);
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn update_clears_the_badge_when_the_store_index_lags_the_catalog() {
        let (game, mods, m) = two_copies("dup-update");
        // The signed index (a mirror) still lists 0.2.4: the store install "succeeds" without
        // changing anything, as it did for the player. The catalog build must follow.
        let mut marketplace_ran = false;
        let msg = install_store_mod(
            &m.id,
            Some(&m),
            || Ok("0.2.4".into()),
            || {
                marketplace_ran = true;
                place_mod_file(&mods, &m.file, b"0.2.5 build").map(|_| "Installed".into())
            },
        );
        assert!(marketplace_ran, "{msg}");
        assert!(!mods.join("viper_collectibles_highlighter.dll.disabled").exists(), "the stale copy is removed");
        let list = listing(&game, &m);
        assert_eq!(list.len(), 1);
        assert!(list[0].enabled);
        assert!(!list[0].has_update, "badge clears after the update");
        assert_eq!(list[0].store_version.as_deref(), Some("0.2.5"));
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn an_up_to_date_store_install_does_not_download_twice() {
        let m = listed_mod("x", "viper_x.dll", "1.0.0", b"x");
        let msg = install_store_mod(&m.id, Some(&m), || Ok("1.0.0".into()), || panic!("no second install"));
        assert_eq!(msg, "Installed x");
    }

    #[test]
    fn updating_a_disabled_only_mod_keeps_it_disabled() {
        let game = tmp_game("disabled-update");
        let mods = viper_patch::mods::dir(&game);
        std::fs::write(mods.join("viper_x.dll.disabled"), b"old").unwrap();
        let p = place_mod_file(&mods, "viper_x.dll", b"new").unwrap();
        assert_eq!(p, mods.join("viper_x.dll.disabled"));
        assert!(!mods.join("viper_x.dll").exists());
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&game);
    }

    fn with_beta(m: UiStoreMod, version: &str, dll: &[u8]) -> UiStoreMod {
        UiStoreMod {
            beta: Some(UiBuild {
                version: version.into(),
                url: "https://example.invalid/beta/x.dll".into(),
                sha256: viper_patch::signed::sha256_hex(dll),
                size: dll.len() as u64,
                ..Default::default()
            }),
            ..m
        }
    }

    #[test]
    fn beta_builds_reach_only_players_who_opted_in() {
        let m = with_beta(listed_mod("x", "viper_x.dll", "0.4.16", b"stable"), "0.4.17-beta.1", b"beta");
        let mut prefs = viper_patch::rollback::Prefs::default();
        let mut list = vec![m.clone()];
        apply_channels(&mut list, &prefs);
        assert_eq!((list[0].version.as_str(), list[0].on_beta), ("0.4.16", false));
        prefs.beta.insert("x".into(), true);
        apply_channels(&mut list, &prefs);
        assert_eq!((list[0].version.as_str(), list[0].on_beta), ("0.4.17-beta.1", true));
        assert_eq!(list[0].sha256, viper_patch::signed::sha256_hex(b"beta"));
        assert_eq!(list[0].stable_version(), "0.4.16");
        // Again (a refresh) changes nothing; opting out puts the stable build back.
        apply_channels(&mut list, &prefs);
        assert_eq!(list[0].version, "0.4.17-beta.1");
        prefs.beta.insert("x".into(), false);
        apply_channels(&mut list, &prefs);
        assert_eq!((list[0].version.as_str(), list[0].sha256.clone()), ("0.4.16", viper_patch::signed::sha256_hex(b"stable")));
        // The global default covers mods without their own choice.
        prefs.beta.clear();
        prefs.beta_default = true;
        apply_channels(&mut list, &prefs);
        assert!(list[0].on_beta);
        // A stable release that reached the beta wins: X.Y.Z-beta.N < X.Y.Z.
        let mut list = vec![with_beta(listed_mod("x", "viper_x.dll", "0.4.17", b"stable"), "0.4.17-beta.1", b"beta")];
        apply_channels(&mut list, &prefs);
        assert_eq!((list[0].version.as_str(), list[0].on_beta), ("0.4.17", false));
    }

    #[test]
    fn a_beta_player_who_opts_out_is_not_downgraded() {
        let game = tmp_game("beta-out");
        let mods = viper_patch::mods::dir(&game);
        let m = with_beta(listed_mod("x", "viper_x.dll", "0.4.16", b"stable"), "0.4.17-beta.1", b"beta");
        std::fs::write(mods.join("viper_x.dll"), b"beta").unwrap();
        let mut st = MarketplaceState::default();
        st.installed.insert(
            "x".into(),
            MarketplaceRecord {
                file: "viper_x.dll".into(),
                version: "0.4.17-beta.1".into(),
                sha256: viper_patch::signed::sha256_hex(b"beta"),
                ..Default::default()
            },
        );
        st.save(&mods);
        let mut catalog = vec![m];
        apply_channels(&mut catalog, &viper_patch::rollback::Prefs::default());
        mark_installed(&game, &mut catalog);
        let list = scan_installed_mods(&game, &catalog);
        assert_eq!(list[0].store_version.as_deref(), Some("0.4.17-beta.1"));
        assert!(!list[0].has_update, "0.4.16 is older than the beta it has");
        assert_eq!(list[0].beta_version.as_deref(), Some("0.4.17-beta.1"));
        assert!(!list[0].beta_opt_in);
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn a_rolled_back_mod_is_pinned_and_shows_no_update() {
        let (game, mods, m) = two_copies("rollback-pin");
        std::fs::remove_file(mods.join("viper_collectibles_highlighter.dll.disabled")).unwrap();
        // The update to 0.2.5 keeps 0.2.4.
        let prev = installed_version_label(&game, &m.file);
        assert_eq!(prev, "0.2.4");
        viper_patch::rollback::keep_before_replace(
            &game,
            &m.file,
            &m.sha256,
            viper_patch::rollback::Label { version: &prev, id: &m.id, replaced_by: "" },
            |_| {},
        );
        place_mod_file(&mods, &m.file, b"0.2.5 build").unwrap();
        let mut st = MarketplaceState::load(&mods);
        let rec = st.installed.get_mut(&m.id).unwrap();
        rec.version = "0.2.5".into();
        rec.sha256 = m.sha256.clone();
        st.save(&mods);
        let list = listing(&game, &m);
        assert_eq!(list[0].rollback.iter().map(|b| b.version.as_str()).collect::<Vec<_>>(), ["0.2.4"]);
        assert!(list[0].pinned.is_none());

        let msg = rollback_mod(&game, &m.file, &list[0].rollback[0].sha256, &[m.clone()]).unwrap();
        assert!(msg.contains("v0.2.4"), "{msg}");
        assert_eq!(std::fs::read(mods.join(&m.file)).unwrap(), b"0.2.4 build");
        let list = listing(&game, &m);
        assert_eq!(list[0].store_version.as_deref(), Some("0.2.4"));
        assert_eq!(list[0].pinned.as_deref(), Some("0.2.4"));
        assert!(!list[0].has_update, "pinned: no update badge");
        assert_eq!(list[0].rollback.iter().map(|b| b.version.as_str()).collect::<Vec<_>>(), ["0.2.5"], "and it can go forward again");
        viper_patch::rollback::unpin(&game, &m.file).unwrap();
        assert!(listing(&game, &m)[0].has_update);
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn a_migrated_mod_can_be_put_back_and_its_successor_is_turned_off() {
        let game = tmp_game("rollback-retired");
        let mods = viper_patch::mods::dir(&game);
        let (old, new) = pair();
        std::fs::write(mods.join(&old.file), b"old").unwrap();
        std::fs::write(mods.join(format!("{}.toml", mod_stem(&old.file))), b"[keys]\nswap = \"F6\"\n").unwrap();
        record_old(&mods, &old, &[]);
        migrate_superseded(&game, &old, &new, || fake_install(&game, &new, &[])).unwrap();
        assert!(!mods.join(&old.file).exists());
        let catalog = vec![old.clone(), new.clone()];
        let list = scan_installed_mods(&game, &catalog);
        let succ = list.iter().find(|m| m.file == new.file).unwrap();
        assert_eq!(succ.retired.len(), 1);
        assert_eq!((succ.retired[0].name.as_str(), succ.retired[0].version.as_str()), ("Character Swap", "0.2.11"));

        let msg = rollback_mod(&game, &old.file, &succ.retired[0].sha256, &catalog).unwrap();
        assert!(msg.contains("turned off"), "{msg}");
        assert_eq!(std::fs::read(mods.join(&old.file)).unwrap(), b"old");
        assert!(mods.join(format!("{}.disabled", new.file)).exists());
        assert!(!mods.join(&new.file).exists());
        // Pinned, so neither the catalog nor the store swaps it again on the next refresh.
        let list = scan_installed_mods(&game, &catalog);
        let back = list.iter().find(|m| m.file == old.file).unwrap();
        assert_eq!(back.pinned.as_deref(), Some("0.2.11"));
        assert!(!back.has_update && back.replaced_by.is_some());
        assert!(MarketplaceState::load(&mods).installed.contains_key(&old.id));
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn remove_mod_assets_cleans_player_drop_companion_binaries() {
        let game = tmp_game("drop-assets-clean");
        let mods = viper_patch::mods::dir(&game);
        let placed = vec![
            "multiplayer/mp-link.exe".to_string(),
            "mp-ui/mp-ui.exe".to_string(),
            "mp-ui/ui/index.html".to_string(),
        ];
        for rel in &placed {
            let p = mods.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"data").unwrap();
        }
        remove_mod_assets(&mods, &placed);
        for rel in &placed {
            assert!(!mods.join(rel).exists(), "{rel} should be removed");
        }
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn installed_version_label_prefers_verified_store_hash_over_legacy_empty_hash_record() {
        let game = tmp_game("version-label-sync");
        let mods = viper_patch::mods::dir(&game);
        let dll = "viper_dive_and_shoot.dll";
        let bytes = b"MZ dive 0.1.12 build";
        let sha = viper_patch::signed::sha256_hex(bytes);
        std::fs::write(mods.join(dll), bytes).unwrap();

        // Simulate an older launcher having written a hashless `0.1.11` record in `.viper-marketplace.json`.
        let mut mp = MarketplaceState::default();
        mp.installed.insert(
            "dive-and-shoot".into(),
            MarketplaceRecord {
                file: dll.into(),
                name: "Dive & Shoot".into(),
                version: "0.1.11".into(),
                sha256: String::new(),
                assets: Vec::new(),
            },
        );
        mp.save(&mods);

        // Signed store updates the mod to `0.1.12` with exact SHA-256.
        viper_patch::store::record_installed(&game, "dive-and-shoot", dll, "0.1.12", &sha).unwrap();
        assert_eq!(installed_version_label(&game, dll), "0.1.12");

        // Syncing marketplace record from store updates `.viper-marketplace.json` too.
        sync_marketplace_from_store(&game, "dive-and-shoot", Some("Dive & Shoot"));
        let synced = MarketplaceState::load(&mods);
        let rec = synced.installed.get("dive-and-shoot").unwrap();
        assert_eq!(rec.version, "0.1.12");
        assert_eq!(rec.sha256, sha);

        // Forgetting removes both records cleanly.
        forget_marketplace_record(&game, "dive-and-shoot", Some(dll));
        viper_patch::store::forget_installed(&game, "dive-and-shoot", dll).unwrap();
        assert!(!MarketplaceState::load(&mods).installed.contains_key("dive-and-shoot"));
        assert!(!viper_patch::store::State::load(&game).unwrap().installed.contains_key("dive-and-shoot"));

        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn external_mod_deserializes_and_is_never_marked_installed_and_open_url_validates() {
        let raw = r#"{
            "id": "ext-demo",
            "name": "External Demo",
            "version": "1.0.0",
            "author": { "name": "Dev" },
            "description": "Hosted externally.",
            "file": "",
            "url": "",
            "sha256": "",
            "size": 0,
            "abi": 0,
            "framework": "external",
            "externalUrl": "https://github.com/dev/ext-demo/releases",
            "source": "https://github.com/dev/ext-demo/releases"
        }"#;
        let m: UiStoreMod = serde_json::from_str(raw).expect("external UiStoreMod must deserialize");
        assert!(m.is_external());
        assert_eq!(m.external_url.as_deref(), Some("https://github.com/dev/ext-demo/releases"));

        let game = tmp_game("ext-mod-mark");
        let mut mods = vec![m];
        mark_installed(&game, &mut mods);
        assert_eq!(mods[0].installed, None);
        let _ = std::fs::remove_dir_all(&game);

        assert!(is_safe_open_url("https://github.com/dev/ext-demo/releases"));
        assert!(is_safe_open_url("http://dev.example.org/mod"));
        assert!(!is_safe_open_url("javascript:alert(1)"));
        assert!(!is_safe_open_url("file:///C:/Windows/cmd.exe"));
        assert!(!is_safe_open_url("https://example.com/a b"));
        assert!(!is_safe_open_url("https://example.com/\"bad\""));
    }
}

#[cfg(test)]
mod ui_page_tests {
    use super::*;

    #[test]
    fn the_page_is_served_whole_whatever_its_size() {
        let r = ui_page_response();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["Content-Type"], "text/html; charset=utf-8");
        assert_eq!(r.body().len(), UI_HTML.len());
        // The bundle is bigger than an inline page may be; it loads through the protocol instead.
        assert!(UI_URL.starts_with("viper://"));
        let _ = NAVIGATE_TO_STRING_LIMIT;
    }
}
