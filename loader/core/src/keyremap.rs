//! Per-mod keypress interception and emulation engine (`%LOCALAPPDATA%\VIper\key_remaps.toml`).
//!
//! Allows remapping keys for mods that do not expose VIper's native `[keys]` button API (such as
//! VISE `.asi` plugins or hardcoded `GetAsyncKeyState` callers):
//! - Physical presses of `emulate` are **swallowed** for the target mod only (the game and all
//!   other mods still see them normally).
//! - Pressing `trigger` (single key or chord like `Ctrl+F8`) **emulates** `emulate` ONLY to the
//!   target mod.
//!
//! Mechanism (zero-risk, lock-free hot path):
//! 1. **IAT patching** of `USER32.dll!GetAsyncKeyState` and `USER32.dll!GetKeyState` inside every
//!    loaded module matching an active remap rule, routing through a 2-instruction x64 asm stub
//!    (`mov rdx, [rsp]; jmp handler`) that passes caller RIP to our lock-free filter.
//! 2. **ViceHook / ScriptHookV `keyboardHandlerRegister` wrapping** (only when `ViceHook.dll` or
//!    `ScriptHookV.dll` is loaded and has a verified position-independent x64 prologue), wrapping
//!    each plugin's registered `KeyboardHandler` callback by its module address range so
//!    WndProc-driven `.asi` plugins also receive per-mod swallowed/emulated keys.
//!
//! Note: `.luau` scripts run inside one shared `vise-luau.asi` module, so return-address / module
//! isolation applies at the DLL/ASI boundary (native `.asi` and `.dll` mods).

#![allow(dead_code)]

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use viper_rt::keys::Chord;

type H = *mut c_void;

const MAX_REMAPS: usize = 32;
const MAX_VH_SLOTS: usize = 32;
const MOD_CTRL: u8 = 1 << 0;
const MOD_SHIFT: u8 = 1 << 1;
const MOD_ALT: u8 = 1 << 2;

const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;
const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> H;
    fn GetProcAddress(m: H, name: *const u8) -> usize;
    fn VirtualProtect(addr: usize, size: usize, new_prot: u32, old_prot: *mut u32) -> i32;
    fn VirtualAlloc(addr: usize, size: usize, alloc_type: u32, protect: u32) -> usize;
    fn FlushInstructionCache(proc: H, addr: usize, size: usize) -> i32;
    fn GetCurrentProcess() -> H;
}

type GetKeyStateFn = unsafe extern "system" fn(i32) -> i16;
type KeyboardHandlerFn = unsafe extern "C" fn(u32, u16, u8, i32, i32, i32, i32);
type KeyboardRegisterFn = unsafe extern "C" fn(KeyboardHandlerFn);

static ORIG_GET_ASYNC_KEY_STATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_KEY_STATE: AtomicUsize = AtomicUsize::new(0);
static HAS_ACTIVE_REMAPS: AtomicBool = AtomicBool::new(false);
static HAS_UNRESOLVED_RULES: AtomicBool = AtomicBool::new(false);
static LAST_HOME: SpinCell<String> = SpinCell::new(String::new());
static PARSED_RULES: SpinCell<Vec<RemapRule>> = SpinCell::new(Vec::new());
static PATCHED_IATS: SpinCell<Vec<PatchedIat>> = SpinCell::new(Vec::new());
static VICEHOOK_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static VICEHOOK_HOOKED: AtomicBool = AtomicBool::new(false);
static LAST_POLL_TICK: AtomicU64 = AtomicU64::new(0);

/// Minimal spinlock cell matching `hot.rs` (only used on control/reload path, NEVER on key hot path).
struct SpinCell<T> {
    locked: AtomicBool,
    val: core::cell::UnsafeCell<T>,
}
unsafe impl<T: Send> Sync for SpinCell<T> {}
impl<T> SpinCell<T> {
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
        SpinGuard { cell: self }
    }
}
struct SpinGuard<'a, T> {
    cell: &'a SpinCell<T>,
}
impl<T> core::ops::Deref for SpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.cell.val.get() }
    }
}
impl<T> core::ops::DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.cell.val.get() }
    }
}
impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.cell.locked.store(false, Ordering::Release);
    }
}

#[derive(Clone, Debug)]
struct RemapRule {
    mod_name: String,
    trigger_vk: u8,
    trigger_mods: u8,
    emulate_vk: u8,
    emulate_mods: u8,
}

#[derive(Clone, Copy)]
struct PatchedIat {
    slot_addr: usize,
    orig_fn: usize,
    is_async: bool,
}

/// Lock-free runtime slot read on every intercepted `GetAsyncKeyState` / `GetKeyState` / ViceHook call.
struct RemapSlot {
    active: AtomicBool,
    mod_base: AtomicUsize,
    mod_end: AtomicUsize,
    trigger_vk: AtomicU8,
    trigger_mods: AtomicU8,
    emulate_vk: AtomicU8,
    was_down: AtomicBool,
    vh_emulated_down: AtomicBool,
}

impl RemapSlot {
    const fn empty() -> Self {
        Self {
            active: AtomicBool::new(false),
            mod_base: AtomicUsize::new(0),
            mod_end: AtomicUsize::new(0),
            trigger_vk: AtomicU8::new(0),
            trigger_mods: AtomicU8::new(0),
            emulate_vk: AtomicU8::new(0),
            was_down: AtomicBool::new(false),
            vh_emulated_down: AtomicBool::new(false),
        }
    }
}

static REMAP_SLOTS: [RemapSlot; MAX_REMAPS] = [const { RemapSlot::empty() }; MAX_REMAPS];

// ---- 2-instruction x64 asm caller-RIP thunks ---------------------------------------------------

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
core::arch::global_asm!(
    ".globl viper_remap_get_async_key_state",
    ".p2align 4",
    "viper_remap_get_async_key_state:",
    "mov rdx, [rsp]",
    "jmp {async_handler}",

    ".globl viper_remap_get_key_state",
    ".p2align 4",
    "viper_remap_get_key_state:",
    "mov rdx, [rsp]",
    "jmp {state_handler}",

    async_handler = sym handle_get_async_key_state,
    state_handler = sym handle_get_key_state,
);

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
extern "system" {
    fn viper_remap_get_async_key_state(vkey: i32) -> i16;
    fn viper_remap_get_key_state(vkey: i32) -> i16;
}

#[inline(always)]
fn call_orig_async(vkey: i32) -> i16 {
    let p = ORIG_GET_ASYNC_KEY_STATE.load(Ordering::Acquire);
    if p == 0 {
        return 0;
    }
    let f: GetKeyStateFn = unsafe { core::mem::transmute(p) };
    unsafe { f(vkey) }
}

#[inline(always)]
fn call_orig_state(vkey: i32) -> i16 {
    let p = ORIG_GET_KEY_STATE.load(Ordering::Acquire);
    if p == 0 {
        return 0;
    }
    let f: GetKeyStateFn = unsafe { core::mem::transmute(p) };
    unsafe { f(vkey) }
}

#[inline(always)]
fn trigger_chord_down(trigger_vk: u8, trigger_mods: u8) -> bool {
    let key_down = (call_orig_async(i32::from(trigger_vk)) as u16 & 0x8000) != 0;
    if !key_down {
        return false;
    }
    if (trigger_mods & MOD_CTRL) != 0 && (call_orig_async(0x11) as u16 & 0x8000) == 0 {
        return false;
    }
    if (trigger_mods & MOD_SHIFT) != 0 && (call_orig_async(0x10) as u16 & 0x8000) == 0 {
        return false;
    }
    if (trigger_mods & MOD_ALT) != 0 && (call_orig_async(0x12) as u16 & 0x8000) == 0 {
        return false;
    }
    true
}

extern "system" fn handle_get_async_key_state(vkey: i32, caller_rip: usize) -> i16 {
    if !HAS_ACTIVE_REMAPS.load(Ordering::Relaxed) || vkey <= 0 || vkey > 0xFF {
        return call_orig_async(vkey);
    }
    let vk = vkey as u8;
    for slot in &REMAP_SLOTS {
        if !slot.active.load(Ordering::Acquire) {
            continue;
        }
        let base = slot.mod_base.load(Ordering::Relaxed);
        let end = slot.mod_end.load(Ordering::Relaxed);
        if caller_rip >= base && caller_rip < end && slot.emulate_vk.load(Ordering::Relaxed) == vk {
            let down = trigger_chord_down(
                slot.trigger_vk.load(Ordering::Relaxed),
                slot.trigger_mods.load(Ordering::Relaxed),
            );
            let prev = slot.was_down.swap(down, Ordering::AcqRel);
            return if down && !prev {
                0x8001u16 as i16
            } else if down {
                0x8000u16 as i16
            } else {
                0
            };
        }
    }
    call_orig_async(vkey)
}

extern "system" fn handle_get_key_state(vkey: i32, caller_rip: usize) -> i16 {
    if !HAS_ACTIVE_REMAPS.load(Ordering::Relaxed) || vkey <= 0 || vkey > 0xFF {
        return call_orig_state(vkey);
    }
    let vk = vkey as u8;
    for slot in &REMAP_SLOTS {
        if !slot.active.load(Ordering::Acquire) {
            continue;
        }
        let base = slot.mod_base.load(Ordering::Relaxed);
        let end = slot.mod_end.load(Ordering::Relaxed);
        if caller_rip >= base && caller_rip < end && slot.emulate_vk.load(Ordering::Relaxed) == vk {
            let down = trigger_chord_down(
                slot.trigger_vk.load(Ordering::Relaxed),
                slot.trigger_mods.load(Ordering::Relaxed),
            );
            return if down { 0x8000u16 as i16 } else { 0 };
        }
    }
    call_orig_state(vkey)
}

// ---- ViceHook / ScriptHookV `keyboardHandlerRegister` callback wrappers ------------------------

static VH_ORIG_HANDLERS: [AtomicUsize; MAX_VH_SLOTS] = [const { AtomicUsize::new(0) }; MAX_VH_SLOTS];
static VH_COUNT: AtomicU32 = AtomicU32::new(0);

fn dispatch_vh_slot(
    idx: usize,
    key: u32,
    repeats: u16,
    scan_code: u8,
    is_extended: i32,
    is_with_alt: i32,
    was_down_before: i32,
    is_up_now: i32,
) {
    let orig_addr = VH_ORIG_HANDLERS[idx].load(Ordering::Acquire);
    if orig_addr == 0 {
        return;
    }
    let orig: KeyboardHandlerFn = unsafe { core::mem::transmute(orig_addr) };
    if HAS_ACTIVE_REMAPS.load(Ordering::Relaxed) && key <= 0xFF {
        let vk = key as u8;
        for slot in &REMAP_SLOTS {
            if !slot.active.load(Ordering::Acquire) {
                continue;
            }
            let base = slot.mod_base.load(Ordering::Relaxed);
            let end = slot.mod_end.load(Ordering::Relaxed);
            if orig_addr < base || orig_addr >= end {
                continue;
            }
            let emu_vk = slot.emulate_vk.load(Ordering::Relaxed);
            let trig_vk = slot.trigger_vk.load(Ordering::Relaxed);
            let trig_mods = slot.trigger_mods.load(Ordering::Relaxed);

            // Swallow physical `emulate` key so the plugin never sees it.
            if vk == emu_vk {
                return;
            }
            // Translate `trigger` key events into `emulate` key events for this plugin only.
            if vk == trig_vk {
                let is_up = is_up_now != 0;
                if !is_up {
                    // Verify required modifiers on key-down.
                    let ctrl_ok = (trig_mods & MOD_CTRL) == 0 || (call_orig_async(0x11) as u16 & 0x8000) != 0;
                    let shift_ok = (trig_mods & MOD_SHIFT) == 0 || (call_orig_async(0x10) as u16 & 0x8000) != 0;
                    let alt_ok = (trig_mods & MOD_ALT) == 0 || is_with_alt != 0 || (call_orig_async(0x12) as u16 & 0x8000) != 0;
                    if ctrl_ok && shift_ok && alt_ok {
                        slot.vh_emulated_down.store(true, Ordering::Release);
                        let forward_alt = if (trig_mods & MOD_ALT) != 0 { 0 } else { is_with_alt };
                        unsafe {
                            orig(u32::from(emu_vk), repeats, scan_code, is_extended, forward_alt, was_down_before, 0);
                        }
                        return;
                    }
                } else if slot.vh_emulated_down.swap(false, Ordering::AcqRel) {
                    let forward_alt = if (trig_mods & MOD_ALT) != 0 { 0 } else { is_with_alt };
                    unsafe {
                        orig(u32::from(emu_vk), repeats, scan_code, is_extended, forward_alt, 1, 1);
                    }
                    return;
                }
            }
        }
    }
    unsafe { orig(key, repeats, scan_code, is_extended, is_with_alt, was_down_before, is_up_now) };
}

macro_rules! vh_wrappers {
    ($($n:ident = $i:expr),* $(,)?) => {
        $(
            unsafe extern "C" fn $n(k: u32, r: u16, s: u8, e: i32, a: i32, w: i32, u: i32) {
                dispatch_vh_slot($i, k, r, s, e, a, w, u);
            }
        )*
        const VH_WRAPPERS: [KeyboardHandlerFn; MAX_VH_SLOTS] = [ $($n),* ];
    };
}

vh_wrappers!(
    vh_w0 = 0, vh_w1 = 1, vh_w2 = 2, vh_w3 = 3, vh_w4 = 4, vh_w5 = 5, vh_w6 = 6, vh_w7 = 7,
    vh_w8 = 8, vh_w9 = 9, vh_w10 = 10, vh_w11 = 11, vh_w12 = 12, vh_w13 = 13, vh_w14 = 14, vh_w15 = 15,
    vh_w16 = 16, vh_w17 = 17, vh_w18 = 18, vh_w19 = 19, vh_w20 = 20, vh_w21 = 21, vh_w22 = 22, vh_w23 = 23,
    vh_w24 = 24, vh_w25 = 25, vh_w26 = 26, vh_w27 = 27, vh_w28 = 28, vh_w29 = 29, vh_w30 = 30, vh_w31 = 31,
);

unsafe extern "C" fn hook_keyboard_handler_register(handler: KeyboardHandlerFn) {
    let orig_reg_addr = VICEHOOK_TRAMPOLINE.load(Ordering::Acquire);
    if orig_reg_addr == 0 {
        return;
    }
    let orig_reg: KeyboardRegisterFn = core::mem::transmute(orig_reg_addr);
    let h_addr = handler as usize;
    // Reuse existing slot if already registered, else claim a fresh slot.
    let mut chosen: Option<usize> = None;
    for i in 0..MAX_VH_SLOTS {
        if VH_ORIG_HANDLERS[i].load(Ordering::Acquire) == h_addr {
            chosen = Some(i);
            break;
        }
    }
    if chosen.is_none() {
        let idx = VH_COUNT.fetch_add(1, Ordering::AcqRel) as usize;
        if idx < MAX_VH_SLOTS {
            VH_ORIG_HANDLERS[idx].store(h_addr, Ordering::Release);
            chosen = Some(idx);
        }
    }
    if let Some(i) = chosen {
        orig_reg(VH_WRAPPERS[i]);
    } else {
        orig_reg(handler);
    }
}

/// Decodes the length of one position-independent MSVC x64 prologue instruction (zero RIP-relative
/// operands). Returns `None` on any unrecognized or RIP-relative opcode so we NEVER patch blindly.
fn safe_x64_prologue_insn_len(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() {
        return None;
    }
    let b0 = bytes[0];
    // Single-byte push reg (0x50..=0x57) or nop (0x90)
    if (0x50..=0x57).contains(&b0) || b0 == 0x90 {
        return Some(1);
    }
    // REX.B push r8..r15: 41 50..57
    if b0 == 0x41 && bytes.len() >= 2 && (0x50..=0x57).contains(&bytes[1]) {
        return Some(2);
    }
    // REX 0x40 push reg: 40 50..57 (common MSVC x64 prologue `push rbx`)
    if b0 == 0x40 && bytes.len() >= 2 && (0x50..=0x57).contains(&bytes[1]) {
        return Some(2);
    }
    // REX.W (0x48) / REX.WR (0x4C) common prologue ops:
    if (b0 == 0x48 || b0 == 0x4C) && bytes.len() >= 3 {
        match bytes[1] {
            // sub/add rsp, imm8: 48 83 EC xx
            0x83 if bytes[2] == 0xEC && bytes.len() >= 4 => return Some(4),
            // sub rsp, imm32: 48 81 EC xx xx xx xx
            0x81 if bytes[2] == 0xEC && bytes.len() >= 7 => return Some(7),
            // mov [rsp+disp8], reg: 48/4C 89 <mod=01 rm=100> 24 <disp8>
            0x89 if (bytes[2] & 0xC7) == 0x44 && bytes.len() >= 5 && bytes[3] == 0x24 => return Some(5),
            // mov [rsp], reg: 48/4C 89 <mod=00 rm=100> 24
            0x89 if (bytes[2] & 0xC7) == 0x04 && bytes.len() >= 4 && bytes[3] == 0x24 => return Some(4),
            // mov reg, reg: 48/4C 89 <mod=11> or 48/4C 8B <mod=11>
            0x89 | 0x8B if (bytes[2] & 0xC0) == 0xC0 => return Some(3),
            // lea reg, [rsp+disp8]: 48 8D <mod=01 rm=100> 24 <disp8>
            0x8D if (bytes[2] & 0xC7) == 0x44 && bytes.len() >= 5 && bytes[3] == 0x24 => return Some(5),
            _ => {}
        }
    }
    // 32-bit mov reg, reg (89 / 8B with mod=11)
    if (b0 == 0x89 || b0 == 0x8B) && bytes.len() >= 2 && (bytes[1] & 0xC0) == 0xC0 {
        return Some(2);
    }
    None
}

/// Attempts to install a verified 14-byte absolute jump hook on `ViceHook.dll!keyboardHandlerRegister`.
/// Skips safely without touching memory if `ViceHook.dll` isn't loaded or its prologue is unrecognized.
fn maybe_hook_vicehook() {
    if VICEHOOK_HOOKED.load(Ordering::Acquire) {
        return;
    }
    let vh = unsafe {
        let w = crate::wide("ViceHook.dll");
        let h = GetModuleHandleW(w.as_ptr());
        if !h.is_null() {
            h
        } else {
            let w2 = crate::wide("ScriptHookV.dll");
            GetModuleHandleW(w2.as_ptr())
        }
    };
    if vh.is_null() {
        return;
    }
    let target = unsafe { GetProcAddress(vh, b"keyboardHandlerRegister\0".as_ptr()) };
    if target == 0 {
        return;
    }
    let preview = unsafe { core::slice::from_raw_parts(target as *const u8, 32) };
    let mut stolen = 0usize;
    while stolen < 14 {
        let Some(len) = safe_x64_prologue_insn_len(&preview[stolen..]) else {
            crate::log("keyremap: skipping ViceHook keyboardHandlerRegister hook (unrecognized prologue)");
            return;
        };
        stolen += len;
        if stolen > 28 {
            return;
        }
    }
    let tramp = unsafe { VirtualAlloc(0, 64, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
    if tramp == 0 {
        return;
    }
    unsafe {
        // Copy stolen bytes + 14-byte absolute jump back to `target + stolen`.
        core::ptr::copy_nonoverlapping(target as *const u8, tramp as *mut u8, stolen);
        let back = (tramp + stolen) as *mut u8;
        write_abs_jmp(back, target + stolen);
        VICEHOOK_TRAMPOLINE.store(tramp, Ordering::Release);

        let mut old = 0u32;
        if VirtualProtect(target, stolen, PAGE_EXECUTE_READWRITE, &mut old) != 0 {
            write_abs_jmp(target as *mut u8, hook_keyboard_handler_register as *const () as usize);
            for i in 14..stolen {
                *((target + i) as *mut u8) = 0x90;
            }
            let _ = VirtualProtect(target, stolen, old, &mut old);
            FlushInstructionCache(GetCurrentProcess(), target, stolen);
            FlushInstructionCache(GetCurrentProcess(), tramp, 64);
            VICEHOOK_HOOKED.store(true, Ordering::Release);
            crate::log(&format!(
                "keyremap: hooked ViceHook!keyboardHandlerRegister ({stolen} stolen bytes)"
            ));
        }
    }
}

unsafe fn write_abs_jmp(dst: *mut u8, target: usize) {
    // jmp qword ptr [rip + 0]; dq target
    let code: [u8; 6] = [0xFF, 0x25, 0x00, 0x00, 0x00, 0x00];
    core::ptr::copy_nonoverlapping(code.as_ptr(), dst, 6);
    core::ptr::write_unaligned(dst.add(6) as *mut u64, target as u64);
}

// ---- PEB module enumeration & PE IAT patching --------------------------------------------------

struct LoadedModule {
    base: usize,
    size: usize,
    name: String,
}

#[repr(C)]
struct UnicodeString {
    len: u16,
    max_len: u16,
    buf: *const u16,
}

#[repr(C)]
struct ListEntry {
    flink: *const ListEntry,
    blink: *const ListEntry,
}

#[repr(C)]
struct LdrDataTableEntry {
    in_load_order: ListEntry,
    in_mem_order: ListEntry,
    in_init_order: ListEntry,
    dll_base: usize,
    entry_point: usize,
    size_of_image: u32,
    _pad: u32,
    full_dll_name: UnicodeString,
    base_dll_name: UnicodeString,
}

/// Enumerates loaded DLL/ASI modules in this process via x64 PEB `InLoadOrderModuleList`.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn enumerate_modules() -> Vec<LoadedModule> {
    let mut out = Vec::new();
    unsafe {
        let peb: usize;
        core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nomem, nostack, preserves_flags));
        if peb == 0 {
            return out;
        }
        let ldr = *((peb + 0x18) as *const usize);
        if ldr == 0 {
            return out;
        }
        let head = (ldr + 0x10) as *const ListEntry;
        let mut cur = (*head).flink;
        let mut guard = 0usize;
        while !cur.is_null() && cur != head && guard < 512 {
            guard += 1;
            let ent = cur as *const LdrDataTableEntry;
            let base = (*ent).dll_base;
            let size = (*ent).size_of_image as usize;
            let uname = &(*ent).base_dll_name;
            if base != 0 && size >= 0x1000 && !uname.buf.is_null() && uname.len > 0 {
                let count = (uname.len as usize / 2).min(260);
                let slice = core::slice::from_raw_parts(uname.buf, count);
                out.push(LoadedModule {
                    base,
                    size,
                    name: String::from_utf16_lossy(slice),
                });
            }
            cur = (*cur).flink;
        }
    }
    out
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
fn enumerate_modules() -> Vec<LoadedModule> {
    Vec::new()
}

fn strip_mod_ext(name: &str) -> &str {
    let lower_end = name.len();
    for ext in [".dll", ".asi", ".luau"] {
        if lower_end > ext.len() && name[lower_end - ext.len()..].eq_ignore_ascii_case(ext) {
            return &name[..lower_end - ext.len()];
        }
    }
    name
}

/// Matches a rule target (e.g. `"Kerosene.asi"`, `"kerosene"`, `"viper_trainer.dll"`) against a
/// loaded module basename (including VIper's content-hashed cache copy `"viper_trainer-<16hex>.dll"`).
fn module_matches(rule_mod: &str, loaded_name: &str) -> bool {
    let want = rule_mod.trim();
    if want.is_empty() {
        return false;
    }
    if loaded_name.eq_ignore_ascii_case(want) {
        return true;
    }
    let want_stem = strip_mod_ext(want);
    let loaded_stem = strip_mod_ext(loaded_name);
    if loaded_stem.eq_ignore_ascii_case(want_stem) {
        return true;
    }
    // VIper content-hashed cache filename: `<16hex>_g<gen>_<name>` or `<16hex>_<name>`
    if let Some((_, tail)) = loaded_name.rsplit_once('_') {
        if tail.eq_ignore_ascii_case(want) || strip_mod_ext(tail).eq_ignore_ascii_case(want_stem) {
            return true;
        }
    }
    if loaded_stem.len() == want_stem.len() + 17 {
        let prefix = &loaded_stem[..want_stem.len()];
        let sep = loaded_stem.as_bytes()[want_stem.len()];
        let suffix = &loaded_stem[want_stem.len() + 1..];
        if sep == b'-'
            && prefix.eq_ignore_ascii_case(want_stem)
            && suffix.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return true;
        }
    }
    false
}

unsafe fn read_cstr(ptr: *const u8, max_len: usize) -> Option<&'static str> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    while len < max_len && *ptr.add(len) != 0 {
        len += 1;
    }
    core::str::from_utf8(core::slice::from_raw_parts(ptr, len)).ok()
}

/// Patches one PE module's IAT entry for `user32.dll!GetAsyncKeyState` / `GetKeyState`.
fn patch_module_user32_iat(module_base: usize, module_size: usize) {
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    {
        let _ = (module_base, module_size);
        return;
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    unsafe {
        if module_size < 0x100 {
            return;
        }
        if *(module_base as *const u16) != 0x5A4D {
            return;
        }
        let e_lfanew = *((module_base + 0x3C) as *const u32) as usize;
        if e_lfanew + 0x90 > module_size {
            return;
        }
        let nt = module_base + e_lfanew;
        if *(nt as *const u32) != 0x0000_4550 {
            return;
        }
        let opt = nt + 24;
        if *(opt as *const u16) != 0x020B {
            return; // PE32+ only
        }
        // DataDirectory[1] (Import Directory) is at opt + 112 + 8 = opt + 120
        let imp_rva = *((opt + 120) as *const u32) as usize;
        let imp_size = *((opt + 124) as *const u32) as usize;
        if imp_rva == 0 || imp_size < 20 || imp_rva + imp_size > module_size {
            return;
        }

        let hook_async = viper_remap_get_async_key_state as *const () as usize;
        let hook_state = viper_remap_get_key_state as *const () as usize;
        let mut patched = PATCHED_IATS.lock();

        let mut desc_off = imp_rva;
        while desc_off + 20 <= imp_rva + imp_size {
            let desc = module_base + desc_off;
            let orig_first_thunk = *(desc as *const u32) as usize;
            let name_rva = *((desc + 12) as *const u32) as usize;
            let first_thunk = *((desc + 16) as *const u32) as usize;
            if orig_first_thunk == 0 && name_rva == 0 && first_thunk == 0 {
                break;
            }
            desc_off += 20;
            if name_rva == 0 || name_rva >= module_size || first_thunk == 0 || first_thunk >= module_size {
                continue;
            }
            let Some(dll_name) = read_cstr((module_base + name_rva) as *const u8, 128) else {
                continue;
            };
            if !dll_name.eq_ignore_ascii_case("user32.dll") {
                continue;
            }
            let ilt_rva = if orig_first_thunk != 0 && orig_first_thunk < module_size {
                orig_first_thunk
            } else {
                first_thunk
            };
            let mut idx = 0usize;
            while ilt_rva + (idx + 1) * 8 <= module_size && first_thunk + (idx + 1) * 8 <= module_size {
                let ilt_val = *((module_base + ilt_rva + idx * 8) as *const u64);
                let iat_slot = module_base + first_thunk + idx * 8;
                idx += 1;
                if ilt_val == 0 {
                    break;
                }
                if (ilt_val & (1u64 << 63)) != 0 {
                    continue; // ordinal import
                }
                let hint_rva = (ilt_val as usize) + 2;
                if hint_rva >= module_size {
                    continue;
                }
                let Some(fn_name) = read_cstr((module_base + hint_rva) as *const u8, 128) else {
                    continue;
                };
                let (new_fn, is_async) = if fn_name == "GetAsyncKeyState" {
                    (hook_async, true)
                } else if fn_name == "GetKeyState" {
                    (hook_state, false)
                } else {
                    continue;
                };
                let cur = *(iat_slot as *const usize);
                if cur == new_fn {
                    continue;
                }
                let mut old = 0u32;
                if VirtualProtect(iat_slot, 8, PAGE_READWRITE, &mut old) != 0 {
                    *(iat_slot as *mut usize) = new_fn;
                    let _ = VirtualProtect(iat_slot, 8, old, &mut old);
                    patched.push(PatchedIat {
                        slot_addr: iat_slot,
                        orig_fn: cur,
                        is_async,
                    });
                    crate::log(&format!(
                        "keyremap: patched {fn_name} IAT @ 0x{iat_slot:x} in module 0x{module_base:x}"
                    ));
                }
            }
        }
    }
}

// ---- TOML parser (`%LOCALAPPDATA%\VIper\key_remaps.toml`) --------------------------------------

fn chord_mods(c: Chord) -> u8 {
    let mut m = 0u8;
    if c.ctrl {
        m |= MOD_CTRL;
    }
    if c.shift {
        m |= MOD_SHIFT;
    }
    if c.alt {
        m |= MOD_ALT;
    }
    m
}

fn unquote_toml_str(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let inner = &v[1..v.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => break,
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        v.to_string()
    }
}

fn parse_remaps_toml(text: &str) -> Vec<RemapRule> {
    let mut out = Vec::new();
    let mut in_remap = false;
    let mut mod_name = String::new();
    let mut trigger = String::new();
    let mut emulate = String::new();

    let flush = |out: &mut Vec<RemapRule>, m: &mut String, t: &mut String, e: &mut String| {
        if !m.is_empty() && !t.is_empty() && !e.is_empty() {
            if let (Ok(tc), Ok(ec)) = (t.parse::<Chord>(), e.parse::<Chord>()) {
                out.push(RemapRule {
                    mod_name: m.clone(),
                    trigger_vk: tc.key.vk(),
                    trigger_mods: chord_mods(tc),
                    emulate_vk: ec.key.vk(),
                    emulate_mods: chord_mods(ec),
                });
            }
        }
        m.clear();
        t.clear();
        e.clear();
    };

    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == "[[remap]]" {
            if in_remap {
                flush(&mut out, &mut mod_name, &mut trigger, &mut emulate);
            }
            in_remap = true;
            continue;
        }
        if line.starts_with('[') {
            if in_remap {
                flush(&mut out, &mut mod_name, &mut trigger, &mut emulate);
                in_remap = false;
            }
            continue;
        }
        if !in_remap {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = unquote_toml_str(v);
            match k {
                "mod" => mod_name = v,
                "trigger" => trigger = v,
                "emulate" => emulate = v,
                _ => {}
            }
        }
    }
    if in_remap {
        flush(&mut out, &mut mod_name, &mut trigger, &mut emulate);
    }
    out
}

fn ensure_orig_user32() -> bool {
    if ORIG_GET_ASYNC_KEY_STATE.load(Ordering::Acquire) != 0
        && ORIG_GET_KEY_STATE.load(Ordering::Acquire) != 0
    {
        return true;
    }
    let u32_w = crate::wide("user32.dll");
    let h = unsafe { GetModuleHandleW(u32_w.as_ptr()) };
    if h.is_null() {
        return false;
    }
    let ga = unsafe { GetProcAddress(h, b"GetAsyncKeyState\0".as_ptr()) };
    let gk = unsafe { GetProcAddress(h, b"GetKeyState\0".as_ptr()) };
    if ga != 0 {
        ORIG_GET_ASYNC_KEY_STATE.store(ga, Ordering::Release);
    }
    if gk != 0 {
        ORIG_GET_KEY_STATE.store(gk, Ordering::Release);
    }
    ga != 0
}

fn bind_rules_to_modules() {
    let rules = PARSED_RULES.lock().clone();
    if rules.is_empty() {
        HAS_ACTIVE_REMAPS.store(false, Ordering::Release);
        HAS_UNRESOLVED_RULES.store(false, Ordering::Release);
        for slot in &REMAP_SLOTS {
            slot.active.store(false, Ordering::Release);
        }
        return;
    }
    if !ensure_orig_user32() {
        HAS_UNRESOLVED_RULES.store(true, Ordering::Release);
        return;
    }
    maybe_hook_vicehook();

    let modules = enumerate_modules();
    let mut slot_idx = 0usize;
    let mut unresolved = false;

    for rule in &rules {
        let mut matched_any = false;
        for m in &modules {
            if !module_matches(&rule.mod_name, &m.name) {
                continue;
            }
            matched_any = true;
            patch_module_user32_iat(m.base, m.size);
            if slot_idx < MAX_REMAPS {
                let s = &REMAP_SLOTS[slot_idx];
                s.active.store(false, Ordering::Release);
                s.mod_base.store(m.base, Ordering::Relaxed);
                s.mod_end.store(m.base.saturating_add(m.size), Ordering::Relaxed);
                s.trigger_vk.store(rule.trigger_vk, Ordering::Relaxed);
                s.trigger_mods.store(rule.trigger_mods, Ordering::Relaxed);
                s.emulate_vk.store(rule.emulate_vk, Ordering::Relaxed);
                s.was_down.store(false, Ordering::Relaxed);
                s.vh_emulated_down.store(false, Ordering::Relaxed);
                s.active.store(true, Ordering::Release);
                slot_idx += 1;
            }
        }
        if !matched_any {
            unresolved = true;
        }
    }
    for s in &REMAP_SLOTS[slot_idx..] {
        s.active.store(false, Ordering::Release);
    }
    HAS_ACTIVE_REMAPS.store(slot_idx > 0, Ordering::Release);
    HAS_UNRESOLVED_RULES.store(unresolved, Ordering::Release);
    crate::log(&format!(
        "keyremap: {} rule(s) -> {} active module slot(s) (unresolved={})",
        rules.len(),
        slot_idx,
        unresolved
    ));
}

/// Initializes per-mod key remaps at `viper_core` startup.
pub fn init(home: &str) {
    *LAST_HOME.lock() = home.to_string();
    reload(home);
}

/// Reloads `%LOCALAPPDATA%\VIper\key_remaps.toml` and rebinds loaded module IATs/ranges.
/// Safe to call live from `hot::on_apply_changes_ext` on "Apply Changes".
pub fn reload(home: &str) -> usize {
    *LAST_HOME.lock() = home.to_string();
    let path = format!("{home}\\key_remaps.toml");
    let rules = match crate::read_file(&path, 64 * 1024) {
        Some(bytes) => match core::str::from_utf8(&bytes) {
            Ok(text) => parse_remaps_toml(text),
            Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    let count = rules.len();
    *PARSED_RULES.lock() = rules;
    bind_rules_to_modules();
    count
}

/// Called periodically from the hook loop (throttled) to catch `.asi` plugins loaded after startup.
pub fn poll_unresolved(tick: u64) {
    if !HAS_UNRESOLVED_RULES.load(Ordering::Relaxed) {
        return;
    }
    let last = LAST_POLL_TICK.load(Ordering::Relaxed);
    if tick.saturating_sub(last) < 120 {
        return;
    }
    LAST_POLL_TICK.store(tick, Ordering::Relaxed);
    bind_rules_to_modules();
}
