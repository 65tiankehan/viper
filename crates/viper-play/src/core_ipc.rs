//! Named-pipe IPC client talking to `viper_core.dll` (`\\.\pipe\VIperCore-<pid>`).
//!
//! Runs a background thread that maintains the duplex connection to the in-game `viper_core.dll`,
//! forwards `toggle_overlay` and `apply_result` events to the overlay UI, sends `overlay_state`
//! heartbeats while open, and executes `apply_changes` hot-reload requests.

use serde::{Deserialize, Serialize};
use std::sync::mpsc::{self, Sender};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LiveModInfo {
    pub file: String,
    pub generation: u32,
    #[serde(alias = "has_unload")]
    pub has_unload: bool,
    #[serde(alias = "has_reload_config")]
    pub has_reload_config: bool,
    #[serde(alias = "has_early_init")]
    pub has_early_init: bool,
    #[serde(alias = "legacy_paths")]
    pub legacy_paths: bool,
    #[serde(alias = "needs_restart")]
    pub needs_restart: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApplyFailure {
    pub file: String,
    pub error: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApplyRestartNote {
    pub file: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ApplyResult {
    pub ok: bool,
    #[serde(default)]
    pub loaded: Vec<String>,
    #[serde(default)]
    pub reloaded: Vec<String>,
    #[serde(default, alias = "config_reloaded")]
    pub config_reloaded: Vec<String>,
    #[serde(default)]
    pub unloaded: Vec<String>,
    #[serde(default)]
    pub failed: Vec<ApplyFailure>,
    #[serde(default, alias = "needs_restart")]
    pub needs_restart: Vec<ApplyRestartNote>,
    #[serde(default, alias = "mods_count")]
    pub mods_count: usize,
    #[serde(default)]
    pub mods: Vec<LiveModInfo>,
}

/// Messages received from `viper_core.dll`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreEvent {
    Welcome {
        pid: u32,
        mods_count: usize,
        mods: Vec<LiveModInfo>,
    },
    ToggleOverlay {
        key: String,
    },
    ApplyResult(ApplyResult),
    ModsList {
        mods_count: usize,
        mods: Vec<LiveModInfo>,
    },
    Connected(bool),
}

/// Commands sent from the overlay UI to the IPC thread.
#[derive(Clone, Debug)]
pub enum CoreCmd {
    OverlayState { open: bool, owner: u8, hwnd: u64 },
    ApplyChanges,
    ListMods,
    Stop,
}

/// Parses one JSON line sent by `viper_core.dll`.
pub fn parse_core_line(line: &str) -> Option<CoreEvent> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let kind = v.get("type")?.as_str()?;
    match kind {
        "welcome" => {
            let pid = v.get("pid").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
            let mods_count = v.get("mods_count").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
            let mods: Vec<LiveModInfo> = v
                .get("mods")
                .and_then(|m| serde_json::from_value(m.clone()).ok())
                .unwrap_or_default();
            Some(CoreEvent::Welcome { pid, mods_count, mods })
        }
        "toggle_overlay" => {
            let key = v
                .get("key")
                .and_then(|x| x.as_str())
                .unwrap_or("F10")
                .to_string();
            Some(CoreEvent::ToggleOverlay { key })
        }
        "apply_result" => {
            let res: ApplyResult = serde_json::from_value(v).ok()?;
            Some(CoreEvent::ApplyResult(res))
        }
        "mods_list" => {
            let mods_count = v.get("mods_count").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
            let mods: Vec<LiveModInfo> = v
                .get("mods")
                .and_then(|m| serde_json::from_value(m.clone()).ok())
                .unwrap_or_default();
            Some(CoreEvent::ModsList { mods_count, mods })
        }
        _ => None,
    }
}

pub fn encode_hello(pid: u32, hwnd: u64) -> String {
    format!("{{\"type\":\"hello\",\"pid\":{pid},\"hwnd\":{hwnd}}}\n")
}

pub fn encode_overlay_state(open: bool, owner: u8, pid: u32, hwnd: u64) -> String {
    format!(
        "{{\"type\":\"overlay_state\",\"open\":{open},\"owner\":{owner},\"pid\":{pid},\"hwnd\":{hwnd}}}\n"
    )
}

pub fn encode_apply_changes() -> &'static str {
    "{\"type\":\"apply_changes\"}\n"
}

pub fn encode_list_mods() -> &'static str {
    "{\"type\":\"list_mods\"}\n"
}

pub fn pipe_path(game_pid: u32) -> String {
    format!("{}{game_pid}", viper_loader::CORE_PIPE_PREFIX)
}

/// Handle to the background IPC thread talking to `viper_core.dll`.
#[derive(Clone)]
pub struct CoreIpc {
    tx: Sender<CoreCmd>,
}

impl CoreIpc {
    pub fn start(game_pid: u32, on_event: impl Fn(CoreEvent) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel::<CoreCmd>();
        #[cfg(windows)]
        {
            std::thread::spawn(move || win_imp::run(game_pid, rx, on_event));
        }
        #[cfg(not(windows))]
        {
            let _ = (game_pid, rx, on_event);
        }
        Self { tx }
    }

    pub fn set_overlay_state(&self, open: bool, owner: u8, hwnd: u64) {
        let _ = self.tx.send(CoreCmd::OverlayState { open, owner, hwnd });
    }

    pub fn apply_changes(&self) {
        let _ = self.tx.send(CoreCmd::ApplyChanges);
    }

    #[allow(dead_code)]
    pub fn list_mods(&self) {
        let _ = self.tx.send(CoreCmd::ListMods);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(CoreCmd::Stop);
    }
}

#[cfg(windows)]
mod win_imp {
    use super::*;
    use std::ffi::c_void;
    use std::sync::mpsc::Receiver;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, FILE_ATTRIBUTE_NORMAL,
        FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn ReadFile(
            h: HANDLE,
            buf: *mut u8,
            len: u32,
            read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            h: HANDLE,
            buf: *const u8,
            len: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn PeekNamedPipe(
            h: HANDLE,
            buf: *mut c_void,
            size: u32,
            read: *mut u32,
            avail: *mut u32,
            left: *mut u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn write_all(h: HANDLE, data: &[u8]) -> bool {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(h, data.as_ptr(), data.len() as u32, &mut written, std::ptr::null_mut())
        } != 0
            && written as usize == data.len();
        if ok {
            unsafe { FlushFileBuffers(h) };
        }
        ok
    }

    pub fn run(game_pid: u32, rx: Receiver<CoreCmd>, on_event: impl Fn(CoreEvent) + Send + 'static) {
        let path = pipe_path(game_pid);
        let path_w = wide(&path);
        let my_pid = std::process::id();
        let mut last_open = false;
        let mut last_owner = 0u8;
        let mut last_hwnd = 0u64;

        'outer: loop {
            // Drain pending commands while disconnected so we know latest hwnd/open state.
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    CoreCmd::OverlayState { open, owner, hwnd } => {
                        last_open = open;
                        last_owner = owner;
                        if hwnd != 0 {
                            last_hwnd = hwnd;
                        }
                    }
                    CoreCmd::Stop => return,
                    CoreCmd::ApplyChanges => {
                        on_event(CoreEvent::ApplyResult(ApplyResult {
                            ok: false,
                            failed: vec![ApplyFailure {
                                file: "viper_core".into(),
                                error: "Not connected to the running game yet".into(),
                            }],
                            ..Default::default()
                        }));
                    }
                    CoreCmd::ListMods => {}
                }
            }

            let h = unsafe {
                CreateFileW(
                    path_w.as_ptr(),
                    FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    std::ptr::null_mut(),
                )
            };
            if h == INVALID_HANDLE_VALUE || h.is_null() {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }

            on_event(CoreEvent::Connected(true));
            let hello = encode_hello(my_pid, last_hwnd);
            if !write_all(h, hello.as_bytes()) {
                unsafe { CloseHandle(h) };
                on_event(CoreEvent::Connected(false));
                continue;
            }

            let mut buf: Vec<u8> = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut last_hb = Instant::now();

            loop {
                // 1. Outgoing commands from UI.
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        CoreCmd::Stop => {
                            let _ = write_all(
                                h,
                                encode_overlay_state(false, 0, my_pid, last_hwnd).as_bytes(),
                            );
                            unsafe { CloseHandle(h) };
                            return;
                        }
                        CoreCmd::OverlayState { open, owner, hwnd } => {
                            last_open = open;
                            last_owner = owner;
                            if hwnd != 0 {
                                last_hwnd = hwnd;
                            }
                            last_hb = Instant::now();
                            let msg = encode_overlay_state(open, owner, my_pid, last_hwnd);
                            if !write_all(h, msg.as_bytes()) {
                                unsafe { CloseHandle(h) };
                                on_event(CoreEvent::Connected(false));
                                continue 'outer;
                            }
                        }
                        CoreCmd::ApplyChanges => {
                            if !write_all(h, encode_apply_changes().as_bytes()) {
                                unsafe { CloseHandle(h) };
                                on_event(CoreEvent::Connected(false));
                                continue 'outer;
                            }
                        }
                        CoreCmd::ListMods => {
                            if !write_all(h, encode_list_mods().as_bytes()) {
                                unsafe { CloseHandle(h) };
                                on_event(CoreEvent::Connected(false));
                                continue 'outer;
                            }
                        }
                    }
                }

                // 2. Heartbeat while open (every 500 ms) so viper_core keeps blocking controls.
                if last_open && last_hb.elapsed() >= Duration::from_millis(500) {
                    last_hb = Instant::now();
                    let msg = encode_overlay_state(true, last_owner, my_pid, last_hwnd);
                    if !write_all(h, msg.as_bytes()) {
                        unsafe { CloseHandle(h) };
                        on_event(CoreEvent::Connected(false));
                        continue 'outer;
                    }
                }

                // 3. Non-blocking peek for incoming messages from viper_core.
                let mut avail = 0u32;
                let peek_ok = unsafe {
                    PeekNamedPipe(
                        h,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null_mut(),
                        &mut avail,
                        std::ptr::null_mut(),
                    )
                } != 0;
                if !peek_ok {
                    unsafe { CloseHandle(h) };
                    on_event(CoreEvent::Connected(false));
                    continue 'outer;
                }
                if avail > 0 {
                    let want = (avail as usize).min(tmp.len()) as u32;
                    let mut got = 0u32;
                    let ok = unsafe {
                        ReadFile(h, tmp.as_mut_ptr(), want, &mut got, std::ptr::null_mut())
                    } != 0;
                    if !ok || got == 0 {
                        unsafe { CloseHandle(h) };
                        on_event(CoreEvent::Connected(false));
                        continue 'outer;
                    }
                    buf.extend_from_slice(&tmp[..got as usize]);
                    while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
                        let line = String::from_utf8_lossy(&buf[..nl]).into_owned();
                        buf.drain(..=nl);
                        if let Some(ev) = parse_core_line(line.trim()) {
                            on_event(ev);
                        }
                    }
                    continue;
                }

                std::thread::sleep(Duration::from_millis(12));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_welcome_toggle_and_apply_result() {
        let w = parse_core_line(
            r#"{"type":"welcome","pid":4242,"mods_count":3,"game_build_ok":true,"mods":[{"file":"viper_trainer.dll","generation":1,"has_unload":true,"has_reload_config":true,"has_early_init":true,"legacy_paths":false,"needs_restart":false}]}"#,
        )
        .unwrap();
        match w {
            CoreEvent::Welcome { pid, mods_count, mods } => {
                assert_eq!(pid, 4242);
                assert_eq!(mods_count, 3);
                assert_eq!(mods.len(), 1);
                assert!(mods[0].has_reload_config);
            }
            _ => panic!("expected welcome"),
        }

        let t = parse_core_line(r#"{"type":"toggle_overlay","key":"Ctrl+R"}"#).unwrap();
        assert_eq!(t, CoreEvent::ToggleOverlay { key: "Ctrl+R".into() });

        let r = parse_core_line(
            r#"{"type":"apply_result","ok":true,"loaded":["a.dll"],"reloaded":[],"config_reloaded":["b.dll"],"unloaded":["c.dll"],"failed":[],"needs_restart":[{"file":"viper_kbm.dll","reason":"icons need restart"}],"mods_count":2,"mods":[]}"#,
        )
        .unwrap();
        match r {
            CoreEvent::ApplyResult(res) => {
                assert!(res.ok);
                assert_eq!(res.loaded, vec!["a.dll"]);
                assert_eq!(res.config_reloaded, vec!["b.dll"]);
                assert_eq!(res.unloaded, vec!["c.dll"]);
                assert_eq!(res.needs_restart.len(), 1);
                assert_eq!(res.mods_count, 2);
            }
            _ => panic!("expected apply_result"),
        }
    }

    #[test]
    fn pipe_path_uses_loader_prefix() {
        assert_eq!(pipe_path(1234), r"\\.\pipe\VIperCore-1234");
    }
}
