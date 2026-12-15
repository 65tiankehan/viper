//! `viper_core.dll`: VIper inside a runtime that runs the game from its own, untouched executable.
//!
//! `viper_asi.dll`, loaded by the runtime from its mods folder, loads a private copy of this DLL and
//! calls [`viper_core_start`], which starts one thread and returns. That thread
//!
//! 1. waits for the runtime to map the game (every runtime measured loads its mods first): it
//!    looks through the address space for an allocation whose PE header is the supported build's,
//!    then for both hook sites to hold their bytes;
//! 2. checks the mapped image against the build (`viper_loader::verify_mapped`: every signature,
//!    allowing the runtime's own rewrite of TLS reads), and does nothing more if it differs;
//! 3. loads every mod in the mods folder (`%VIPER_HOME%\mods`, default `%LOCALAPPDATA%\VIper\mods`,
//!    or `VIPER_MODS_DIR`) with the system loader, from copies named by their content in
//!    `core\mods-cache` (the originals stay free to be replaced), after checking each has no
//!    entry point and no imports (this step runs first, before the game is mapped); fills each
//!    link block as `viper-patch` would (the game's base and import slots, the mod's slot, its
//!    `<name>.toml`, the next mod's hook entry as `hook_resume`) and its `VIPER_GAME_TABLE`;
//! 4. writes a code page within 2 GB of the game (the trampoline of the input hook, a jump to the
//!    first mod's hook entry, the early-registration stub calling every mod's
//!    `viper_early_init`) and registers its unwind data;
//! 5. points the two hook sites at it, each with one atomic 8-byte write: the cheat-input
//!    handler's prologue jumps to the first mod's hook entry, and the call that creates each
//!    streamed UI movie goes through the early stub;
//! 6. keeps an eye on both sites for two minutes, in case the runtime writes over them.
//!
//! The mods are the same DLLs `viper-patch` links, with the same ABI; nothing in them changes.
//! Log: `%VIPER_HOME%\logs\viper-core.log`.

#![no_std]
#![allow(suspicious_runtime_symbol_definitions)]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use viper_layout::{
    game, GameTable, Image, CONFIG_SIZE, EARLY_EXPORT, GAME_TABLE_EXPORT, HOME_DIR_EXPORT,
    HOME_DIR_LEN, HOOK_EXPORT, LINK_EXPORT, NOTICE_EXPORT, NOTICE_LEN, RELOAD_CONFIG_EXPORT,
    UNLOAD_EXPORT,
};
use viper_loader as vl;
use viper_rt::hot::{self as rthot, LinkValues};

type H = *mut c_void;

#[repr(C)]
struct Mbi {
    base: usize,
    alloc_base: usize,
    alloc_protect: u32,
    partition: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    typ: u32,
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}

#[repr(C)]
struct FindData {
    attrs: u32,
    times: [u32; 6],
    size_high: u32,
    size_low: u32,
    reserved: [u32; 2],
    name: [u16; 260],
    alt: [u16; 14],
}

#[link(name = "kernel32", kind = "raw-dylib")]
extern "system" {
    fn CreateFileW(n: *const u16, a: u32, s: u32, sa: H, c: u32, f: u32, t: H) -> H;
    fn ReadFile(h: H, b: *mut u8, n: u32, r: *mut u32, o: H) -> i32;
    fn WriteFile(h: H, b: *const u8, n: u32, w: *mut u32, o: H) -> i32;
    fn GetFileSizeEx(h: H, s: *mut i64) -> i32;
    fn SetFilePointerEx(h: H, dist: i64, new_pos: *mut i64, method: u32) -> i32;
    fn CloseHandle(h: H) -> i32;
    fn CreateDirectoryW(n: *const u16, sa: H) -> i32;
    fn DeleteFileW(n: *const u16) -> i32;
    fn RemoveDirectoryW(n: *const u16) -> i32;
    fn MoveFileExW(a: *const u16, b: *const u16, f: u32) -> i32;
    fn FindFirstFileW(n: *const u16, d: *mut FindData) -> H;
    fn FindNextFileW(h: H, d: *mut FindData) -> i32;
    fn FindClose(h: H) -> i32;
    fn GetEnvironmentVariableW(n: *const u16, b: *mut u16, s: u32) -> u32;
    fn GetModuleFileNameW(m: H, b: *mut u16, n: u32) -> u32;
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcess() -> H;
    fn GetSystemTimeAsFileTime(t: *mut u64);
    fn GetProcessTimes(p: H, c: *mut u64, e: *mut u64, k: *mut u64, u: *mut u64) -> i32;
    fn CreateThread(a: H, s: usize, f: extern "system" fn(H) -> u32, p: H, fl: u32, id: *mut u32) -> H;
    fn Sleep(ms: u32);
    fn VirtualQuery(a: usize, m: *mut Mbi, l: usize) -> usize;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> H;
    fn Process32FirstW(h: H, e: *mut ProcessEntry) -> i32;
    fn Process32NextW(h: H, e: *mut ProcessEntry) -> i32;
    fn ReadProcessMemory(p: H, a: usize, b: *mut u8, n: usize, r: *mut usize) -> i32;
    fn VirtualAlloc(a: usize, s: usize, t: u32, p: u32) -> usize;
    fn VirtualProtect(a: usize, s: usize, p: u32, o: *mut u32) -> i32;
    fn FlushInstructionCache(p: H, a: usize, s: usize) -> i32;
    fn LoadLibraryExW(n: *const u16, f: H, fl: u32) -> usize;
    fn GetProcAddress(m: H, name: *const u8) -> *const c_void;
    fn GetLastError() -> u32;
    fn GetProcessHeap() -> H;
    fn HeapAlloc(h: H, f: u32, n: usize) -> *mut u8;
    fn HeapReAlloc(h: H, f: u32, p: *mut u8, n: usize) -> *mut u8;
    fn HeapFree(h: H, f: u32, p: *mut u8) -> i32;
    fn ExitThread(code: u32) -> !;
    fn AddVectoredExceptionHandler(first: u32, f: unsafe extern "system" fn(*mut ExceptionPointers) -> i32) -> H;
    fn RemoveVectoredExceptionHandler(h: H) -> u32;
}

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    fn RtlAddFunctionTable(t: *const u32, n: u32, base: u64) -> u8;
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
    fn strlen(s: *const u8) -> usize;
}

#[no_mangle]
#[used]
static _fltused: i32 = 0;

/// The personality routine the precompiled `core`/`alloc` name in their unwind data. Nothing in
/// this DLL catches anything (`panic = "abort"`): a foreign exception passing through is left to
/// the frames above (`ExceptionContinueSearch`).
#[no_mangle]
pub extern "C" fn __CxxFrameHandler3(_: H, _: H, _: H, _: H) -> i32 {
    1
}

// ---- allocator and panics ----------------------------------------------------------------------

struct Heap;
unsafe impl core::alloc::GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: core::alloc::Layout) -> *mut u8 {
        if l.align() > 16 {
            return core::ptr::null_mut();
        }
        HeapAlloc(GetProcessHeap(), 0, l.size())
    }
    unsafe fn alloc_zeroed(&self, l: core::alloc::Layout) -> *mut u8 {
        if l.align() > 16 {
            return core::ptr::null_mut();
        }
        HeapAlloc(GetProcessHeap(), 8, l.size())
    }
    unsafe fn dealloc(&self, p: *mut u8, _: core::alloc::Layout) {
        HeapFree(GetProcessHeap(), 0, p);
    }
    unsafe fn realloc(&self, p: *mut u8, l: core::alloc::Layout, n: usize) -> *mut u8 {
        if l.align() > 16 {
            return core::ptr::null_mut();
        }
        HeapReAlloc(GetProcessHeap(), 0, p, n)
    }
}

#[global_allocator]
static HEAP: Heap = Heap;

/// Everything runs on the core's own thread: a panic ends that thread only, and the game runs on
/// (with whatever was installed before it, which is consistent: the hook sites are written last).
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    log(&format!("PANIC: {info}; VIper stops here, the game runs on"));
    unsafe { ExitThread(3) }
}

// ---- a fault on the core's thread ends that thread, not the game --------------------------------

#[repr(C)]
pub struct ExceptionPointers {
    record: *const u32,
    context: *mut u8,
}

/// The core's own thread while it runs (0 once it is done, so a game thread that later gets the
/// same id is never touched).
static WORKER_TID: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// An access violation on the core's thread (memory a runtime freed under us, say) must not take
/// the game down: the thread is sent to `ExitThread` instead. The hook sites are written last and
/// each in one step, so whatever was installed before is consistent.
unsafe extern "system" fn on_fault(p: *mut ExceptionPointers) -> i32 {
    const ACCESS_VIOLATION: u32 = 0xC000_0005;
    let tid = WORKER_TID.load(Ordering::Relaxed);
    if tid == 0 || tid != GetCurrentThreadId() || p.is_null() || (*p).record.is_null() || *(*p).record != ACCESS_VIOLATION {
        return 0; // EXCEPTION_CONTINUE_SEARCH
    }
    WORKER_TID.store(0, Ordering::Relaxed);
    let ctx = (*p).context;
    // CONTEXT (x64): Rcx at 0x80, Rsp at 0x98, Rip at 0xF8. "Call" ExitThread(4) on an aligned stack.
    let rsp = (core::ptr::read_unaligned(ctx.add(0x98) as *const u64) & !0xF) - 8;
    core::ptr::write_unaligned(ctx.add(0x98) as *mut u64, rsp);
    core::ptr::write_unaligned(ctx.add(0x80) as *mut u64, 4);
    core::ptr::write_unaligned(ctx.add(0xF8) as *mut u64, ExitThread as *const () as usize as u64);
    -1 // EXCEPTION_CONTINUE_EXECUTION
}

// ---- small Windows helpers ---------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

fn narrow(w: &[u16]) -> String {
    String::from_utf16_lossy(w.split(|&c| c == 0).next().unwrap_or(&[]))
}

fn env(name: &str) -> Option<String> {
    let n = wide(name);
    let mut b = [0u16; 1024];
    let len = unsafe { GetEnvironmentVariableW(n.as_ptr(), b.as_mut_ptr(), b.len() as u32) } as usize;
    (len > 0 && len < b.len()).then(|| narrow(&b[..len]))
}

fn now_ms() -> u64 {
    let mut ft = 0u64;
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    ft / 10_000
}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

fn read_file(path: &str, max: usize) -> Option<Vec<u8>> {
    let p = wide(path);
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            0x8000_0000,
            1 | 2 | 4,
            core::ptr::null_mut(),
            3,
            0x80,
            core::ptr::null_mut(),
        )
    };
    if h as isize == -1 {
        return None;
    }
    let mut size = 0i64;
    let ok = unsafe { GetFileSizeEx(h, &mut size) } != 0 && size >= 0 && (size as usize) <= max;
    let mut out = Vec::new();
    if ok {
        out.resize(size as usize, 0);
        let mut at = 0usize;
        while at < out.len() {
            let mut n = 0u32;
            let chunk = (out.len() - at).min(1 << 24) as u32;
            if unsafe { ReadFile(h, out.as_mut_ptr().add(at), chunk, &mut n, core::ptr::null_mut()) } == 0 || n == 0 {
                break;
            }
            at += n as usize;
        }
        out.truncate(at);
    }
    unsafe { CloseHandle(h) };
    (ok && out.len() == size as usize).then_some(out)
}

fn write_file(path: &str, bytes: &[u8]) -> bool {
    let p = wide(path);
    let h = unsafe { CreateFileW(p.as_ptr(), 0x4000_0000, 0, core::ptr::null_mut(), 2, 0x80, core::ptr::null_mut()) };
    if h as isize == -1 {
        return false;
    }
    let mut w = 0u32;
    let ok = unsafe { WriteFile(h, bytes.as_ptr(), bytes.len() as u32, &mut w, core::ptr::null_mut()) } != 0 && w as usize == bytes.len();
    unsafe { CloseHandle(h) };
    ok
}

fn mkdir(path: &str) {
    let p = wide(path);
    unsafe { CreateDirectoryW(p.as_ptr(), core::ptr::null_mut()) };
}

fn delete(path: &str) -> bool {
    let p = wide(path);
    unsafe { DeleteFileW(p.as_ptr()) != 0 }
}

/// `(name, is_dir)` of each entry of `dir`.
fn list(dir: &str) -> Vec<(String, bool)> {
    let pat = wide(&format!("{dir}\\*"));
    let mut d: FindData = unsafe { core::mem::zeroed() };
    let h = unsafe { FindFirstFileW(pat.as_ptr(), &mut d) };
    let mut out = Vec::new();
    if h as isize == -1 {
        return out;
    }
    loop {
        let name = narrow(&d.name);
        if name != "." && name != ".." {
            out.push((name, d.attrs & 0x10 != 0));
        }
        if unsafe { FindNextFileW(h, &mut d) } == 0 {
            break;
        }
    }
    unsafe { FindClose(h) };
    out
}

// ---- log ----------------------------------------------------------------------------------------

static mut LOG_PATH: Option<Vec<u16>> = None;
static PROC_START_MS: AtomicU64 = AtomicU64::new(0);

fn log(msg: &str) {
    // SAFETY: written once by `viper_core_start` before the thread starts; read-only after.
    let Some(path) = (unsafe { (*core::ptr::addr_of!(LOG_PATH)).as_ref() }) else {
        return;
    };
    let line = format!(
        "[pid {} tid {} +{} ms] {msg}\r\n",
        unsafe { GetCurrentProcessId() },
        unsafe { GetCurrentThreadId() },
        now_ms().saturating_sub(PROC_START_MS.load(Ordering::Relaxed))
    );
    unsafe {
        let h = CreateFileW(path.as_ptr(), 4, 3, core::ptr::null_mut(), 4, 0x80, core::ptr::null_mut());
        if h as isize != -1 {
            let mut w = 0;
            WriteFile(h, line.as_ptr(), line.len() as u32, &mut w, core::ptr::null_mut());
            CloseHandle(h);
        }
    }
}

macro_rules! log { ($($t:tt)*) => { log(&format!($($t)*)) } }

// ---- memory -------------------------------------------------------------------------------------

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_FREE: u32 = 0x10000;
const MEM_IMAGE: u32 = 0x100_0000;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;

fn query(a: usize) -> Option<Mbi> {
    let mut m: Mbi = unsafe { core::mem::zeroed() };
    (unsafe { VirtualQuery(a, &mut m, core::mem::size_of::<Mbi>()) } != 0).then_some(m)
}

fn readable(m: &Mbi) -> bool {
    m.state == MEM_COMMIT && m.protect & 0xFF != 0 && m.protect & 0x01 == 0 && m.protect & 0x100 == 0
}

/// The mapped game, as `viper_layout::Image`: reads are checked against the image's committed,
/// readable regions (listed once).
struct Mapped {
    base: usize,
    size: usize,
    regions: Vec<(usize, usize)>,
}

impl Mapped {
    fn new(base: usize, size: usize) -> Self {
        let mut regions: Vec<(usize, usize)> = Vec::new();
        let mut a = base;
        while a < base + size {
            let Some(m) = query(a) else { break };
            let end = (m.base + m.region_size).min(base + size);
            if readable(&m) {
                match regions.last_mut() {
                    Some(last) if last.1 == m.base => last.1 = end,
                    _ => regions.push((m.base.max(base), end)),
                }
            }
            a = m.base + m.region_size.max(0x1000);
        }
        Self { base, size, regions }
    }
}

impl Image for Mapped {
    fn read(&self, rva: u32, len: usize) -> Option<&[u8]> {
        let a = self.base.checked_add(rva as usize)?;
        let e = a.checked_add(len)?;
        if rva as usize + len > self.size || !self.regions.iter().any(|&(s, t)| a >= s && e <= t) {
            return None;
        }
        // SAFETY: inside a committed, readable region of the image.
        Some(unsafe { core::slice::from_raw_parts(a as *const u8, len) })
    }
}

/// Looks through the address space for an allocation that starts with the supported build's
/// header. A runtime maps the game where it likes and keeps it out of the module list.
/// `image_only`: only image mappings count. ReVIctory also keeps the executable's raw bytes in
/// private memory (same header, file layout), next to the image it maps; that copy is never the game.
fn find_game(skip: &[usize], image_only: bool) -> Option<usize> {
    let b = &game::SUPPORTED;
    let mut a = 0x10000usize;
    while a < 0x7FFF_FFFE_0000 {
        let m = query(a)?;
        if m.base == m.alloc_base && readable(&m) && m.region_size >= 0x400 {
            // Copied, not read in place: the runtime may free the region between the query and
            // the read (it is busy mapping), and a copy then just fails.
            let mut header = [0u8; 0x400];
            let mut got = 0usize;
            let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), m.base, header.as_mut_ptr(), header.len(), &mut got) } != 0;
            if ok && got == header.len() && vl::header_matches(b, &header) && !skip.contains(&m.base) && (!image_only || m.typ == MEM_IMAGE)
            {
                return Some(m.base);
            }
        }
        a = m.base + m.region_size.max(0x1000);
    }
    None
}

/// A mapped game executable of another build than the supported one: an image mapping with an
/// x86-64 executable header (not a DLL), the console title's preferred base and an image size
/// over 128 MiB. Returns its timestamp and size for the status file.
fn other_build() -> Option<String> {
    let mut a = 0x10000usize;
    while a < 0x7FFF_FFFE_0000 {
        let m = query(a)?;
        if m.base == m.alloc_base && m.typ == MEM_IMAGE && readable(&m) && m.region_size >= 0x400 {
            let mut h = [0u8; 0x400];
            let mut got = 0usize;
            let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), m.base, h.as_mut_ptr(), h.len(), &mut got) } != 0;
            let u16_at = |o: usize| h.get(o..o + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
            let u32_at = |o: usize| h.get(o..o + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
            let u64_at = |o: usize| h.get(o..o + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
            let nt = u32_at(0x3C) as usize;
            if ok
                && u16_at(0) == 0x5A4D
                && nt < 0x300
                && u32_at(nt) == 0x4550
                && u16_at(nt + 4) == 0x8664
                && u16_at(nt + 22) & 0x2000 == 0
                && u64_at(nt + 24 + 24) == game::PREFERRED_BASE
                && u32_at(nt + 24 + 56) >= 0x0800_0000
                && u32_at(nt + 8) != game::TIMESTAMP
            {
                return Some(format!(
                    "timestamp {:#010x}, image size {:#x}",
                    u32_at(nt + 8),
                    u32_at(nt + 24 + 56)
                ));
            }
        }
        a = m.base + m.region_size.max(0x1000);
    }
    None
}

fn site_ok(img: &Mapped, s: &viper_layout::Site) -> bool {
    img.read(s.rva, s.bytes.len()) == Some(s.bytes)
}

/// Commits a read-write 64 KiB granule within reach of `sites`.
fn alloc_near(base: usize, sites: &[u64]) -> Option<usize> {
    let mut k = 0u64;
    while let Some(a) = vl::page_candidate(base as u64, game::SIZE_OF_IMAGE, sites, k) {
        k += 1;
        if query(a as usize).is_some_and(|m| m.state == MEM_FREE) {
            let p = unsafe { VirtualAlloc(a as usize, 0x1_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
            if p != 0 {
                return Some(p);
            }
        }
    }
    None
}

/// Writes one [`vl::QwordPatch`] with a compare-and-swap. `false` if the qword changed since it
/// was read, or the page could not be made writable.
fn write_qword(p: &vl::QwordPatch) -> bool {
    let at = p.at as usize;
    let mut old = 0u32;
    if unsafe { VirtualProtect(at, 8, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        log!("VirtualProtect({at:#x}) failed: error {}", last_error());
        return false;
    }
    // SAFETY: an aligned qword of the game's code, writable now.
    let a = unsafe { &*(at as *const AtomicU64) };
    let ok = a.compare_exchange(p.old, p.new, Ordering::SeqCst, Ordering::SeqCst).is_ok();
    let mut x = 0u32;
    unsafe {
        VirtualProtect(at, 8, old, &mut x);
        FlushInstructionCache(GetCurrentProcess(), at, 8);
    }
    ok
}

fn qword(at: u64) -> u64 {
    // SAFETY: an aligned qword inside the mapped image (the caller checked the site is readable).
    unsafe { core::ptr::read_volatile((at & !7) as *const u64) }
}

/// UNWIND_INFO of the game function starting at `rva`, from the image's exception table.
fn function_unwind(img: &Mapped, rva: u32) -> Option<&[u8]> {
    let nt = u32::from_le_bytes(img.read(0x3C, 4)?.try_into().ok()?);
    let dir = img.read(nt + 24 + 112 + 3 * 8, 8)?;
    let (prva, psize) = (
        u32::from_le_bytes(dir[..4].try_into().ok()?),
        u32::from_le_bytes(dir[4..].try_into().ok()?),
    );
    let t = img.read(prva, psize as usize)?;
    let (mut lo, mut hi) = (0usize, t.len() / 12);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let b = u32::from_le_bytes(t[12 * mid..12 * mid + 4].try_into().ok()?);
        if b == rva {
            let u = u32::from_le_bytes(t[12 * mid + 8..12 * mid + 12].try_into().ok()?);
            let codes = *img.read(u + 2, 1)?.first()? as usize;
            return img.read(u, 4 + 2 * (codes + (codes & 1)));
        }
        if b < rva {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    None
}

// ---- mods -----------------------------------------------------------------------------------------

/// The game's symbol table, as `viper-patch` places it in `.viper` for the supported build. Each
/// mod that exports `VIPER_GAME_TABLE` gets its address.
static TABLE: GameTable = GameTable::for_supported();

pub struct Loaded {
    pub file: String,
    pub base: usize,
    pub link: usize,
    pub entry: usize,
    pub unload: Option<usize>,
    pub reload_config: Option<usize>,
    pub early: Option<usize>,
    pub table_slot: Option<usize>,
    /// `VIPER_HOME_DIR`, when the mod has it (SDK 0.3 and later): the VIper folder, where the mod
    /// keeps `viper.toml`, its settings, storage and log. Older mods use the game folder.
    pub home_slot: Option<usize>,
    /// `VIPER_NOTICE` (`[u16; NOTICE_LEN]`), the built-in host mod's: the startup notice it shows.
    pub notice_slot: Option<usize>,
    pub dll_hash: u64,
    pub config: Vec<u8>,
}

/// Loads every mod in `dir` (file-name order, case-insensitive) from a copy in `cache`, and
/// removes the copies there no mod needs any more (those another game has loaded stay).
fn load_mods(dir: &str, cache: &str, refused: &mut Vec<(String, String)>) -> Vec<Loaded> {
    let mut keep: Vec<String> = Vec::new();
    let mut names: Vec<String> = list(dir)
        .into_iter()
        .filter(|(n, d)| !d && vl::is_mod_name(n))
        .map(|(n, _)| n)
        .collect();
    names.sort_by_key(|n| n.to_ascii_lowercase());
    // A mod that is also in the hot-reload folder next to the mods folder runs from there (the
    // hot-reload host loads it), never twice: as the launcher does for a patched game.
    let hot: Vec<String> = dir
        .rsplit_once('\\')
        .map(|(parent, _)| list(&format!("{parent}\\{}", viper_layout::HOT_DIR)))
        .unwrap_or_default()
        .into_iter()
        .filter(|(n, d)| !d && vl::is_mod_name(n))
        .map(|(n, _)| n.to_ascii_lowercase())
        .collect();
    let mut out = Vec::new();
    for name in names {
        if hot.contains(&name.to_ascii_lowercase()) && !name.eq_ignore_ascii_case("viper_hotload.dll") {
            log!("mod {name}: left out, the hot-reload folder has it");
            continue;
        }
        if out.len() >= vl::MAX_MODS {
            log!("more than {} mods: {name} and later ones are left out", vl::MAX_MODS);
            break;
        }
        let path = format!("{dir}\\{name}");
        let Some(bytes) = read_file(&path, rthot::MAX_DLL) else {
            log!("mod {name}: cannot read it (error {})", last_error());
            continue;
        };
        if let Err(e) = vl::check_mod_file(&bytes) {
            log!("mod {name}: not loaded: {e}");
            refused.push((name.clone(), e.into()));
            continue;
        }
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
        let toml = format!("{dir}\\{stem}.toml");
        let config = match file_size(&toml) {
            None => Vec::new(),
            Some(n) if n >= CONFIG_SIZE as u64 => {
                log!("mod {name}: not loaded: {stem}.toml is {n} bytes; at most {} fit", CONFIG_SIZE - 1);
                refused.push((name.clone(), format!("{stem}.toml is over 4 KiB")));
                continue;
            }
            Some(_) => read_file(&toml, CONFIG_SIZE).unwrap_or_default(),
        };
        if config.contains(&0) {
            log!("mod {name}: not loaded: {stem}.toml contains a NUL byte");
            refused.push((name.clone(), format!("{stem}.toml contains a NUL byte")));
            continue;
        }
        if config.len() >= CONFIG_SIZE {
            log!(
                "mod {name}: not loaded: {stem}.toml is {} bytes; at most {} fit",
                config.len(),
                CONFIG_SIZE - 1
            );
            continue;
        }
        // The copy is named by its content, so an unchanged mod is not written (and scanned)
        // again at every start, and two games never fight over one copy.
        let dll_hash = rthot::fnv1a(&bytes);
        let copy = format!("{cache}\\{:016x}_{name}", dll_hash);
        if file_size(&copy) != Some(bytes.len() as u64) {
            let tmp = format!("{copy}.{}.tmp", unsafe { GetCurrentProcessId() });
            let (t, c) = (wide(&tmp), wide(&copy));
            if !write_file(&tmp, &bytes) || unsafe { MoveFileExW(t.as_ptr(), c.as_ptr(), 1) } == 0 {
                delete(&tmp);
                if file_size(&copy) != Some(bytes.len() as u64) {
                    log!("mod {name}: cannot write its copy {copy} (error {})", last_error());
                    continue;
                }
            }
        }
        keep.push(copy.clone());
        let w = wide(&copy);
        let base = unsafe { LoadLibraryExW(w.as_ptr(), core::ptr::null_mut(), 0) };
        if base == 0 {
            let e = last_error();
            log!("mod {name}: the system loader refused it (error {e})");
            refused.push((name.clone(), format!("Windows refused to load it (error {e})")));
            continue;
        }
        // SAFETY: an image the system loader just mapped.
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
        let notice_slot = unsafe { rthot::find_export(base, NOTICE_EXPORT) };
        let (Some(link), Some(entry)) = (link, entry) else {
            log!("mod {name}: not a VIper mod (no {LINK_EXPORT} and {HOOK_EXPORT} exports); left mapped, never called");
            refused.push((name.clone(), "not a VIper mod".into()));
            continue;
        };
        log!(
            "mod {name}: mapped at {base:#x} ({} KB){}{}",
            bytes.len() / 1024,
            if early.is_some() { ", registers early" } else { "" },
            if config.is_empty() {
                String::new()
            } else {
                format!(", {stem}.toml {} bytes", config.len())
            }
        );
        out.push(Loaded {
            file: name,
            base,
            link,
            entry,
            unload,
            reload_config,
            early,
            table_slot,
            home_slot,
            notice_slot,
            dll_hash,
            config,
        });
    }
    for (f, d) in list(cache) {
        let path = format!("{cache}\\{f}");
        // Not one written in the last hour: another game starting now may be about to load it.
        if !d && !keep.iter().any(|k| k.eq_ignore_ascii_case(&path)) && file_age_ms(&path).is_some_and(|a| a > 3_600_000) {
            delete(&path);
        }
    }
    out
}

/// How long ago the file was last written.
fn file_age_ms(path: &str) -> Option<u64> {
    let p = wide(path);
    let mut d: FindData = unsafe { core::mem::zeroed() };
    let h = unsafe { FindFirstFileW(p.as_ptr(), &mut d) };
    if h as isize == -1 {
        return None;
    }
    unsafe { FindClose(h) };
    let written = ((d.times[5] as u64) << 32 | d.times[4] as u64) / 10_000;
    Some(now_ms().saturating_sub(written))
}

fn file_size(path: &str) -> Option<u64> {
    let p = wide(path);
    let h = unsafe { CreateFileW(p.as_ptr(), 0x80, 7, core::ptr::null_mut(), 3, 0x80, core::ptr::null_mut()) };
    if h as isize == -1 {
        return None;
    }
    let mut size = 0i64;
    let ok = unsafe { GetFileSizeEx(h, &mut size) } != 0;
    unsafe { CloseHandle(h) };
    ok.then_some(size as u64)
}

/// Removes the core copies of earlier runs that are no longer loaded (deleting a loaded DLL fails).
fn sweep(run_root: &str, own: &str) {
    for (name, is_dir) in list(run_root) {
        let path = format!("{run_root}\\{name}");
        if is_dir {
            for (f, d) in list(&path) {
                if !d {
                    delete(&format!("{path}\\{f}"));
                }
            }
            let w = wide(&path);
            unsafe { RemoveDirectoryW(w.as_ptr()) };
        } else if !is_dir && name.starts_with("viper_core-") && !own.eq_ignore_ascii_case(&name) {
            delete(&path);
        }
    }
}

// ---- status file (core -> launcher) -------------------------------------------------------------

/// What the launcher shows about this game: `<VIper folder>\status\<pid>.json`, rewritten (tmp +
/// rename) at each step and every 5 s while the game runs (`heartbeat`).
#[derive(Default)]
struct Status {
    pid: u32,
    parent_pid: u32,
    started_at: u64,
    runtime_exe: String,
    via: String,
    /// `waiting`, `running`, `unsupported`, `no-mods`, `failed`, `child` (the game runs in a child
    /// process of this one, which has its own file).
    state: &'static str,
    detail: String,
    game_build_ok: bool,
    mods_loaded: Vec<String>,
    mods_refused: Vec<(String, String)>,
    legacy_paths: Vec<String>,
    early_registration: bool,
    hooked_after_imports: bool,
    /// The game executable the player started (its folder is the game folder; [`attach::game_exe`]).
    game_exe: String,
    /// `viper.exe` started this game (`VIPER_FROM_LAUNCHER`).
    from_viper: bool,
    /// The core started the launcher for this game ([`attach`]).
    launcher_started: bool,
    /// The title was held at its entry point until Play ([`attach`]).
    held: bool,
    /// VISE runtime state: `"disabled"`, `"builtin"`, `"external"`, or `"failed"`.
    vise_state: &'static str,
    /// Shared beta-log session ID so periodic DLL uploads and final launcher exit upload coalesce.
    session_id: String,
    heartbeat: u64,
}

fn unix_now() -> u64 {
    let mut ft = 0u64;
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    (ft / 10_000_000).saturating_sub(11_644_473_600)
}

fn json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

impl Status {
    fn to_json(&self) -> String {
        let mut o = String::from("{");
        o.push_str(&format!(
            "\"version\":1,\"pid\":{},\"parent_pid\":{},\"started_at\":{},\"heartbeat\":{},",
            self.pid, self.parent_pid, self.started_at, self.heartbeat
        ));
        o.push_str("\"core_version\":");
        json_str(&mut o, env!("CARGO_PKG_VERSION"));
        for (k, v) in [
            ("runtime_exe", &self.runtime_exe),
            ("game_exe", &self.game_exe),
            ("via", &self.via),
            ("detail", &self.detail),
            ("session_id", &self.session_id),
        ] {
            o.push_str(&format!(",\"{k}\":"));
            json_str(&mut o, v);
        }
        o.push_str(",\"state\":");
        json_str(&mut o, self.state);
        if !self.vise_state.is_empty() {
            o.push_str(",\"vise_state\":");
            json_str(&mut o, self.vise_state);
        }
        o.push_str(&format!(
            ",\"game_build_ok\":{},\"early_registration\":{},\"hooked_after_imports\":{},\"from_viper\":{},\"launcher_started\":{},\"held\":{}",
            self.game_build_ok, self.early_registration, self.hooked_after_imports, self.from_viper, self.launcher_started, self.held
        ));
        for (k, list) in [("mods_loaded", &self.mods_loaded), ("legacy_paths", &self.legacy_paths)] {
            o.push_str(&format!(",\"{k}\":["));
            for (i, m) in list.iter().enumerate() {
                if i > 0 {
                    o.push(',');
                }
                json_str(&mut o, m);
            }
            o.push(']');
        }
        o.push_str(",\"mods_refused\":[");
        for (i, (n, why)) in self.mods_refused.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            o.push_str("{\"name\":");
            json_str(&mut o, n);
            o.push_str(",\"why\":");
            json_str(&mut o, why);
            o.push('}');
        }
        o.push_str("]}\n");
        o
    }

    fn write(&mut self, dir: &str) {
        self.heartbeat = unix_now();
        let path = format!("{dir}\\{}.json", self.pid);
        let tmp = format!("{path}.tmp");
        if write_file(&tmp, self.to_json().as_bytes()) {
            let (a, b) = (wide(&tmp), wide(&path));
            unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 1) };
        }
    }
}

/// The parent of this process (0 when unknown).
fn parent_pid() -> u32 {
    let me = unsafe { GetCurrentProcessId() };
    let h = unsafe { CreateToolhelp32Snapshot(2, 0) };
    if h as isize == -1 {
        return 0;
    }
    let mut e: ProcessEntry = unsafe { core::mem::zeroed() };
    e.size = core::mem::size_of::<ProcessEntry>() as u32;
    let mut found = 0;
    let mut ok = unsafe { Process32FirstW(h, &mut e) } != 0;
    while ok {
        if e.pid == me {
            found = e.parent;
            break;
        }
        ok = unsafe { Process32NextW(h, &mut e) } != 0;
    }
    unsafe { CloseHandle(h) };
    found
}

/// A child of this process whose core runs the game (Darner starts the game in a child of the
/// process that loaded its mods; both load the core). Its pid, when its status file says so.
fn child_with_game(dir: &str) -> Option<u32> {
    let me = unsafe { GetCurrentProcessId() };
    let needle = format!("\"parent_pid\":{me},");
    for (name, is_dir) in list(dir) {
        if is_dir || !name.ends_with(".json") {
            continue;
        }
        let Some(text) = read_file(&format!("{dir}\\{name}"), 64 * 1024) else {
            continue;
        };
        let text = String::from_utf8_lossy(&text);
        if text.contains(&needle) && !text.contains("\"state\":\"waiting\"") && !text.contains("\"state\":\"child\"") {
            return name.trim_end_matches(".json").parse().ok();
        }
    }
    None
}

/// Removes status files of processes that ended more than a day ago, keeping the newest 20.
fn prune_status(dir: &str) {
    let mut files: Vec<(u64, String)> = list(dir)
        .into_iter()
        .filter(|(n, d)| !d && n.ends_with(".json"))
        .filter_map(|(n, _)| {
            let p = format!("{dir}\\{n}");
            file_age_ms(&p).map(|a| (a, p))
        })
        .collect();
    files.sort();
    for (age, p) in files.into_iter().skip(20) {
        if age > 86_400_000 {
            delete(&p);
        }
    }
}

// ---- start --------------------------------------------------------------------------------------

/// What `viper_asi.dll` passes (see its `StartInfo`).
#[repr(C)]
pub struct StartInfo {
    pub size: u32,
    pub stub_version: u32,
    pub stub_path: *const u16,
    pub home: *const u16,
}

struct Settings {
    home: String,
    mods: String,
    stub: String,
}

static mut SETTINGS: Option<Settings> = None;
static STARTED: AtomicBool = AtomicBool::new(false);

unsafe fn cstr16(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while *p.add(n) != 0 && n < 4096 {
        n += 1;
    }
    narrow(core::slice::from_raw_parts(p, n))
}

/// Starts VIper in this process: one thread, which does everything (see the crate docs). Returns
/// at once: 0 started, 1 already running in this process, a negative value on a refusal.
///
/// # Safety
/// `info` points to a `StartInfo` (its strings NUL-terminated) for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn viper_core_start(info: *const StartInfo) -> i32 {
    if info.is_null() || ((*info).size as usize) < core::mem::size_of::<StartInfo>() {
        return -1;
    }
    if attach::is_helper_subprocess() {
        return 0;
    }
    if STARTED.swap(true, Ordering::SeqCst) {
        return 1;
    }
    let home = cstr16((*info).home);
    let stub = cstr16((*info).stub_path);
    if home.is_empty() {
        return -2;
    }
    let mods = env("VIPER_MODS_DIR").unwrap_or_else(|| format!("{home}\\mods"));
    let logs = env("VIPER_LOG_DIR").unwrap_or_else(|| format!("{home}\\logs"));
    mkdir(&home);
    mkdir(&logs);
    let log_file = format!("{logs}\\viper-core.log");
    // Keep the previous run's log as .old once it grows.
    if read_file(&log_file, 0).is_none() {
        let (a, b) = (wide(&log_file), wide(&format!("{log_file}.old")));
        MoveFileExW(a.as_ptr(), b.as_ptr(), 1);
    }
    LOG_PATH = Some(wide(&log_file));
    let mut created = 0u64;
    let mut x = 0u64;
    GetProcessTimes(GetCurrentProcess(), &mut created, &mut x, &mut x, &mut x);
    PROC_START_MS.store(created / 10_000, Ordering::Relaxed);
    SETTINGS = Some(Settings { home, mods, stub });
    let mut id = 0;
    let h = CreateThread(core::ptr::null_mut(), 0, main, core::ptr::null_mut(), 0, &mut id);
    if h.is_null() {
        log!("could not start the VIper thread (error {})", last_error());
        return -3;
    }
    CloseHandle(h);
    0
}

/// How long the thread waits for the runtime to map the game.
const WAIT_FOR_GAME_MS: u64 = 30 * 60 * 1000;
/// How long it waits, once the header is there, for the image to be complete and check out.
const WAIT_FOR_IMAGE_MS: u64 = 10_000;
/// How long it watches the hook sites afterwards.
const WATCH_MS: u64 = 120_000;

extern "system" fn main(_: H) -> u32 {
    WORKER_TID.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
    let veh = unsafe { AddVectoredExceptionHandler(1, on_fault) };
    let r = run();
    WORKER_TID.store(0, Ordering::SeqCst);
    if !veh.is_null() {
        unsafe { RemoveVectoredExceptionHandler(veh) };
    }
    r
}

fn run() -> u32 {
    // SAFETY: written before this thread started, never again.
    let s = unsafe { (*core::ptr::addr_of!(SETTINGS)).as_ref().unwrap() };
    let mut exe = [0u16; 520];
    unsafe { GetModuleFileNameW(core::ptr::null_mut(), exe.as_mut_ptr(), 520) };
    log!(
        "viper_core {} started in {} by {} (VIper folder {}, mods {})",
        env!("CARGO_PKG_VERSION"),
        narrow(&exe),
        s.stub,
        s.home,
        s.mods
    );
    let run_root = format!("{}\\core\\run", s.home);
    let cache = format!("{}\\core\\mods-cache", s.home);
    mkdir(&format!("{}\\core", s.home));
    mkdir(&run_root);
    mkdir(&cache);
    sweep(&run_root, &format!("viper_core-{}.dll", unsafe { GetCurrentProcessId() }));
    let status_dir = format!("{}\\status", s.home);
    mkdir(&status_dir);
    prune_status(&status_dir);
    let mut st = Status {
        pid: unsafe { GetCurrentProcessId() },
        parent_pid: parent_pid(),
        started_at: unix_now(),
        runtime_exe: narrow(&exe),
        via: s.stub.clone(),
        state: "waiting",
        ..Default::default()
    };
    st.write(&status_dir);

    // The mods first: the runtime maps the game after it has loaded its mods, and every moment
    // between that and the hooks lets the title run further without them. Even with 0 mods on
    // disk, viper_core still hooks the game so the player can press F10 / Ctrl+R and install mods
    // live in-game.
    let mods = load_mods(&s.mods, &cache, &mut st.mods_refused);
    if mods.is_empty() {
        log!("0 mods in {} at boot; hooking anyway for in-game overlay & live install", s.mods);
    }

    // 1. The game, and 2. whether it is complete and the supported build. A header that never
    // checks out (a raw copy of the file, say) is passed over and the search goes on.
    let b = &game::SUPPORTED;
    let t0 = now_ms();
    let mut rejected: Vec<usize> = Vec::new();
    let (base, img, t1) = 'search: loop {
        let mut next_child_look = 0u64;
        let base = loop {
            let waited = now_ms() - t0;
            // An image mapping is the game; anything else only once none has turned up for 10 s.
            if let Some(b) = find_game(&rejected, waited < 10_000) {
                break b;
            }
            if waited > WAIT_FOR_GAME_MS {
                log!(
                    "the game was not mapped within {} minutes: nothing to do",
                    WAIT_FOR_GAME_MS / 60_000
                );
                st.state = "failed";
                st.detail = "the game was not mapped in this process".into();
                st.write(&status_dir);
                return 0;
            }
            if waited > 10_000 && now_ms() >= next_child_look {
                next_child_look = now_ms() + 1000;
                // Darner runs the game in a child of the process that loaded its mods.
                if let Some(child) = child_with_game(&status_dir) {
                    log!("the game runs in process {child}, a child of this one: nothing to do here");
                    st.state = "child";
                    st.detail = format!("{child}");
                    st.write(&status_dir);
                    return 0;
                }
                if let Some(other) = other_build() {
                    if waited > 30_000 && st.detail.is_empty() {
                        log!("a game executable of another build is mapped ({other}); VIper stays out");
                        st.state = "unsupported";
                        st.detail = other;
                        st.write(&status_dir);
                    }
                }
            }
            // Every runtime measured maps the game within 1.3 s of loading its mods; past 10 s
            // (a runtime that builds shaders first, or the outer process of Darner) a slower look
            // is enough.
            unsafe { Sleep(if waited < 10_000 { 2 } else { 250 }) };
        };
        let kind = query(base).map_or(0, |m| m.typ);
        log!(
            "game image at {base:#x} ({}, after {} ms)",
            if kind == MEM_IMAGE { "image mapping" } else { "private memory" },
            now_ms() - t0
        );
        let t1 = now_ms();
        loop {
            let img = Mapped::new(base, game::SIZE_OF_IMAGE as usize);
            let sites = site_ok(&img, &b.input_dispatch.site) && site_ok(&img, &b.early_dispatch.site);
            let check = if sites {
                vl::verify_mapped(b, &img, base as u64).err()
            } else {
                None
            };
            if sites && check.is_none() {
                break 'search (base, img, t1);
            }
            // A copy outside an image mapping: move to the image as soon as one appears.
            if kind != MEM_IMAGE && find_game(&[base], true).is_some() {
                log!("{base:#x} is a copy in private memory, an image mapping has appeared; looking there");
                rejected.push(base);
                continue 'search;
            }
            if now_ms() - t1 > WAIT_FOR_IMAGE_MS {
                if let Some(e) = &check {
                    st.state = "unsupported";
                    st.detail = format!("{e:?}");
                    st.write(&status_dir);
                }
                match check {
                    Some(e) => log!("{base:#x} is not the build VIper supports ({e:?}); looking on"),
                    None => log!("{base:#x}: the hook sites never held the expected bytes (another tool hooks there?); looking on"),
                }
                rejected.push(base);
                continue 'search;
            }
            unsafe { Sleep(2) };
        }
    };
    log!("{} checked: every signature matches ({} ms)", b.name, now_ms() - t1);

    // Prepare per-mod key interception before VISE loads plugins, then bind again right after
    // VISE finishes booting so newly loaded `.asi` plugins get their IATs/ViceHook wrapped.
    keyremap::init(&s.home);

    // Boot built-in VISE (or detect & yield to an external VISE like VODKA) right as the
    // verified game image is ready, before the title executes.
    st.vise_state = vise::maybe_boot_on_start(&s.home);
    keyremap::reload(&s.home);

    // 4. The code page.
    let site = (base + b.input_dispatch.site.rva as usize) as u64;
    let esite = (base + b.early_dispatch.site.rva as usize) as u64;
    let Some(page) = alloc_near(base, &[site, esite]) else {
        log!("no free memory within 2 GB of the game for the hook code; VIper does not run");
        return 0;
    };
    let relocated = match b.input_dispatch.kind {
        viper_layout::HookKind::Prologue { len } => len as usize,
        viper_layout::HookKind::Branch => {
            log!("the input hook of this build is a branch; viper_core only does prologue hooks");
            return 0;
        }
    };
    let input_bytes = img.read(b.input_dispatch.site.rva, relocated).unwrap_or(&[]).to_vec();
    let early_target = img.read(b.early_dispatch.site.rva, 5).and_then(|e| vl::branch_target(esite, e));
    let early_calls: Vec<u64> = mods.iter().filter_map(|m| m.early.map(|e| e as u64)).collect();
    let unwind = function_unwind(&img, b.input_dispatch.site.rva);
    let mut code = alloc::vec![0u8; vl::PAGE_SIZE];
    let layout = match vl::build_page(
        &vl::PageInput {
            page: page as u64,
            input_site: site,
            input_bytes: &input_bytes,
            first_entry: hot::viper_core_input_hook as *const () as usize as u64,
            input_unwind: unwind,
            early_target,
            early_calls: &early_calls,
        },
        &mut code,
    ) {
        Ok(l) => l,
        Err(e) => {
            log!("the hook code: {e}; VIper does not run");
            return 0;
        }
    };

    // Link blocks: every mod returns to `hot::core_mod_resume` so viper_core can hot-add,
    // hot-unload, hot-replace, and config-reload any mod dynamically at runtime.
    let imports = vl::link_imports(base as u64, &game::IMPORT_SLOTS);
    let count = (mods.len() as u16).max(2);
    let mut linked = 0;
    let mut boot_ok: Vec<Loaded> = Vec::with_capacity(mods.len());
    for (k, m) in mods.into_iter().enumerate() {
        let v = LinkValues {
            game_base: base as u64,
            game_timestamp: game::TIMESTAMP,
            slot: (k as u16, count),
            imports,
            hook_resume: hot::core_mod_resume as *const () as usize as u64,
            config: &m.config,
        };
        // SAFETY: the mod's exported link block, in its writable data.
        match unsafe { rthot::fill_link(m.link as *mut u8, &v) } {
            Ok(()) => linked += 1,
            Err(e) => {
                log!("mod {}: {e}; skipping it", m.file);
                st.mods_refused.push((m.file.clone(), e.into()));
                continue;
            }
        }
        if let Some(slot) = m.table_slot {
            // SAFETY: the mod's exported `u64` slot.
            unsafe { core::ptr::write_volatile(slot as *mut u64, &TABLE as *const GameTable as u64) };
        }
        match m.home_slot {
            Some(slot) => {
                let w: Vec<u16> = s.home.encode_utf16().chain([b'\\' as u16, 0]).collect();
                if w.len() <= HOME_DIR_LEN {
                    // SAFETY: the mod's exported `[u16; HOME_DIR_LEN]`, written before it runs.
                    unsafe { core::ptr::copy_nonoverlapping(w.as_ptr(), slot as *mut u16, w.len()) };
                }
            }
            None => st.legacy_paths.push(m.file.clone()),
        }
        boot_ok.push(m);
    }
    let notice = attach::notice(&s.home, &boot_ok.iter().map(|m| m.file.clone()).collect::<Vec<_>>());
    for m in &boot_ok {
        if let Some(slot) = m.notice_slot {
            let w: Vec<u16> = notice.encode_utf16().take(NOTICE_LEN - 1).chain([0]).collect();
            // SAFETY: the host mod's exported `[u16; NOTICE_LEN]`; it reads it once in the game.
            unsafe { core::ptr::copy_nonoverlapping(w.as_ptr(), slot as *mut u16, w.len()) };
        }
    }
    st.mods_loaded = boot_ok.iter().map(|m| m.file.clone()).collect();
    hot::init_host(base, imports, layout.trampoline, &s.home, boot_ok);
    unsafe {
        core::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, vl::PAGE_SIZE);
        // Code read + execute, its unwind data and function table read-only on the next page:
        // no data on an executable page (a runtime that scans executable bytes reads only code).
        let mut old = 0u32;
        VirtualProtect(page, vl::CODE_SIZE, PAGE_EXECUTE_READ, &mut old);
        VirtualProtect(page + vl::CODE_SIZE, vl::PAGE_SIZE - vl::CODE_SIZE, PAGE_READONLY, &mut old);
        FlushInstructionCache(GetCurrentProcess(), page, vl::CODE_SIZE);
        if layout.table_entries > 0 && RtlAddFunctionTable(layout.table as *const u32, layout.table_entries, page as u64) == 0 {
            log!("RtlAddFunctionTable refused the hook code's unwind data");
        }
    }

    // 5. The hook sites: the early call first, then the input handler.
    let patches = match vl::site_patches(site, relocated, qword(site), &layout, esite, qword(esite)) {
        Ok(p) => p,
        Err(e) => {
            log!("the hook sites: {e}; VIper does not run");
            return 0;
        }
    };
    if let Some(e) = &patches.1 {
        if !write_qword(e) {
            log!("the early site changed under us; early registration is off (mods register on their first input call)");
        }
    }
    if !write_qword(&patches.0) {
        log!("the input site changed under us; VIper does not run");
        return 0;
    }
    let bound = vl::slot_is_bound(unsafe { core::ptr::read_volatile(imports[0] as *const u64) }, game::SIZE_OF_IMAGE);
    log!(
        "{linked} mod(s) linked and hooked: code page at {page:#x} ({} MB {} the game), dynamic dispatcher active, early registration {} ({} mod(s)), imports {} bound yet",
        (page as i64 - base as i64).unsigned_abs() >> 20,
        if page < base { "below" } else { "above" },
        if layout.early_stub.is_some() && patches.1.is_some() { "on" } else { "off" },
        early_calls.len(),
        if bound { "already" } else { "not" }
    );
    for m in &hot::live_mods_snapshot() {
        log!("  {} at {:#x} (unload={}, reload_cfg={})", m.file, m.base, m.unload.is_some(), m.reload_config.is_some());
    }
    if !st.legacy_paths.is_empty() {
        log!(
            "built with an older VIper (settings and logs stay in the game folder): {}",
            st.legacy_paths.join(", ")
        );
    }
    st.state = "running";
    st.detail.clear();
    st.game_build_ok = true;
    st.early_registration = layout.early_stub.is_some() && patches.1.is_some();
    st.hooked_after_imports = bound;
    st.game_exe = attach::game_exe(base, &st.runtime_exe);
    if !st.game_exe.is_empty() {
        log!("the game: {}", st.game_exe);
    }
    st.from_viper = attach::started_by_viper();
    // Load user-configured overlay hotkey before starting IPC / overlay host.
    hot::load_overlay_hotkey(&s.home);
    // Start named-pipe IPC server first so the overlay process connects immediately.
    ipc::start(&s.home, &s.mods, &cache, &status_dir);
    // Launch viper.exe silently in in-game overlay mode (no desktop window, no entry hold;
    // shows the top-right badge and opens on F10 / Ctrl+R).
    st.held = false;
    st.launcher_started = attach::start_overlay(&s.home, hot::active_user_mod_count());
    st.session_id = beta_logs::new_session_id(st.pid, st.started_at);
    st.write(&status_dir);
    beta_logs::start(
        s.home.clone(),
        &st.game_exe,
        &st.runtime_exe,
        st.mods_loaded.clone(),
        st.session_id.clone(),
    );

    // 6. Watch the sites for a while: a runtime that writes over them gets them written again.
    let t2 = now_ms();
    let mut bound_logged = bound;
    let mut next_beat = now_ms() + 5000;
    while now_ms() - t2 < WATCH_MS {
        unsafe { Sleep(20) };
        if now_ms() >= next_beat {
            next_beat = now_ms() + 5000;
            st.mods_loaded = hot::live_mods_snapshot().into_iter().map(|m| m.file).collect();
            st.vise_state = vise::state_str();
            st.write(&status_dir);
        }
        if !bound_logged && vl::slot_is_bound(unsafe { core::ptr::read_volatile(imports[0] as *const u64) }, game::SIZE_OF_IMAGE) {
            bound_logged = true;
            log!("the runtime bound the game's imports ({} ms after the hooks)", now_ms() - t2);
        }
        for p in [Some(patches.0), patches.1].into_iter().flatten() {
            let now = unsafe { core::ptr::read_volatile(p.at as *const u64) };
            // Only the bytes the hook wrote are ours; the neighbours are left as they are now.
            let ours = (0..8).fold(0u64, |m, k| {
                if (p.old ^ p.new) >> (8 * k) & 0xFF != 0 {
                    m | 0xFF << (8 * k)
                } else {
                    m
                }
            });
            if now & ours != p.new & ours {
                log!("the runtime wrote over the hook at {:#x} ({:#018x}); writing it again", p.at, now);
                let again = vl::QwordPatch {
                    old: now,
                    new: (now & !ours) | (p.new & ours),
                    ..p
                };
                if !write_qword(&again) {
                    log!("could not write it again");
                }
            }
        }
    }
    log!("hook sites unchanged for {} s; heartbeat every 5 s from now on", WATCH_MS / 1000);
    loop {
        unsafe { Sleep(5000) };
        st.mods_loaded = hot::live_mods_snapshot().into_iter().map(|m| m.file).collect();
        st.vise_state = vise::state_str();
        st.write(&status_dir);
    }
}

mod attach;
mod beta_logs;
mod hot;
mod ipc;
mod keyremap;
mod vise;

/// The entry point: nothing happens before `viper_core_start`.
#[no_mangle]
pub extern "system" fn DllMain(_: H, _: u32, _: H) -> i32 {
    1
}
