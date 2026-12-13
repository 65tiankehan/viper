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
}

impl PhoneSession {
    pub(crate) fn new() -> Self {
        Self {
            toggle_requested: None,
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

/// Writes `<game>/surfaces/apps/<id>/index.html` (for `InlineHtml`) and
/// `<game>/surfaces/active_phone.toml` so the VIper Launcher automatically starts the matching
/// surface producer (CEF, Servo, or a modder's custom `surface.toml` producer).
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
    let mut producer_id = info.producer.clone().unwrap_or_else(|| String::from("cef"));

    match source {
        PhoneSource::InlineHtml(html) => {
            let rel = format!("surfaces\\apps\\{}", info.id);
            let app_path = WidePath::join(&[&dir], &rel);
            if !sys::is_dir(&app_path) {
                let _ = sys::create_dir(&app_path);
            }
            let index_path = WidePath::join(&[&dir], &format!("{rel}\\index.html"));
            let _ = sys::write_file_atomic(&index_path, html.as_bytes());
            app_dir_rel = Some(format!("surfaces/apps/{}", info.id));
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

    let mut toml = String::new();
    toml.push_str("# Managed by VIper phone surface runtime. Read by viper-play to launch the surface host.\n");
    toml.push_str(&format!("id = \"{}\"\n", escape_toml(&info.id)));
    toml.push_str(&format!("title = \"{}\"\n", escape_toml(&info.title)));
    toml.push_str(&format!("producer = \"{}\"\n", escape_toml(&producer_id)));
    toml.push_str(&format!("region = \"{}\"\n", DEFAULT_SHM_FILE));
    toml.push_str(&format!("width = {}\n", info.width));
    toml.push_str(&format!("height = {}\n", info.height));
    if let Some(d) = app_dir_rel {
        toml.push_str(&format!("app_dir = \"{}\"\n", escape_toml(&d)));
    }
    if let Some(u) = url {
        toml.push_str(&format!("url = \"{}\"\n", escape_toml(&u)));
    }

    let manifest_path = WidePath::join(&[&dir], "surfaces\\active_phone.toml");
    let _ = sys::write_file_atomic(&manifest_path, toml.as_bytes());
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

/// Internal runtime driver managed by `crate::runtime::Runtime` when a mod calls `m.phone_app(...)`.
pub(crate) struct PhoneRuntime {
    app: Box<dyn PhoneApp>,
    info: PhoneAppInfo,
    source: PhoneSource,
    started: bool,
    /// When `true`, opening the 3D phone displays this app (default `true`). Players can toggle
    /// between the Web Phone and the stock GTA VI phone anytime with `Tab` / `Y` while holding it.
    web_mode: bool,
    was_active: bool,
    closing_until: u64,
    suppress_veh_exit_until: u64,
    last_heartbeat_ms: u64,
    last_tick_ms: u64,
    keys: KeyPresses,
    pad: PadPresses,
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
            was_active: false,
            closing_until: 0,
            suppress_veh_exit_until: 0,
            last_heartbeat_ms: 0,
            last_tick_ms: 0,
            keys: KeyPresses::new(),
            pad: PadPresses::new(),
        }
    }

    pub(crate) fn info(&self) -> &PhoneAppInfo {
        &self.info
    }

    pub(crate) fn toggle_web_mode(&mut self, g: &Game<'_>) {
        self.web_mode = !self.web_mode;
        let label = if self.web_mode {
            format!("Phone: {}", self.info.title)
        } else {
            String::from("Phone: Stock UI")
        };
        let _ = g.notify(&label);
    }

    /// Returns `true` when the active web phone app should suppress game controls so directional
    /// keys and Enter/A never leak to stock phone apps underneath. Immediately releases control
    /// blocking when `Backspace`, `Escape`, or `B` is pressed so the player can close the phone.
    pub(crate) fn wants_control_block(
        &mut self,
        table: &dyn KeyState,
        pad_state: &PadState,
        now: u64,
    ) -> bool {
        let phone_rendering = surface::is_phone_rendering(now);
        if phone_rendering && (pad_state.buttons & pad::BTN_Y) != 0 {
            self.suppress_veh_exit_until = now.saturating_add(650);
        }
        // Pressing Triangle/Y while the 3D phone is open toggles Web Phone <-> Stock UI.
        // Suppress vehicle exit/enter on every tick while the phone is up (in BOTH web and
        // stock modes) and briefly after releasing Y so toggling never jumps out of a car/heli.
        if phone_rendering || now < self.suppress_veh_exit_until {
            crate::controls::disable_raw(crate::controls::Control::named("INPUT_VEH_EXIT"));
            crate::controls::disable_raw(crate::controls::Control::named("INPUT_ENTER"));
        }
        if !self.was_active || !self.web_mode || !phone_rendering {
            return false;
        }
        let close_down = table.is_down(Key::Backspace)
            || table.is_down(Key::Escape)
            || (pad_state.buttons & pad::BTN_B) != 0;
        // NOTE: Do NOT call `controls::disable_all_for(0)` here!
        // `Controls_DisableAllFor` unconditionally calls `Controls_DisableEveryAction`
        // for the current frame, which would black out Circle/B/Backspace/Escape and
        // prevent GTA VI's native phone UI / TaskT354 from closing the 3D phone.
        if close_down {
            self.closing_until = now.saturating_add(500);
            return false;
        }
        if now < self.closing_until {
            return false;
        }
        true
    }

    /// Initializes SHM + hooks + manifest on first world tick, drives input/messages while the 3D
    /// phone is open, and toggles cleanly between Web Phone and Stock Phone.
    pub(crate) fn step(&mut self, g: &Game<'_>, table: &dyn KeyState, pad_state: &PadState, now: u64) {
        if !self.started {
            self.started = true;
            materialize_manifest(&self.info, &self.source);
            let _ = surface::start(DEFAULT_SHM_FILE, self.info.width, self.info.height);
            self.keys.sync(table);
            self.pad.sync(pad_state);
        }

        let phone_rendering = surface::is_phone_rendering(now);
        let producer_up = surface::producer_alive();

        if now.saturating_sub(self.last_heartbeat_ms) >= 150 {
            self.last_heartbeat_ms = now;
            let visible = phone_rendering && self.web_mode && producer_up;
            surface::heartbeat(visible, visible, now);
        }

        let key_presses = if phone_rendering {
            self.keys.poll(table, now)
        } else {
            self.keys.sync(table);
            alloc::vec::Vec::new()
        };
        let pad_presses = if phone_rendering {
            self.pad.poll(pad_state, now)
        } else {
            self.pad.sync(pad_state);
            alloc::vec::Vec::new()
        };

        // Allow toggling Web Phone <-> Stock Phone whenever the 3D phone is open (Tab / Y).
        if phone_rendering
            && (key_presses.contains(&Key::Tab) || pad_presses.contains(&PadButton::Y))
        {
            self.web_mode = !self.web_mode;
            let msg = if self.web_mode {
                format!("Phone: {} (Tab/Y for Stock)", self.info.title)
            } else {
                format!("Phone: Stock UI (Tab/Y for {})", self.info.title)
            };
            let _ = g.notify(&msg);
        }

        let active = phone_rendering && self.web_mode && producer_up;
        surface::set_override_active(active);

        // Edge: opened.
        if active && !self.was_active {
            self.was_active = true;
            let mut session = PhoneSession::new();
            if let Err(e) = self.app.on_open(g, &mut session) {
                crate::log!("phone app `{}` on_open failed: {e}", self.info.id);
            }
            if let Some(req) = session.toggle_requested {
                self.web_mode = req;
            }
        }

        // Edge: closed.
        if !active && self.was_active {
            self.was_active = false;
            if let Err(e) = self.app.on_close(g) {
                crate::log!("phone app `{}` on_close failed: {e}", self.info.id);
            }
            return;
        }

        if !active {
            return;
        }

        // Forward keyboard & gamepad navigation into the surface InputRing.
        let push_nav = |code: i32| {
            let _ = surface::push_input(InputEvent {
                kind: ev_kind::NAV,
                modifiers: 0,
                a: code,
                b: 0,
                c: 0,
                d: 0,
                time_ms: now,
            });
        };

        for k in &key_presses {
            match k {
                Key::Up | Key::Numpad8 => push_nav(nav::UP),
                Key::Down | Key::Numpad2 => push_nav(nav::DOWN),
                Key::Left | Key::Numpad4 => push_nav(nav::LEFT),
                Key::Right | Key::Numpad6 => push_nav(nav::RIGHT),
                Key::Enter | Key::Numpad5 => push_nav(nav::SELECT),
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
                PadButton::Lb => push_nav(nav::TAB_PREV),
                PadButton::Rb => push_nav(nav::TAB_NEXT),
                _ => {}
            }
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

    #[test]
    fn json_helpers_parse_and_escape() {
        let s = r#"{"action":"dispatch","mission":"raid","count":4,"note":"a\"b\\c"}"#;
        assert_eq!(json_get_str(s, "action").as_deref(), Some("dispatch"));
        assert_eq!(json_get_str(s, "note").as_deref(), Some("a\"b\\c"));
        assert_eq!(json_get_i64(s, "count"), Some(4));
        assert_eq!(json_escape("hi \"boss\"\n"), "hi \\\"boss\\\"\\n");
    }
}
