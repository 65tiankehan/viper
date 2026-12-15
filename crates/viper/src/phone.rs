//! 3D in-hand phone apps powered by live web / freeform surfaces (`viper-surface`).
//!
//! Any VIper mod can render an interactive HTML5/CSS3/JS webpage — or attach any external
//! surface producer (CEF, Servo, Android emulator, Python/Rust app) — directly onto GTA VI's
//! 3D in-hand phone screen (`512×1024`, `DXGI_FORMAT_R8G8B8A8_UNORM_SRGB`).
//!
//! ```ignore
//! use viper::phone::{PhoneApp, PhoneAppInfo, PhoneSession, PhoneSource};
//! use viper::{Game, Mod, Result};
//!
//! struct MyPhoneApp;
//! impl PhoneApp for MyPhoneApp {
//!     fn info(&self) -> PhoneAppInfo {
//!         PhoneAppInfo::new("my_app", "My Phone App")
//!     }
//!     fn source(&self) -> PhoneSource {
//!         PhoneSource::InlineHtml(include_str!("phone_ui.html"))
//!     }
//!     fn on_open(&mut self, _g: &Game<'_>, phone: &mut PhoneSession) -> Result<()> {
//!         phone.send_json(r#"{"type":"hello"}"#);
//!         Ok(())
//!     }
//!     fn on_message(&mut self, g: &Game<'_>, _phone: &mut PhoneSession, msg: &str) -> Result<()> {
//!         g.notify(msg)
//!     }
//! }
//! ```

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;

use viper_rt::keys::{Key, KeyPresses, KeyState};
use viper_rt::pad::{self, PadButton, PadPresses, PadState};
use viper_rt::surface::proto::{kind as ev_kind, nav, InputEvent, MAX_MESSAGE};
use viper_rt::surface::{self, SurfaceStats, DEFAULT_SHM_FILE, PHONE_NATIVE_H, PHONE_NATIVE_W};
use viper_rt::sys::{self, WidePath};

use crate::{Game, Result};

/// Metadata describing a mod's 3D phone app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneAppInfo {
    /// Stable lowercase identifier (`a-z`, `0-9`, `_`, `-`), e.g. `"crime_syndicate"`.
    pub id: String,
    /// Display title shown in notifications and the launcher manifest.
    pub title: String,
    /// Optional preferred surface producer id (e.g. `"cef"`, `"servo"`, `"android-emulator"`).
    /// When `None`, the launcher's default web producer (`cef`, falling back to `servo`) is used.
    pub producer: Option<String>,
    /// Desired surface width in pixels (defaults to native phone RT width `512`).
    pub width: u32,
    /// Desired surface height in pixels (defaults to native phone RT height `1024`).
    pub height: u32,
}

impl PhoneAppInfo {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            producer: None,
            width: PHONE_NATIVE_W,
            height: PHONE_NATIVE_H,
        }
    }

    pub fn producer(mut self, producer: impl Into<String>) -> Self {
        self.producer = Some(producer.into());
        self
    }

    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.width = width.clamp(64, surface::SHM_MAX_W);
        self.height = height.clamp(64, surface::SHM_MAX_H);
        self
    }
}

/// Content source rendered onto the 3D phone screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneSource {
    /// Self-contained HTML/CSS/JS document written by VIper to `<game>/surfaces/apps/<id>/index.html`
    /// and served by the browser host at `viper://app/index.html`.
    InlineHtml(&'static str),
    /// Relative folder under `<game>/` containing `index.html` and static assets.
    AppDir(String),
    /// External URL (e.g. `http://127.0.0.1:8080/`) or custom freeform producer (`surface.toml`).
    Url(String),
    /// External freeform producer that writes directly into `<game>/phone_surface.shm`
    /// (e.g. an Android emulator bridge, Python/Rust app, or custom `surface.toml` producer).
    ExternalProducer { producer_id: String },
}

/// Active session handle passed to [`PhoneApp`] callbacks to communicate with the webpage/producer.
pub struct PhoneSession {
    toggle_requested: Option<bool>,
    capture_back_requested: Option<bool>,
}

impl PhoneSession {
    pub(crate) fn new() -> Self {
        Self {
            toggle_requested: None,
            capture_back_requested: None,
        }
    }

    /// Sends a UTF-8 JSON string to the webpage (`window.viper.onmessage`).
    pub fn send_json(&mut self, json: &str) -> bool {
        surface::send_message(json.as_bytes())
    }

    /// Pushes a raw [`InputEvent`] (navigation, click, scroll, key, text) into the surface.
    pub fn push_input(&mut self, ev: InputEvent) -> bool {
        surface::push_input(ev)
    }

    /// Switches between this web phone app (`true`) and the stock GTA VI phone (`false`).
    pub fn set_active(&mut self, active: bool) {
        self.toggle_requested = Some(active);
    }

    /// When `true` (inside a phone subpage), pressing `B`/`Circle`/`Backspace`/`Esc` emits
    /// `nav::BACK` to the webpage instead of closing the 3D phone. Set `false` on the Homescreen
    /// so `B`/`Circle` puts the 3D phone away natively.
    pub fn set_capture_back(&mut self, capture: bool) {
        self.capture_back_requested = Some(capture);
    }

    /// Returns `true` when an external surface producer (CEF, Servo, emulator, etc.) is connected.
    pub fn producer_connected(&self) -> bool {
        surface::producer_alive()
    }

    /// Returns live surface diagnostics (frames uploaded, blits, SHM sequence).
    pub fn stats(&self) -> SurfaceStats {
        surface::stats()
    }
}

/// Implemented by mods that render an interactive UI on GTA VI's 3D in-hand phone.
pub trait PhoneApp {
    /// Static metadata for this phone app.
    fn info(&self) -> PhoneAppInfo;

    /// Where the phone webpage or freeform producer comes from.
    fn source(&self) -> PhoneSource;

    /// Called whenever the 3D phone opens with this app active (or when toggling from stock phone).
    fn on_open(&mut self, g: &Game<'_>, phone: &mut PhoneSession) -> Result<()>;

    /// Called when the webpage calls `window.viper.send(msg)` (or a freeform producer sends a message).
    fn on_message(&mut self, g: &Game<'_>, phone: &mut PhoneSession, msg: &str) -> Result<()>;

    /// Called periodically while the 3D phone is open with this app active.
    fn on_tick(&mut self, _g: &Game<'_>, _phone: &mut PhoneSession) -> Result<()> {
        Ok(())
    }

    /// Called when the player closes the 3D phone or switches back to the stock phone.
    fn on_close(&mut self, _g: &Game<'_>) -> Result<()> {
        Ok(())
    }
}

/// Bus event emitted to switch active 3D phone focus between cooperating `PhoneApp` mods
/// (arg 0: target `PhoneAppInfo::id`, e.g. `"viper_phone_os"` or `"crime_syndicate"`).
pub const PHONE_FOCUS_EVENT: &str = "viper.phone.focus";

/// Writes `<game>/surfaces/active_phone.toml` directly so a launcher/OS mod can switch the live
/// 3D phone surface host to any installed web app folder under `<game>/surfaces/apps/<id>`.
pub fn write_active_app_manifest(
    id: &str,
    title: &str,
    app_dir: &str,
    producer: &str,
    width: u32,
    height: u32,
) {
    let dir = sys::exe_dir();
    let surfaces_dir = WidePath::join(&[&dir], "surfaces");
    if !sys::is_dir(&surfaces_dir) {
        let _ = sys::create_dir(&surfaces_dir);
    }
    let mut toml = String::new();
    toml.push_str("# Managed by VIper phone surface runtime. Read by viper-play to launch the surface host.\n");
    toml.push_str(&format!("id = \"{}\"\n", escape_toml(id)));
    toml.push_str(&format!("title = \"{}\"\n", escape_toml(title)));
    toml.push_str(&format!("producer = \"{}\"\n", escape_toml(producer)));
    toml.push_str(&format!("region = \"{}\"\n", DEFAULT_SHM_FILE));
    toml.push_str(&format!("width = {}\n", width.clamp(64, surface::SHM_MAX_W)));
    toml.push_str(&format!("height = {}\n", height.clamp(64, surface::SHM_MAX_H)));
    if !app_dir.is_empty() {
        toml.push_str(&format!("app_dir = \"{}\"\n", escape_toml(app_dir)));
    }
    let manifest_path = WidePath::join(&[&dir], "surfaces\\active_phone.toml");
    let _ = sys::write_file_atomic(&manifest_path, toml.as_bytes());
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Formats the `active_phone.toml` manifest (with an automatic content-hash comment for inline
/// HTML so `SurfaceSupervisor` always reloads CEF when a mod ships updated HTML).
fn format_manifest_toml(
    info: &PhoneAppInfo,
    producer_id: &str,
    app_dir_rel: Option<&str>,
    url: Option<&str>,
    content_hash: Option<u64>,
) -> String {
    let mut toml = String::new();
    toml.push_str("# Managed by VIper phone surface runtime. Read by viper-play to launch the surface host.\n");
    if let Some(h) = content_hash {
        toml.push_str(&format!("# content_hash = \"{h:016x}\"\n"));
    }
    toml.push_str(&format!("id = \"{}\"\n", escape_toml(&info.id)));
    toml.push_str(&format!("title = \"{}\"\n", escape_toml(&info.title)));
    toml.push_str(&format!("producer = \"{}\"\n", escape_toml(producer_id)));
    toml.push_str(&format!("region = \"{}\"\n", DEFAULT_SHM_FILE));
    toml.push_str(&format!("width = {}\n", info.width));
    toml.push_str(&format!("height = {}\n", info.height));
    if let Some(d) = app_dir_rel {
        toml.push_str(&format!("app_dir = \"{}\"\n", escape_toml(d)));
    }
    if let Some(u) = url {
        toml.push_str(&format!("url = \"{}\"\n", escape_toml(u)));
    }
    toml
}

/// Writes `<game>/surfaces/apps/<id>/index.html` (for `InlineHtml`), `<game>/surfaces/apps/<id>/app.toml`
/// (for multi-app discovery by `VIper Phone OS`), and `<game>/surfaces/active_phone.toml`.
fn materialize_manifest(info: &PhoneAppInfo, source: &PhoneSource) {
    let dir = sys::exe_dir();
    let surfaces_dir = WidePath::join(&[&dir], "surfaces");
    if !sys::is_dir(&surfaces_dir) {
        let _ = sys::create_dir(&surfaces_dir);
    }
    let apps_dir = WidePath::join(&[&dir], "surfaces\\apps");
    if !sys::is_dir(&apps_dir) {
        let _ = sys::create_dir(&apps_dir);
    }

    let mut app_dir_rel: Option<String> = None;
    let mut url: Option<String> = None;
    let mut content_hash: Option<u64> = None;
    let mut html_ok: Option<bool> = None;
    let mut html_len: usize = 0;
    let mut producer_id = info.producer.clone().unwrap_or_else(|| String::from("cef"));

    match source {
        PhoneSource::InlineHtml(html) => {
            let rel = format!("surfaces\\apps\\{}", info.id);
            let app_path = WidePath::join(&[&dir], &rel);
            if !sys::is_dir(&app_path) {
                let _ = sys::create_dir(&app_path);
            }
            let index_path = WidePath::join(&[&dir], &format!("{rel}\\index.html"));
            html_ok = Some(sys::write_file_atomic(&index_path, html.as_bytes()));
            html_len = html.len();
            let h = fnv1a_64(html.as_bytes());
            app_dir_rel = Some(format!("surfaces/apps/{}", info.id));
            // Embed the content hash directly in the `viper://app/` query string too so BOTH
            // parsed-field manifest watchers and Chromium's URL loader treat every mod HTML
            // update as a fresh page (never serving cached HTML across updates).
            url = Some(format!("viper://app/index.html?v={h:016x}"));
            content_hash = Some(h);
        }
        PhoneSource::AppDir(rel) => {
            app_dir_rel = Some(rel.clone());
        }
        PhoneSource::Url(u) => {
            url = Some(u.clone());
        }
        PhoneSource::ExternalProducer { producer_id: pid } => {
            producer_id = pid.clone();
        }
    }

    let toml = format_manifest_toml(
        info,
        &producer_id,
        app_dir_rel.as_deref(),
        url.as_deref(),
        content_hash,
    );

    // Write per-app discovery metadata so VIper Phone OS can list installed web phone apps.
    let app_meta_dir = WidePath::join(&[&dir], &format!("surfaces\\apps\\{}", info.id));
    if !sys::is_dir(&app_meta_dir) {
        let _ = sys::create_dir(&app_meta_dir);
    }
    let app_meta_path = WidePath::join(&[&dir], &format!("surfaces\\apps\\{}\\app.toml", info.id));
    let _ = sys::write_file_atomic(&app_meta_path, toml.as_bytes());

    let manifest_path = WidePath::join(&[&dir], "surfaces\\active_phone.toml");
    let toml_ok = sys::write_file_atomic(&manifest_path, toml.as_bytes());
    if viper_rt::link::is_linked() {
        let dir_tail = short_dir_tail(&dir);
        match (html_ok, content_hash) {
            (Some(hok), Some(h)) => {
                crate::log!(
                    "viper::phone: materialized {} ({html_len} bytes, hash={h:016x}, html_ok={hok}, toml_ok={toml_ok}, dir={dir_tail})",
                    info.id
                );
            }
            _ => {
                crate::log!(
                    "viper::phone: materialized {} (toml_ok={toml_ok}, dir={dir_tail})",
                    info.id
                );
            }
        }
    }
}

/// Returns only the last 2 folder names of a wide path (e.g. `.../GTA6/bin`) for safe logging.
fn short_dir_tail(wide: &[u16]) -> String {
    let full = String::from_utf16_lossy(wide);
    let mut parts: alloc::vec::Vec<&str> = full
        .split(['\\', '/'])
        .filter(|s| !s.is_empty() && !s.ends_with(':'))
        .collect();
    if parts.len() > 2 {
        let keep = parts.len() - 2;
        parts.drain(0..keep);
        format!(".../{}", parts.join("/"))
    } else if parts.is_empty() {
        String::from(".")
    } else {
        parts.join("/")
    }
}

fn escape_toml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// Escapes a string for embedding inside a JSON string literal (`"..."`).
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = core::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Extracts a simple `"key":"value"` string field from a flat JSON object (no external parser needed
/// in `no_std`). Handles `\"` and `\\` escapes.
pub fn json_get_str(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let val = rest[colon + 1..].trim_start();
    if !val.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = val[1..].chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

/// Extracts a signed integer `"key":123` field from a flat JSON object.
pub fn json_get_i64(json: &str, key: &str) -> Option<i64> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let val = rest[colon + 1..].trim_start();
    let end = val
        .find(|c: char| !c.is_ascii_digit() && c != '-')
        .unwrap_or(val.len());
    val[..end].parse::<i64>().ok()
}

/// Short release debounce (ms) for 3D phone navigation so rapid 30–60 ms Up/Down double-taps
/// never get eaten while still filtering single-frame contact bounce.
pub(crate) const PHONE_RELEASE_DEBOUNCE_MS: u64 = 15;

/// How [`PhoneRuntime`] wants the game's controls suppressed for the current tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhoneBlockMode {
    /// Do not block game controls (phone closed, yielded, or player is pressing B on Homescreen).
    None,
    /// Block stock phone nav & conflicting actions while keeping Circle/B cancel native so the
    /// player can close the 3D phone on the first tap from the Homescreen.
    KeepCancel,
    /// Block ALL controls including Circle/B cancel while inside a phone subpage (or briefly while
    /// releasing B after backing out to Homescreen) so `B`/`Circle` returns to Homescreen instead
    /// of putting the 3D phone away.
    BlockCancelToo,
}

fn nav_code_name(code: i32) -> &'static str {
    match code {
        nav::UP => "UP",
        nav::DOWN => "DOWN",
        nav::LEFT => "LEFT",
        nav::RIGHT => "RIGHT",
        nav::SELECT => "SELECT",
        nav::BACK => "BACK",
        nav::HOME => "HOME",
        nav::TAB_NEXT => "TAB_NEXT",
        nav::TAB_PREV => "TAB_PREV",
        _ => "?",
    }
}

/// Internal runtime driver managed by `crate::runtime::Runtime` when a mod calls `m.phone_app(...)`.
pub(crate) struct PhoneRuntime {
    app: Box<dyn PhoneApp>,
    info: PhoneAppInfo,
    source: PhoneSource,
    started: bool,
    /// When `true`, opening the 3D phone displays this app (default `true`). Players can toggle
    /// between the Web Phone and the stock GTA VI phone anytime with `Tab` / `Y` while holding it.
    web_mode: bool,
    /// Multi-app focus arbitration (`PHONE_FOCUS_EVENT`): `true` when this app owns the shared
    /// SHM input/message rings; `false` when yielded to another `PhoneApp` (e.g. Phone OS <-> app).
    focused: bool,
    /// When `true`, `B`/`Circle`/`Backspace`/`Esc` routes to `nav::BACK` instead of closing the phone.
    capture_back: bool,
    was_active: bool,
    /// Deferred mode-switch toast queued on the 30 Hz fast path and shown on the home thread.
    pending_mode_notify: Option<bool>,
    closing_until: u64,
    /// Keeps cancel blocked briefly after a subpage `nav::BACK` press so releasing `B` never closes the phone.
    back_block_until: u64,
    suppress_veh_exit_until: u64,
    last_heartbeat_ms: u64,
    last_tick_ms: u64,
    keys: KeyPresses,
    pad: PadPresses,
    arbiter: crate::pad_menu::Arbiter,
    chord_filter: crate::pad_menu::ChordFilter,
    diag_conflict_logs: u8,
    nav_trace_logs: u8,
}

impl PhoneRuntime {
    pub(crate) fn new(app: Box<dyn PhoneApp>) -> Self {
        let info = app.info();
        let source = app.source();
        Self {
            app,
            info,
            source,
            started: false,
            web_mode: true,
            focused: true,
            capture_back: false,
            was_active: false,
            pending_mode_notify: None,
            closing_until: 0,
            back_block_until: 0,
            suppress_veh_exit_until: 0,
            last_heartbeat_ms: 0,
            last_tick_ms: 0,
            keys: KeyPresses::new().with_release_debounce(PHONE_RELEASE_DEBOUNCE_MS),
            pad: PadPresses::new().with_release_debounce(PHONE_RELEASE_DEBOUNCE_MS),
            arbiter: Default::default(),
            chord_filter: Default::default(),
            diag_conflict_logs: 0,
            nav_trace_logs: 0,
        }
    }

    pub(crate) fn info(&self) -> &PhoneAppInfo {
        &self.info
    }

    /// Updates multi-app focus when [`PHONE_FOCUS_EVENT`] arrives on the VIper bus.
    pub(crate) fn on_focus_event(&mut self, target_id: &str) {
        let now_focused = target_id.is_empty() || target_id == self.info.id;
        if now_focused != self.focused {
            self.focused = now_focused;
            if now_focused && self.started {
                // Flush stale incoming messages from the previous app and re-write our manifest so
                // SurfaceSupervisor restores our UI cleanly.
                let _ = surface::flush_incoming();
                materialize_manifest(&self.info, &self.source);
            }
        }
    }

    pub(crate) fn toggle_web_mode(&mut self, g: &Game<'_>) {
        self.web_mode = !self.web_mode;
        surface::set_override_active(self.web_mode && surface::producer_alive());
        let label = if self.web_mode {
            format!("Phone: {}", self.info.title)
        } else {
            String::from("Phone: Stock UI")
        };
        let _ = g.notify(&label);
    }

    /// Keeps key/pad state synced without firing navigation events (e.g. while a mod menu has focus).
    pub(crate) fn sync_inputs(&mut self, table: &dyn KeyState, sources: &crate::pad_menu::Sources, now: u64) {
        self.keys.sync(table);
        self.arbiter.sync(sources);
        let all = self.chord_filter.apply(sources.pad(), crate::pad_menu::active_chord());
        let picked = self.chord_filter.hide(self.arbiter.pick(sources, now));
        let mut combined = all;
        combined.buttons |= picked.buttons;
        // Left stick walks/steers while holding the 3D phone; only digital D-Pad navigates the phone.
        combined.left_stick_x = 0;
        combined.left_stick_y = 0;
        self.pad.sync(&combined);
    }

    /// High-frequency (~30 Hz, pre-`gate.admit`) phone navigation poller.
    ///
    /// Runs on every hook tick across worker threads (synchronized by `BUSY` in `runtime.rs`)
    /// without needing `Game` or waiting for the slower home thread (`125–500 ms` gaps):
    /// * Keeps `OVERRIDE_ACTIVE` decoupled from `phone_rendering` (`web_mode && producer_up`) so
    ///   the very first rendered phone frame and frames right after a render hitch blit the web UI
    ///   with zero stock-phone flash.
    /// * Uses [`crate::pad_menu::Arbiter`] + [`crate::pad_menu::ChordFilter`] so only one pad
    ///   source drives the phone at a time, chord buttons (`View + DPadDown`) never steer the
    ///   phone, and keyboard + pad presses are deduplicated per canonical `nav::*` direction.
    pub(crate) fn poll_nav_fast(
        &mut self,
        table: &dyn KeyState,
        sources: &crate::pad_menu::Sources,
        now: u64,
    ) {
        if !self.started || !self.focused {
            return;
        }

        let phone_rendering = surface::is_phone_rendering(now);
        let producer_up = surface::producer_alive();

        // Keep glass override armed whenever web mode + producer are ready: `maybe_blit_phone_rt`
        // only runs inside the 3D phone RT hook, so frame 1 on open blits immediately with no flash.
        surface::set_override_active(self.web_mode && producer_up);

        if !phone_rendering {
            self.sync_inputs(table, sources, now);
            return;
        }

        // Arbitrate single pad source (Device / GameInput / XInput+Bus) and filter out active
        // mod-menu chord buttons so opening a mod menu never leaks D-pad presses into the phone.
        let _ = self.chord_filter.apply(sources.pad(), crate::pad_menu::active_chord());
        let mut pad_state = self.chord_filter.hide(self.arbiter.pick(sources, now));
        // Left stick stays dedicated to walking/driving while holding the 3D phone (exact GTA V/VI
        // behavior) so walking with the phone up never fires phantom D-Pad nav events.
        pad_state.left_stick_x = 0;
        pad_state.left_stick_y = 0;

        let key_presses = self.keys.poll(table, now);
        let pad_presses = self.pad.poll(&pad_state, now);

        // Allow toggling Web Phone <-> Stock Phone whenever the 3D phone is open (Tab / Y).
        if key_presses.contains(&Key::Tab) || pad_presses.contains(&PadButton::Y) {
            self.web_mode = !self.web_mode;
            self.pending_mode_notify = Some(self.web_mode);
            surface::set_override_active(self.web_mode && producer_up);
        }

        if !(self.web_mode && producer_up) {
            return;
        }

        // Rate-limited diagnostic if an external remapper/driver ever fires Left/Right
        // simultaneously with A/B in the same tick.
        let lr_hit = pad_presses.contains(&PadButton::Left) || pad_presses.contains(&PadButton::Right);
        let ab_hit = pad_presses.contains(&PadButton::A) || pad_presses.contains(&PadButton::B);
        if lr_hit && ab_hit && self.diag_conflict_logs < 8 {
            self.diag_conflict_logs += 1;
            crate::log!(
                "phone nav conflict: simultaneous L/R + A/B ({})",
                sources.describe(viper_rt::pad::gameinput_status())
            );
        }

        // Forward keyboard & gamepad navigation directly into the lock-free SHM InputRing,
        // deduplicating canonical nav directions so one physical press never fires twice.
        let mut emitted_mask = 0u16;
        let capture_back = self.capture_back;
        let mut sent_back = false;
        let mut trace_left = 30u8.saturating_sub(self.nav_trace_logs);
        let mut trace_emitted = 0u8;
        let mut push_nav = |code: i32| {
            if (0..16).contains(&code) {
                let bit = 1u16 << (code as u16);
                if (emitted_mask & bit) != 0 {
                    return;
                }
                emitted_mask |= bit;
            }
            if code == nav::BACK {
                sent_back = true;
            }
            let _ = surface::push_input(InputEvent {
                kind: ev_kind::NAV,
                modifiers: 0,
                a: code,
                b: 0,
                c: 0,
                d: 0,
                time_ms: now,
            });
            if trace_left > 0 && viper_rt::link::is_linked() {
                trace_left -= 1;
                trace_emitted += 1;
                let idx = self.nav_trace_logs + trace_emitted;
                crate::log!(
                    "phone nav[{idx}]: {} (subpage={capture_back}, keys={:?}, pad={:?}, {})",
                    nav_code_name(code),
                    key_presses,
                    pad_presses,
                    sources.describe(viper_rt::pad::gameinput_status())
                );
            }
        };

        for k in &key_presses {
            match k {
                Key::Up | Key::Numpad8 => push_nav(nav::UP),
                Key::Down | Key::Numpad2 => push_nav(nav::DOWN),
                Key::Left | Key::Numpad4 => push_nav(nav::LEFT),
                Key::Right | Key::Numpad6 => push_nav(nav::RIGHT),
                Key::Enter | Key::Numpad5 => push_nav(nav::SELECT),
                Key::Backspace | Key::Escape if capture_back => push_nav(nav::BACK),
                Key::Q => push_nav(nav::TAB_PREV),
                Key::E => push_nav(nav::TAB_NEXT),
                _ => {}
            }
        }
        for b in &pad_presses {
            match b {
                PadButton::Up => push_nav(nav::UP),
                PadButton::Down => push_nav(nav::DOWN),
                PadButton::Left => push_nav(nav::LEFT),
                PadButton::Right => push_nav(nav::RIGHT),
                PadButton::A => push_nav(nav::SELECT),
                PadButton::B if capture_back => push_nav(nav::BACK),
                PadButton::Lb => push_nav(nav::TAB_PREV),
                PadButton::Rb => push_nav(nav::TAB_NEXT),
                _ => {}
            }
        }
        self.nav_trace_logs = self.nav_trace_logs.saturating_add(trace_emitted);
        if sent_back {
            self.back_block_until = now.saturating_add(450);
        }
    }

    /// Returns how the active web phone app wants game controls suppressed on this tick.
    ///
    /// * On the Homescreen (`capture_back == false`): keeps `B`/`Circle`/`Backspace`/`Esc` native
    ///   so the player can close the 3D phone on the first tap (`PhoneBlockMode::KeepCancel`),
    ///   except during the brief `back_block_until` tail right after backing out of a subpage.
    /// * Inside a subpage (`capture_back == true`): blocks cancel too (`PhoneBlockMode::BlockCancelToo`)
    ///   so `B`/`Circle` navigates back to Homescreen without closing the 3D phone.
    pub(crate) fn control_block_mode(
        &mut self,
        table: &dyn KeyState,
        pad_state: &PadState,
        now: u64,
    ) -> PhoneBlockMode {
        if !self.focused {
            return PhoneBlockMode::None;
        }
        let producer_up = surface::producer_alive();
        let phone_rendering = if self.web_mode && producer_up {
            surface::is_phone_rendering(now)
        } else {
            surface::is_phone_rendering_recent(now, surface::PHONE_CONTROL_TIMEOUT_MS)
        };
        if phone_rendering && (pad_state.buttons & pad::BTN_Y) != 0 {
            self.suppress_veh_exit_until = now.saturating_add(650);
        }
        if (phone_rendering || now < self.suppress_veh_exit_until) && viper_rt::link::is_linked() {
            crate::controls::disable_raw(crate::controls::Control::named("INPUT_VEH_EXIT"));
            crate::controls::disable_raw(crate::controls::Control::named("INPUT_ENTER"));
        }
        let web_active = self.was_active || (self.started && producer_up);
        if !web_active || !self.web_mode || !phone_rendering {
            return PhoneBlockMode::None;
        }
        let close_down = table.is_down(Key::Backspace)
            || table.is_down(Key::Escape)
            || (pad_state.buttons & pad::BTN_B) != 0;

        if self.capture_back {
            if close_down {
                self.back_block_until = now.saturating_add(450);
            }
            return PhoneBlockMode::BlockCancelToo;
        }
        if now < self.back_block_until {
            if close_down {
                // Keep extending until the B press that returned from the subpage is let go.
                self.back_block_until = now.saturating_add(200);
            }
            return PhoneBlockMode::BlockCancelToo;
        }
        if close_down {
            self.closing_until = now.saturating_add(500);
            return PhoneBlockMode::None;
        }
        if now < self.closing_until {
            return PhoneBlockMode::None;
        }
        PhoneBlockMode::KeepCancel
    }

    #[cfg(test)]
    pub(crate) fn wants_control_block(
        &mut self,
        table: &dyn KeyState,
        pad_state: &PadState,
        now: u64,
    ) -> bool {
        self.control_block_mode(table, pad_state, now) != PhoneBlockMode::None
    }

    /// Initializes SHM + hooks + manifest on first world tick and drives home-thread app
    /// callbacks (`on_open`, `on_close`, `on_message`, `on_tick`, heartbeat).
    ///
    /// Navigation input is polled separately at ~30 Hz in [`PhoneRuntime::poll_nav_fast`] so rapid
    /// D-Pad/keyboard taps are never delayed by the home-thread gate.
    pub(crate) fn step(&mut self, g: &Game<'_>, table: &dyn KeyState, pad_state: &PadState, now: u64) {
        if !self.started {
            self.started = true;
            if self.focused {
                materialize_manifest(&self.info, &self.source);
            }
            let _ = surface::start(DEFAULT_SHM_FILE, self.info.width, self.info.height);
            self.keys.sync(table);
            self.pad.sync(pad_state);
        }

        if !self.focused {
            if self.was_active {
                self.was_active = false;
                let _ = self.app.on_close(g);
            }
            self.keys.sync(table);
            self.pad.sync(pad_state);
            return;
        }

        if let Some(web_now) = self.pending_mode_notify.take() {
            let msg = if web_now {
                format!("Phone: {} (Tab/Y for Stock)", self.info.title)
            } else {
                format!("Phone: Stock UI (Tab/Y for {})", self.info.title)
            };
            let _ = g.notify(&msg);
        }

        let phone_rendering = surface::is_phone_rendering(now);
        let producer_up = surface::producer_alive();

        if now.saturating_sub(self.last_heartbeat_ms) >= 150 {
            self.last_heartbeat_ms = now;
            let visible = phone_rendering && self.web_mode && producer_up;
            surface::heartbeat(visible, visible, now);
        }

        // Decoupled from `phone_rendering`: stays armed while `web_mode && producer_up` so opening
        // the phone or recovering from a shader hitch never flashes the stock phone screen.
        surface::set_override_active(self.web_mode && producer_up);

        let active = phone_rendering && self.web_mode && producer_up;

        // Edge: opened.
        if active && !self.was_active {
            self.was_active = true;
            let mut session = PhoneSession::new();
            if let Err(e) = self.app.on_open(g, &mut session) {
                crate::log!("phone app `{}` on_open failed: {e}", self.info.id);
            }
            if let Some(req) = session.toggle_requested {
                self.web_mode = req;
                surface::set_override_active(self.web_mode && producer_up);
            }
            if let Some(cap) = session.capture_back_requested {
                self.capture_back = cap;
            }
        }

        // Edge: closed.
        if !active && self.was_active {
            self.was_active = false;
            self.capture_back = false;
            if let Err(e) = self.app.on_close(g) {
                crate::log!("phone app `{}` on_close failed: {e}", self.info.id);
            }
            return;
        }

        if !active {
            return;
        }

        // Drain incoming messages sent by the webpage (`window.viper.send`).
        let mut buf = [0u8; MAX_MESSAGE];
        for _ in 0..16 {
            let Some(n) = surface::recv_message(&mut buf) else {
                break;
            };
            if let Ok(text) = core::str::from_utf8(&buf[..n]) {
                let mut session = PhoneSession::new();
                if let Err(e) = self.app.on_message(g, &mut session, text) {
                    crate::log!("phone app `{}` on_message failed: {e}", self.info.id);
                }
                if let Some(req) = session.toggle_requested {
                    self.web_mode = req;
                    surface::set_override_active(self.web_mode && producer_up);
                }
                if let Some(cap) = session.capture_back_requested {
                    self.capture_back = cap;
                }
            }
        }

        // Periodic app tick (~250 ms) for live state sync.
        if now.saturating_sub(self.last_tick_ms) >= 250 {
            self.last_tick_ms = now;
            let mut session = PhoneSession::new();
            if let Err(e) = self.app.on_tick(g, &mut session) {
                crate::log!("phone app `{}` on_tick failed: {e}", self.info.id);
            }
            if let Some(req) = session.toggle_requested {
                self.web_mode = req;
                surface::set_override_active(self.web_mode && producer_up);
            }
            if let Some(cap) = session.capture_back_requested {
                self.capture_back = cap;
            }
        }
    }

    /// Cleanly shuts down the phone app and restores vtable hooks on hot-reload / unload.
    pub(crate) fn unload(&mut self, g: &Game<'_>) {
        if self.was_active {
            self.was_active = false;
            let _ = self.app.on_close(g);
        }
        if self.started {
            self.started = false;
            surface::shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::rc::Rc;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct FakeKeys {
        down: Vec<Key>,
    }

    impl FakeKeys {
        fn new(keys: &[Key]) -> Self {
            Self { down: keys.to_vec() }
        }
    }

    impl KeyState for FakeKeys {
        fn is_down(&self, k: Key) -> bool {
            self.down.contains(&k)
        }
    }

    struct Counters {
        opens: u32,
        closes: u32,
        ticks: u32,
    }

    struct DummyApp {
        counters: Rc<RefCell<Counters>>,
    }

    impl PhoneApp for DummyApp {
        fn info(&self) -> PhoneAppInfo {
            PhoneAppInfo::new("test_phone", "Test Phone")
        }
        fn source(&self) -> PhoneSource {
            PhoneSource::InlineHtml("<html></html>")
        }
        fn on_open(&mut self, _g: &Game<'_>, _phone: &mut PhoneSession) -> Result<()> {
            self.counters.borrow_mut().opens += 1;
            Ok(())
        }
        fn on_message(&mut self, _g: &Game<'_>, _phone: &mut PhoneSession, _msg: &str) -> Result<()> {
            Ok(())
        }
        fn on_tick(&mut self, _g: &Game<'_>, _phone: &mut PhoneSession) -> Result<()> {
            self.counters.borrow_mut().ticks += 1;
            Ok(())
        }
        fn on_close(&mut self, _g: &Game<'_>) -> Result<()> {
            self.counters.borrow_mut().closes += 1;
            Ok(())
        }
    }

    struct TestShm {
        buf: Vec<u8>,
    }

    impl TestShm {
        fn attach_with_live_producer() -> Self {
            let layout = viper_rt::surface::proto::Layout::new(64, 64);
            let mut buf = alloc::vec![0u8; layout.size];
            // SAFETY: `buf` lives inside `TestShm` and is detached on `Drop`.
            let region = unsafe {
                viper_rt::surface::proto::Region::init(buf.as_mut_ptr(), buf.len(), 64, 64)
                    .expect("init test shm")
            };
            region.producer_alive(1, 1, 100);
            unsafe {
                surface::attach_shm_for_test(buf.as_mut_ptr(), buf.len());
            }
            Self { buf }
        }

        fn drain_nav_codes(&mut self) -> Vec<i32> {
            let region = unsafe {
                viper_rt::surface::proto::Region::open(self.buf.as_mut_ptr(), self.buf.len())
                    .expect("open test shm")
            };
            let mut out = Vec::new();
            while let Some(ev) = region.pop_input() {
                if ev.kind == ev_kind::NAV {
                    out.push(ev.a);
                }
            }
            out
        }
    }

    impl Drop for TestShm {
        fn drop(&mut self) {
            surface::detach_shm_for_test();
        }
    }

    #[test]
    fn json_helpers_parse_and_escape() {
        let s = r#"{"action":"dispatch","mission":"raid","count":4,"note":"a\"b\\c"}"#;
        assert_eq!(json_get_str(s, "action").as_deref(), Some("dispatch"));
        assert_eq!(json_get_str(s, "note").as_deref(), Some("a\"b\\c"));
        assert_eq!(json_get_i64(s, "count"), Some(4));
        assert_eq!(json_escape("hi \"boss\"\n"), "hi \\\"boss\\\"\\n");
    }

    #[test]
    fn poll_nav_fast_pushes_at_30hz_without_step_and_zero_duplicates() {
        let _guard = TEST_LOCK.lock().unwrap();
        let mut shm = TestShm::attach_with_live_producer();
        let counters = Rc::new(RefCell::new(Counters { opens: 0, closes: 0, ticks: 0 }));
        let mut rt = PhoneRuntime::new(Box::new(DummyApp { counters: counters.clone() }));
        rt.started = true;

        let no_keys = FakeKeys::new(&[]);
        let idle_src = crate::pad_menu::Sources {
            xinput_bus: PadState { connected: true, ..Default::default() },
            ..Default::default()
        };
        surface::set_last_phone_frame_ms_for_test(1_000);

        // Press Down, Up, Left, Right, A (Select), LB (TabPrev), RB (TabNext) at 30 Hz without step().
        let seq = [
            (pad::BTN_DPAD_DOWN, nav::DOWN),
            (pad::BTN_DPAD_UP, nav::UP),
            (pad::BTN_DPAD_LEFT, nav::LEFT),
            (pad::BTN_DPAD_RIGHT, nav::RIGHT),
            (pad::BTN_A, nav::SELECT),
            (pad::BTN_LB, nav::TAB_PREV),
            (pad::BTN_RB, nav::TAB_NEXT),
        ];
        let mut t = 1_000u64;
        for (btn, _) in seq {
            let s = crate::pad_menu::Sources {
                xinput_bus: PadState { buttons: btn, connected: true, ..Default::default() },
                ..Default::default()
            };
            rt.poll_nav_fast(&no_keys, &s, t);
            t += 16;
            rt.poll_nav_fast(&no_keys, &idle_src, t);
            t += 17;
            surface::set_last_phone_frame_ms_for_test(t);
        }

        let got = shm.drain_nav_codes();
        let expected: Vec<i32> = seq.iter().map(|&(_, code)| code).collect();
        assert_eq!(got, expected);

        // Now run `step()` while Down is held (already polled in `poll_nav_fast`) -> zero duplicates!
        let down_pad = PadState { buttons: pad::BTN_DPAD_DOWN, connected: true, ..Default::default() };
        let down_src = crate::pad_menu::Sources { xinput_bus: down_pad, ..Default::default() };
        t += 20;
        rt.poll_nav_fast(&no_keys, &down_src, t);
        assert_eq!(shm.drain_nav_codes(), alloc::vec![nav::DOWN]);

        let state = RefCell::new(crate::game::State::default());
        let game = Game::new(&state, t);
        rt.step(&game, &no_keys, &down_pad, t);
        assert!(shm.drain_nav_codes().is_empty(), "step() must not double-poll navigation");
        assert_eq!(counters.borrow().opens, 1);
    }

    #[test]
    fn rapid_30ms_up_down_double_taps_are_not_dropped() {
        let _guard = TEST_LOCK.lock().unwrap();
        let mut shm = TestShm::attach_with_live_producer();
        let counters = Rc::new(RefCell::new(Counters { opens: 0, closes: 0, ticks: 0 }));
        let mut rt = PhoneRuntime::new(Box::new(DummyApp { counters }));
        rt.started = true;
        surface::set_last_phone_frame_ms_for_test(2_000);

        let no_keys = FakeKeys::new(&[]);
        let down = crate::pad_menu::Sources {
            xinput_bus: PadState { buttons: pad::BTN_DPAD_DOWN, connected: true, ..Default::default() },
            ..Default::default()
        };
        let up = crate::pad_menu::Sources {
            xinput_bus: PadState { buttons: pad::BTN_DPAD_UP, connected: true, ..Default::default() },
            ..Default::default()
        };
        let idle = crate::pad_menu::Sources {
            xinput_bus: PadState { connected: true, ..Default::default() },
            ..Default::default()
        };

        // Three rapid 30 ms Down taps followed by two rapid 30 ms Up taps.
        rt.poll_nav_fast(&no_keys, &down, 2_000);
        rt.poll_nav_fast(&no_keys, &idle, 2_012);
        rt.poll_nav_fast(&no_keys, &down, 2_030);
        rt.poll_nav_fast(&no_keys, &idle, 2_042);
        rt.poll_nav_fast(&no_keys, &down, 2_060);
        rt.poll_nav_fast(&no_keys, &idle, 2_072);
        rt.poll_nav_fast(&no_keys, &up, 2_090);
        rt.poll_nav_fast(&no_keys, &idle, 2_102);
        rt.poll_nav_fast(&no_keys, &up, 2_120);

        assert_eq!(
            shm.drain_nav_codes(),
            alloc::vec![nav::DOWN, nav::DOWN, nav::DOWN, nav::UP, nav::UP]
        );
    }

    #[test]
    fn override_stays_armed_and_hitch_does_not_trigger_on_close() {
        let _guard = TEST_LOCK.lock().unwrap();
        let _shm = TestShm::attach_with_live_producer();
        let counters = Rc::new(RefCell::new(Counters { opens: 0, closes: 0, ticks: 0 }));
        let mut rt = PhoneRuntime::new(Box::new(DummyApp { counters: counters.clone() }));
        rt.started = true;

        let no_keys = FakeKeys::new(&[]);
        let idle = PadState { connected: true, ..Default::default() };
        let idle_src = crate::pad_menu::Sources { xinput_bus: idle, ..Default::default() };
        let state = RefCell::new(crate::game::State::default());

        // Phone opens at t=1000.
        surface::set_last_phone_frame_ms_for_test(1_000);
        rt.poll_nav_fast(&no_keys, &idle_src, 1_000);
        assert!(surface::is_override_active());
        rt.step(&Game::new(&state, 1_000), &no_keys, &idle, 1_000);
        assert_eq!(counters.borrow().opens, 1);
        assert_eq!(counters.borrow().closes, 0);

        // 500 ms and 600 ms render hitches: OVERRIDE_ACTIVE stays true and on_close does NOT fire!
        rt.poll_nav_fast(&no_keys, &idle_src, 1_500);
        assert!(surface::is_override_active());
        rt.step(&Game::new(&state, 1_600), &no_keys, &idle, 1_600);
        assert!(surface::is_override_active());
        assert_eq!(counters.borrow().closes, 0);

        // Real close past 900 ms (t=1950): on_close fires cleanly, while OVERRIDE_ACTIVE stays
        // armed (`web_mode && producer_up`) so the very next open frame blits with zero flash!
        rt.step(&Game::new(&state, 1_950), &no_keys, &idle, 1_950);
        assert_eq!(counters.borrow().closes, 1);
        assert!(surface::is_override_active());
    }

    #[test]
    fn wants_control_block_survives_600ms_hitch_and_releases_on_cancel_or_focus_yield() {
        let _guard = TEST_LOCK.lock().unwrap();
        let mut shm = TestShm::attach_with_live_producer();
        let counters = Rc::new(RefCell::new(Counters { opens: 0, closes: 0, ticks: 0 }));
        let mut rt = PhoneRuntime::new(Box::new(DummyApp { counters }));
        rt.started = true;

        let no_keys = FakeKeys::new(&[]);
        let idle = PadState { connected: true, ..Default::default() };
        surface::set_last_phone_frame_ms_for_test(1_000);

        // Even during a 600 ms frame spike, control block stays TRUE so A/Cross never leaks into
        // GTA VI's hidden stock Camera app underneath!
        assert!(rt.wants_control_block(&no_keys, &idle, 1_600));

        // Pressing Circle/B immediately drops control block so the native phone closes.
        let b_pad = PadState { buttons: pad::BTN_B, connected: true, ..Default::default() };
        assert!(!rt.wants_control_block(&no_keys, &b_pad, 1_610));
        assert!(!rt.wants_control_block(&no_keys, &idle, 1_700)); // still within 500 ms closing_until

        // After closing window expires, yielding focus to another PhoneApp stops both control block
        // and SHM input polling (zero contention with hosted web apps like Syndicate OS).
        rt.on_focus_event("crime_syndicate");
        assert!(!rt.wants_control_block(&no_keys, &idle, 2_200));
        surface::set_last_phone_frame_ms_for_test(2_200);
        let down = crate::pad_menu::Sources {
            xinput_bus: PadState { buttons: pad::BTN_DPAD_DOWN, connected: true, ..Default::default() },
            ..Default::default()
        };
        rt.poll_nav_fast(&no_keys, &down, 2_200);
        assert!(shm.drain_nav_codes().is_empty(), "yielded app must not steal SHM inputs");
    }

    #[test]
    fn dpad_left_right_deduplicate_across_sources_and_never_emit_select_or_back() {
        let _guard = TEST_LOCK.lock().unwrap();
        let mut shm = TestShm::attach_with_live_producer();
        let counters = Rc::new(RefCell::new(Counters { opens: 0, closes: 0, ticks: 0 }));
        let mut rt = PhoneRuntime::new(Box::new(DummyApp { counters }));
        rt.started = true;
        surface::set_last_phone_frame_ms_for_test(3_000);

        let no_keys = FakeKeys::new(&[]);
        let left_keys = FakeKeys::new(&[Key::Left]);
        let left_pad = PadState { buttons: pad::BTN_DPAD_LEFT, connected: true, ..Default::default() };
        let right_pad = PadState { buttons: pad::BTN_DPAD_RIGHT, connected: true, ..Default::default() };
        let idle_src = crate::pad_menu::Sources {
            device: Some(PadState { connected: true, ..Default::default() }),
            xinput_bus: PadState { connected: true, ..Default::default() },
            ..Default::default()
        };

        // Press D-Pad Left on BOTH game device + XInput bridge + Left arrow simultaneously -> ONE nav::LEFT!
        let both_left = crate::pad_menu::Sources {
            device: Some(left_pad),
            xinput_bus: left_pad,
            keyboard_busy: true,
            ..Default::default()
        };
        rt.poll_nav_fast(&left_keys, &both_left, 3_000);
        // Device releases 16 ms before XInput bridge releases -> Arbiter prevents double fire!
        let xinput_lag = crate::pad_menu::Sources {
            device: Some(PadState { connected: true, ..Default::default() }),
            xinput_bus: left_pad,
            ..Default::default()
        };
        rt.poll_nav_fast(&no_keys, &xinput_lag, 3_016);
        rt.poll_nav_fast(&no_keys, &idle_src, 3_200);

        // Press D-Pad Right -> ONE nav::RIGHT (never SELECT or BACK)!
        let right_src = crate::pad_menu::Sources {
            device: Some(right_pad),
            xinput_bus: right_pad,
            ..Default::default()
        };
        rt.poll_nav_fast(&no_keys, &right_src, 3_250);
        rt.poll_nav_fast(&no_keys, &idle_src, 3_270);

        assert_eq!(shm.drain_nav_codes(), alloc::vec![nav::LEFT, nav::RIGHT]);
    }

    #[test]
    fn manifest_includes_content_hash_and_changes_when_html_updates() {
        let info = PhoneAppInfo::new("viper_phone_os", "VIper Phone OS");
        let h1 = fnv1a_64(b"<html>v1</html>");
        let h2 = fnv1a_64(b"<html>v2</html>");
        let u1 = format!("viper://app/index.html?v={h1:016x}");
        let u2 = format!("viper://app/index.html?v={h2:016x}");
        let a = format_manifest_toml(&info, "cef", Some("surfaces/apps/viper_phone_os"), Some(&u1), Some(h1));
        let b = format_manifest_toml(&info, "cef", Some("surfaces/apps/viper_phone_os"), Some(&u2), Some(h2));
        assert!(a.contains("# content_hash = "));
        assert!(a.contains("url = \"viper://app/index.html?v="));
        assert_ne!(a, b, "updated inline HTML must change active_phone.toml so CEF reloads");
    }

    #[test]
    fn flush_incoming_discards_stale_queued_producer_messages() {
        let _guard = TEST_LOCK.lock().unwrap();
        let mut shm = TestShm::attach_with_live_producer();
        let region = unsafe {
            viper_rt::surface::proto::Region::open(shm.buf.as_mut_ptr(), shm.buf.len())
                .expect("open test shm")
        };
        assert!(region.send(true, br#"{"action":"hello"}"#));
        assert!(region.send(true, br#"{"action":"hello"}"#));
        assert!(region.send(true, br#"{"action":"hello"}"#));
        assert_eq!(surface::flush_incoming(), 3);
        let mut buf = [0u8; MAX_MESSAGE];
        assert_eq!(surface::recv_message(&mut buf), None);
    }

    #[test]
    fn subpage_capture_back_emits_nav_back_and_holds_cancel_until_release() {
        let _guard = TEST_LOCK.lock().unwrap();
        let mut shm = TestShm::attach_with_live_producer();
        let counters = Rc::new(RefCell::new(Counters { opens: 0, closes: 0, ticks: 0 }));
        let mut rt = PhoneRuntime::new(Box::new(DummyApp { counters }));
        rt.started = true;
        rt.capture_back = true;
        surface::set_last_phone_frame_ms_for_test(4_000);

        let no_keys = FakeKeys::new(&[]);
        let b_pad = PadState { buttons: pad::BTN_B, connected: true, ..Default::default() };
        let b_src = crate::pad_menu::Sources { xinput_bus: b_pad, ..Default::default() };
        let idle = PadState { connected: true, ..Default::default() };

        // In subpage: B emits nav::BACK and keeps cancel blocked so the 3D phone stays up!
        rt.poll_nav_fast(&no_keys, &b_src, 4_000);
        assert_eq!(shm.drain_nav_codes(), alloc::vec![nav::BACK]);
        assert_eq!(rt.control_block_mode(&no_keys, &b_pad, 4_000), PhoneBlockMode::BlockCancelToo);

        // App returns to Homescreen (capture_back=false) while player is still holding B -> still blocked!
        rt.capture_back = false;
        assert_eq!(rt.control_block_mode(&no_keys, &b_pad, 4_100), PhoneBlockMode::BlockCancelToo);
        // After grace expires and player taps B freshly on Homescreen -> releases to close phone!
        assert_eq!(rt.control_block_mode(&no_keys, &idle, 4_700), PhoneBlockMode::KeepCancel);
        assert_eq!(rt.control_block_mode(&no_keys, &b_pad, 4_750), PhoneBlockMode::None);
    }

    #[test]
    fn left_stick_walking_does_not_steer_phone_cursor() {
        let _guard = TEST_LOCK.lock().unwrap();
        let mut shm = TestShm::attach_with_live_producer();
        let counters = Rc::new(RefCell::new(Counters { opens: 0, closes: 0, ticks: 0 }));
        let mut rt = PhoneRuntime::new(Box::new(DummyApp { counters }));
        rt.started = true;
        surface::set_last_phone_frame_ms_for_test(5_000);

        let no_keys = FakeKeys::new(&[]);
        // Full Left Stick down-right (walking) with zero digital buttons -> MUST NOT emit phone nav!
        let walk_pad = PadState {
            buttons: 0,
            left_stick_x: 30_000,
            left_stick_y: -30_000,
            connected: true,
            ..Default::default()
        };
        let walk_src = crate::pad_menu::Sources { xinput_bus: walk_pad, ..Default::default() };
        rt.poll_nav_fast(&no_keys, &walk_src, 5_000);
        assert!(shm.drain_nav_codes().is_empty(), "left stick walking must not drive phone cursor");

        // Digital D-Pad Right while walking -> emits clean nav::RIGHT!
        let dpad_right = PadState { buttons: pad::BTN_DPAD_RIGHT, ..walk_pad };
        let dpad_src = crate::pad_menu::Sources { xinput_bus: dpad_right, ..Default::default() };
        rt.poll_nav_fast(&no_keys, &dpad_src, 5_050);
        assert_eq!(shm.drain_nav_codes(), alloc::vec![nav::RIGHT]);
    }
}
