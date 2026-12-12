//! `xinput1_4.dll`: VIper for runtimes that load no mods folder (ReVIctory 0.2.0, VIctory-xmem,
//! VODKA). Each imports `xinput1_4.dll`, and Windows looks beside the program first, so this DLL
//! placed there is loaded with the runtime. It forwards every XInput function to the system's own
//! `xinput1_4.dll` (`%SystemRoot%\System32`), and starts VIper exactly as `viper_asi.dll` does
//! (`loader/asi/src/start.rs`).
//!
//! Exports: the named XInput functions, and the ordinal-only ones (100 `XInputGetStateEx`, 101
//! `XInputWaitForGuideButton`, 102 `XInputCancelGuideButtonWait`, 103 `XInputPowerOffController`,
//! 104 `XInputGetBaseBusInformation`, 108 `XInputGetCapabilitiesEx`; see `.cargo/config.toml`).
//! Each is one `jmp` through a slot that holds the system function, or, when the system DLL could
//! not be loaded, a function that answers `ERROR_DEVICE_NOT_CONNECTED`.

#![no_std]
#![allow(suspicious_runtime_symbol_definitions)]

use core::ffi::c_void;

type H = *mut c_void;

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetSystemDirectoryW(b: *mut u16, n: u32) -> u32;
    fn LoadLibraryExW(n: *const u16, f: H, fl: u32) -> H;
    fn GetProcAddress(m: H, name: *const u8) -> H;
}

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

#[path = "../../asi/src/start.rs"]
mod start;

/// What a slot holds until the system function is found: `ERROR_DEVICE_NOT_CONNECTED`, which every
/// XInput function may answer (no pad).
unsafe extern "system" fn not_connected() -> u32 {
    1167
}

/// The system functions, in the order of [`NAMES`].
static mut SLOTS: [unsafe extern "system" fn() -> u32; 13] = [not_connected; 13];

/// Each slot's function in the system DLL: a name, or an ordinal.
enum Proc {
    Name(&'static [u8]),
    Ordinal(u16),
}

const NAMES: [Proc; 13] = [
    Proc::Name(b"XInputGetState\0"),
    Proc::Name(b"XInputSetState\0"),
    Proc::Name(b"XInputGetCapabilities\0"),
    Proc::Name(b"XInputEnable\0"),
    Proc::Name(b"XInputGetBatteryInformation\0"),
    Proc::Name(b"XInputGetKeystroke\0"),
    Proc::Name(b"XInputGetAudioDeviceIds\0"),
    Proc::Ordinal(100),
    Proc::Ordinal(101),
    Proc::Ordinal(102),
    Proc::Ordinal(103),
    Proc::Ordinal(104),
    Proc::Ordinal(108),
];

macro_rules! thunk {
    ($name:ident, $i:literal) => {
        #[unsafe(naked)]
        #[no_mangle]
        pub unsafe extern "system" fn $name() {
            core::arch::naked_asm!("jmp qword ptr [rip + {slots} + {off}]", slots = sym SLOTS, off = const $i * 8);
        }
    };
}

thunk!(XInputGetState, 0);
thunk!(XInputSetState, 1);
thunk!(XInputGetCapabilities, 2);
thunk!(XInputEnable, 3);
thunk!(XInputGetBatteryInformation, 4);
thunk!(XInputGetKeystroke, 5);
thunk!(XInputGetAudioDeviceIds, 6);
thunk!(viper_xinput_100, 7);
thunk!(viper_xinput_101, 8);
thunk!(viper_xinput_102, 9);
thunk!(viper_xinput_103, 10);
thunk!(viper_xinput_104, 11);
thunk!(viper_xinput_108, 12);

/// Loads `%SystemRoot%\System32\xinput1_4.dll` by its full path (not this DLL again) and fills
/// the slots.
fn resolve() {
    let mut p = [0u16; 300];
    let n = unsafe { GetSystemDirectoryW(p.as_mut_ptr(), 260) } as usize;
    if n == 0 || n > 260 {
        return;
    }
    for (k, c) in "\\xinput1_4.dll".encode_utf16().enumerate() {
        p[n + k] = c;
    }
    let m = unsafe { LoadLibraryExW(p.as_ptr(), core::ptr::null_mut(), 0) };
    if m.is_null() {
        return;
    }
    for (i, proc_) in NAMES.iter().enumerate() {
        let f = match proc_ {
            Proc::Name(n) => unsafe { GetProcAddress(m, n.as_ptr()) },
            Proc::Ordinal(o) => unsafe { GetProcAddress(m, *o as usize as *const u8) },
        };
        if !f.is_null() {
            // SAFETY: written once, here, before anything can call a thunk (the loader runs this
            // DllMain before the program that imports us runs).
            unsafe { (*core::ptr::addr_of_mut!(SLOTS))[i] = core::mem::transmute::<H, unsafe extern "system" fn() -> u32>(f) };
        }
    }
}

/// The entry point: on process attach, the system XInput first, then VIper.
#[no_mangle]
pub extern "system" fn DllMain(me: H, reason: u32, _: H) -> i32 {
    if reason == 1 {
        unsafe { start::DisableThreadLibraryCalls(me) };
        resolve();
        start::start(me);
    }
    1
}
