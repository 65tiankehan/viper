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

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn GetEnvironmentVariableW(n: *const u16, b: *mut u16, s: u32) -> u32;
    fn CreateDirectoryW(n: *const u16, sa: H) -> i32;
    fn CopyFileW(from: *const u16, to: *const u16, fail_if_exists: i32) -> i32;
    fn GetFileAttributesW(n: *const u16) -> u32;
    fn LoadLibraryExW(n: *const u16, f: H, fl: u32) -> H;
    fn GetProcAddress(m: H, name: *const u8) -> H;
    fn GetCurrentProcessId() -> u32;
    fn CreateFileW(n: *const u16, a: u32, s: u32, sa: H, c: u32, f: u32, t: H) -> H;
    fn WriteFile(h: H, b: *const u8, n: u32, w: *mut u32, o: H) -> i32;
    fn CloseHandle(h: H) -> i32;
    fn GetModuleFileNameW(m: H, b: *mut u16, n: u32) -> u32;
    fn DisableThreadLibraryCalls(m: H) -> i32;
    fn GetLastError() -> u32;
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

/// Bumped when [`StartInfo`] changes.
const STUB_VERSION: u32 = 1;

/// Handed to `viper_core_start`.
#[repr(C)]
pub struct StartInfo {
    pub size: u32,
    pub stub_version: u32,
    /// This DLL's own path, NUL-terminated.
    pub stub_path: *const u16,
    /// The VIper folder, NUL-terminated, without a trailing separator.
    pub home: *const u16,
}

/// A NUL-terminated UTF-16 path built in place.
struct Path {
    b: [u16; 600],
    n: usize,
}

impl Path {
    const fn new() -> Self {
        Self { b: [0; 600], n: 0 }
    }
    fn push(&mut self, s: &str) -> &mut Self {
        for c in s.encode_utf16() {
            if self.n < self.b.len() - 1 {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
        self.b[self.n] = 0;
        self
    }
    fn push_u32(&mut self, mut v: u32) -> &mut Self {
        let mut d = [0u8; 10];
        let mut k = 0;
        loop {
            d[k] = b'0' + (v % 10) as u8;
            k += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while k > 0 {
            k -= 1;
            let s = [d[k]];
            self.push(core::str::from_utf8(&s).unwrap_or("0"));
        }
        self
    }
    fn env(&mut self, name: &str) -> bool {
        let mut n = Path::new();
        n.push(name);
        let len = unsafe { GetEnvironmentVariableW(n.b.as_ptr(), self.b.as_mut_ptr(), self.b.len() as u32) } as usize;
        if len == 0 || len >= self.b.len() {
            self.n = 0;
            self.b[0] = 0;
            return false;
        }
        self.n = len;
        true
    }
    fn ptr(&self) -> *const u16 {
        self.b.as_ptr()
    }
    fn mkdir(&self) {
        unsafe { CreateDirectoryW(self.ptr(), core::ptr::null_mut()) };
    }
}

/// The VIper folder.
fn home() -> Option<Path> {
    let mut p = Path::new();
    if p.env("VIPER_HOME") {
        while p.n > 0 && matches!(p.b[p.n - 1], 0x5C | 0x2F) {
            p.n -= 1;
            p.b[p.n] = 0;
        }
        return Some(p);
    }
    if !p.env("LOCALAPPDATA") {
        return None;
    }
    p.push("\\VIper");
    Some(p)
}

/// Appends one line to `<home>\logs\viper-asi.log`.
fn log(home: &Path, msg: &str, code: u32) {
    let mut p = Path::new();
    p.b[..home.n].copy_from_slice(&home.b[..home.n]);
    p.n = home.n;
    p.push("\\logs");
    p.mkdir();
    p.push("\\viper-asi.log");
    let mut line = [0u8; 400];
    let mut n = 0;
    let mut put = |s: &[u8]| {
        for &c in s {
            if n < line.len() - 2 {
                line[n] = c;
                n += 1;
            }
        }
    };
    put(b"viper_asi: ");
    put(msg.as_bytes());
    if code != 0 {
        put(b" (error ");
        let mut d = [0u8; 10];
        let (mut v, mut k) = (code, 0);
        while v > 0 || k == 0 {
            d[k] = b'0' + (v % 10) as u8;
            v /= 10;
            k += 1;
        }
        while k > 0 {
            k -= 1;
            put(&[d[k]]);
        }
        put(b")");
    }
    put(b"\r\n");
    unsafe {
        let h = CreateFileW(p.ptr(), 4, 3, core::ptr::null_mut(), 4, 0x80, core::ptr::null_mut());
        if h as isize != -1 {
            let mut w = 0;
            WriteFile(h, line.as_ptr(), n as u32, &mut w, core::ptr::null_mut());
            CloseHandle(h);
        }
    }
}

type StartFn = unsafe extern "C" fn(*const StartInfo) -> i32;

fn start(me: H) {
    let Some(home) = home() else { return };
    let mut src = Path::new();
    if !src.env("VIPER_CORE") {
        src.b[..home.n].copy_from_slice(&home.b[..home.n]);
        src.n = home.n;
        src.push("\\core\\viper_core.dll");
    }
    if unsafe { GetFileAttributesW(src.ptr()) } == u32::MAX {
        log(&home, "viper_core.dll is not in the VIper folder's core folder: VIper does not run (start the game from the VIper launcher once)", 0);
        return;
    }
    // A copy of its own for this process, so the original can be replaced while the game runs.
    let mut dst = Path::new();
    dst.b[..home.n].copy_from_slice(&home.b[..home.n]);
    dst.n = home.n;
    dst.push("\\core");
    dst.mkdir();
    dst.push("\\run");
    dst.mkdir();
    dst.push("\\viper_core-").push_u32(unsafe { GetCurrentProcessId() }).push(".dll");
    let copied = unsafe { CopyFileW(src.ptr(), dst.ptr(), 0) } != 0;
    // Not copied: another copy of this DLL (in a second mods folder) may have loaded it already.
    let path = if copied || unsafe { GetFileAttributesW(dst.ptr()) } != u32::MAX { &dst } else { &src };
    let m = unsafe { LoadLibraryExW(path.ptr(), core::ptr::null_mut(), 0) };
    if m.is_null() {
        log(&home, "viper_core.dll did not load", unsafe { GetLastError() });
        return;
    }
    let f = unsafe { GetProcAddress(m, b"viper_core_start\0".as_ptr()) };
    if f.is_null() {
        log(&home, "viper_core.dll has no viper_core_start", 0);
        return;
    }
    let mut own = Path::new();
    own.n = unsafe { GetModuleFileNameW(me, own.b.as_mut_ptr(), own.b.len() as u32) } as usize;
    let info = StartInfo {
        size: core::mem::size_of::<StartInfo>() as u32,
        stub_version: STUB_VERSION,
        stub_path: own.ptr(),
        home: home.ptr(),
    };
    // SAFETY: the export `viper_core_start` of viper_core.dll has this signature. It copies what
    // it keeps before returning.
    let r = unsafe { core::mem::transmute::<H, StartFn>(f)(&info) };
    if r < 0 {
        log(&home, "viper_core_start refused to start", (-r) as u32);
    }
}

/// The entry point: starts VIper on process attach, does nothing else.
#[no_mangle]
pub extern "system" fn DllMain(me: H, reason: u32, _: H) -> i32 {
    if reason == 1 {
        unsafe { DisableThreadLibraryCalls(me) };
        start(me);
    }
    1
}
