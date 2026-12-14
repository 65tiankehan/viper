//! In-process VISE (VI Script Extender) bootstrap, external-VISE detection, and live hot-reload.
//!
//! - Detects any pre-existing external VISE in this process (e.g., VODKA's `xinput1_4.dll` proxy +
//!   `vise_core.dll`) and yields cleanly so two `vise_core.dll` instances never fight over
//!   `scrThread_interp` (`0x03DE2550`).
//! - Otherwise, when `<home>\vise\.viper-boot` is present, loads `<home>\vise\vise_core.dll` via
//!   `LoadLibraryExW` and calls `vise_core_bootstrap("<home>\\vise")`.
//! - Exposes [`apply_changes`] for `hot::on_apply_changes_ext` (in-game "Apply Changes" IPC):
//!   lazily boots built-in VISE mid-session if a player installs their first VISE mod in-game, or
//!   triggers `vise_core_reload_plugin(NULL)` on an already-loaded VISE core.

use alloc::format;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

type H = *mut c_void;

const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetFileAttributesW(name: *const u16) -> u32;
    fn GetModuleHandleW(name: *const u16) -> H;
    fn GetProcAddress(module: H, name: *const u8) -> usize;
    fn LoadLibraryExW(name: *const u16, file: H, flags: u32) -> usize;
    fn FreeLibrary(module: usize) -> i32;
    fn GetLastError() -> u32;
}

const STATE_NONE: u8 = 0;
const STATE_DISABLED: u8 = 1;
const STATE_BUILTIN: u8 = 2;
const STATE_EXTERNAL: u8 = 3;
const STATE_FAILED: u8 = 4;

static VISE_STATE: AtomicU8 = AtomicU8::new(STATE_NONE);
static BUILTIN_MODULE: AtomicUsize = AtomicUsize::new(0);

type ViseCoreBootstrapFn = unsafe extern "C" fn(*const u16) -> i32;
type ViseCoreReloadPluginFn = unsafe extern "C" fn(*const u8) -> i32;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// Returns the current VISE state string for `StatusFile.vise_state`.
#[allow(dead_code)]
pub fn state_str() -> &'static str {
    match VISE_STATE.load(Ordering::Acquire) {
        STATE_BUILTIN => "builtin",
        STATE_EXTERNAL => "external",
        STATE_FAILED => "failed",
        _ => "disabled",
    }
}

/// Whether `<home>\vise\.viper-boot` exists (written by `viper-patch::vise::refresh_boot_marker`).
pub fn boot_marker_present(home: &str) -> bool {
    let p = wide(&format!("{home}\\vise\\.viper-boot"));
    unsafe { GetFileAttributesW(p.as_ptr()) != INVALID_FILE_ATTRIBUTES }
}

/// Whether an external VISE (not booted by VIper) is already present in this process:
/// either `vise_core.dll` is already loaded or `xinput1_4.dll` exports VISE's proxy API.
pub fn detect_external_vise() -> bool {
    if BUILTIN_MODULE.load(Ordering::Acquire) != 0 {
        return false;
    }
    let core_name = wide("vise_core.dll");
    if unsafe { !GetModuleHandleW(core_name.as_ptr()).is_null() } {
        return true;
    }
    let xinput_name = wide("xinput1_4.dll");
    let xinput = unsafe { GetModuleHandleW(xinput_name.as_ptr()) };
    if !xinput.is_null() {
        let sym = unsafe { GetProcAddress(xinput, b"vise_xinput_get_suppress_mask\0".as_ptr()) };
        if sym != 0 {
            return true;
        }
    }
    false
}

/// Boots built-in `<home>\vise\vise_core.dll` if not already loaded.
fn boot_builtin(home: &str) -> Result<(), u32> {
    if BUILTIN_MODULE.load(Ordering::Acquire) != 0 {
        return Ok(());
    }
    let root = format!("{home}\\vise");
    let dll = format!("{root}\\vise_core.dll");
    let dll_w = wide(&dll);
    if unsafe { GetFileAttributesW(dll_w.as_ptr()) } == INVALID_FILE_ATTRIBUTES {
        return Err(2); // ERROR_FILE_NOT_FOUND
    }
    let h = unsafe {
        LoadLibraryExW(
            dll_w.as_ptr(),
            core::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if h == 0 {
        return Err(unsafe { GetLastError() });
    }
    let sym = unsafe { GetProcAddress(h as H, b"vise_core_bootstrap\0".as_ptr()) };
    if sym == 0 {
        unsafe { FreeLibrary(h) };
        return Err(127); // ERROR_PROC_NOT_FOUND
    }
    let root_w = wide(&root);
    // SAFETY: `vise_core_bootstrap` is VISE's documented C ABI entry point (`int (*)(const wchar_t*)`).
    let bootstrap: ViseCoreBootstrapFn = unsafe { core::mem::transmute(sym) };
    let ok = unsafe { bootstrap(root_w.as_ptr()) };
    if ok == 0 {
        unsafe { FreeLibrary(h) };
        return Err(1);
    }
    BUILTIN_MODULE.store(h, Ordering::Release);
    VISE_STATE.store(STATE_BUILTIN, Ordering::Release);
    Ok(())
}

/// Called once when the supported game image is verified in this process.
/// Returns the resulting `vise_state` (`"external"`, `"builtin"`, `"disabled"`, or `"failed"`).
pub fn maybe_boot_on_start(home: &str) -> &'static str {
    if detect_external_vise() {
        VISE_STATE.store(STATE_EXTERNAL, Ordering::Release);
        crate::log("vise: external VISE detected - built-in VISE disabled");
        return "external";
    }
    if !boot_marker_present(home) {
        VISE_STATE.store(STATE_DISABLED, Ordering::Release);
        return "disabled";
    }
    match boot_builtin(home) {
        Ok(()) => {
            crate::log(&format!("vise: built-in VISE bootstrapped from {home}\\vise"));
            "builtin"
        }
        Err(err) => {
            VISE_STATE.store(STATE_FAILED, Ordering::Release);
            crate::log(&format!(
                "vise: built-in VISE failed to start from {home}\\vise (error {err})"
            ));
            "failed"
        }
    }
}

/// Outcome of [`apply_changes`] (used by the in-game "Apply Changes" hot-reload IPC seam).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ApplyOutcome {
    /// No VISE action needed.
    NoOp,
    /// Built-in VISE was lazily booted mid-session.
    BootedBuiltin,
    /// Already-running built-in VISE was asked to reload eligible plugins.
    ReloadedBuiltin,
    /// External VISE (e.g. VODKA) was asked to reload eligible plugins.
    ReloadedExternal,
    /// Built-in VISE failed to boot.
    Failed(u32),
}

/// Triggers live VISE hot-reload (or lazy mid-session bootstrap) when the player clicks
/// "Apply Changes" in the in-game VIper overlay.
#[allow(dead_code)]
pub fn apply_changes(home: &str) -> ApplyOutcome {
    if detect_external_vise() {
        VISE_STATE.store(STATE_EXTERNAL, Ordering::Release);
        let core_name = wide("vise_core.dll");
        let h = unsafe { GetModuleHandleW(core_name.as_ptr()) } as usize;
        if h != 0 && trigger_reload(h) {
            crate::log("vise: queued plugin reload on external VISE");
            return ApplyOutcome::ReloadedExternal;
        }
        return ApplyOutcome::NoOp;
    }
    let builtin = BUILTIN_MODULE.load(Ordering::Acquire);
    if builtin != 0 {
        if trigger_reload(builtin) {
            crate::log("vise: queued plugin reload on built-in VISE");
            return ApplyOutcome::ReloadedBuiltin;
        }
        return ApplyOutcome::NoOp;
    }
    if boot_marker_present(home) {
        return match boot_builtin(home) {
            Ok(()) => {
                crate::log(&format!("vise: lazily bootstrapped built-in VISE from {home}\\vise"));
                ApplyOutcome::BootedBuiltin
            }
            Err(e) => {
                VISE_STATE.store(STATE_FAILED, Ordering::Release);
                crate::log(&format!("vise: lazy bootstrap failed (error {e})"));
                ApplyOutcome::Failed(e)
            }
        };
    }
    ApplyOutcome::NoOp
}

fn trigger_reload(module: usize) -> bool {
    let sym = unsafe { GetProcAddress(module as H, b"vise_core_reload_plugin\0".as_ptr()) };
    if sym == 0 {
        return false;
    }
    // SAFETY: `vise_core_reload_plugin(NULL)` queues a reload of all reloadable plugins.
    let reload_fn: ViseCoreReloadPluginFn = unsafe { core::mem::transmute(sym) };
    unsafe { reload_fn(core::ptr::null()) != 0 }
}
