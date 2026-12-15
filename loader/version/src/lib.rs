//! `version.dll`: fallback proxy for runtimes without a mods folder (ReVIctory, VIctory, Darner)
//! when `xinput1_4.dll` is already owned by a third-party tool (external VISE, x360ce, etc.).
//! Forwards all 17 Windows `version.dll` exports to `%SystemRoot%\System32\version.dll`, and starts
//! VIper exactly as `viper_asi.dll` does (`loader/asi/src/start.rs`).

#![no_std]
#![allow(suspicious_runtime_symbol_definitions, non_snake_case)]

use core::ffi::c_void;

type H = *mut c_void;

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetSystemDirectoryW(b: *mut u16, n: u32) -> u32;
    fn LoadLibraryExW(n: *const u16, f: H, fl: u32) -> H;
    fn GetProcAddress(m: H, name: *const u8) -> H;
}

// The compiler's own calls (copies, fills, stack probe) go to ntdll's.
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

/// Fallback stub if a system function could not be resolved: returns 0 (FALSE / 0 bytes).
unsafe extern "system" fn missing() -> u32 {
    0
}

const COUNT: usize = 17;

/// The system functions, in the order of [`NAMES`].
static mut SLOTS: [unsafe extern "system" fn() -> u32; COUNT] = [missing; COUNT];

const NAMES: [&[u8]; COUNT] = [
    b"GetFileVersionInfoA\0",
    b"GetFileVersionInfoByHandle\0",
    b"GetFileVersionInfoExA\0",
    b"GetFileVersionInfoExW\0",
    b"GetFileVersionInfoSizeA\0",
    b"GetFileVersionInfoSizeExA\0",
    b"GetFileVersionInfoSizeExW\0",
    b"GetFileVersionInfoSizeW\0",
    b"GetFileVersionInfoW\0",
    b"VerFindFileA\0",
    b"VerFindFileW\0",
    b"VerInstallFileA\0",
    b"VerInstallFileW\0",
    b"VerLanguageNameA\0",
    b"VerLanguageNameW\0",
    b"VerQueryValueA\0",
    b"VerQueryValueW\0",
];

macro_rules! thunk {
    ($name:ident, $i:literal) => {
        #[unsafe(naked)]
        #[no_mangle]
        pub unsafe extern "system" fn $name() {
            core::arch::naked_asm!(
                "jmp qword ptr [rip + {slots} + {off}]",
                slots = sym SLOTS,
                off = const $i * 8
            );
        }
    };
}

thunk!(GetFileVersionInfoA, 0);
thunk!(GetFileVersionInfoByHandle, 1);
thunk!(GetFileVersionInfoExA, 2);
thunk!(GetFileVersionInfoExW, 3);
thunk!(GetFileVersionInfoSizeA, 4);
thunk!(GetFileVersionInfoSizeExA, 5);
thunk!(GetFileVersionInfoSizeExW, 6);
thunk!(GetFileVersionInfoSizeW, 7);
thunk!(GetFileVersionInfoW, 8);
thunk!(VerFindFileA, 9);
thunk!(VerFindFileW, 10);
thunk!(VerInstallFileA, 11);
thunk!(VerInstallFileW, 12);
thunk!(VerLanguageNameA, 13);
thunk!(VerLanguageNameW, 14);
thunk!(VerQueryValueA, 15);
thunk!(VerQueryValueW, 16);

/// Loads `%SystemRoot%\System32\version.dll` by its full path and fills the jump table.
fn resolve() {
    let mut p = [0u16; 300];
    let n = unsafe { GetSystemDirectoryW(p.as_mut_ptr(), 260) } as usize;
    if n == 0 || n > 260 {
        return;
    }
    for (k, c) in "\\version.dll".encode_utf16().enumerate() {
        p[n + k] = c;
    }
    let m = unsafe { LoadLibraryExW(p.as_ptr(), core::ptr::null_mut(), 0) };
    if m.is_null() {
        return;
    }
    for (i, name) in NAMES.iter().enumerate() {
        let f = unsafe { GetProcAddress(m, name.as_ptr()) };
        if !f.is_null() {
            // SAFETY: written once during DllMain process attach before any caller invokes a thunk.
            unsafe {
                (*core::ptr::addr_of_mut!(SLOTS))[i] =
                    core::mem::transmute::<H, unsafe extern "system" fn() -> u32>(f);
            }
        }
    }
}

/// Entry point: resolve System32\version.dll first, then boot VIper core.
#[no_mangle]
pub extern "system" fn DllMain(me: H, reason: u32, _: H) -> i32 {
    if reason == 1 {
        unsafe { start::DisableThreadLibraryCalls(me) };
        resolve();
        start::start(me);
    }
    1
}
