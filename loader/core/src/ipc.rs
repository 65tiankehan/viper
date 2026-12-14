//! Named-pipe IPC server inside `viper_core.dll` (`\\.\pipe\VIperCore-<pid>`).
//!
//! Connects `viper_core.dll` (in the game process) with `viper.exe --overlay` (the unified
//! in-game overlay process) using line-delimited JSON over a Windows named pipe (pure `kernel32`,
//! zero sockets / firewall prompts).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicU8, Ordering};

use viper_loader as vl;
use viper_rt::bus;

use super::hot::{self, ApplyReport, LiveMod};
use super::*;

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn CreateNamedPipeW(
        name: *const u16,
        open_mode: u32,
        pipe_mode: u32,
        max_instances: u32,
        out_buf: u32,
        in_buf: u32,
        default_timeout: u32,
        sa: H,
    ) -> H;
    fn ConnectNamedPipe(h: H, ov: H) -> i32;
    fn DisconnectNamedPipe(h: H) -> i32;
    fn PeekNamedPipe(h: H, buf: *mut u8, size: u32, read: *mut u32, avail: *mut u32, left: *mut u32) -> i32;
    fn FlushFileBuffers(h: H) -> i32;
    fn CreateEventW(sa: H, manual: i32, initial: i32, name: *const u16) -> H;
    fn SetEvent(h: H) -> i32;
    fn WaitForSingleObject(h: H, ms: u32) -> u32;
}

const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
const PIPE_WAIT: u32 = 0x0000_0000;
const ERROR_PIPE_CONNECTED: u32 = 535;
const INVALID_HANDLE: isize = -1;

/// Pending root-key toggle notification: 0 = none, 1 = F10, 2 = Ctrl+R, 3 = Cmd+R, 4 = Custom.
static TOGGLE_KEY: AtomicU8 = AtomicU8::new(0);
static TOGGLE_EVENT: AtomicU64 = AtomicU64::new(0);

struct IpcConfig {
    home: String,
    mods_dir: String,
    cache_dir: String,
    status_dir: String,
}

static mut IPC_CFG: Option<IpcConfig> = None;

/// Called by the hook thread when the overlay root key (`F10`, custom chord, `Ctrl+R`, or `Cmd+R`)
/// is pressed.
pub fn notify_toggle(key: vl::RootKey) {
    let code = match key {
        vl::RootKey::F10 => 1,
        vl::RootKey::CtrlR => 2,
        vl::RootKey::MetaR => 3,
        vl::RootKey::Custom => 4,
    };
    TOGGLE_KEY.store(code, Ordering::Release);
    let ev = TOGGLE_EVENT.load(Ordering::Acquire) as H;
    if !ev.is_null() {
        unsafe { SetEvent(ev) };
    }
}

/// Starts the background named-pipe server thread.
pub fn start(home: &str, mods_dir: &str, cache_dir: &str, status_dir: &str) {
    let ev = unsafe { CreateEventW(core::ptr::null_mut(), 0, 0, core::ptr::null()) };
    if !ev.is_null() {
        TOGGLE_EVENT.store(ev as u64, Ordering::Release);
    }
    unsafe {
        IPC_CFG = Some(IpcConfig {
            home: String::from(home),
            mods_dir: String::from(mods_dir),
            cache_dir: String::from(cache_dir),
            status_dir: String::from(status_dir),
        });
    }
    let mut tid = 0u32;
    let h = unsafe { CreateThread(core::ptr::null_mut(), 0, server_thread, core::ptr::null_mut(), 0, &mut tid) };
    if !h.is_null() {
        unsafe { CloseHandle(h) };
    } else {
        log!("ipc: could not start pipe server thread (error {})", last_error());
    }
}

extern "system" fn server_thread(_: H) -> u32 {
    let pid = unsafe { GetCurrentProcessId() };
    let pipe_name = format!("{}{pid}", vl::CORE_PIPE_PREFIX);
    let pipe_w = wide(&pipe_name);
    log!("ipc: listening on {pipe_name}");

    loop {
        let h = unsafe {
            CreateNamedPipeW(
                pipe_w.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                4,
                64 * 1024,
                64 * 1024,
                0,
                core::ptr::null_mut(),
            )
        };
        if h as isize == INVALID_HANDLE {
            log!("ipc: CreateNamedPipeW failed (error {})", last_error());
            unsafe { Sleep(1000) };
            continue;
        }
        let connected = unsafe { ConnectNamedPipe(h, core::ptr::null_mut()) } != 0
            || last_error() == ERROR_PIPE_CONNECTED;
        if !connected {
            unsafe { CloseHandle(h) };
            continue;
        }
        log!("ipc: overlay connected");
        serve_client(h);
        log!("ipc: overlay disconnected");
        hot::set_overlay_state(false, bus::OVERLAY_NONE);
        hot::set_overlay_peer(0, 0);
        unsafe {
            DisconnectNamedPipe(h);
            CloseHandle(h);
        }
    }
}

fn write_line(h: H, line: &str) -> bool {
    let mut bytes = Vec::with_capacity(line.len() + 1);
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    let mut written = 0u32;
    let ok = unsafe { WriteFile(h, bytes.as_ptr(), bytes.len() as u32, &mut written, core::ptr::null_mut()) } != 0
        && written as usize == bytes.len();
    if ok {
        unsafe { FlushFileBuffers(h) };
    }
    ok
}

fn serve_client(h: H) {
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    let ev = TOGGLE_EVENT.load(Ordering::Acquire) as H;

    loop {
        // 1. Flush any pending root-key toggle event to the overlay immediately.
        let code = TOGGLE_KEY.swap(0, Ordering::AcqRel);
        if code != 0 {
            let key = match code {
                1 => "F10",
                2 => "Ctrl+R",
                3 => "Cmd+R",
                _ => "Overlay",
            };
            let msg = format!("{{\"type\":\"toggle_overlay\",\"key\":\"{key}\"}}");
            if !write_line(h, &msg) {
                break;
            }
        }

        // 2. Non-blocking peek for incoming messages from the overlay.
        let mut avail = 0u32;
        let peek_ok = unsafe {
            PeekNamedPipe(h, core::ptr::null_mut(), 0, core::ptr::null_mut(), &mut avail, core::ptr::null_mut())
        } != 0;
        if !peek_ok {
            break;
        }
        if avail > 0 {
            let want = (avail as usize).min(tmp.len()) as u32;
            let mut got = 0u32;
            let ok = unsafe { ReadFile(h, tmp.as_mut_ptr(), want, &mut got, core::ptr::null_mut()) } != 0;
            if !ok || got == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..got as usize]);
            while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
                let line = String::from_utf8_lossy(&buf[..nl]).into_owned();
                buf.drain(..=nl);
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    if let Some(reply) = handle_message(trimmed) {
                        if !write_line(h, &reply) {
                            return;
                        }
                    }
                }
            }
            continue;
        }

        // 3. Sleep briefly or wake immediately on root-key toggle event.
        if !ev.is_null() {
            unsafe { WaitForSingleObject(ev, 15) };
        } else {
            unsafe { Sleep(15) };
        }
    }
}

fn json_str_val<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":\"");
    let start = json.find(&needle)? + needle.len();
    let rest = &json[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn json_u64_val(json: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\":");
    let start = json.find(&needle)? + needle.len();
    let rest = json[start..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn json_bool_val(json: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\":");
    let start = json.find(&needle)? + needle.len();
    let rest = json[start..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn encode_mods_array(mods: &[LiveMod]) -> String {
    let mut o = String::from("[");
    for (i, m) in mods.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        o.push_str("{\"file\":");
        json_str(&mut o, &m.file);
        o.push_str(&format!(
            ",\"generation\":{},\"has_unload\":{},\"has_reload_config\":{},\"has_early_init\":{},\"legacy_paths\":{},\"needs_restart\":{}}}",
            m.generation,
            m.unload.is_some(),
            m.reload_config.is_some(),
            m.early.is_some(),
            m.legacy_paths,
            m.needs_restart
        ));
    }
    o.push(']');
    o
}

fn encode_string_array(items: &[String]) -> String {
    let mut o = String::from("[");
    for (i, s) in items.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        json_str(&mut o, s);
    }
    o.push(']');
    o
}

fn encode_pairs_array(items: &[(String, String)], val_key: &str) -> String {
    let mut o = String::from("[");
    for (i, (f, v)) in items.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        o.push_str("{\"file\":");
        json_str(&mut o, f);
        o.push_str(&format!(",\"{val_key}\":"));
        json_str(&mut o, v);
        o.push('}');
    }
    o.push(']');
    o
}

fn encode_apply_report(r: &ApplyReport) -> String {
    let mods = hot::live_mods_snapshot();
    format!(
        "{{\"type\":\"apply_result\",\"ok\":{},\"loaded\":{},\"reloaded\":{},\"config_reloaded\":{},\"unloaded\":{},\"failed\":{},\"needs_restart\":{},\"mods_count\":{},\"mods\":{}}}",
        r.failed.is_empty(),
        encode_string_array(&r.loaded),
        encode_string_array(&r.reloaded),
        encode_string_array(&r.config_reloaded),
        encode_string_array(&r.unloaded),
        encode_pairs_array(&r.failed, "error"),
        encode_pairs_array(&r.needs_restart, "reason"),
        r.mods_count,
        encode_mods_array(&mods),
    )
}

fn handle_message(msg: &str) -> Option<String> {
    let kind = json_str_val(msg, "type")?;
    match kind {
        "hello" => {
            let pid = json_u64_val(msg, "pid").unwrap_or(0) as u32;
            let hwnd = json_u64_val(msg, "hwnd").unwrap_or(0);
            hot::set_overlay_peer(pid, hwnd);
            if let Some(cfg) = unsafe { (*core::ptr::addr_of!(IPC_CFG)).as_ref() } {
                hot::load_overlay_hotkey(&cfg.home);
            }
            let mods = hot::live_mods_snapshot();
            let count = hot::active_user_mod_count();
            let game_pid = unsafe { GetCurrentProcessId() };
            Some(format!(
                "{{\"type\":\"welcome\",\"pid\":{game_pid},\"mods_count\":{count},\"game_build_ok\":true,\"mods\":{}}}",
                encode_mods_array(&mods)
            ))
        }
        "overlay_state" => {
            let open = json_bool_val(msg, "open").unwrap_or(false);
            let owner = json_u64_val(msg, "owner").unwrap_or(if open { 1 } else { 0 }) as u8;
            if let Some(hwnd) = json_u64_val(msg, "hwnd") {
                if hwnd != 0 {
                    hot::set_overlay_peer(
                        json_u64_val(msg, "pid").unwrap_or(0) as u32,
                        hwnd,
                    );
                }
            }
            if !open {
                if let Some(cfg) = unsafe { (*core::ptr::addr_of!(IPC_CFG)).as_ref() } {
                    hot::load_overlay_hotkey(&cfg.home);
                }
            }
            hot::set_overlay_state(open, owner);
            if open {
                // Hand foreground permission & focus from the game process (same trick as mp-ui:
                // Windows always allows the foreground process to hand focus to our overlay HWND).
                hot::hand_foreground_to_overlay();
            }
            None
        }
        "apply_changes" => {
            let cfg = unsafe { (*core::ptr::addr_of!(IPC_CFG)).as_ref()? };
            hot::load_overlay_hotkey(&cfg.home);
            let report = hot::apply_changes_from_disk(&cfg.mods_dir, &cfg.cache_dir, &cfg.home);
            let _ = &cfg.status_dir;
            Some(encode_apply_report(&report))
        }
        "list_mods" => {
            let mods = hot::live_mods_snapshot();
            let count = hot::active_user_mod_count();
            Some(format!(
                "{{\"type\":\"mods_list\",\"mods_count\":{count},\"mods\":{}}}",
                encode_mods_array(&mods)
            ))
        }
        "ping" => Some(String::from("{\"type\":\"pong\"}")),
        _ => None,
    }
}
