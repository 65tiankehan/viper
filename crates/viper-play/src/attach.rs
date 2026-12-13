//! The launcher beside a game the player started without `viper.exe` (from their own runtime or
//! launcher). The core starts `viper.exe --attach <game pid>` when it loads into such a game
//! (`loader/core/src/attach.rs`); a launcher already open gets the pid instead (`WM_COPYDATA`,
//! "attach:<pid>") and switches to that game.
//!
//! While it shows that game, the launcher rewrites `<VIper folder>\status\<pid>.launcher` every
//! 2 s. A title the core holds at its entry point waits for Play (`Local\VIperPlay-<pid>`); it
//! goes on by itself when that file is gone or stale for 10 s (the launcher closed or hangs), so
//! the game never waits for nothing. Play releases it, brings the game to the front and closes
//! the launcher.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The command-line option the core starts the launcher with.
pub const ARG: &str = "--attach";
/// `WM_COPYDATA` text an already-open launcher gets: `attach:<pid>`.
pub const COPYDATA_PREFIX: &str = "attach:";
/// How often the heartbeat file is rewritten (the core lets the title go after 10 s without).
const HEARTBEAT_SECS: u64 = 2;

/// The game this launcher shows (0: none; the launcher's own Play starts a game as usual).
pub static ATTACHED: AtomicU32 = AtomicU32::new(0);
static HEARTBEAT_STARTED: AtomicBool = AtomicBool::new(false);

/// `--attach <pid>` in `args`.
pub fn pid_from_args(args: &[std::ffi::OsString]) -> Option<u32> {
    let i = args.iter().position(|a| a == ARG)?;
    args.get(i + 1)?.to_str()?.trim().parse().ok().filter(|&p| p != 0)
}

/// The pid in a `WM_COPYDATA` text.
pub fn pid_from_copydata(bytes: &[u8]) -> Option<u32> {
    std::str::from_utf8(bytes)
        .ok()?
        .trim_end_matches('\0')
        .strip_prefix(COPYDATA_PREFIX)?
        .trim()
        .parse()
        .ok()
        .filter(|&p| p != 0)
}

/// The arguments without `--attach <pid>` (the launcher's own options stay).
pub fn without_attach(args: &[std::ffi::OsString]) -> Vec<std::ffi::OsString> {
    let mut out = Vec::new();
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        if a == ARG {
            skip = true;
            continue;
        }
        out.push(a.clone());
    }
    out
}

fn heartbeat_file(pid: u32) -> Option<PathBuf> {
    viper_patch::loader::home().map(|h| h.join(viper_patch::loader::STATUS_DIR).join(format!("{pid}.launcher")))
}

fn beat(pid: u32) {
    if let Some(f) = heartbeat_file(pid) {
        let _ = std::fs::create_dir_all(f.parent().unwrap_or(&f));
        let _ = std::fs::write(&f, format!("{}", std::process::id()));
    }
}

fn forget(pid: u32) {
    if let Some(f) = heartbeat_file(pid) {
        let _ = std::fs::remove_file(f);
    }
}

/// Shows game `pid` from now on: the heartbeat starts at once (the core waits at most 10 s for
/// it). A game shown before is let go (its title is not held any more).
pub fn attach(pid: u32) {
    beat(pid);
    let before = ATTACHED.swap(pid, Ordering::AcqRel);
    if before != 0 && before != pid {
        play_event(before);
        forget(before);
    }
    println!("attach         showing the game in process {pid} (started without viper.exe)");
    if !HEARTBEAT_STARTED.swap(true, Ordering::AcqRel) {
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(HEARTBEAT_SECS));
            let pid = ATTACHED.load(Ordering::Acquire);
            if pid == 0 {
                continue;
            }
            if alive(pid) {
                beat(pid);
            } else {
                println!("attach         the game in process {pid} ended");
                let _ = ATTACHED.compare_exchange(pid, 0, Ordering::AcqRel, Ordering::Acquire);
                forget(pid);
            }
        });
    }
}

/// The game executable of the attached game `pid`, from its status file (the core writes it
/// right after it started this launcher; waits up to `wait` for it).
pub fn game_exe(pid: u32, wait: std::time::Duration) -> Option<PathBuf> {
    let home = viper_patch::loader::home()?;
    let until = std::time::Instant::now() + wait;
    loop {
        if let Some(s) = viper_patch::loader::status_of(&home, pid).filter(|s| !s.game_exe.is_empty()) {
            return Some(PathBuf::from(s.game_exe)).filter(|p| p.is_file());
        }
        if std::time::Instant::now() >= until {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Play for the attached game: lets a held title go, brings the game's window to the front, and
/// returns its PID so the launcher can supervise phone surfaces until it exits.
/// `None`: no game attached (Play starts one as usual).
pub fn play() -> Option<u32> {
    let pid = ATTACHED.swap(0, Ordering::AcqRel);
    if pid == 0 {
        return None;
    }
    println!("attach         Play: the game in process {pid} goes on");
    play_event(pid);
    forget(pid);
    front(pid);
    Some(pid)
}

/// Waits until process `pid` exits (used to keep the 3D phone surface host and periodic beta log
/// uploader alive for an attached game and cleanly terminate them as soon as the game closes).
/// Returns the Windows process exit code when available.
#[cfg(windows)]
pub fn wait_exit(pid: u32) -> Option<i32> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    };
    // SAFETY: handle is opened and closed cleanly within this function.
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        WaitForSingleObject(h, INFINITE);
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok.then_some(code as i32)
    }
}

#[cfg(not(windows))]
pub fn wait_exit(_pid: u32) -> Option<i32> {
    None
}

/// The launcher is closing: a held title goes on at once (not 10 s later).
pub fn let_go() {
    let pid = ATTACHED.swap(0, Ordering::AcqRel);
    if pid != 0 {
        forget(pid);
    }
}

#[cfg(windows)]
fn play_event(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    let name: Vec<u16> = format!("Local\\VIperPlay-{pid}\0").encode_utf16().collect();
    // SAFETY: a NUL-terminated name; the handle is closed here.
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if !h.is_null() {
            SetEvent(h);
            CloseHandle(h);
        }
    }
}
#[cfg(not(windows))]
fn play_event(_: u32) {}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    // SAFETY: plain process queries; the handle is closed here.
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return false;
        }
        let r = WaitForSingleObject(h, 0);
        CloseHandle(h);
        r == WAIT_TIMEOUT
    }
}
#[cfg(not(windows))]
fn alive(_: u32) -> bool {
    false
}

#[cfg(windows)]
fn front(pid: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_RESTORE};
    // The game's window may come a moment after the title goes on.
    std::thread::spawn(move || {
        for _ in 0..40 {
            if let Some(w) = crate::ui::game_window(pid) {
                // SAFETY: a window handle just found.
                unsafe {
                    ShowWindow(w, SW_RESTORE);
                    SetForegroundWindow(w);
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
}
#[cfg(not(windows))]
fn front(_: u32) {}

/// Hands `pid` to a launcher that is already open (its window is titled "VIper"). `false`: none
/// answered.
#[cfg(windows)]
pub fn forward(pid: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SendMessageTimeoutW, SMTO_ABORTIFHUNG};
    #[repr(C)]
    struct CopyData {
        data: usize,
        len: u32,
        ptr: *const u8,
    }
    let title: Vec<u16> = "VIper\0".encode_utf16().collect();
    let text = format!("{COPYDATA_PREFIX}{pid}");
    let cd = CopyData {
        data: 0x5649_5045, // "VIPE"
        len: text.len() as u32,
        ptr: text.as_ptr(),
    };
    // SAFETY: WM_COPYDATA with a struct and text that live through the synchronous call.
    unsafe {
        let w = FindWindowW(std::ptr::null(), title.as_ptr());
        if w.is_null() {
            return false;
        }
        let mut res = 0usize;
        SendMessageTimeoutW(w, 0x004A, 0, &cd as *const CopyData as isize, SMTO_ABORTIFHUNG, 5000, &mut res) != 0
            && res == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn attach_arguments_and_copydata() {
        let args: Vec<OsString> = ["--attach", "4242", "--offline"].iter().map(OsString::from).collect();
        assert_eq!(pid_from_args(&args), Some(4242));
        assert_eq!(without_attach(&args), [OsString::from("--offline")]);
        assert_eq!(pid_from_args(&[OsString::from("--attach")]), None);
        assert_eq!(pid_from_args(&[OsString::from("--attach"), OsString::from("0")]), None);
        assert_eq!(pid_from_copydata(b"attach:77"), Some(77));
        assert_eq!(pid_from_copydata(b"attach:77\0"), Some(77));
        assert_eq!(pid_from_copydata(b"focus"), None);
    }
}
