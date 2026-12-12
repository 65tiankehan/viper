//! `viper_asi.dll`: what a runtime loads from its mods folder (`%LOCALAPPDATA%\victory\mods`,
//! `%LOCALAPPDATA%\darner\mods`, `%LOCALAPPDATA%\larp\mods`, ...).
//!
//! It stays small and rarely changes, so one copy per runtime folder is enough: on
//! `DLL_PROCESS_ATTACH` it copies `viper_core.dll` from the VIper folder to a name of its own for
//! this process (`core\run\viper_core-<pid>.dll`, so the launcher can update the original while a
//! game runs), loads the copy and calls its `viper_core_start`, which does the real work on a
//! thread of its own and returns at once. Anything that goes wrong is written to
//! `logs\viper-asi.log` and the runtime carries on without VIper: this DLL never fails its load.
//!
//! The VIper folder is `%VIPER_HOME%` when set, else `%LOCALAPPDATA%\VIper`.

#![no_std]
#![allow(suspicious_runtime_symbol_definitions)]

use core::ffi::c_void;

type H = *mut c_void;


// The compiler's own calls (copies, fills, the stack probe of frames over a page) go to ntdll's.
#[link(name = "ntdll", kind = "raw-dylib")]
#[allow(dead_code, clashing_extern_declarations, improper_ctypes)]
extern "C" {
    fn __chkstk();
    fn memcpy(d: *mut u8, s: *const u8, n: usize) -> *mut u8;
    fn memset(d: *mut u8, c: i32, n: usize) -> *mut u8;
    fn memmove(d: *mut u8, s: *const u8, n: usize) -> *mut u8;
    fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32;
}

#[no_mangle]
#[used]
static _fltused: i32 = 0;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("ud2") };
    }
}

mod start;

/// The entry point: starts VIper on process attach, does nothing else.
#[no_mangle]
pub extern "system" fn DllMain(me: H, reason: u32, _: H) -> i32 {
    if reason == 1 {
        unsafe { start::DisableThreadLibraryCalls(me) };
        start::start(me);
    }
    1
}
