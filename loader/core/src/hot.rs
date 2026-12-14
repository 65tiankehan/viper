#![allow(dead_code)]
//! Hot-reload-first dynamic mod host inside `viper_core.dll`.
//!
//! Instead of chaining mods statically via `hook_resume`, `viper_core` owns the single
//! `Cheat_ProcessPadInput` hook entry (`viper_core_input_hook`) and dispatches every loaded mod
//! from a lock-free `AtomicUsize` table (`MOD_ENTRIES`, up to [`vl::MAX_MODS`]). Every mod's
//! `hook_resume` points at [`core_mod_resume`], which returns straight back here.
//!
//! On every hook call (`__viper_core_dispatch`), this module:
//! 1. Polls the root overlay keybind (`F10`, `Ctrl+R`, or `Cmd/Win+R`) and signals the IPC
//!    thread to toggle the in-game VIper overlay (handing foreground to the overlay window).
//! 2. While the overlay is open, publishes `bus::OVERLAY_LAUNCHER` and extends
//!    `bus.header.menu_block_until_ms` so `viper_kbm` and the built-in host mod suppress game
//!    controls cleanly.
//! 3. Drains any queued `ApplyPlan` prepared by the IPC thread (adding, unloading, replacing, or
//!    in-place config-reloading mods) **on the hook thread** so `on_unload` / `viper_reload_config`
//!    run safely on a game thread.
//! 4. Invokes every active mod's `viper_input_hook`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use viper_layout::{
    game, link_offsets as lo, GameTable, CONFIG_SIZE, EARLY_EXPORT, GAME_TABLE_EXPORT,
    HOME_DIR_EXPORT, HOME_DIR_LEN, HOOK_EXPORT, IMPORT_COUNT, LINK_EXPORT, RELOAD_CONFIG_EXPORT,
    UNLOAD_EXPORT,
};
use viper_loader as vl;
use viper_rt::bus;
use viper_rt::hot::{self as rthot, LinkValues};

use super::*;

type EntryFn = extern "C" fn();
type UnloadFn = extern "C" fn() -> i32;
type ReloadConfigFn = extern "C" fn() -> i32;

/// Where `viper_core_input_hook` jumps after `__viper_core_dispatch` returns (the relocated game
/// prologue trampoline). Written once before hooking `Cheat_ProcessPadInput`.
#[no_mangle]
pub static CORE_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);

/// Active mod hook entries (`viper_input_hook`), read lock-free on every hook call.
static MOD_ENTRIES: [AtomicUsize; vl::MAX_MODS] = [const { AtomicUsize::new(0) }; vl::MAX_MODS];

/// Game base and resolved IAT slots, recorded once when `viper_core` attaches.
static GAME_BASE: AtomicUsize = AtomicUsize::new(0);
static GAME_IMPORTS: [AtomicU64; IMPORT_COUNT] = [const { AtomicU64::new(0) }; IMPORT_COUNT];

/// Overlay state reported by `viper.exe --overlay` over the named pipe.
static OVERLAY_OPEN: AtomicBool = AtomicBool::new(false);
static OVERLAY_OWNER: AtomicU8 = AtomicU8::new(bus::OVERLAY_NONE);
static OVERLAY_HEARTBEAT_MS: AtomicU64 = AtomicU64::new(0);
static OVERLAY_PID: AtomicU32 = AtomicU32::new(0);
static OVERLAY_HWND: AtomicU64 = AtomicU64::new(0);
/// Whether we previously wrote a non-zero overlay state to the bus (so we clear it once on close).
static BUS_WAS_OPEN: AtomicBool = AtomicBool::new(false);
/// Cached bus block address once discovered (`0` = not yet found).
static CACHED_BUS: AtomicUsize = AtomicUsize::new(0);

/// Loads the user-configured primary overlay hotkey from `{home}\overlay_hotkey.txt` into
/// `ROOT_KEY` (default `F10`; `"none"` disables the primary chord while keeping `Ctrl+R`).
pub fn load_overlay_hotkey(home: &str) {
    let primary = match read_file(&format!("{home}\\overlay_hotkey.txt"), 256) {
        Some(b) => {
            let raw = String::from_utf8_lossy(&b);
            let s = raw.trim();
            if s.is_empty() || s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("unbound") {
                None
            } else {
                viper_rt::keys::parse_bindings(s)
                    .ok()
                    .and_then(|v| v.first().copied())
                    .map(|c| vl::OverlayChord::new(c.key.vk(), c.ctrl, c.shift, c.alt))
                    .or(Some(vl::OverlayChord::DEFAULT))
            }
        }
        None => Some(vl::OverlayChord::DEFAULT),
    };
    let mut rk = ROOT_KEY.lock();
    if rk.primary() != primary {
        rk.set_primary(primary);
    }
}

/// Serializes access to `ROOT_KEY` and `PENDING_PLAN` on the hook thread.
static DISPATCH_GUARD: AtomicBool = AtomicBool::new(false);
static RELOAD_PENDING: AtomicBool = AtomicBool::new(false);

/// Simple spinlock for cross-thread sharing of `LIVE_MODS` / `PENDING_PLAN` / `LAST_REPORT`.
struct SpinLock<T> {
    locked: AtomicBool,
    val: core::cell::UnsafeCell<T>,
}
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    const fn new(v: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            val: core::cell::UnsafeCell::new(v),
        }
    }
    fn lock(&self) -> SpinGuard<'_, T> {
        while self.locked.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        SpinGuard { lock: self }
    }
}

struct SpinGuard<'a, T> {
    lock: &'a SpinLock<T>,
}
impl<T> core::ops::Deref for SpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.lock.val.get() }
    }
}
impl<T> core::ops::DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.lock.val.get() }
    }
}
impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}

/// Metadata for one live mod managed by `viper_core`.
#[derive(Clone)]
pub struct LiveMod {
    pub file: String,
    pub slot: usize,
    pub base: usize,
    pub link: usize,
    pub entry: usize,
    pub unload: Option<usize>,
    pub reload_config: Option<usize>,
    pub early: Option<usize>,
    pub dll_hash: u64,
    pub config_hash: u64,
    pub viper_toml_hash: u64,
    pub generation: u32,
    pub legacy_paths: bool,
    pub needs_restart: bool,
}

/// One prepared mod DLL ready to be linked and swapped on the hook thread.
struct PreparedMod {
    file: String,
    base: usize,
    link: usize,
    entry: usize,
    unload: Option<usize>,
    reload_config: Option<usize>,
    early: Option<usize>,
    table_slot: Option<usize>,
    home_slot: Option<usize>,
    dll_hash: u64,
    config: Vec<u8>,
    config_hash: u64,
    viper_toml_hash: u64,
}

enum PlanOp {
    Add {
        slot: usize,
        prepared: PreparedMod,
    },
    Remove {
        slot: usize,
        file: String,
    },
    Replace {
        slot: usize,
        prepared: PreparedMod,
    },
    ReloadConfig {
        slot: usize,
        file: String,
        config: Vec<u8>,
        config_hash: u64,
        viper_toml_hash: u64,
    },
}

struct ApplyPlan {
    home: String,
    ops: Vec<PlanOp>,
    failed: Vec<(String, String)>,
}

#[derive(Default)]
pub struct ApplyReport {
    pub loaded: Vec<String>,
    pub reloaded: Vec<String>,
    pub config_reloaded: Vec<String>,
    pub unloaded: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub needs_restart: Vec<(String, String)>,
    pub mods_count: usize,
}

static LIVE_MODS: SpinLock<Vec<LiveMod>> = SpinLock::new(Vec::new());
static PENDING_PLAN: SpinLock<Option<ApplyPlan>> = SpinLock::new(None);
static LAST_REPORT: SpinLock<Option<ApplyReport>> = SpinLock::new(None);
static PLAN_DONE_EVENT: AtomicU64 = AtomicU64::new(0);
static ROOT_KEY: SpinLock<vl::RootKeyDetector> = SpinLock::new(vl::RootKeyDetector::new());
static HOOK_TICKS: AtomicU64 = AtomicU64::new(0);

/// Every loaded mod's `hook_resume` jumps here, returning cleanly to `__viper_core_dispatch`.
pub extern "C" fn core_mod_resume() {}

// The input hook entry installed at `Cheat_ProcessPadInput` via the near code page thunk.
// Saves all volatile argument registers + XMM0-3 (with proper x64 SEH unwind data), runs
// `__viper_core_dispatch`, restores all registers, and tail-jumps to `CORE_TRAMPOLINE`.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
core::arch::global_asm!(
    ".globl viper_core_input_hook",
    ".seh_proc viper_core_input_hook",
    "viper_core_input_hook:",
    "push rcx",
    ".seh_pushreg rcx",
    "push rdx",
    ".seh_pushreg rdx",
    "push r8",
    ".seh_pushreg r8",
    "push r9",
    ".seh_pushreg r9",
    "sub rsp, 0x68",
    ".seh_stackalloc 0x68",
    ".seh_endprologue",
    "movdqu [rsp + 0x20], xmm0",
    "movdqu [rsp + 0x30], xmm1",
    "movdqu [rsp + 0x40], xmm2",
    "movdqu [rsp + 0x50], xmm3",
    "call {dispatch}",
    "movdqu xmm0, [rsp + 0x20]",
    "movdqu xmm1, [rsp + 0x30]",
    "movdqu xmm2, [rsp + 0x40]",
    "movdqu xmm3, [rsp + 0x50]",
    "add rsp, 0x68",
    "pop r9",
    "pop r8",
    "pop rdx",
    "pop rcx",
    "jmp qword ptr [rip + {tramp}]",
    ".seh_endproc",
    dispatch = sym __viper_core_dispatch,
    tramp = sym CORE_TRAMPOLINE,
);

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
extern "C" {
    pub fn viper_core_input_hook();
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
pub extern "C" fn viper_core_input_hook() {}

// ---- Lazy user32 resolution (keeps viper_core static imports kernel32+ntdll only) ---------------

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> H;
    fn GetProcAddress(m: H, name: *const u8) -> usize;
    fn CreateEventW(sa: H, manual: i32, initial: i32, name: *const u16) -> H;
    fn ResetEvent(h: H) -> i32;
    fn SetEvent(h: H) -> i32;
    fn WaitForSingleObject(h: H, ms: u32) -> u32;
    fn QueryPerformanceCounter(out: *mut i64) -> i32;
    fn QueryPerformanceFrequency(out: *mut i64) -> i32;
}

/// Monotonic millisecond clock matching `viper_rt::sys::now_ms()` (`QPC / QPF`), required for
/// writing shared bus timestamps (`OVERLAY_STATE_OFFSET`, `menu_block_until_ms`).
fn qpc_now_ms() -> u64 {
    let (mut c, mut f) = (0i64, 0i64);
    unsafe {
        QueryPerformanceCounter(&mut c);
        QueryPerformanceFrequency(&mut f);
    }
    if f <= 0 {
        return 0;
    }
    ((c as i128 * 1_000) / f as i128) as u64
}

struct User32 {
    get_foreground_window: unsafe extern "system" fn() -> usize,
    get_window_thread_process_id: unsafe extern "system" fn(usize, *mut u32) -> u32,
    get_async_key_state: unsafe extern "system" fn(i32) -> i16,
    allow_set_foreground_window: unsafe extern "system" fn(u32) -> i32,
    set_foreground_window: unsafe extern "system" fn(usize) -> i32,
}

static USER32_TRIED: AtomicBool = AtomicBool::new(false);
static mut USER32_API: Option<User32> = None;

fn user32() -> Option<&'static User32> {
    if !USER32_TRIED.swap(true, Ordering::AcqRel) {
        unsafe {
            let mut m = GetModuleHandleW(wide("user32.dll").as_ptr());
            if m.is_null() {
                m = LoadLibraryExW(wide("user32.dll").as_ptr(), core::ptr::null_mut(), 0) as H;
            }
            if !m.is_null() {
                let p1 = GetProcAddress(m, b"GetForegroundWindow\0".as_ptr());
                let p2 = GetProcAddress(m, b"GetWindowThreadProcessId\0".as_ptr());
                let p3 = GetProcAddress(m, b"GetAsyncKeyState\0".as_ptr());
                let p4 = GetProcAddress(m, b"AllowSetForegroundWindow\0".as_ptr());
                let p5 = GetProcAddress(m, b"SetForegroundWindow\0".as_ptr());
                if p1 != 0 && p2 != 0 && p3 != 0 && p4 != 0 && p5 != 0 {
                    USER32_API = Some(User32 {
                        get_foreground_window: core::mem::transmute(p1),
                        get_window_thread_process_id: core::mem::transmute(p2),
                        get_async_key_state: core::mem::transmute(p3),
                        allow_set_foreground_window: core::mem::transmute(p4),
                        set_foreground_window: core::mem::transmute(p5),
                    });
                }
            }
        }
    }
    unsafe { (*core::ptr::addr_of!(USER32_API)).as_ref() }
}

/// Whether this game process currently owns the foreground window.
fn game_is_foreground() -> bool {
    let Some(u) = user32() else { return false };
    unsafe {
        let fg = (u.get_foreground_window)();
        if fg == 0 {
            return false;
        }
        let mut pid = 0u32;
        (u.get_window_thread_process_id)(fg, &mut pid);
        pid == GetCurrentProcessId()
    }
}

/// Hands foreground permission (and focus if HWND is known) to the overlay process.
pub fn hand_foreground_to_overlay() {
    let Some(u) = user32() else { return };
    let pid = OVERLAY_PID.load(Ordering::Acquire);
    let hwnd = OVERLAY_HWND.load(Ordering::Acquire) as usize;
    unsafe {
        if pid != 0 {
            (u.allow_set_foreground_window)(pid);
        }
        if hwnd != 0 {
            (u.set_foreground_window)(hwnd);
        }
    }
}

/// Reads the game's double-buffered keyboard table (`KEYBOARD_STATE` / `KEYBOARD_CURRENT`).
fn read_game_key_down(vk: u8) -> bool {
    let base = GAME_BASE.load(Ordering::Acquire);
    if base == 0 {
        return false;
    }
    unsafe {
        let cur = core::ptr::read_volatile((base + game::KEYBOARD_CURRENT as usize) as *const u32);
        let half = (cur & 1) as usize;
        let ptr = (base + game::KEYBOARD_STATE as usize + half * game::KEYBOARD_BUFFER + vk as usize) as *const u8;
        core::ptr::read_volatile(ptr) & 0x80 != 0
    }
}

/// Checks if virtual key `vk` is down (uses `GetAsyncKeyState` when game is foreground, plus game
/// keyboard table fallback so all runtimes work).
fn is_vk_down(vk: u8, use_async: bool) -> bool {
    if use_async {
        if let Some(u) = user32() {
            if (unsafe { (u.get_async_key_state)(vk as i32) } as u16) & 0x8000 != 0 {
                return true;
            }
        }
    }
    read_game_key_down(vk)
}

// ---- Shared bus access from viper_core ----------------------------------------------------------

fn find_bus() -> Option<usize> {
    let cached = CACHED_BUS.load(Ordering::Acquire);
    if cached != 0 {
        return Some(cached);
    }
    for &addr in &bus::ADDRESSES {
        let Some(m) = query(addr) else { continue };
        if m.base != addr || m.region_size < bus::SIZE || (m.protect & 0x04 == 0 && m.protect & 0x40 == 0) {
            continue;
        }
        unsafe {
            let magic = core::ptr::read_volatile(addr as *const u64);
            let version = core::ptr::read_volatile((addr + 8) as *const u32);
            let ready = core::ptr::read_volatile((addr + 24) as *const u32);
            if magic == bus::MAGIC && version == bus::VERSION && ready == 1 {
                CACHED_BUS.store(addr, Ordering::Release);
                return Some(addr);
            }
        }
    }
    None
}

fn update_bus_overlay(open: bool, owner: u8, qpc_ms: u64) {
    let Some(b) = find_bus() else { return };
    unsafe {
        let overlay_slot = &*((b + bus::OVERLAY_STATE_OFFSET) as *const AtomicU64);
        // Offset of `menu_block_until_ms` in `bus::Header` (magic 8 + ver 4 + size 4 + lock 8
        // + ready 4 + pad 4 + next_seq 8 = 40). Must use the exact same QPC clock as
        // `viper_rt::sys::now_ms()`.
        let menu_slot = &*((b + 40) as *const AtomicU64);
        if open {
            let eff_owner = if owner == bus::OVERLAY_NONE {
                bus::OVERLAY_LAUNCHER
            } else {
                owner
            };
            overlay_slot.store(bus::pack_overlay_state(eff_owner, qpc_ms), Ordering::Release);
            menu_slot.fetch_max(qpc_ms.saturating_add(250), Ordering::AcqRel);
            BUS_WAS_OPEN.store(true, Ordering::Release);
        } else if BUS_WAS_OPEN.swap(false, Ordering::AcqRel) {
            overlay_slot.store(0, Ordering::Release);
            menu_slot.store(0, Ordering::Release);
        }
    }
}

// ---- Initial setup & boot-time registration -----------------------------------------------------

/// Initializes the dynamic mod host with the game's base, IAT slots, trampoline, and boot-loaded mods.
pub fn init_host(
    base: usize,
    imports: [u64; IMPORT_COUNT],
    trampoline: u64,
    home: &str,
    boot_mods: Vec<Loaded>,
) {
    GAME_BASE.store(base, Ordering::Release);
    for (slot, val) in GAME_IMPORTS.iter().zip(imports.iter()) {
        slot.store(*val, Ordering::Release);
    }
    CORE_TRAMPOLINE.store(trampoline as usize, Ordering::Release);
    let ev = unsafe { CreateEventW(core::ptr::null_mut(), 1, 0, core::ptr::null()) };
    if !ev.is_null() {
        PLAN_DONE_EVENT.store(ev as u64, Ordering::Release);
    }

    let viper_toml_hash = file_hash(&format!("{home}\\viper.toml"));
    let mut live = LIVE_MODS.lock();
    live.clear();
    for (k, m) in boot_mods.into_iter().enumerate() {
        if k >= vl::MAX_MODS {
            break;
        }
        MOD_ENTRIES[k].store(m.entry, Ordering::Release);
        live.push(LiveMod {
            file: m.file,
            slot: k,
            base: m.base,
            link: m.link,
            entry: m.entry,
            unload: m.unload,
            reload_config: m.reload_config,
            early: m.early,
            dll_hash: m.dll_hash,
            config_hash: rthot::fnv1a(&m.config),
            viper_toml_hash,
            generation: 1,
            legacy_paths: m.home_slot.is_none(),
            needs_restart: false,
        });
    }
}

pub fn set_overlay_peer(pid: u32, hwnd: u64) {
    OVERLAY_PID.store(pid, Ordering::Release);
    OVERLAY_HWND.store(hwnd, Ordering::Release);
}

pub fn set_overlay_state(open: bool, owner: u8) {
    let qpc = qpc_now_ms();
    OVERLAY_OPEN.store(open, Ordering::Release);
    OVERLAY_OWNER.store(if open { owner } else { bus::OVERLAY_NONE }, Ordering::Release);
    OVERLAY_HEARTBEAT_MS.store(qpc, Ordering::Release);
    update_bus_overlay(open, owner, qpc);
}

pub fn live_mods_snapshot() -> Vec<LiveMod> {
    LIVE_MODS.lock().clone()
}

pub fn active_user_mod_count() -> usize {
    LIVE_MODS
        .lock()
        .iter()
        .filter(|m| !m.file.eq_ignore_ascii_case("viper_hotload.dll"))
        .count()
}

/// Main hook dispatcher called on every `Cheat_ProcessPadInput` invocation.
#[no_mangle]
extern "C" fn __viper_core_dispatch() {
    let ticks = HOOK_TICKS.fetch_add(1, Ordering::Relaxed);
    let now = now_ms();
    let qpc = qpc_now_ms();

    // 1. Poll root key + overlay bus state + pending hot-reload plan (one thread at a time).
    if !DISPATCH_GUARD.swap(true, Ordering::Acquire) {
        let overlay_open = OVERLAY_OPEN.load(Ordering::Acquire);
        let hb = OVERLAY_HEARTBEAT_MS.load(Ordering::Acquire);
        let fresh_open = overlay_open && qpc.saturating_sub(hb) <= 2500;
        if overlay_open && !fresh_open {
            // Overlay stopped heartbeating (crashed or killed): release input cleanly.
            OVERLAY_OPEN.store(false, Ordering::Release);
            update_bus_overlay(false, bus::OVERLAY_NONE, qpc);
        } else {
            update_bus_overlay(fresh_open, OVERLAY_OWNER.load(Ordering::Acquire), qpc);
        }

        // Poll F10 / Ctrl+R / Cmd+R as a fallback only when no overlay host is connected; when the
        // overlay host is connected (`OVERLAY_PID != 0`), it polls at 16 ms across loading screens,
        // menus, and in-game without double-toggle races.
        let fg = game_is_foreground();
        let has_overlay = OVERLAY_PID.load(Ordering::Acquire) != 0;
        if !has_overlay && (fg || ticks > 0) {
            let triggered = {
                let mut det = ROOT_KEY.lock();
                if fg {
                    det.poll(now, |vk| is_vk_down(vk, true))
                } else {
                    // Keep edge state synced when unfocused without firing.
                    let _ = det.poll(now, |_| false);
                    None
                }
            };
            if let Some(key) = triggered {
                log!("root key {} pressed: toggling in-game VIper overlay", key.as_str());
                if !fresh_open {
                    hand_foreground_to_overlay();
                }
                super::ipc::notify_toggle(key);
            }
        }

        // Execute queued hot-reload plan safely on the hook thread.
        if RELOAD_PENDING.swap(false, Ordering::AcqRel) {
            let plan = PENDING_PLAN.lock().take();
            if let Some(plan) = plan {
                let report = execute_plan_on_hook_thread(plan);
                *LAST_REPORT.lock() = Some(report);
                let ev = PLAN_DONE_EVENT.load(Ordering::Acquire) as H;
                if !ev.is_null() {
                    unsafe { SetEvent(ev) };
                }
            }
        }
        crate::keyremap::poll_unresolved(ticks);
        DISPATCH_GUARD.store(false, Ordering::Release);
    }

    // 2. Call every active mod's `viper_input_hook` (each returns via `core_mod_resume`).
    for slot in &MOD_ENTRIES {
        let f = slot.load(Ordering::Acquire);
        if f != 0 {
            // SAFETY: a linked mod image that stays mapped; its `hook_resume` is `core_mod_resume`.
            let f: EntryFn = unsafe { core::mem::transmute(f) };
            f();
        }
    }
}

// ---- Hot-reload planning (IPC thread) & execution (hook thread) ---------------------------------

fn file_hash(path: &str) -> u64 {
    read_file(path, 64 * 1024).map_or(0, |b| rthot::fnv1a(&b))
}

fn read_sidecar_config(dir: &str, name: &str) -> Result<Vec<u8>, String> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let toml = format!("{dir}\\{stem}.toml");
    let config = match file_size(&toml) {
        None => Vec::new(),
        Some(n) if n >= CONFIG_SIZE as u64 => {
            return Err(format!("{stem}.toml is {n} bytes; at most {} fit", CONFIG_SIZE - 1));
        }
        Some(_) => read_file(&toml, CONFIG_SIZE).unwrap_or_default(),
    };
    if config.contains(&0) {
        return Err(format!("{stem}.toml contains a NUL byte"));
    }
    if config.len() >= CONFIG_SIZE {
        return Err(format!("{stem}.toml is over 4 KiB"));
    }
    Ok(config)
}

/// Preloads a mod DLL into `cache` (unique per content + generation so `LoadLibraryExW` maps a
/// fresh image even if the same bytes are re-loaded after an earlier unload).
fn preload_mod_dll(
    dir: &str,
    cache: &str,
    name: &str,
    generation: u32,
    viper_toml_hash: u64,
) -> Result<PreparedMod, String> {
    let path = format!("{dir}\\{name}");
    let bytes = read_file(&path, rthot::MAX_DLL)
        .ok_or_else(|| format!("cannot read {name} (error {})", last_error()))?;
    vl::check_mod_file(&bytes).map_err(String::from)?;
    let config = read_sidecar_config(dir, name)?;
    let dll_hash = rthot::fnv1a(&bytes);
    let config_hash = rthot::fnv1a(&config);

    // Unique filename per reload generation so Windows maps a fresh image with fresh statics.
    let copy = format!("{cache}\\{:016x}_g{generation}_{name}", dll_hash);
    if file_size(&copy) != Some(bytes.len() as u64) {
        let tmp = format!("{copy}.{}.tmp", unsafe { GetCurrentProcessId() });
        let (t, c) = (wide(&tmp), wide(&copy));
        if !write_file(&tmp, &bytes) || unsafe { MoveFileExW(t.as_ptr(), c.as_ptr(), 1) } == 0 {
            delete(&tmp);
            if file_size(&copy) != Some(bytes.len() as u64) {
                return Err(format!("cannot write cache copy {copy} (error {})", last_error()));
            }
        }
    }
    let w = wide(&copy);
    let base = unsafe { LoadLibraryExW(w.as_ptr(), core::ptr::null_mut(), 0) };
    if base == 0 {
        return Err(format!("Windows refused to load {name} (error {})", last_error()));
    }
    let (link, entry, unload, reload_config, early, table_slot, home_slot) = unsafe {
        (
            rthot::find_export(base, LINK_EXPORT),
            rthot::find_export(base, HOOK_EXPORT),
            rthot::find_export(base, UNLOAD_EXPORT),
            rthot::find_export(base, RELOAD_CONFIG_EXPORT),
            rthot::find_export(base, EARLY_EXPORT),
            rthot::find_export(base, GAME_TABLE_EXPORT),
            rthot::find_export(base, HOME_DIR_EXPORT),
        )
    };
    let (Some(link), Some(entry)) = (link, entry) else {
        return Err("not a VIper mod (missing VIPER_LINK / viper_input_hook)".into());
    };
    Ok(PreparedMod {
        file: String::from(name),
        base,
        link,
        entry,
        unload,
        reload_config,
        early,
        table_slot,
        home_slot,
        dll_hash,
        config,
        config_hash,
        viper_toml_hash,
    })
}

fn link_prepared(p: &PreparedMod, slot: usize, total: usize, home: &str) -> Result<(), &'static str> {
    let base = GAME_BASE.load(Ordering::Acquire) as u64;
    let mut imports = [0u64; IMPORT_COUNT];
    for (dst, src) in imports.iter_mut().zip(GAME_IMPORTS.iter()) {
        *dst = src.load(Ordering::Acquire);
    }
    let count = (total.max(2) as u16).max(slot as u16 + 1);
    let v = LinkValues {
        game_base: base,
        game_timestamp: game::TIMESTAMP,
        slot: (slot as u16, count),
        imports,
        hook_resume: core_mod_resume as EntryFn as usize as u64,
        config: &p.config,
    };
    unsafe { rthot::fill_link(p.link as *mut u8, &v) }?;
    if let Some(tslot) = p.table_slot {
        unsafe { core::ptr::write_volatile(tslot as *mut u64, &TABLE as *const GameTable as u64) };
    }
    if let Some(hslot) = p.home_slot {
        let w: Vec<u16> = home.encode_utf16().chain([b'\\' as u16, 0]).collect();
        if w.len() <= HOME_DIR_LEN {
            unsafe { core::ptr::copy_nonoverlapping(w.as_ptr(), hslot as *mut u16, w.len()) };
        }
    }
    Ok(())
}

fn write_link_config(link_addr: usize, config: &[u8]) {
    let len = config.len().min(CONFIG_SIZE - 1);
    unsafe {
        let dst = (link_addr + lo::CONFIG) as *mut u8;
        core::ptr::write_bytes(dst, 0, CONFIG_SIZE);
        core::ptr::copy_nonoverlapping(config.as_ptr(), dst, len);
    }
}

/// Scans `%LOCALAPPDATA%\VIper\mods` + `viper.toml`, diffs against currently live mods, preloads
/// any new/updated DLLs on the IPC thread, dispatches the swap/unload/config-reload onto the hook
/// thread, and waits for the [`ApplyReport`].
pub fn apply_changes_from_disk(mods_dir: &str, cache_dir: &str, home: &str) -> ApplyReport {
    let viper_toml_hash = file_hash(&format!("{home}\\viper.toml"));
    let mut disk_names: Vec<String> = list(mods_dir)
        .into_iter()
        .filter(|(n, d)| !d && vl::is_mod_name(n))
        .map(|(n, _)| n)
        .collect();
    disk_names.sort_by_key(|n| n.to_ascii_lowercase());

    // Respect `hotreload\` override so a dev mod never loads twice.
    let hot_names: Vec<String> = mods_dir
        .rsplit_once('\\')
        .map(|(parent, _)| list(&format!("{parent}\\{}", viper_layout::HOT_DIR)))
        .unwrap_or_default()
        .into_iter()
        .filter(|(n, d)| !d && vl::is_mod_name(n))
        .map(|(n, _)| n.to_ascii_lowercase())
        .collect();
    disk_names.retain(|n| {
        n.eq_ignore_ascii_case("viper_hotload.dll") || !hot_names.contains(&n.to_ascii_lowercase())
    });

    let current = LIVE_MODS.lock().clone();
    let mut used_slots = [false; vl::MAX_MODS];
    for m in &current {
        if m.slot < vl::MAX_MODS {
            used_slots[m.slot] = true;
        }
    }

    let mut ops: Vec<PlanOp> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();

    // 1. Removed / disabled mods.
    for m in &current {
        if m.file.eq_ignore_ascii_case("viper_hotload.dll") {
            continue;
        }
        let still_present = disk_names.iter().any(|n| n.eq_ignore_ascii_case(&m.file));
        if !still_present {
            ops.push(PlanOp::Remove {
                slot: m.slot,
                file: m.file.clone(),
            });
            used_slots[m.slot] = false;
        }
    }

    // 2. Added, updated, or config-changed mods.
    for name in &disk_names {
        let existing = current.iter().find(|m| m.file.eq_ignore_ascii_case(name));
        let path = format!("{mods_dir}\\{name}");
        let Some(bytes) = read_file(&path, rthot::MAX_DLL) else {
            failed.push((name.clone(), format!("cannot read {name}")));
            continue;
        };
        let dll_hash = rthot::fnv1a(&bytes);
        let config = match read_sidecar_config(mods_dir, name) {
            Ok(c) => c,
            Err(e) => {
                failed.push((name.clone(), e));
                continue;
            }
        };
        let config_hash = rthot::fnv1a(&config);

        match existing {
            Some(cur) => {
                let dll_changed = cur.dll_hash != dll_hash;
                let cfg_changed = cur.config_hash != config_hash;
                let global_changed = cur.viper_toml_hash != viper_toml_hash;

                if dll_changed {
                    match preload_mod_dll(mods_dir, cache_dir, name, cur.generation + 1, viper_toml_hash) {
                        Ok(prepared) => ops.push(PlanOp::Replace {
                            slot: cur.slot,
                            prepared,
                        }),
                        Err(e) => failed.push((name.clone(), e)),
                    }
                } else if cfg_changed || (global_changed && cur.reload_config.is_some()) {
                    if cur.reload_config.is_some() {
                        ops.push(PlanOp::ReloadConfig {
                            slot: cur.slot,
                            file: cur.file.clone(),
                            config,
                            config_hash,
                            viper_toml_hash,
                        });
                    } else if cfg_changed {
                        // Older SDK mod without `viper_reload_config`: fall back to full hot reload.
                        match preload_mod_dll(mods_dir, cache_dir, name, cur.generation + 1, viper_toml_hash) {
                            Ok(prepared) => ops.push(PlanOp::Replace {
                                slot: cur.slot,
                                prepared,
                            }),
                            Err(e) => failed.push((name.clone(), e)),
                        }
                    }
                }
            }
            None => {
                let Some(free_slot) = used_slots.iter().position(|&u| !u) else {
                    failed.push((name.clone(), format!("maximum of {} mods reached", vl::MAX_MODS)));
                    continue;
                };
                match preload_mod_dll(mods_dir, cache_dir, name, 1, viper_toml_hash) {
                    Ok(prepared) => {
                        used_slots[free_slot] = true;
                        ops.push(PlanOp::Add {
                            slot: free_slot,
                            prepared,
                        });
                    }
                    Err(e) => failed.push((name.clone(), e)),
                }
            }
        }
    }

    let mut report = if ops.is_empty() {
        ApplyReport {
            failed,
            mods_count: active_user_mod_count(),
            ..Default::default()
        }
    } else {
        // Hand the plan to the hook thread and wait for completion.
        let ev = PLAN_DONE_EVENT.load(Ordering::Acquire) as H;
        if !ev.is_null() {
            unsafe { ResetEvent(ev) };
        }
        *LAST_REPORT.lock() = None;
        *PENDING_PLAN.lock() = Some(ApplyPlan {
            home: String::from(home),
            ops,
            failed,
        });
        RELOAD_PENDING.store(true, Ordering::Release);

        let mut got = None;
        // Wait up to 5 seconds for the game hook thread to execute the plan.
        if !ev.is_null() {
            let wait_rc = unsafe { WaitForSingleObject(ev, 5000) };
            if wait_rc == 0 {
                got = LAST_REPORT.lock().take();
            }
        }

        // Fallback if game hasn't reached the input hook yet (e.g. still on boot splash screen):
        // execute right here if the hook hasn't picked it up yet.
        if got.is_none() && RELOAD_PENDING.swap(false, Ordering::AcqRel) {
            if let Some(plan) = PENDING_PLAN.lock().take() {
                log!("apply_changes: input hook idle; executing plan directly");
                got = Some(execute_plan_on_hook_thread(plan));
            }
        }

        got.or_else(|| LAST_REPORT.lock().take()).unwrap_or_else(|| ApplyReport {
            failed: alloc::vec![(
                String::from("viper_core"),
                String::from("Timed out waiting for game frame to apply changes"),
            )],
            mods_count: active_user_mod_count(),
            ..Default::default()
        })
    };

    // Extension seam for sibling frameworks (e.g. native VISE hot-reload / lazy bootstrap).
    on_apply_changes_ext(home, &mut report);
    report
}

/// Extension hook called at the end of every `apply_changes` request (on the IPC thread).
/// Wires native VISE live plugin reload, mid-session lazy bootstrap, and per-mod key remaps into
/// "Apply Changes".
fn on_apply_changes_ext(home: &str, report: &mut ApplyReport) {
    let _ = crate::keyremap::reload(home);
    match crate::vise::apply_changes(home) {
        crate::vise::ApplyOutcome::NoOp => {}
        crate::vise::ApplyOutcome::BootedBuiltin => {
            report.loaded.push(String::from("VISE (built-in)"));
        }
        crate::vise::ApplyOutcome::ReloadedBuiltin => {
            report.reloaded.push(String::from("VISE plugins"));
        }
        crate::vise::ApplyOutcome::ReloadedExternal => {
            report.reloaded.push(String::from("VISE plugins (external)"));
        }
        crate::vise::ApplyOutcome::Failed(code) => {
            report.failed.push((String::from("VISE"), format!("error {code}")));
        }
    }
    let _ = crate::keyremap::reload(home);
}

fn execute_plan_on_hook_thread(plan: ApplyPlan) -> ApplyReport {
    let mut report = ApplyReport {
        failed: plan.failed,
        ..Default::default()
    };
    let mut live = LIVE_MODS.lock();
    let total_after = live.len().max(2);

    for op in plan.ops {
        match op {
            PlanOp::Remove { slot, file } => {
                MOD_ENTRIES[slot].store(0, Ordering::Release);
                if let Some(pos) = live.iter().position(|m| m.slot == slot) {
                    let old = live.remove(pos);
                    if let Some(u) = old.unload {
                        let f: UnloadFn = unsafe { core::mem::transmute(u) };
                        let rc = f();
                        log!("hot-unload {file} (slot {slot}): viper_unload -> {rc}");
                    } else {
                        log!("hot-unload {file} (slot {slot}): no viper_unload export; restart recommended");
                        report.needs_restart.push((
                            file.clone(),
                            String::from("Mod has no unload hook; restart game to fully clean up"),
                        ));
                    }
                }
                report.unloaded.push(file);
            }
            PlanOp::Replace { slot, prepared } => {
                let file = prepared.file.clone();
                let next_gen = live
                    .iter()
                    .find(|m| m.slot == slot)
                    .map_or(1, |m| m.generation + 1);
                if let Err(e) = link_prepared(&prepared, slot, total_after, &plan.home) {
                    report.failed.push((file, String::from(e)));
                    continue;
                }
                MOD_ENTRIES[slot].store(0, Ordering::Release);
                if let Some(pos) = live.iter().position(|m| m.slot == slot) {
                    let old = live.remove(pos);
                    if let Some(u) = old.unload {
                        let f: UnloadFn = unsafe { core::mem::transmute(u) };
                        let rc = f();
                        log!("hot-replace {file}: old gen {} viper_unload -> {rc}", old.generation);
                    } else {
                        log!("hot-replace {file}: old gen {} lacks viper_unload", old.generation);
                        report.needs_restart.push((
                            file.clone(),
                            String::from("Previous build has no unload hook; restart recommended"),
                        ));
                    }
                }
                MOD_ENTRIES[slot].store(prepared.entry, Ordering::Release);
                live.push(LiveMod {
                    file: file.clone(),
                    slot,
                    base: prepared.base,
                    link: prepared.link,
                    entry: prepared.entry,
                    unload: prepared.unload,
                    reload_config: prepared.reload_config,
                    early: prepared.early,
                    dll_hash: prepared.dll_hash,
                    config_hash: prepared.config_hash,
                    viper_toml_hash: prepared.viper_toml_hash,
                    generation: next_gen,
                    legacy_paths: prepared.home_slot.is_none(),
                    needs_restart: false,
                });
                log!("hot-replace {file}: gen {next_gen} live at {:#x}", prepared.base);
                report.reloaded.push(file);
            }
            PlanOp::ReloadConfig {
                slot,
                file,
                config,
                config_hash,
                viper_toml_hash,
            } => {
                if let Some(m) = live.iter_mut().find(|m| m.slot == slot) {
                    write_link_config(m.link, &config);
                    if let Some(rc_fn) = m.reload_config {
                        let f: ReloadConfigFn = unsafe { core::mem::transmute(rc_fn) };
                        let rc = f();
                        log!("config-reload {file} (slot {slot}): viper_reload_config -> {rc}");
                        m.config_hash = config_hash;
                        m.viper_toml_hash = viper_toml_hash;
                        report.config_reloaded.push(file);
                    }
                }
            }
            PlanOp::Add { slot, prepared } => {
                let file = prepared.file.clone();
                if let Err(e) = link_prepared(&prepared, slot, total_after + 1, &plan.home) {
                    report.failed.push((file, String::from(e)));
                    continue;
                }
                MOD_ENTRIES[slot].store(prepared.entry, Ordering::Release);
                // Early-init mods loaded mid-session (e.g. K&M icon movie) still work for actions,
                // but boot-time Scaleform asset swaps only take effect on next game launch.
                let is_early_boot_asset = file.to_ascii_lowercase().contains("kbm");
                if is_early_boot_asset {
                    report.needs_restart.push((
                        file.clone(),
                        String::from("Loaded live, but boot-time button icon prompts require a game restart"),
                    ));
                }
                live.push(LiveMod {
                    file: file.clone(),
                    slot,
                    base: prepared.base,
                    link: prepared.link,
                    entry: prepared.entry,
                    unload: prepared.unload,
                    reload_config: prepared.reload_config,
                    early: prepared.early,
                    dll_hash: prepared.dll_hash,
                    config_hash: prepared.config_hash,
                    viper_toml_hash: prepared.viper_toml_hash,
                    generation: 1,
                    legacy_paths: prepared.home_slot.is_none(),
                    needs_restart: is_early_boot_asset,
                });
                log!("hot-load {file}: live in slot {slot} at {:#x}", prepared.base);
                report.loaded.push(file);
            }
        }
    }

    report.mods_count = live
        .iter()
        .filter(|m| !m.file.eq_ignore_ascii_case("viper_hotload.dll"))
        .count();
    report
}
