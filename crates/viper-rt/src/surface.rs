//! Native RAGE9 dynamic texture upload & 3D in-hand phone screen surface bridge.
//!
//! Connects any [`viper_surface`] shared-memory producer (CEF / Chromium OSR, Servo, Android
//! emulator bridge, or any freeform modder app) directly to GTA VI's 3D phone render target:
//!
//! * Hooks `UiMovieRtDrawCmd::Execute` (`vtable +0x28`, `0x061BB988` → `0x00118C10`) and
//!   `UiRenderTargetDrawCmd::Execute` (`vtable +0x28`, `0x061BB488` → `0x023495A0`) via atomic
//!   8-byte vtable swaps (cleanly restored in [`shutdown`]).
//! * Maps `<game>/phone_surface.shm` (`1024×1024` triple-buffered BGRA8 + input/message rings)
//!   using PEB-resolved Win32 APIs (zero DLL imports).
//! * Allocates a double-buffered native RAGE9 CPU-upload staging ring (`SgaImage_Create` with
//!   `mem_type=2, usage=0x100, cpu_flags=1`, matching the phone RT's `512×1024` `R8G8B8A8_UNORM_SRGB`).
//! * Maps the next staging slot via `SgaImage_Map`, converts BGRA8 → RGBA8 (fast 1:1 row copy when
//!   dimensions match, 16.16 bilinear resample otherwise), calls `SgaImage_Unmap`, and copies into
//!   the phone RT via `SgaGraphicsContext_TransitionResource` + `SgaGraphicsContext_CopyTextureRegion`.
//! * Resolves the render-thread `gfx_ctx` across all PC runners (follows Darner's patched TLS
//!   trampoline at `RtScope_Pop+0x26` when present, or reads `gs:[0x58]` directly on native/VIctory).

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use alloc::format;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use viper_layout::game as g;
pub use viper_surface as proto;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use viper_surface::{Frame, Layout};
use viper_surface::{InputEvent, Region, MAX_MESSAGE};

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use crate::{engine, hooks, log, sys};

/// Shared-memory buffer capacity (supports up to 1024×1024 frames, ~13 MiB total).
pub const SHM_MAX_W: u32 = 1024;
pub const SHM_MAX_H: u32 = 1024;
/// Native portrait resolution of GTA VI's 3D in-hand phone render target (`512×1024`, SRGB).
pub const PHONE_NATIVE_W: u32 = 512;
pub const PHONE_NATIVE_H: u32 = 1024;
/// Default shared-memory filename next to the game executable.
pub const DEFAULT_SHM_FILE: &str = "phone_surface.shm";
/// Tolerance (ms) before the 3D phone is considered closed for lifecycle (`on_close`, CEF visibility).
/// High enough that brief shader/streaming hitches never thrash `on_close`/`on_open` or flash stock UI.
pub const PHONE_RENDER_TIMEOUT_MS: u64 = 900;
/// Tighter timeout (ms) used for control blocking so closing the 3D phone releases controls snappily.
pub const PHONE_CONTROL_TIMEOUT_MS: u64 = 300;
/// Bounded spin count for acquiring `RENDER_LOCK` on the render thread so microsecond render-pass
/// overlap never drops a blit and flashes the stock phone screen.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const RENDER_LOCK_MAX_SPINS: u32 = 4096;

/// Runtime telemetry snapshot for diagnostics and status bars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfaceStats {
    pub hooks_installed: bool,
    pub shm_ready: bool,
    pub override_active: bool,
    pub exec_calls: u64,
    pub phone_blits: u64,
    pub frames_uploaded: u64,
    pub shm_seq: u64,
    pub prod_pid: u32,
    pub prod_state: u32,
    pub prod_hb_ms: u64,
    pub last_phone_frame_ms: u64,
    pub last_w: u16,
    pub last_h: u16,
}

#[repr(C)]
struct SgaImageMapContext {
    mapped_ptr: *mut u8,
    row_pitch: u32,
    slice_pitch: u32,
    d3d12_resource: *mut c_void,
    mapped_size: u32,
    pad_1c: u32,
    written_begin: u64,
    written_end: u64,
    image: *mut u8,
    subresource: u32,
    map_flags: u8,
    pad_3d: [u8; 3],
}

#[repr(C)]
struct SgaCopyImageDesc {
    kind: u32,
    pad_04: u32,
    image: *mut u8,
    offset: u64,
    subresource: i64,
    box_coords: [u32; 6],
    slice: i32,
    pad_3c: u32,
}

const _: () = {
    assert!(core::mem::size_of::<SgaImageMapContext>() == 0x40);
    assert!(core::mem::size_of::<SgaCopyImageDesc>() == 0x40);
};

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnUiRtExecute = unsafe extern "C" fn(*mut u8) -> u8;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnUiMovieRtExecute = unsafe extern "C" fn(*mut u8);
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnSgaImageDescInit = unsafe extern "C" fn(*mut u8, u8, u16, u16, u8, u8, u8, u16, u8) -> bool;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnSgaImageCreate = unsafe extern "C" fn(
    u64,
    *const u8,
    i32,
    i32,
    *const u8,
    u32,
    u8,
    *const u8,
    *const i32,
    *mut u8,
) -> *mut u8;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnSgaImageMap = unsafe extern "C" fn(*mut SgaImageMapContext) -> bool;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnSgaImageUnmap = unsafe extern "C" fn(*mut SgaImageMapContext);
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnSgaImageRelease = unsafe extern "C" fn(*mut u8);
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnSgaGfxTransition = unsafe extern "C" fn(*mut u8, u8, *mut u8, *const u32, u16);
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
type FnSgaGfxCopyTex =
    unsafe extern "C" fn(*mut u8, *const SgaCopyImageDesc, *const SgaCopyImageDesc) -> u8;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
static RT_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static MOVIE_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static OVERRIDE_ACTIVE: AtomicBool = AtomicBool::new(false);
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
static IN_FLIGHT: AtomicU32 = AtomicU32::new(0);
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
static ORIG_RT_EXECUTE: AtomicUsize = AtomicUsize::new(0);
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
static ORIG_MOVIE_EXECUTE: AtomicUsize = AtomicUsize::new(0);

static EXEC_CALLS: AtomicU64 = AtomicU64::new(0);
static PHONE_BLITS: AtomicU64 = AtomicU64::new(0);
static FRAMES_UPLOADED: AtomicU64 = AtomicU64::new(0);
static LAST_PHONE_FRAME_MS: AtomicU64 = AtomicU64::new(0);
static REQ_W: AtomicU32 = AtomicU32::new(PHONE_NATIVE_W);
static REQ_H: AtomicU32 = AtomicU32::new(PHONE_NATIVE_H);

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
static SHM_FILE_HANDLE: AtomicUsize = AtomicUsize::new(0);
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
static SHM_MAP_HANDLE: AtomicUsize = AtomicUsize::new(0);
static SHM_BASE: AtomicUsize = AtomicUsize::new(0);
static SHM_LEN: AtomicUsize = AtomicUsize::new(0);
static SHM_READY: AtomicBool = AtomicBool::new(false);

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
static RENDER_LOCK: AtomicBool = AtomicBool::new(false);

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
struct RenderState {
    staging: [*mut u8; 2],
    staging_w: u16,
    staging_h: u16,
    staging_fmt: u8,
    cur_idx: usize,
    has_frame: bool,
    last_seq: u64,
    logged_first_copy: bool,
    logged_tls_err: bool,
    logged_err_count: u32,
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
static mut RENDER_STATE: RenderState = RenderState {
    staging: [core::ptr::null_mut(); 2],
    staging_w: 0,
    staging_h: 0,
    staging_fmt: 0,
    cur_idx: 0,
    has_frame: false,
    last_seq: 0,
    logged_first_copy: false,
    logged_tls_err: false,
    logged_err_count: 0,
};

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
struct InFlightGuard;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::Release);
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
struct SpinLockGuard;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
impl SpinLockGuard {
    fn try_lock() -> Option<Self> {
        if RENDER_LOCK
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Some(Self)
        } else {
            None
        }
    }

    fn lock_bounded(max_spins: u32) -> Option<Self> {
        for _ in 0..max_spins {
            if RENDER_LOCK
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return Some(Self);
            }
            core::hint::spin_loop();
        }
        None
    }
}
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
impl Drop for SpinLockGuard {
    fn drop(&mut self) {
        RENDER_LOCK.store(false, Ordering::Release);
    }
}

/// Converts BGRA8 pixels (`src`, `src_w × src_h`, row stride `src_stride`) into RGBA8 (`dst`,
/// `dst_w × dst_h`, row stride `dst_pitch`) with opaque alpha (`255`).
///
/// Uses a tight 1:1 row copy when source and destination dimensions match, and 16.16 fixed-point
/// bilinear resampling otherwise.
///
/// # Safety
/// `dst` must point to at least `dst_h * dst_pitch` writable bytes (with `dst_pitch >= dst_w * 4`).
pub unsafe fn convert_bgra_to_rgba(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    dst: *mut u8,
    dst_w: u32,
    dst_h: u32,
    dst_pitch: usize,
) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    let src_len = src.len();

    // Fast path: native 1:1 resolution (e.g. 512x1024 -> 512x1024).
    if src_w == dst_w && src_h == dst_h {
        let row_bytes = (dst_w as usize) * 4;
        for y in 0..(dst_h as usize) {
            let s_off = y * src_stride;
            if s_off + row_bytes > src_len {
                break;
            }
            let s_row = &src[s_off..s_off + row_bytes];
            let d_row = dst.add(y * dst_pitch);
            let mut x = 0usize;
            while x < row_bytes {
                *d_row.add(x) = s_row[x + 2];     // R <- B
                *d_row.add(x + 1) = s_row[x + 1]; // G <- G
                *d_row.add(x + 2) = s_row[x];     // B <- R
                *d_row.add(x + 3) = 255;          // A
                x += 4;
            }
        }
        return;
    }

    // General path: 16.16 fixed-point bilinear resample for arbitrary producer resolutions.
    let step_x = ((src_w as u64) << 16) / (dst_w as u64);
    let step_y = ((src_h as u64) << 16) / (dst_h as u64);
    let max_x = (src_w - 1) as usize;
    let max_y = (src_h - 1) as usize;

    for dy in 0..(dst_h as usize) {
        let sy_fp = (dy as u64) * step_y + (step_y >> 1);
        let sy0 = ((sy_fp >> 16) as usize).min(max_y);
        let sy1 = (sy0 + 1).min(max_y);
        let fy = (sy_fp & 0xFFFF) as u32;
        let fy_inv = 65536 - fy;

        let row0_off = sy0 * src_stride;
        let row1_off = sy1 * src_stride;
        let dst_row = dst.add(dy * dst_pitch);

        for dx in 0..(dst_w as usize) {
            let sx_fp = (dx as u64) * step_x + (step_x >> 1);
            let sx0 = ((sx_fp >> 16) as usize).min(max_x);
            let sx1 = (sx0 + 1).min(max_x);
            let fx = (sx_fp & 0xFFFF) as u32;
            let fx_inv = 65536 - fx;

            let i00 = row0_off + sx0 * 4;
            let i10 = row0_off + sx1 * 4;
            let i01 = row1_off + sx0 * 4;
            let i11 = row1_off + sx1 * 4;

            if i11 + 3 >= src_len || i10 + 3 >= src_len || i01 + 3 >= src_len {
                continue;
            }

            let w00 = ((fx_inv as u64 * fy_inv as u64) >> 16) as u32;
            let w10 = ((fx as u64 * fy_inv as u64) >> 16) as u32;
            let w01 = ((fx_inv as u64 * fy as u64) >> 16) as u32;
            let w11 = 65536u32.saturating_sub(w00 + w10 + w01);

            let b = (src[i00] as u32 * w00
                + src[i10] as u32 * w10
                + src[i01] as u32 * w01
                + src[i11] as u32 * w11)
                >> 16;
            let g_ch = (src[i00 + 1] as u32 * w00
                + src[i10 + 1] as u32 * w10
                + src[i01 + 1] as u32 * w01
                + src[i11 + 1] as u32 * w11)
                >> 16;
            let r = (src[i00 + 2] as u32 * w00
                + src[i10 + 2] as u32 * w10
                + src[i01 + 2] as u32 * w01
                + src[i11 + 2] as u32 * w11)
                >> 16;

            let out = dst_row.add(dx * 4);
            *out = r as u8;
            *out.add(1) = g_ch as u8;
            *out.add(2) = b as u8;
            *out.add(3) = 255;
        }
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod win_shm {
    use super::*;
    use crate::win32;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_ALL: u32 = 0x0000_0007;
    const OPEN_ALWAYS: u32 = 4;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const PAGE_READWRITE: u32 = 0x04;
    const FILE_MAP_ALL_ACCESS: u32 = 0x000F_001F;
    const INVALID_HANDLE: usize = !0usize;

    type FnCreateFileW = unsafe extern "system" fn(
        *const u16,
        u32,
        u32,
        *const c_void,
        u32,
        u32,
        *mut c_void,
    ) -> *mut c_void;
    type FnCreateFileMappingW = unsafe extern "system" fn(
        *mut c_void,
        *const c_void,
        u32,
        u32,
        u32,
        *const u16,
    ) -> *mut c_void;
    type FnMapViewOfFile =
        unsafe extern "system" fn(*mut c_void, u32, u32, u32, usize) -> *mut c_void;
    type FnUnmapViewOfFile = unsafe extern "system" fn(*const c_void) -> i32;
    type FnCloseHandle = unsafe extern "system" fn(*mut c_void) -> i32;
    type FnSleep = unsafe extern "system" fn(u32);

    pub fn sleep_ms(ms: u32) {
        unsafe {
            let Some(k32) = win32::find_module("kernel32.dll") else {
                return;
            };
            let Some(p) = win32::find_export(k32, "Sleep") else {
                return;
            };
            let f: FnSleep = core::mem::transmute(p);
            f(ms);
        }
    }

    pub fn init_shm(file_name: &str) -> bool {
        if SHM_READY.load(Ordering::Acquire) {
            return true;
        }
        unsafe {
            let Some(k32) = win32::find_module("kernel32.dll") else {
                log::write("viper::surface: kernel32.dll not found");
                return false;
            };
            let Some(p_create_file) = win32::find_export(k32, "CreateFileW") else {
                return false;
            };
            let Some(p_create_map) = win32::find_export(k32, "CreateFileMappingW") else {
                return false;
            };
            let Some(p_map_view) = win32::find_export(k32, "MapViewOfFile") else {
                return false;
            };
            let Some(p_close) = win32::find_export(k32, "CloseHandle") else {
                return false;
            };

            let create_file: FnCreateFileW = core::mem::transmute(p_create_file);
            let create_map: FnCreateFileMappingW = core::mem::transmute(p_create_map);
            let map_view: FnMapViewOfFile = core::mem::transmute(p_map_view);
            let close_handle: FnCloseHandle = core::mem::transmute(p_close);

            let dir = sys::exe_dir();
            let mut wpath: Vec<u16> = dir.iter().copied().collect();
            wpath.extend(file_name.encode_utf16());
            wpath.push(0);

            let layout = Layout::new(SHM_MAX_W, SHM_MAX_H);
            let total_size = layout.size;

            let fh = create_file(
                wpath.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_ALL,
                core::ptr::null(),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                core::ptr::null_mut(),
            );
            if fh.is_null() || fh as usize == INVALID_HANDLE {
                log::write(&format!("viper::surface: CreateFileW({file_name}) failed"));
                return false;
            }

            let mh = create_map(
                fh,
                core::ptr::null(),
                PAGE_READWRITE,
                (total_size >> 32) as u32,
                (total_size & 0xFFFF_FFFF) as u32,
                core::ptr::null(),
            );
            if mh.is_null() {
                close_handle(fh);
                log::write("viper::surface: CreateFileMappingW failed");
                return false;
            }

            let view = map_view(mh, FILE_MAP_ALL_ACCESS, 0, 0, total_size);
            if view.is_null() {
                close_handle(mh);
                close_handle(fh);
                log::write("viper::surface: MapViewOfFile failed");
                return false;
            }

            let base_ptr = view as *mut u8;
            let now = sys::now_ms();
            let rw = REQ_W.load(Ordering::Relaxed);
            let rh = REQ_H.load(Ordering::Relaxed);
            if let Ok(r) = Region::open(base_ptr, total_size) {
                r.request_size(rw, rh);
                r.consumer_alive(true, true, now);
                // Drain any stale producer->consumer messages left in the persistent SHM file
                // from previous sessions or pre-world CEF boot respawns so the mod starts clean.
                let mut discard = alloc::vec![0u8; MAX_MESSAGE];
                let mut flushed = 0u32;
                if let Ok(buf) = <&mut [u8; MAX_MESSAGE]>::try_from(discard.as_mut_slice()) {
                    while r.recv_into(false, buf).is_some() {
                        flushed = flushed.saturating_add(1);
                        if flushed >= 4096 {
                            break;
                        }
                    }
                }
                let h = r.header();
                log::write(&format!(
                    "viper::surface: opened existing {file_name} ({total_size} bytes, seq={}, prod_pid={}, prod_state={}, flushed={} stale msg(s))",
                    h.publish_seq.load(Ordering::Acquire),
                    h.producer_pid.load(Ordering::Acquire),
                    h.producer_state.load(Ordering::Acquire),
                    flushed
                ));
            } else {
                let Ok(r) = Region::init(base_ptr, total_size, SHM_MAX_W, SHM_MAX_H) else {
                    close_handle(mh);
                    close_handle(fh);
                    log::write("viper::surface: Region::init failed");
                    return false;
                };
                r.request_size(rw, rh);
                r.consumer_alive(true, true, now);
                log::write(&format!(
                    "viper::surface: initialized {file_name} ({SHM_MAX_W}x{SHM_MAX_H}, {total_size} bytes)"
                ));
            }

            SHM_FILE_HANDLE.store(fh as usize, Ordering::Release);
            SHM_MAP_HANDLE.store(mh as usize, Ordering::Release);
            SHM_BASE.store(base_ptr as usize, Ordering::Release);
            SHM_LEN.store(total_size, Ordering::Release);
            SHM_READY.store(true, Ordering::Release);
            true
        }
    }

    pub fn close_shm() {
        if !SHM_READY.swap(false, Ordering::AcqRel) {
            return;
        }
        unsafe {
            let base = SHM_BASE.swap(0, Ordering::AcqRel);
            SHM_LEN.store(0, Ordering::Release);
            let mh = SHM_MAP_HANDLE.swap(0, Ordering::AcqRel);
            let fh = SHM_FILE_HANDLE.swap(0, Ordering::AcqRel);
            if let Some(k32) = win32::find_module("kernel32.dll") {
                if base != 0 {
                    if let Some(p) = win32::find_export(k32, "UnmapViewOfFile") {
                        let unmap: FnUnmapViewOfFile = core::mem::transmute(p);
                        unmap(base as *const c_void);
                    }
                }
                if let Some(p) = win32::find_export(k32, "CloseHandle") {
                    let close: FnCloseHandle = core::mem::transmute(p);
                    if mh != 0 {
                        close(mh as *mut c_void);
                    }
                    if fh != 0 {
                        close(fh as *mut c_void);
                    }
                }
            }
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod win_shm {
    pub fn init_shm(_file_name: &str) -> bool {
        false
    }
    pub fn close_shm() {}
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[inline]
unsafe fn read_tls_gfx_ctx(base: usize, logged_tls_err: &mut bool) -> *mut u8 {
    let ok_ptr = |p: usize| p >= 0x1_0000 && p < 0x7FFF_FFFF_0000;

    // On Darner (and any runner that redirects Xbox static TLS), the 9-byte `mov rax, gs:[0x58]`
    // at RtScope_Pop+0x26 is patched in-place to `call rel32; nop4` returning the game's TLS
    // pointer array in RAX. Follow that patched call when present; otherwise read gs:[0x58].
    let tls_array: *const *const u8 = if base != 0
        && *((base + g::RT_SCOPE_POP_TLS_LOAD_RVA as usize) as *const u8) == 0xE8
    {
        let rel = *((base + g::RT_SCOPE_POP_TLS_LOAD_RVA as usize + 1) as *const i32) as isize;
        let helper_addr = (base + g::RT_SCOPE_POP_TLS_LOAD_RVA as usize + 5).wrapping_add_signed(rel);
        let helper: unsafe extern "C" fn() -> *const *const u8 = core::mem::transmute(helper_addr);
        helper()
    } else {
        let p: *const *const u8;
        core::arch::asm!(
            "mov {}, gs:[0x58]",
            out(reg) p,
            options(nostack, pure, readonly)
        );
        p
    };

    if ok_ptr(tls_array as usize) {
        let slot0 = *tls_array;
        if ok_ptr(slot0 as usize) {
            let ctx0 = *(slot0.add(0x12A8) as *const *mut u8);
            if ok_ptr(ctx0 as usize) {
                return ctx0;
            }
        }
        let tls_idx = if base != 0 {
            *((base + g::GAME_TLS_INDEX as usize) as *const u32) as usize
        } else {
            0
        };
        if tls_idx > 0 && tls_idx < 64 {
            let slot = *tls_array.add(tls_idx);
            if ok_ptr(slot as usize) {
                let ctx = *(slot.add(0x12A8) as *const *mut u8);
                if ok_ptr(ctx as usize) {
                    return ctx;
                }
            }
        }
    }
    if !*logged_tls_err {
        *logged_tls_err = true;
        log::write(&format!(
            "viper::surface: read_tls_gfx_ctx returned NULL (tls_array={tls_array:p})"
        ));
    }
    core::ptr::null_mut()
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
unsafe fn ensure_staging(state: &mut RenderState, base: usize, w: u16, h: u16, fmt: u8) -> bool {
    if !state.staging[0].is_null()
        && !state.staging[1].is_null()
        && state.staging_w == w
        && state.staging_h == h
        && state.staging_fmt == fmt
    {
        return true;
    }

    let desc_init: FnSgaImageDescInit = core::mem::transmute(base + g::SGA_IMAGE_DESC_INIT.rva as usize);
    let img_create: FnSgaImageCreate = core::mem::transmute(base + g::SGA_IMAGE_CREATE.rva as usize);

    let mut desc = [0u8; 14];
    desc_init(desc.as_mut_ptr(), 0, 0, 0, 1, 0, 255, 1, 1);
    desc[0..2].copy_from_slice(&w.to_le_bytes());
    desc[2..4].copy_from_slice(&h.to_le_bytes());
    desc[8] = 0;

    let zero16 = [0u8; 16];
    let mut create_pair = |try_fmt: u8| -> (*mut u8, *mut u8) {
        desc[7] = try_fmt;
        let a = img_create(
            0,
            desc.as_ptr(),
            2,
            2,
            core::ptr::null(),
            0x100,
            1,
            zero16.as_ptr(),
            core::ptr::null(),
            core::ptr::null_mut(),
        );
        let b = img_create(
            0,
            desc.as_ptr(),
            2,
            2,
            core::ptr::null(),
            0x100,
            1,
            zero16.as_ptr(),
            core::ptr::null(),
            core::ptr::null_mut(),
        );
        (a, b)
    };

    let (mut s0, mut s1) = create_pair(fmt);
    if (s0.is_null() || s1.is_null()) && fmt == 0x1D {
        let pair = create_pair(0x1C);
        s0 = pair.0;
        s1 = pair.1;
    }
    if s0.is_null() || s1.is_null() {
        log::write(&format!(
            "viper::surface: SgaImage_Create failed ({w}x{h} fmt={fmt:#x})"
        ));
        return false;
    }
    state.staging = [s0, s1];
    state.staging_w = w;
    state.staging_h = h;
    state.staging_fmt = fmt;
    state.cur_idx = 0;
    state.has_frame = false;
    log::write(&format!(
        "viper::surface: staging ring ready ({w}x{h} fmt={fmt:#x})"
    ));
    true
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
unsafe fn try_acquire_and_upload_cpu(state: &mut RenderState, base: usize) {
    if !SHM_READY.load(Ordering::Acquire) {
        return;
    }
    let shm_base = SHM_BASE.load(Ordering::Acquire) as *mut u8;
    let shm_len = SHM_LEN.load(Ordering::Acquire);
    if shm_base.is_null() || shm_len == 0 {
        return;
    }
    let Ok(mut region) = Region::open(shm_base, shm_len) else {
        return;
    };
    let Some(frame): Option<Frame> = region.acquire() else {
        return;
    };
    if frame.width == 0 || frame.height == 0 {
        return;
    }

    let next_idx = state.cur_idx ^ 1;
    let staging = state.staging[next_idx];
    if staging.is_null() {
        return;
    }

    let img_map: FnSgaImageMap = core::mem::transmute(base + g::SGA_IMAGE_MAP.rva as usize);
    let img_unmap: FnSgaImageUnmap = core::mem::transmute(base + g::SGA_IMAGE_UNMAP.rva as usize);

    let mut ctx = SgaImageMapContext {
        mapped_ptr: core::ptr::null_mut(),
        row_pitch: 0,
        slice_pitch: 0,
        d3d12_resource: core::ptr::null_mut(),
        mapped_size: 0,
        pad_1c: 0,
        written_begin: 0,
        written_end: 0,
        image: staging,
        subresource: 0,
        map_flags: 2,
        pad_3d: [0; 3],
    };

    if !img_map(&mut ctx) || ctx.mapped_ptr.is_null() || ctx.row_pitch == 0 {
        if state.logged_err_count < 5 {
            state.logged_err_count += 1;
            log::write("viper::surface: SgaImage_Map failed");
        }
        return;
    }

    let src_pixels = region.frame_pixels(&frame);
    convert_bgra_to_rgba(
        src_pixels,
        frame.width,
        frame.height,
        frame.stride,
        ctx.mapped_ptr,
        state.staging_w as u32,
        state.staging_h as u32,
        ctx.row_pitch as usize,
    );

    img_unmap(&mut ctx);

    state.cur_idx = next_idx;
    state.has_frame = true;
    state.last_seq = frame.seq;
    FRAMES_UPLOADED.fetch_add(1, Ordering::Relaxed);
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
unsafe fn copy_staging_to_rt(base: usize, gfx_ctx: *mut u8, staging: *mut u8, dst_img: *mut u8) -> u8 {
    let transition: FnSgaGfxTransition =
        core::mem::transmute(base + g::SGA_GFX_TRANSITION_RESOURCE.rva as usize);
    let copy_tex: FnSgaGfxCopyTex =
        core::mem::transmute(base + g::SGA_GFX_COPY_TEXTURE_REGION.rva as usize);
    let tracker_max = *((base + g::SGA_STATE_TRACKER_MAX as usize) as *const u16);

    let all_subres: [u32; 2] = [0xFFFF_FFFF, 0x0000_FFFF];

    let s_idx = *((staging.add(18)) as *const u16);
    if s_idx.wrapping_sub(1) < tracker_max {
        *gfx_ctx.add(74148) = 1;
        transition(gfx_ctx, 0, staging, all_subres.as_ptr(), 280); // COPY_SRC
    }

    let d_idx = *((dst_img.add(18)) as *const u16);
    if d_idx.wrapping_sub(1) < tracker_max {
        *gfx_ctx.add(74148) = 1;
        transition(gfx_ctx, 0, dst_img, all_subres.as_ptr(), 281); // COPY_DST
    }

    *gfx_ctx.add(74148) = 1;
    let src_desc = SgaCopyImageDesc {
        kind: 0,
        pad_04: 0,
        image: staging,
        offset: 0,
        subresource: -1,
        box_coords: [0; 6],
        slice: -1,
        pad_3c: 0,
    };
    let dst_desc = SgaCopyImageDesc {
        kind: 0,
        pad_04: 0,
        image: dst_img,
        offset: 0,
        subresource: -1,
        box_coords: [0; 6],
        slice: -1,
        pad_3c: 0,
    };
    let ok = copy_tex(gfx_ctx, &dst_desc, &src_desc);

    if d_idx.wrapping_sub(1) < tracker_max {
        *gfx_ctx.add(74148) = 1;
        transition(gfx_ctx, 0, dst_img, all_subres.as_ptr(), 259); // SRV | NON_PIXEL
    }
    ok
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
unsafe fn maybe_blit_phone_rt(dst_img: *mut u8, backbuf: u8) {
    let w = *(dst_img.add(0x38) as *const u16);
    let h = *(dst_img.add(0x3A) as *const u16);
    let fmt = *dst_img.add(0x3F);

    if !(backbuf == 0 && w == 512 && (h == 1024 || h == 512) && (fmt == 0x1C || fmt == 0x1D)) {
        return;
    }

    // The 3D phone render target drew this frame -> record live phone visibility.
    LAST_PHONE_FRAME_MS.store(sys::now_ms(), Ordering::Release);

    if !OVERRIDE_ACTIVE.load(Ordering::Acquire) {
        return;
    }

    let Some(_lock) = SpinLockGuard::lock_bounded(RENDER_LOCK_MAX_SPINS) else {
        return;
    };
    let state = &mut *core::ptr::addr_of_mut!(RENDER_STATE);
    let base = hooks::game_base();
    if base == 0 {
        return;
    }

    if ensure_staging(state, base, w, h, fmt) {
        try_acquire_and_upload_cpu(state, base);
        if state.has_frame {
            let gfx_ctx = read_tls_gfx_ctx(base, &mut state.logged_tls_err);
            if !gfx_ctx.is_null() {
                let staging = state.staging[state.cur_idx];
                let ok = copy_staging_to_rt(base, gfx_ctx, staging, dst_img);
                PHONE_BLITS.fetch_add(1, Ordering::Relaxed);
                if !state.logged_first_copy {
                    state.logged_first_copy = true;
                    log::write(&format!(
                        "viper::surface: live 3D phone glass blit active (ok={ok}, {w}x{h} fmt={fmt:#x}, seq={})",
                        state.last_seq
                    ));
                }
            }
        }
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
unsafe extern "C" fn hook_ui_rt_execute(cmd: *mut u8) -> u8 {
    IN_FLIGHT.fetch_add(1, Ordering::Acquire);
    let _guard = InFlightGuard;

    let orig_addr = ORIG_RT_EXECUTE.load(Ordering::Acquire);
    let orig: FnUiRtExecute = core::mem::transmute(orig_addr);
    let ret = orig(cmd);

    if SHUTTING_DOWN.load(Ordering::Acquire) || !engine::plausible(cmd as usize) {
        return ret;
    }
    EXEC_CALLS.fetch_add(1, Ordering::Relaxed);

    let backbuf = *cmd.add(0x90);
    let rtv = *(cmd.add(0x88) as *const *mut u8);
    if engine::plausible(rtv as usize) {
        let dst_img = *(rtv.add(0x08) as *const *mut u8);
        if engine::plausible(dst_img as usize) {
            maybe_blit_phone_rt(dst_img, backbuf);
        }
    }
    ret
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
unsafe extern "C" fn hook_ui_movie_rt_execute(cmd: *mut u8) {
    IN_FLIGHT.fetch_add(1, Ordering::Acquire);
    let _guard = InFlightGuard;

    let orig_addr = ORIG_MOVIE_EXECUTE.load(Ordering::Acquire);
    let orig: FnUiMovieRtExecute = core::mem::transmute(orig_addr);
    orig(cmd);

    if SHUTTING_DOWN.load(Ordering::Acquire) || !engine::plausible(cmd as usize) {
        return;
    }
    EXEC_CALLS.fetch_add(1, Ordering::Relaxed);

    if *cmd.add(52) != 1 {
        return;
    }
    let rtv = *(cmd.add(0x70) as *const *mut u8);
    if engine::plausible(rtv as usize) {
        let dst_img = *(rtv.add(0x08) as *const *mut u8);
        if engine::plausible(dst_img as usize) {
            maybe_blit_phone_rt(dst_img, 0);
        }
    }
}

/// Installs the 3D phone render-target hooks and opens/initializes `<game>/<shm_file>`.
/// Safe to call repeatedly; idempotent once initialized.
pub fn start(shm_file: &str, req_w: u32, req_h: u32) -> bool {
    SHUTTING_DOWN.store(false, Ordering::Release);
    REQ_W.store(req_w.clamp(64, SHM_MAX_W), Ordering::Relaxed);
    REQ_H.store(req_h.clamp(64, SHM_MAX_H), Ordering::Relaxed);

    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        let base = hooks::game_base();
        if base != 0 {
            if !RT_HOOK_INSTALLED.load(Ordering::Acquire) {
                let slot_rva = g::UI_RT_DRAW_CMD_VTABLE + g::VT_UI_RT_EXECUTE * 8;
                let orig_ptr = (base + g::UI_RT_DRAW_CMD_EXECUTE.rva as usize) as u64;
                let hook_ptr = (hook_ui_rt_execute as *const () as usize) as u64;
                ORIG_RT_EXECUTE.store(orig_ptr as usize, Ordering::Release);
                if unsafe {
                    hooks::patch_bytes(
                        base,
                        hooks::game_size(),
                        slot_rva,
                        &orig_ptr.to_le_bytes(),
                        &hook_ptr.to_le_bytes(),
                        true,
                    )
                }
                .is_ok()
                {
                    RT_HOOK_INSTALLED.store(true, Ordering::Release);
                }
            }
            if !MOVIE_HOOK_INSTALLED.load(Ordering::Acquire) {
                let slot_rva = g::UI_MOVIE_RT_DRAW_CMD_VTABLE + g::VT_UI_MOVIE_RT_EXECUTE * 8;
                let orig_ptr = (base + g::UI_MOVIE_RT_DRAW_CMD_EXECUTE.rva as usize) as u64;
                let hook_ptr = (hook_ui_movie_rt_execute as *const () as usize) as u64;
                ORIG_MOVIE_EXECUTE.store(orig_ptr as usize, Ordering::Release);
                if unsafe {
                    hooks::patch_bytes(
                        base,
                        hooks::game_size(),
                        slot_rva,
                        &orig_ptr.to_le_bytes(),
                        &hook_ptr.to_le_bytes(),
                        true,
                    )
                }
                .is_ok()
                {
                    MOVIE_HOOK_INSTALLED.store(true, Ordering::Release);
                    log::write("viper::surface: hooked 3D phone render target (UiMovieRtDrawCmd)");
                }
            }
        }
    }

    win_shm::init_shm(shm_file)
}

/// Restores all vtable hooks, drains in-flight render-thread calls, releases staging images,
/// and unmaps the shared-memory region. Called automatically on hot-reload / `on_unload`.
pub fn shutdown() {
    SHUTTING_DOWN.store(true, Ordering::Release);
    OVERRIDE_ACTIVE.store(false, Ordering::Release);

    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        let base = hooks::game_base();
        let mut restored_any = false;
        if RT_HOOK_INSTALLED.swap(false, Ordering::AcqRel) {
            let slot_rva = g::UI_RT_DRAW_CMD_VTABLE + g::VT_UI_RT_EXECUTE * 8;
            let orig_ptr = ORIG_RT_EXECUTE.load(Ordering::Acquire) as u64;
            let hook_ptr = (hook_ui_rt_execute as *const () as usize) as u64;
            if base != 0 && orig_ptr != 0 {
                let _ = unsafe {
                    hooks::patch_bytes(
                        base,
                        hooks::game_size(),
                        slot_rva,
                        &orig_ptr.to_le_bytes(),
                        &hook_ptr.to_le_bytes(),
                        false,
                    )
                };
            }
            restored_any = true;
        }
        if MOVIE_HOOK_INSTALLED.swap(false, Ordering::AcqRel) {
            let slot_rva = g::UI_MOVIE_RT_DRAW_CMD_VTABLE + g::VT_UI_MOVIE_RT_EXECUTE * 8;
            let orig_ptr = ORIG_MOVIE_EXECUTE.load(Ordering::Acquire) as u64;
            let hook_ptr = (hook_ui_movie_rt_execute as *const () as usize) as u64;
            if base != 0 && orig_ptr != 0 {
                let _ = unsafe {
                    hooks::patch_bytes(
                        base,
                        hooks::game_size(),
                        slot_rva,
                        &orig_ptr.to_le_bytes(),
                        &hook_ptr.to_le_bytes(),
                        false,
                    )
                };
            }
            restored_any = true;
        }
        if restored_any {
            for _ in 0..200 {
                if IN_FLIGHT.load(Ordering::Acquire) == 0 {
                    break;
                }
                win_shm::sleep_ms(1);
            }
            win_shm::sleep_ms(30);
            if let Some(_lock) = SpinLockGuard::try_lock() {
                unsafe {
                    let state = &mut *core::ptr::addr_of_mut!(RENDER_STATE);
                    if base != 0 {
                        let release: FnSgaImageRelease =
                            core::mem::transmute(base + g::SGA_IMAGE_RELEASE.rva as usize);
                        for slot in &mut state.staging {
                            if !slot.is_null() {
                                release(*slot);
                                *slot = core::ptr::null_mut();
                            }
                        }
                    }
                    state.has_frame = false;
                }
            }
            log::write("viper::surface: shutdown complete (vtables restored)");
        }
    }

    win_shm::close_shm();
}

/// Enables or disables overriding the 3D phone screen with the shared-memory surface.
/// When `false`, the stock GTA VI phone UI renders untouched.
pub fn set_override_active(active: bool) {
    OVERRIDE_ACTIVE.store(active, Ordering::Release);
}

/// Returns whether the 3D phone glass override is currently enabled.
pub fn is_override_active() -> bool {
    OVERRIDE_ACTIVE.load(Ordering::Acquire)
}

/// Returns `true` if GTA VI's 3D phone render target drew within the last `timeout_ms`.
pub fn is_phone_rendering_recent(now_ms: u64, timeout_ms: u64) -> bool {
    let last = LAST_PHONE_FRAME_MS.load(Ordering::Acquire);
    last > 0 && now_ms.saturating_sub(last) < timeout_ms
}

/// Returns `true` if GTA VI's 3D phone render target drew within [`PHONE_RENDER_TIMEOUT_MS`] (`900 ms`).
pub fn is_phone_rendering(now_ms: u64) -> bool {
    is_phone_rendering_recent(now_ms, PHONE_RENDER_TIMEOUT_MS)
}

/// Test-only hook for attaching an in-memory `viper_surface::Region` on non-Windows host targets.
#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
#[doc(hidden)]
pub unsafe fn attach_shm_for_test(base: *mut u8, len: usize) {
    SHM_BASE.store(base as usize, Ordering::Release);
    SHM_LEN.store(len, Ordering::Release);
    SHM_READY.store(!base.is_null() && len > 0, Ordering::Release);
}

/// Test-only hook for detaching the in-memory region on non-Windows host targets.
#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
#[doc(hidden)]
pub fn detach_shm_for_test() {
    SHM_READY.store(false, Ordering::Release);
    SHM_BASE.store(0, Ordering::Release);
    SHM_LEN.store(0, Ordering::Release);
    LAST_PHONE_FRAME_MS.store(0, Ordering::Release);
    OVERRIDE_ACTIVE.store(false, Ordering::Release);
}

/// Test-only hook for simulating the render-thread `LAST_PHONE_FRAME_MS` timestamp on host targets.
#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
#[doc(hidden)]
pub fn set_last_phone_frame_ms_for_test(ms: u64) {
    LAST_PHONE_FRAME_MS.store(ms, Ordering::Release);
}

/// Updates the consumer heartbeat and desired size in the shared-memory header.
pub fn heartbeat(visible: bool, focused: bool, now_ms: u64) {
    if !SHM_READY.load(Ordering::Acquire) {
        return;
    }
    let b = SHM_BASE.load(Ordering::Acquire) as *mut u8;
    let l = SHM_LEN.load(Ordering::Acquire);
    if b.is_null() || l == 0 {
        return;
    }
    if let Ok(r) = unsafe { Region::open(b, l) } {
        r.request_size(REQ_W.load(Ordering::Relaxed), REQ_H.load(Ordering::Relaxed));
        r.consumer_alive(visible, focused, now_ms);
    }
}

/// Returns `true` if a surface producer (CEF, Servo, emulator, etc.) has published frames or
/// updated its heartbeat recently.
pub fn producer_alive() -> bool {
    if !SHM_READY.load(Ordering::Acquire) {
        return false;
    }
    let b = SHM_BASE.load(Ordering::Acquire) as *mut u8;
    let l = SHM_LEN.load(Ordering::Acquire);
    if b.is_null() || l == 0 {
        return false;
    }
    unsafe { Region::open(b, l) }
        .map(|r| {
            r.header().publish_seq.load(Ordering::Acquire) > 0
                || r.header().producer_heartbeat_ms.load(Ordering::Acquire) > 0
        })
        .unwrap_or(false)
}

/// Pushes an input event (gamepad/keyboard navigation, click, scroll, key, text) into the surface.
pub fn push_input(ev: InputEvent) -> bool {
    if !SHM_READY.load(Ordering::Acquire) {
        return false;
    }
    let b = SHM_BASE.load(Ordering::Acquire) as *mut u8;
    let l = SHM_LEN.load(Ordering::Acquire);
    if b.is_null() || l == 0 {
        return false;
    }
    unsafe { Region::open(b, l) }
        .map(|r| r.push_input(ev))
        .unwrap_or(false)
}

/// Sends a UTF-8 JSON message from the game mod to the webpage (`window.viper.onmessage`).
pub fn send_message(bytes: &[u8]) -> bool {
    if !SHM_READY.load(Ordering::Acquire) {
        return false;
    }
    let b = SHM_BASE.load(Ordering::Acquire) as *mut u8;
    let l = SHM_LEN.load(Ordering::Acquire);
    if b.is_null() || l == 0 {
        return false;
    }
    unsafe { Region::open(b, l) }
        .map(|r| r.send(false, bytes))
        .unwrap_or(false)
}

/// Pops one UTF-8 JSON message sent by the webpage (`window.viper.send`) into `buf`.
pub fn recv_message(buf: &mut [u8; MAX_MESSAGE]) -> Option<usize> {
    if !SHM_READY.load(Ordering::Acquire) {
        return None;
    }
    let b = SHM_BASE.load(Ordering::Acquire) as *mut u8;
    let l = SHM_LEN.load(Ordering::Acquire);
    if b.is_null() || l == 0 {
        return None;
    }
    unsafe { Region::open(b, l) }
        .ok()
        .and_then(|r| r.recv_into(false, buf))
}

/// Drains and discards all currently queued producer->consumer messages from the SHM ring.
/// Returns the number of stale messages discarded.
pub fn flush_incoming() -> u32 {
    if !SHM_READY.load(Ordering::Acquire) {
        return 0;
    }
    let b = SHM_BASE.load(Ordering::Acquire) as *mut u8;
    let l = SHM_LEN.load(Ordering::Acquire);
    if b.is_null() || l == 0 {
        return 0;
    }
    let Ok(r) = (unsafe { Region::open(b, l) }) else {
        return 0;
    };
    let mut discard = alloc::vec![0u8; MAX_MESSAGE];
    let Ok(buf) = <&mut [u8; MAX_MESSAGE]>::try_from(discard.as_mut_slice()) else {
        return 0;
    };
    let mut flushed = 0u32;
    while r.recv_into(false, buf).is_some() {
        flushed = flushed.saturating_add(1);
        if flushed >= 4096 {
            break;
        }
    }
    flushed
}

/// Returns live diagnostic counters.
pub fn stats() -> SurfaceStats {
    let (shm_seq, prod_pid, prod_state, prod_hb_ms) = if SHM_READY.load(Ordering::Acquire) {
        let b = SHM_BASE.load(Ordering::Acquire) as *mut u8;
        let l = SHM_LEN.load(Ordering::Acquire);
        if !b.is_null() && l > 0 {
            unsafe { Region::open(b, l) }
                .map(|r| {
                    let h = r.header();
                    (
                        h.publish_seq.load(Ordering::Acquire),
                        h.producer_pid.load(Ordering::Acquire),
                        h.producer_state.load(Ordering::Acquire),
                        h.producer_heartbeat_ms.load(Ordering::Acquire),
                    )
                })
                .unwrap_or((0, 0, 0, 0))
        } else {
            (0, 0, 0, 0)
        }
    } else {
        (0, 0, 0, 0)
    };
    SurfaceStats {
        hooks_installed: MOVIE_HOOK_INSTALLED.load(Ordering::Acquire),
        shm_ready: SHM_READY.load(Ordering::Acquire),
        override_active: OVERRIDE_ACTIVE.load(Ordering::Acquire),
        exec_calls: EXEC_CALLS.load(Ordering::Relaxed),
        phone_blits: PHONE_BLITS.load(Ordering::Relaxed),
        frames_uploaded: FRAMES_UPLOADED.load(Ordering::Relaxed),
        shm_seq,
        prod_pid,
        prod_state,
        prod_hb_ms,
        last_phone_frame_ms: LAST_PHONE_FRAME_MS.load(Ordering::Acquire),
        last_w: REQ_W.load(Ordering::Relaxed) as u16,
        last_h: REQ_H.load(Ordering::Relaxed) as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_bgra_to_rgba_fast_path_swizzles_and_sets_opaque_alpha() {
        // Two pixels in BGRA8: (B=10, G=20, R=30, A=0) and (B=200, G=150, R=100, A=128).
        let src = [10u8, 20, 30, 0, 200, 150, 100, 128];
        let mut dst = [0u8; 8];
        unsafe {
            convert_bgra_to_rgba(&src, 2, 1, 8, dst.as_mut_ptr(), 2, 1, 8);
        }
        assert_eq!(dst, [30, 20, 10, 255, 100, 150, 200, 255]);
    }

    #[test]
    fn convert_bgra_to_rgba_resamples_and_respects_pitch() {
        // 2x2 solid BGRA(50, 100, 180, 255) -> 1x2 with 8-byte pitch.
        let src = [
            50u8, 100, 180, 255, 50, 100, 180, 255,
            50, 100, 180, 255, 50, 100, 180, 255,
        ];
        let mut dst = [0xAAu8; 16];
        unsafe {
            convert_bgra_to_rgba(&src, 2, 2, 8, dst.as_mut_ptr(), 1, 2, 8);
        }
        assert_eq!(&dst[0..4], &[180, 100, 50, 255]);
        assert_eq!(&dst[4..8], &[0xAA; 4]); // pitch padding untouched
        assert_eq!(&dst[8..12], &[180, 100, 50, 255]);
    }

    #[test]
    fn phone_rendering_timeout_tolerates_600ms_hitch_but_control_timeout_is_tight() {
        LAST_PHONE_FRAME_MS.store(1_000, Ordering::Release);
        assert!(is_phone_rendering(1_200));
        assert!(is_phone_rendering(1_600)); // 600 ms shader/streaming hitch stays open
        assert!(is_phone_rendering(1_899));
        assert!(!is_phone_rendering(1_900)); // 900 ms cleanly closes

        assert!(is_phone_rendering_recent(1_250, PHONE_CONTROL_TIMEOUT_MS));
        assert!(!is_phone_rendering_recent(1_300, PHONE_CONTROL_TIMEOUT_MS));
        LAST_PHONE_FRAME_MS.store(0, Ordering::Release);
    }
}
