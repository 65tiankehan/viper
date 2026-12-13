//! What the launcher checks about this PC before the game starts (graphics adapters, free
//! memory), and how it explains a game that stopped (VIctory's crash log).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The game needs about this much commit memory (RAM plus paging file), in GiB.
const NEEDED_COMMIT_GIB: u64 = 33;

/// On hybrid-GPU systems where DXGI lists an integrated GPU before a discrete GPU (more dedicated
/// VRAM), writes Windows' per-app "High performance" preference (`GpuPreference=2;`) under
/// `HKCU\Software\Microsoft\DirectX\UserGpuPreferences` for `exe`, unless the user already set a
/// preference there. Takes effect for the child process (`--play` / `--warm` / external `victory.exe`)
/// spawned right after. Returns `true` if the preference was written just now.
pub fn ensure_high_performance_gpu(exe: &Path) -> bool {
    let adapters = adapters();
    let Some(first) = adapters.first() else {
        return false;
    };
    let Some(best) = adapters.iter().max_by_key(|a| a.dedicated_mb) else {
        return false;
    };
    // Only intervene when another hardware adapter has strictly more dedicated VRAM than adapter 0.
    if best.dedicated_mb <= first.dedicated_mb {
        return false;
    }
    let raw = exe.to_string_lossy();
    let exe_key = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    match set_windows_gpu_preference(exe_key) {
        Ok(true) => {
            println!(
                "graphics preference: set Windows High Performance GPU for {exe_key} \
                 (DXGI adapter 0 was {} ({} MB), preferring {} ({} MB))",
                first.name, first.dedicated_mb, best.name, best.dedicated_mb
            );
            true
        }
        Ok(false) => false,
        Err(e) => {
            println!("graphics preference: could not set High Performance GPU for {exe_key}: {e}");
            false
        }
    }
}

/// Writes `GpuPreference=2;` for `exe_path` in `HKCU\Software\Microsoft\DirectX\UserGpuPreferences`
/// if no explicit preference (1 or 2) is already stored. Returns `Ok(true)` if written.
fn set_windows_gpu_preference(exe_path: &str) -> Result<bool, String> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const KEY_READ: u32 = 0x0002_0019;
    const KEY_WRITE: u32 = 0x0002_0006;
    const REG_SZ: u32 = 1;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            key: isize,
            subkey: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            access: u32,
            security: *const c_void,
            result: *mut isize,
            disposition: *mut u32,
        ) -> i32;
        fn RegQueryValueExW(
            key: isize,
            name: *const u16,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            size: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            key: isize,
            name: *const u16,
            reserved: u32,
            kind: u32,
            data: *const u8,
            size: u32,
        ) -> i32;
        fn RegCloseKey(key: isize) -> i32;
    }

    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let subkey = wide(r"Software\Microsoft\DirectX\UserGpuPreferences");
    let name = wide(exe_path);
    let mut hkey: isize = 0;
    // SAFETY: valid NUL-terminated UTF-16 strings and output pointer.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            null(),
            0,
            KEY_READ | KEY_WRITE,
            null(),
            &mut hkey,
            null_mut(),
        )
    };
    if rc != 0 {
        return Err(format!("RegCreateKeyExW failed ({rc})"));
    }

    struct KeyGuard(isize);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            // SAFETY: handle opened by RegCreateKeyExW above.
            unsafe { RegCloseKey(self.0) };
        }
    }
    let _guard = KeyGuard(hkey);

    // Check existing value: preserve an explicit user choice (GpuPreference=1 or 2).
    let mut buf = [0u16; 128];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    let mut kind = 0u32;
    // SAFETY: `buf` holds `bytes` bytes.
    let qrc = unsafe {
        RegQueryValueExW(
            hkey,
            name.as_ptr(),
            null_mut(),
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if qrc == 0 && kind == REG_SZ {
        let words = (bytes as usize / 2).min(buf.len());
        let len = buf[..words].iter().position(|&c| c == 0).unwrap_or(words);
        let existing = String::from_utf16_lossy(&buf[..len]);
        if existing.contains("GpuPreference=2") || existing.contains("GpuPreference=1") {
            return Ok(false);
        }
    }

    let val = wide("GpuPreference=2;");
    // SAFETY: `val` is NUL-terminated UTF-16; length is in bytes including the NUL.
    let src = unsafe {
        RegSetValueExW(
            hkey,
            name.as_ptr(),
            0,
            REG_SZ,
            val.as_ptr().cast(),
            (val.len() * 2) as u32,
        )
    };
    if src != 0 {
        return Err(format!("RegSetValueExW failed ({src})"));
    }
    Ok(true)
}

/// One line per point worth knowing before the game starts, for the window and the log.
pub fn preflight(
    managed_runtime: Option<crate::runtime::ManagedRuntime>,
    gpu_pref_set: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    let adapters = adapters();
    let best = adapters.iter().max_by_key(|a| a.dedicated_mb);
    for (i, a) in adapters.iter().enumerate() {
        let tag = if gpu_pref_set {
            if best.is_some_and(|b| b.name == a.name && b.dedicated_mb == a.dedicated_mb) {
                " <- High Performance (used by game)"
            } else {
                ""
            }
        } else if i == 0 {
            " <- used"
        } else {
            ""
        };
        println!(
            "graphics adapter {i}: {} (vendor {:#06x}, device {:#06x}, {} MB dedicated){tag}",
            a.name,
            a.vendor,
            a.device_id,
            a.dedicated_mb,
        );
    }
    let chosen = if gpu_pref_set { best } else { adapters.first() };
    if let Some(a) = chosen {
        notes.push(tr!("native.system.graphics", gpu = a.name, gb = (a.dedicated_mb + 512) / 1024));
        if !gpu_pref_set {
            if let Some(b) = best {
                if b.dedicated_mb > a.dedicated_mb {
                    notes.push(tr!("native.system.wrongGpu", used = a.name, best = b.name));
                }
            }
        }
        if a.vendor == crate::runtime_detect::VENDOR_AMD
            && matches!(
                managed_runtime,
                Some(
                    crate::runtime::ManagedRuntime::Darner
                        | crate::runtime::ManagedRuntime::VictoryNvidia
                )
            )
        {
            notes.push(tr!("native.system.amdTip"));
        }
    }
    if let Some((free, limit)) = commit_gib() {
        println!("memory: {free} GiB of {limit} GiB commit free (the game needs about {NEEDED_COMMIT_GIB})");
        if free < NEEDED_COMMIT_GIB {
            notes.push(tr!("native.system.lowMemory", free = free, needed = NEEDED_COMMIT_GIB));
        }
    }
    notes
}

/// Returns `true` when running under Wine or Steam Proton on Linux.
fn is_wine_or_proton() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    // SAFETY: static NUL-terminated ASCII strings; ntdll is always loaded.
    let wine_export = unsafe {
        let ntdll = GetModuleHandleA(b"ntdll.dll\0".as_ptr());
        !ntdll.is_null() && GetProcAddress(ntdll, b"wine_get_version\0".as_ptr()).is_some()
    };
    wine_export
        || std::env::var_os("WINEPREFIX").is_some()
        || std::env::var_os("STEAM_COMPAT_DATA_PATH").is_some()
}

/// Collects GPU adapters, RAM/commit memory, and Wine/Proton state for runtime auto-detection.
pub fn system_profile() -> crate::runtime_detect::SystemProfile {
    let adapters = adapters()
        .into_iter()
        .enumerate()
        .map(|(i, a)| crate::runtime_detect::GpuAdapter {
            name: a.name,
            vendor_id: a.vendor,
            device_id: a.device_id,
            dedicated_vram_mb: a.dedicated_mb,
            is_dxgi_primary: i == 0,
        })
        .collect();
    crate::runtime_detect::SystemProfile {
        adapters,
        total_ram_gb: total_ram_gb(),
        avail_commit_gb: commit_gib().map(|(free, _)| free),
        is_wine_or_proton: is_wine_or_proton(),
    }
}

/// One line on how to control the game here: an Xbox-style (XInput) controller if one is
/// connected, otherwise the keyboard (VIctory reads no other controllers).
pub fn controls() -> String {
    use windows_sys::Win32::UI::Input::XboxController::{XInputGetState, XINPUT_STATE};
    // SAFETY: plain queries into a zeroed struct.
    let pads = (0..4u32)
        .filter(|&i| unsafe {
            let mut st: XINPUT_STATE = std::mem::zeroed();
            XInputGetState(i, &mut st) == 0
        })
        .count();
    println!("xbox-style controllers connected: {pads}");
    if pads > 0 {
        tr!("native.system.controllerConnected")
    } else {
        tr!("native.system.noController")
    }
}

struct Adapter {
    name: String,
    vendor: u32,
    device_id: u32,
    dedicated_mb: u64,
}

/// The hardware graphics adapters in DXGI's order; VIctory uses the first one (Windows' per-app
/// graphics preference changes the order).
fn adapters() -> Vec<Adapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
    let mut out = Vec::new();
    // SAFETY: plain DXGI queries; no device is made.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return out;
        };
        let mut i = 0;
        while let Ok(a) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(d) = a.GetDesc1() else { continue };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let len = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
            out.push(Adapter {
                name: String::from_utf16_lossy(&d.Description[..len]),
                vendor: d.VendorId,
                device_id: d.DeviceId,
                dedicated_mb: d.DedicatedVideoMemory as u64 >> 20,
            });
        }
    }
    out
}

/// Free and total commit memory (RAM plus paging file), in GiB.
fn commit_gib() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a plain query into a zeroed struct of the documented size.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then(|| (m.ullAvailPageFile >> 30, m.ullTotalPageFile >> 30))
    }
}

/// What to tell the player when the game stopped with `code`: VIctory's crash report from this
/// start (if it wrote one), in plain words where the cause is known.
pub fn explain_stop(code: i32, since: SystemTime, log: &Path) -> String {
    let crash = newest_crash_log(since);
    let tail = crash.as_ref().map(|(_, t)| t.as_str()).unwrap_or("");
    let lower = tail.to_ascii_lowercase();
    let mut env: Vec<(String, String)> = std::env::vars().collect();
    env.extend(viper_patch::update::parse_custom_env_vars(&viper_patch::update::custom_env_vars(
        &viper_patch::cli::program_dir(),
    )));
    // The runtime's own output (LARP / Vodka write theirs into the launcher's log): frame generation
    // its settings.ini turned on, and the GPU failing, show up only there.
    let runtime_log = read_head_and_tail(log, 8 << 20);
    let runtime_fg = crate::crash_hints::runtime_frame_generation(&runtime_log).filter(|_| {
        crate::crash_hints::gpu_fault(&lower) || crate::crash_hints::gpu_fault(&runtime_log.to_ascii_lowercase())
    });
    let mut msg = if frame_generation_crash(&lower, &env) {
        tr!("native.system.crashFrameGeneration")
    } else if let Some(fg) = &runtime_fg {
        crate::crash_hints::runtime_frame_generation_hint(fg)
    } else if lower.contains("device removed") || lower.contains("host gpu failure") {
        tr!("native.system.crashDeviceRemoved")
    } else if lower.contains("1455") || lower.contains("paging file") {
        tr!("native.system.crashOutOfMemory")
    } else {
        tr!("native.system.crashUnknown", code = format!("{:#x}", code as u32))
    };
    if let Some((path, tail)) = &crash {
        let last: Vec<&str> = tail.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        msg = tr!("native.system.withCrashReport", message = msg, path = path.display(), lines = last.join("\n"));
    }
    msg = tr!("native.system.withDetails", message = msg, log = log.display());
    println!("{msg}");
    msg
}

/// Whether a crash points at frame generation: the crash report names a frame-generation module
/// (FidelityFX frame generation, an MFG Unlocker / RTXMFG proxy) while the game was stopped by a GPU
/// fault, or frame generation was forced on (`*_MFG_UNLOCKER`, `DARNER_FSR_FRAMEGEN`) and the GPU
/// failed. Forced frame generation on cards without it crashes drivers ("device removed", access
/// violations in the driver called from the frame-generation DLL); turning it off fixes those.
pub fn frame_generation_crash(crash_lower: &str, env: &[(String, String)]) -> bool {
    const MODULES: [&str; 4] = ["fidelityfx_framegeneration", "rtxmfg", "mfg_proxy", "mfg unlocker"];
    if MODULES.iter().any(|m| crash_lower.contains(m)) {
        return true;
    }
    let forced = env.iter().any(|(k, v)| {
        let k = k.to_ascii_uppercase();
        let on = matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes");
        on && (k.ends_with("_MFG_UNLOCKER") || k == "DARNER_FSR_FRAMEGEN")
    });
    forced && crate::crash_hints::gpu_fault(crash_lower)
}

/// The text of `path`: all of it when it is at most `2 * half` bytes, else its first and last `half`
/// bytes (the runtime says what it turned on at the start, and how it failed at the end).
fn read_head_and_tail(path: &Path, half: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut bytes = Vec::new();
    if len <= 2 * half {
        let _ = file.read_to_end(&mut bytes);
    } else {
        let _ = file.by_ref().take(half).read_to_end(&mut bytes);
        bytes.push(b'\n');
        if file.seek(SeekFrom::End(-(half as i64))).is_ok() {
            let _ = file.read_to_end(&mut bytes);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The newest `crashes.log` VIctory / ReVIctory / FoxHound wrote since `since`, with its last few KB.
fn newest_crash_log(since: SystemTime) -> Option<(PathBuf, String)> {
    let mut roots = Vec::new();
    if let Some(data_dir) = std::env::var_os("VICTORY_DATA_DIR").filter(|v| !v.is_empty()) {
        roots.push(PathBuf::from(data_dir));
    }
    if let Some(data_dir) = std::env::var_os("LARP_DATA_DIR").filter(|v| !v.is_empty()) {
        roots.push(PathBuf::from(data_dir));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        let base = PathBuf::from(local);
        roots.push(base.join("darner").join("data"));
        roots.push(base.join("victory").join("data"));
        roots.push(base.join("revictory").join("data"));
        roots.push(base.join("foxhound").join("data"));
    }
    let newest = roots
        .into_iter()
        .filter_map(|data| std::fs::read_dir(&data).ok())
        .flatten()
        .flatten()
        .map(|e| e.path().join("crashes.log"))
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .filter(|(t, _)| *t >= since)
        .max_by_key(|(t, _)| *t)?
        .1;
    let bytes = std::fs::read(&newest).ok()?;
    let tail = &bytes[bytes.len().saturating_sub(4096)..];
    Some((newest, String::from_utf8_lossy(tail).into_owned()))
}

/// Dedicated memory of the graphics adapter VIctory will use (DXGI's first), in MB.
#[allow(dead_code)]
pub fn first_adapter_vram_mb() -> Option<u64> {
    adapters().first().map(|a| a.dedicated_mb)
}

/// Dedicated memory of the highest-VRAM hardware adapter (matching the discrete GPU that
/// [`ensure_high_performance_gpu`] routes the game to on hybrid laptops), in MB.
pub fn best_adapter_vram_mb() -> Option<u64> {
    adapters().into_iter().map(|a| a.dedicated_mb).max()
}

/// Total physical RAM in whole GiB (rounded to nearest GiB).
pub fn total_ram_gb() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 {
            return None;
        }
        Some((m.ullTotalPhys + (1 << 29)) >> 30)
    }
}

/// Hardware summary `(ram_gb, vram_gb, recommended_low_spec, recommended_preload_jobs)` for
/// Performance Mode auto-detection.
pub fn performance_profile() -> (Option<u64>, Option<u64>, bool, u32) {
    let ram = total_ram_gb();
    let vram = best_adapter_vram_mb().map(|mb| (mb + 512) / 1024);
    let low_ram = ram.is_some_and(|g| g <= 16);
    let low_vram = vram.is_some_and(|g| g <= 8);
    let recommend = low_ram || low_vram;
    let jobs = if ram.is_some_and(|g| g <= 16) { 2 } else { 4 };
    (ram, vram, recommend, jobs)
}

/// Free space where VIctory keeps its cache (its configured folder, by default under
/// `%LOCALAPPDATA%`), in GiB.
pub fn free_cache_gib() -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let dir = std::env::var_os("VICTORY_CACHE_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| std::path::PathBuf::from(p).join("VIctory")))?;
    // The folder may not exist yet: ask about the nearest one that does.
    let dir = dir.ancestors().find(|d| d.exists())?.to_owned();
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: a plain query; `wide` is NUL-terminated and outlives the call.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free >> 30)
}

#[cfg(test)]
mod frame_generation_tests {
    use super::frame_generation_crash;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    // The tail of a player's crashes.log: a driver access violation called from FidelityFX frame
    // generation after "device removed" (0x887A0005), with frame generation forced on.
    const CRACKY: &str = "darner: host gpu failure: host gpu device removed after 1 submissions sent ahead of 32 lists; \
        device removed: die gpu-geräteinstanz wurde angehalten. (0x887a0005)\n\
        darner: unhandled exception 0xc0000005 at nvwgf2umx.dll+0x7e08ee (read 0x20: nothing mapped there)\n\
          #5  nvwgf2umx.dll+0x7c8bc7\n  #6  amd_fidelityfx_framegeneration_dx12.dll+0x61df\n";

    #[test]
    fn framegen_module_in_the_crash_report() {
        assert!(frame_generation_crash(CRACKY, &[]));
        assert!(frame_generation_crash("unhandled exception in rtxmfg-darner proxy", &[]));
    }

    #[test]
    fn forced_framegen_with_a_gpu_fault() {
        let fault = "host gpu failure: device removed (0x887a0006)";
        assert!(frame_generation_crash(fault, &env(&[("LARP_MFG_UNLOCKER", "1")])));
        assert!(frame_generation_crash(fault, &env(&[("DARNER_FSR_FRAMEGEN", "1")])));
        assert!(!frame_generation_crash(fault, &env(&[("DARNER_FSR_FRAMEGEN", "0")])));
        assert!(!frame_generation_crash(fault, &[]));
    }

    #[test]
    fn forced_framegen_without_a_gpu_fault_is_not_blamed() {
        assert!(!frame_generation_crash("paging file too small (1455)", &env(&[("LARP_MFG_UNLOCKER", "1")])));
    }
}

/// One running process: its id, its parent's id and its executable's file name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
}

/// Every running process (a ToolHelp snapshot; empty if Windows refuses one).
pub fn processes() -> Vec<Proc> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    let mut out = Vec::new();
    // SAFETY: a process snapshot, walked with a correctly sized entry and closed.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            out.push(Proc {
                pid: e.th32ProcessID,
                parent: e.th32ParentProcessID,
                name: String::from_utf16_lossy(&e.szExeFile[..len]),
            });
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

/// The process that started `pid`, if `pid` is running.
pub fn parent_pid(pid: u32) -> Option<u32> {
    processes().into_iter().find(|p| p.pid == pid).map(|p| p.parent)
}

/// The processes a runtime started, followed over time: every process whose parent is the root or
/// a process seen in the tree before, even after that parent has ended. A runtime that restarts
/// itself and ends (LARP and its forks on the title's `XLaunchNewGame`) leaves a process whose
/// parent no longer exists; behind `cmd /C` the chain is cmd -> larp -> new larp, and once the old
/// larp is gone nothing alive leads from cmd to the new one. Refresh it while they run.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    root: u32,
    known: std::collections::HashSet<u32>,
}

impl Tree {
    pub fn new(root: u32) -> Self {
        Tree { root, known: std::collections::HashSet::new() }
    }

    /// Adds what `all` (a snapshot) shows started by the tree, and returns those still running,
    /// the root not included.
    pub fn refresh(&mut self, all: &[Proc]) -> Vec<Proc> {
        loop {
            let before = self.known.len();
            for p in all {
                if p.pid != self.root && p.pid != 0 && (p.parent == self.root || self.known.contains(&p.parent)) {
                    self.known.insert(p.pid);
                }
            }
            if self.known.len() == before {
                break;
            }
        }
        all.iter().filter(|p| self.known.contains(&p.pid)).cloned().collect()
    }
}

/// A [`Tree`] refreshed twice a second on its own thread while the caller waits for the root.
pub struct TreeWatch {
    shared: std::sync::Arc<(std::sync::Mutex<Tree>, std::sync::atomic::AtomicBool)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TreeWatch {
    pub fn start(root: u32) -> Self {
        let shared = std::sync::Arc::new((std::sync::Mutex::new(Tree::new(root)), std::sync::atomic::AtomicBool::new(false)));
        let s = shared.clone();
        let thread = std::thread::spawn(move || {
            while !s.1.load(std::sync::atomic::Ordering::Relaxed) {
                let all = processes();
                if let Ok(mut t) = s.0.lock() {
                    t.refresh(&all);
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
        TreeWatch { shared, thread: Some(thread) }
    }

    /// Stops watching and returns the tree, refreshed once more.
    pub fn stop(mut self) -> Tree {
        self.shared.1.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let mut tree = self.shared.0.lock().map(|t| t.clone()).unwrap_or_default();
        tree.refresh(&processes());
        tree
    }
}

/// Every running process started by `root` or by one of those, however deep, in one snapshot
/// (see [`Tree`] to follow them over time).
#[cfg(test)]
pub fn descendants(root: u32, all: &[Proc]) -> Vec<Proc> {
    Tree::new(root).refresh(all)
}

/// Executable names of the game and of the runtimes that host it.
const GAME_PROCESSES: &[&str] = &[
    "game_scarlett_master",
    "victory",
    "revictory",
    "viper-darner",
    "darner",
    "larp",
    "foxhound",
    "vodka",
    "leila",
    "clancy.exe",
];

/// Whether `name` (an executable's file name) is the game or a runtime that hosts it.
pub fn is_game_process(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    GAME_PROCESSES.iter().any(|g| name.starts_with(g))
}

/// Whether a game started by VIper (or by another launcher) is running: the game itself or a
/// runtime that hosts it. Used to never swap the launcher under a running game.
pub fn game_running() -> bool {
    let me = std::process::id();
    processes().iter().any(|p| p.pid != me && is_game_process(&p.name))
}

/// Now in UTC as `2026-12-12T14:05:09Z`.
pub fn utc_now_text() -> String {
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    utc_text(secs)
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ` (days to civil date: Howard Hinnant's algorithm).
fn utc_text(secs: u64) -> String {
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem / 60 % 60, rem % 60)
}

#[cfg(test)]
mod process_tree_tests {
    use super::*;

    fn p(pid: u32, parent: u32, name: &str) -> Proc {
        Proc { pid, parent, name: name.to_owned() }
    }

    #[test]
    fn a_runtime_that_restarted_itself_still_leads_to_its_new_process() {
        // VIper 100 started larp 200, which restarted itself as 300 and ended; 300 started 400.
        let all = [p(100, 1, "viper.exe"), p(300, 200, "larp.exe"), p(400, 300, "conhost.exe"), p(500, 1, "larp.exe")];
        let d = descendants(200, &all);
        assert_eq!(d.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![300, 400]);
        assert!(descendants(100, &all).is_empty());
    }

    #[test]
    fn a_tree_keeps_processes_whose_parent_ended() {
        // cmd 100 started larp 200; larp restarted itself as 300 and ended; then cmd ended too.
        let mut t = Tree::new(100);
        let live = t.refresh(&[p(200, 100, "larp.exe"), p(150, 100, "conhost.exe")]);
        assert_eq!(live.len(), 2);
        let live = t.refresh(&[p(300, 200, "larp.exe"), p(999, 7, "larp.exe")]);
        assert_eq!(live.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![300]);
        // A snapshot alone can't see 300: its parent is gone.
        assert!(descendants(100, &[p(300, 200, "larp.exe")]).is_empty());
    }

    #[test]
    fn game_process_names() {
        assert!(is_game_process("LARP.exe"));
        assert!(is_game_process("clancy.exe"));
        assert!(!is_game_process("Clancy Launcher.exe"));
        assert!(is_game_process("game_scarlett_master.viper.exe"));
        assert!(!is_game_process("viper.exe"));
        assert!(!is_game_process("cmd.exe"));
    }

    #[test]
    fn utc_text_formats_civil_dates() {
        assert_eq!(utc_text(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_text(1_797_077_174), "2026-12-12T12:06:14Z");
        assert_eq!(utc_text(951_782_400), "2000-02-29T00:00:00Z");
    }
}
