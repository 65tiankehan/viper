#![allow(dead_code)]
//! A game the player started from their own runtime or launcher (not from `viper.exe`):
//!
//! - the VIper launcher comes up beside it (`viper.exe --attach <game pid>`, the `viper.exe` the
//!   install pass wrote into `<VIper folder>\launcher.txt`), showing that game;
//! - on runtimes where holding was proven safe, the title is held before its first instruction
//!   until the player presses Play there: the title's entry point jumps through a stub that
//!   waits. It never waits for nothing: no launcher heartbeat (`<VIper folder>\status\<pid>.launcher`,
//!   rewritten every 2 s while the launcher shows this game) within 10 s, the heartbeat stopping
//!   for 10 s, or the file going away (the launcher closed) lets the title go on;
//! - the built-in host mod gets the startup notice ("VIper loaded · N mods · F4 for the menu", in
//!   the player's language, from `<VIper folder>\notice.txt`) in its `VIPER_NOTICE` export and
//!   shows it once the player is in the game (for every game, `viper.exe`'s too).
//!
//! A game `viper.exe` started has `VIPER_FROM_LAUNCHER=1` in its environment: no launcher, no hold.

use super::*;

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn CreateProcessW(
        app: *const u16,
        cmd: *mut u16,
        pa: H,
        ta: H,
        inherit: i32,
        flags: u32,
        env: H,
        cwd: *const u16,
        si: *const StartupInfo,
        pi: *mut ProcessInfo,
    ) -> i32;
    fn CreateEventW(sa: H, manual: i32, initial: i32, name: *const u16) -> H;
    fn SetEvent(h: H) -> i32;
    fn WaitForSingleObject(h: H, ms: u32) -> u32;
    fn GetCommandLineW() -> *const u16;
    fn GetCurrentDirectoryW(n: u32, b: *mut u16) -> u32;
    fn GetFileAttributesW(p: *const u16) -> u32;
    fn K32GetMappedFileNameW(p: H, a: usize, b: *mut u16, n: u32) -> u32;
    fn QueryDosDeviceW(d: *const u16, b: *mut u16, n: u32) -> u32;
}

#[repr(C)]
struct StartupInfo {
    cb: u32,
    rest: [u8; 100],
}

#[repr(C)]
struct ProcessInfo {
    process: H,
    thread: H,
    pid: u32,
    tid: u32,
}

/// The launcher must show a heartbeat this soon, and keep it this fresh, or the title goes on.
pub const LAUNCHER_TIMEOUT_MS: u64 = 10_000;
/// The mod the notice leaves out of its count (it is VIper itself).
const HOST_MOD: &str = "viper_hotload.dll";

/// The Play event (`Local\VIperPlay-<pid>`, manual reset); 0 when nothing is held.
static PLAY_EVENT: AtomicU64 = AtomicU64::new(0);
/// `<VIper folder>\status\<pid>.launcher`, set once before the entry point is patched.
static mut HEARTBEAT_FILE: Option<String> = None;

/// `viper.exe` started this game.
pub fn started_by_viper() -> bool {
    env("VIPER_FROM_LAUNCHER").is_some()
}

/// The notice text for `count` mods: `notice.txt` holds `<n>\t<text>` lines (and `*\t<text>` for
/// any other count), written by the launcher in the player's language.
pub fn notice_for(text: &str, count: usize) -> Option<String> {
    let n = format!("{count}");
    let mut other = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once('\t') else { continue };
        let v = v.trim_end_matches('\r');
        if k == n {
            return Some(v.into());
        }
        if k == "*" {
            other = Some(v.replace("{n}", &n));
        }
    }
    other
}

/// Reads the user-configured primary overlay hotkey from `{home}\overlay_hotkey.txt` (default `"F10"`).
pub fn overlay_hotkey_label(home: &str) -> String {
    match read_file(&format!("{home}\\overlay_hotkey.txt"), 256) {
        Some(b) => {
            let raw = String::from_utf8_lossy(&b);
            let s = raw.trim();
            if s.is_empty() || s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("unbound") {
                String::from("none")
            } else {
                String::from(s)
            }
        }
        None => String::from("F10"),
    }
}

/// Path to the optional VIper Mod Manager executable (`mod-manager.txt`, falling back to legacy
/// `launcher.txt`). `None` when running the standalone VIper framework without the mod manager.
fn manager_exe(home: &str) -> Option<String> {
    for file in ["mod-manager.txt", "launcher.txt"] {
        if let Some(exe) = read_file(&format!("{home}\\{file}"), 4096)
            .map(|b| String::from(String::from_utf8_lossy(&b).trim()))
            .filter(|p| !p.is_empty())
        {
            return Some(exe);
        }
    }
    None
}

/// The startup notice for the mods loaded (the host mod left out of the count).
pub fn notice(home: &str, mods: &[String]) -> String {
    let count = mods.iter().filter(|m| !m.eq_ignore_ascii_case(HOST_MOD)).count();
    read_file(&format!("{home}\\notice.txt"), 64 * 1024)
        .and_then(|b| notice_for(&String::from_utf8_lossy(&b), count))
        .unwrap_or_else(|| {
            if manager_exe(home).is_none() {
                return format!("VIper loaded \u{b7} {count} mods \u{b7} F4 for Trainer");
            }
            let hk = overlay_hotkey_label(home);
            if hk.eq_ignore_ascii_case("none") || hk.eq_ignore_ascii_case("Ctrl+R") {
                format!("VIper loaded \u{b7} {count} mods \u{b7} Ctrl+R for VIper")
            } else {
                format!("VIper loaded \u{b7} {count} mods \u{b7} {hk} or Ctrl+R for VIper")
            }
        })
}

/// Whether to hold this runtime's title until Play. `VIPER_HOLD=0` / `1` decides; otherwise only
/// the runtimes where a held title was tested and came through.
pub fn hold_wanted(runtime_exe: &str, via: &str) -> bool {
    match env("VIPER_HOLD").as_deref() {
        Some("0") => return false,
        Some("1") => return true,
        _ => {}
    }
    hold_proven(runtime_exe, via)
}

/// The runtimes a held title was tested on (see `docs/architecture.md`, "A game started without
/// viper.exe").
pub fn hold_proven(runtime_exe: &str, via: &str) -> bool {
    let _ = (runtime_exe, via);
    false
}

/// The entry point of the mapped game at `base`, if it is the usual start (`sub rsp,28h;
/// call rel32; add rsp,28h; jmp`) at an 8-byte boundary: `(address, call target)`.
fn entry_of(base: usize) -> Option<(usize, usize)> {
    let nt = unsafe { core::ptr::read_unaligned((base + 0x3C) as *const u32) } as usize;
    let mut rva = unsafe { core::ptr::read_unaligned((base + nt + 0x28) as *const u32) } as usize;
    if rva == 0 {
        // The runtime zeroed it in the mapped header (it calls the entry itself): the build's.
        rva = viper_layout::game::ENTRY_RVA as usize;
    }
    let ep = base + rva;
    let b = unsafe { core::slice::from_raw_parts(ep as *const u8, 13) };
    if ep % 8 != 0 || b[..5] != [0x48, 0x83, 0xEC, 0x28, 0xE8] || b[9..13] != [0x48, 0x83, 0xC4, 0x28] {
        return None;
    }
    let rel = i32::from_le_bytes([b[5], b[6], b[7], b[8]]) as isize;
    Some((ep, (ep as isize + 9 + rel) as usize))
}

/// The stub the entry point jumps to: calls [`hold`] (argument registers kept), then does what
/// the entry's first two instructions did (`sub rsp,28h; call target` returning to `ep + 9`).
fn stub_code(hold_fn: u64, ep: u64, target: u64) -> Vec<u8> {
    let mut c = Vec::new();
    c.extend_from_slice(&[0x51, 0x52, 0x41, 0x50, 0x41, 0x51]); // push rcx, rdx, r8, r9
    c.extend_from_slice(&[0x48, 0x83, 0xEC, 0x28]); // sub rsp, 28h
    c.extend_from_slice(&[0x48, 0xB8]); // mov rax, hold
    c.extend_from_slice(&hold_fn.to_le_bytes());
    c.extend_from_slice(&[0xFF, 0xD0]); // call rax
    c.extend_from_slice(&[0x48, 0x83, 0xC4, 0x28]); // add rsp, 28h
    c.extend_from_slice(&[0x41, 0x59, 0x41, 0x58, 0x5A, 0x59]); // pop r9, r8, rdx, rcx
    c.extend_from_slice(&[0x48, 0x83, 0xEC, 0x28]); // sub rsp, 28h (the entry's own)
    c.extend_from_slice(&[0x48, 0xB8]); // mov rax, ep + 9
    c.extend_from_slice(&(ep + 9).to_le_bytes());
    c.push(0x50); // push rax: where the entry's call returns
    c.extend_from_slice(&[0x48, 0xB8]); // mov rax, target
    c.extend_from_slice(&target.to_le_bytes());
    c.extend_from_slice(&[0xFF, 0xE0]); // jmp rax
    c
}

/// Holds the title (on its own thread, at its entry point) until Play or until the launcher is
/// gone; see the module docs.
extern "system" fn hold() {
    let ev = PLAY_EVENT.load(Ordering::Acquire) as H;
    if ev.is_null() {
        return;
    }
    // SAFETY: written before the entry point was patched, never again.
    let Some(file) = (unsafe { (*core::ptr::addr_of!(HEARTBEAT_FILE)).as_ref() }) else {
        return;
    };
    log!("the title is held at its entry point until Play in the launcher");
    let t0 = now_ms();
    let mut seen = false;
    loop {
        if unsafe { WaitForSingleObject(ev, 250) } == 0 {
            log!("Play: the title goes on after {} ms", now_ms() - t0);
            return;
        }
        match file_age_ms(file) {
            Some(age) if age < LAUNCHER_TIMEOUT_MS => seen = true,
            Some(_) => {
                log!("the launcher stopped answering: the title goes on after {} ms", now_ms() - t0);
                return;
            }
            None if seen => {
                log!("the launcher closed: the title goes on after {} ms", now_ms() - t0);
                return;
            }
            None if now_ms() - t0 > LAUNCHER_TIMEOUT_MS => {
                log!("no launcher within {} s: the title goes on", LAUNCHER_TIMEOUT_MS / 1000);
                return;
            }
            None => {}
        }
    }
}

/// Patches the title's entry point to go through [`hold`]. Only before the runtime has bound the
/// game's imports (so the entry has not run). `false`: not held (logged).
pub fn arm_hold(base: usize, home: &str) -> bool {
    let pid = unsafe { GetCurrentProcessId() };
    let Some((ep, target)) = entry_of(base) else {
        let nt = unsafe { core::ptr::read_unaligned((base + 0x3C) as *const u32) } as usize;
        let mut rva = unsafe { core::ptr::read_unaligned((base + nt + 0x28) as *const u32) } as usize;
        if rva == 0 {
            rva = viper_layout::game::ENTRY_RVA as usize;
        }
        let b = unsafe { core::slice::from_raw_parts((base + rva) as *const u8, 16) };
        log!("the game's entry point (rva {rva:#x}) is not the usual start ({b:02x?}): the title is not held");
        return false;
    };
    let Some(page) = alloc_near(base, &[ep as u64]) else {
        log!("no memory near the game for the hold stub: the title is not held");
        return false;
    };
    let ev = unsafe { CreateEventW(core::ptr::null_mut(), 1, 0, wide(&format!("Local\\VIperPlay-{pid}")).as_ptr()) };
    if ev.is_null() {
        log!("could not create the Play event (error {}): the title is not held", last_error());
        return false;
    }
    unsafe { HEARTBEAT_FILE = Some(format!("{home}\\status\\{pid}.launcher")) };
    PLAY_EVENT.store(ev as u64, Ordering::Release);
    let code = stub_code(hold as extern "system" fn() as usize as u64, ep as u64, target as u64);
    unsafe {
        core::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len());
        let mut old = 0u32;
        VirtualProtect(page, 0x1_0000, PAGE_EXECUTE_READ, &mut old);
        FlushInstructionCache(GetCurrentProcess(), page, code.len());
    }
    let now = qword(ep as u64);
    let rel = (page as i64 - (ep as i64 + 5)) as i32;
    let mut new = now.to_le_bytes();
    new[0] = 0xE9;
    new[1..5].copy_from_slice(&rel.to_le_bytes());
    let p = vl::QwordPatch {
        at: ep as u64,
        old: now,
        new: u64::from_le_bytes(new),
    };
    if !write_qword(&p) {
        log!("the entry point changed under us: the title is not held");
        PLAY_EVENT.store(0, Ordering::Release);
        return false;
    }
    log!("the title will wait at its entry point ({ep:#x}) for Play in the launcher (at most {} s without it)", LAUNCHER_TIMEOUT_MS / 1000);
    true
}

/// Lets a held title go (the launcher could not be started).
pub fn release() {
    let ev = PLAY_EVENT.load(Ordering::Acquire) as H;
    if !ev.is_null() {
        unsafe { SetEvent(ev) };
    }
}

/// Starts `viper-mod-manager.exe --overlay --pid <pid> --mods <count>` silently in the background
/// (the path in `<home>\mod-manager.txt` or legacy `launcher.txt`). Returns `false` silently when
/// running standalone without the mod manager.
pub fn start_overlay(home: &str, mods_count: usize) -> bool {
    let pid = unsafe { GetCurrentProcessId() };
    let Some(exe) = manager_exe(home) else {
        log!("no mod-manager.txt in the VIper folder: running standalone without in-game overlay");
        return false;
    };
    let dir = exe.rsplit_once('\\').map(|(d, _)| String::from(d)).unwrap_or_default();
    let app = wide(&exe);
    let cwd = wide(&dir);
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    for flags in [CREATE_BREAKAWAY_FROM_JOB | CREATE_NO_WINDOW, CREATE_NO_WINDOW] {
        let mut cmd = wide(&format!("\"{exe}\" --overlay --pid {pid} --mods {mods_count}"));
        let mut si = StartupInfo { cb: 104, rest: [0; 100] };
        si.cb = core::mem::size_of::<StartupInfo>() as u32;
        let mut pi = ProcessInfo {
            process: core::ptr::null_mut(),
            thread: core::ptr::null_mut(),
            pid: 0,
            tid: 0,
        };
        let ok = unsafe {
            CreateProcessW(
                app.as_ptr(),
                cmd.as_mut_ptr(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                0,
                flags,
                core::ptr::null_mut(),
                if dir.is_empty() { core::ptr::null() } else { cwd.as_ptr() },
                &si,
                &mut pi,
            )
        } != 0;
        if ok {
            unsafe {
                CloseHandle(pi.thread);
                CloseHandle(pi.process);
            }
            log!("started the in-game VIper overlay host: {exe} (process {})", pi.pid);
            return true;
        }
        log!("could not start overlay host {exe} (flags {flags:#x}, error {})", last_error());
    }
    false
}

/// Starts `viper-mod-manager.exe --attach <pid>` (the path in `<home>\mod-manager.txt` or legacy
/// `launcher.txt`), out of the runtime's job when the job allows it.
#[allow(dead_code)]
pub fn start_launcher(home: &str) -> bool {
    let pid = unsafe { GetCurrentProcessId() };
    let Some(exe) = manager_exe(home) else {
        log!("no mod-manager.txt in the VIper folder: mod manager is not started");
        return false;
    };
    let dir = exe.rsplit_once('\\').map(|(d, _)| String::from(d)).unwrap_or_default();
    let app = wide(&exe);
    let cwd = wide(&dir);
    for flags in [0x0100_0000u32 /* CREATE_BREAKAWAY_FROM_JOB */, 0] {
        let mut cmd = wide(&format!("\"{exe}\" --attach {pid}"));
        let mut si = StartupInfo { cb: 104, rest: [0; 100] };
        si.cb = core::mem::size_of::<StartupInfo>() as u32;
        let mut pi = ProcessInfo {
            process: core::ptr::null_mut(),
            thread: core::ptr::null_mut(),
            pid: 0,
            tid: 0,
        };
        let ok = unsafe {
            CreateProcessW(
                app.as_ptr(),
                cmd.as_mut_ptr(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                0,
                flags,
                core::ptr::null_mut(),
                if dir.is_empty() { core::ptr::null() } else { cwd.as_ptr() },
                &si,
                &mut pi,
            )
        } != 0;
        if ok {
            unsafe {
                CloseHandle(pi.thread);
                CloseHandle(pi.process);
            }
            log!("started the launcher for this game: {exe} (process {})", pi.pid);
            return true;
        }
        log!("could not start {exe} (flags {flags:#x}, error {})", last_error());
    }
    false
}

/// Splits a Windows command line into its arguments (quotes group, as the C runtime does for paths).
fn args_of(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in cmd.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            ' ' | '\t' if !quoted => {
                if any {
                    out.push(core::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

fn is_file(path: &str) -> bool {
    let a = unsafe { GetFileAttributesW(wide(path).as_ptr()) };
    a != u32::MAX && a & 0x10 == 0
}

/// Returns `true` when the current process is a short-lived runtime helper subcommand
/// (e.g., Darner's `preload`, `nv-profile`, `get-dlss` worker processes) that will never
/// map or run the game image. `viper_core` must exit immediately without rotating logs
/// or mapping mods into these helpers.
pub fn is_helper_subprocess() -> bool {
    let cmd = unsafe { cstr16(GetCommandLineW()) };
    let args = args_of(&cmd);
    let Some(sub) = args.get(1) else {
        return false;
    };
    sub.eq_ignore_ascii_case("preload")
        || sub.eq_ignore_ascii_case("nv-profile")
        || sub.eq_ignore_ascii_case("get-dlss")
}

/// The game executable the player started (its folder is the game folder): the argument on the
/// runtime's command line that names an existing `.exe` other than the runtime itself, else the
/// file behind the game's image mapping. Empty when neither says.
pub fn game_exe(base: usize, runtime_exe: &str) -> String {
    let cmd = unsafe { cstr16(GetCommandLineW()) };
    let mut cwd = [0u16; 520];
    let n = unsafe { GetCurrentDirectoryW(520, cwd.as_mut_ptr()) } as usize;
    let cwd = narrow(&cwd[..n.min(520)]);
    for a in args_of(&cmd).into_iter().skip(1) {
        if !a.to_ascii_lowercase().ends_with(".exe") {
            continue;
        }
        let full = if a.len() > 2 && (a.as_bytes()[1] == b':' || a.starts_with("\\\\")) {
            a
        } else {
            format!("{}\\{a}", cwd.trim_end_matches('\\'))
        };
        if !full.eq_ignore_ascii_case(runtime_exe) && is_file(&full) {
            return full;
        }
    }
    // The mapping's file, `\Device\HarddiskVolume3\...`: back to a drive letter.
    let mut buf = [0u16; 1024];
    let len = unsafe { K32GetMappedFileNameW(GetCurrentProcess(), base, buf.as_mut_ptr(), 1024) } as usize;
    let dev_path = narrow(&buf[..len.min(1024)]);
    if !dev_path.to_ascii_lowercase().ends_with(".exe") {
        return String::new();
    }
    for d in b'A'..=b'Z' {
        let drive = format!("{}:", d as char);
        let mut target = [0u16; 512];
        let n = unsafe { QueryDosDeviceW(wide(&drive).as_ptr(), target.as_mut_ptr(), 512) } as usize;
        if n == 0 {
            continue;
        }
        let dev = narrow(&target[..n]);
        if !dev.is_empty() && dev_path.len() > dev.len() && dev_path[..dev.len()].eq_ignore_ascii_case(&dev) && dev_path.as_bytes()[dev.len()] == b'\\' {
            return format!("{drive}{}", &dev_path[dev.len()..]);
        }
    }
    String::new()
}
