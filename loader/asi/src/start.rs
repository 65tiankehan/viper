//! Starting VIper from a DLL a runtime loads: shared by `viper_asi.dll` (this crate) and the
//! `xinput1_4.dll` proxy (`loader/proxy`). Copies `viper_core.dll` to a name of its own for this
//! process, loads it and calls `viper_core_start`. Never fails the caller: problems go to
//! `<VIper folder>\logs\viper-asi.log`.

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
    pub fn DisableThreadLibraryCalls(m: H) -> i32;
    fn GetLastError() -> u32;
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
    fn exists(&self) -> bool {
        unsafe { GetFileAttributesW(self.ptr()) != u32::MAX }
    }
    fn copy_from(&mut self, other: &Path) {
        self.b[..other.n].copy_from_slice(&other.b[..other.n]);
        self.n = other.n;
        self.b[self.n] = 0;
    }
    fn trim_trailing_sep(&mut self) {
        while self.n > 0 && matches!(self.b[self.n - 1], 0x5C | 0x2F) {
            self.n -= 1;
            self.b[self.n] = 0;
        }
    }
    fn parent_dir(&mut self) -> bool {
        self.trim_trailing_sep();
        while self.n > 0 && !matches!(self.b[self.n - 1], 0x5C | 0x2F) {
            self.n -= 1;
        }
        self.trim_trailing_sep();
        self.b[self.n] = 0;
        self.n > 0
    }
}

/// Resolves `(home, core_dll)` with portable fallback:
/// 1. `VIPER_HOME` (and optional `VIPER_CORE`) if set;
/// 2. Portable install next to this DLL (`<stub_dir>\viper\core\viper_core.dll`,
///    `<stub_dir>\core\viper_core.dll`, or `<stub_dir>\viper_core.dll`);
/// 3. Shared install in `%LOCALAPPDATA%\VIper\core\viper_core.dll`.
fn resolve_home_and_core(own: &Path) -> Option<(Path, Path)> {
    let mut home = Path::new();
    if home.env("VIPER_HOME") {
        home.trim_trailing_sep();
        let mut src = Path::new();
        if !src.env("VIPER_CORE") {
            src.copy_from(&home);
            src.push("\\core\\viper_core.dll");
        }
        return Some((home, src));
    }

    // Portable mode: a standalone framework drop next to viper_asi.dll / xinput1_4.dll.
    let mut stub_dir = Path::new();
    stub_dir.copy_from(own);
    if stub_dir.parent_dir() {
        let mut h = Path::new();
        h.copy_from(&stub_dir);
        h.push("\\viper");
        let mut c = Path::new();
        c.copy_from(&h);
        c.push("\\core\\viper_core.dll");
        if c.exists() {
            return Some((h, c));
        }
        c.copy_from(&stub_dir);
        c.push("\\core\\viper_core.dll");
        if c.exists() {
            return Some((stub_dir, c));
        }
        c.copy_from(&stub_dir);
        c.push("\\viper_core.dll");
        if c.exists() {
            return Some((stub_dir, c));
        }
    }

    if !home.env("LOCALAPPDATA") {
        return None;
    }
    home.push("\\VIper");
    let mut src = Path::new();
    if !src.env("VIPER_CORE") {
        src.copy_from(&home);
        src.push("\\core\\viper_core.dll");
    }
    Some((home, src))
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

fn starts_with_ascii_ci(name: &[u16], prefix: &[u8]) -> bool {
    let lower = |c: u16| if (0x41..=0x5A).contains(&c) { c + 0x20 } else { c };
    name.len() > prefix.len() && name.iter().zip(prefix).all(|(&c, &p)| lower(c) == p as u16)
}

/// Whether this process is VIper's own mod manager (`viper-mod-manager.exe`, `viper.exe`,
/// `*.previous.exe`, ...): it imports `xinput1_4.dll` too, and the proxy may sit beside a runtime.
fn in_mod_manager() -> bool {
    let mut p = Path::new();
    p.n = unsafe { GetModuleFileNameW(core::ptr::null_mut(), p.b.as_mut_ptr(), p.b.len() as u32) } as usize;
    let name = p.b[..p.n].rsplit(|&c| c == 0x5C || c == 0x2F).next().unwrap_or(&[]);
    starts_with_ascii_ci(name, b"viper.") || starts_with_ascii_ci(name, b"viper-mod-manager.")
}

pub fn start(me: H) {
    // Not in VIper's own mod manager, and not when the game is started without mods (VIPER_OFF=1).
    if in_mod_manager() || Path::new().env("VIPER_OFF") {
        return;
    }
    let mut own = Path::new();
    own.n = unsafe { GetModuleFileNameW(me, own.b.as_mut_ptr(), own.b.len() as u32) } as usize;
    let Some((home, src)) = resolve_home_and_core(&own) else { return };
    if !src.exists() {
        log(
            &home,
            "viper_core.dll not found: VIper does not run (run Install-VIper.cmd or VIper Mod Manager once)",
            0,
        );
        return;
    }
    // A copy of its own for this process, so the original can be replaced while the game runs.
    let mut dst = Path::new();
    dst.copy_from(&home);
    dst.push("\\core");
    dst.mkdir();
    dst.push("\\run");
    dst.mkdir();
    dst.push("\\viper_core-").push_u32(unsafe { GetCurrentProcessId() }).push(".dll");
    let copied = unsafe { CopyFileW(src.ptr(), dst.ptr(), 0) } != 0;
    // Not copied: another copy of this DLL (in a second mods folder) may have loaded it already.
    let path = if copied || dst.exists() { &dst } else { &src };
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
