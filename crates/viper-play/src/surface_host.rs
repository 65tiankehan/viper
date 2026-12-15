//! Launches and supervises the active 3D phone surface producer while the game runs.
//!
//! When any loaded VIper mod registers a [`viper::phone::PhoneApp`], the in-game runtime writes
//! `<root>/surfaces/active_phone.toml` and creates `<root>/phone_surface.shm` (where `<root>` is
//! the game/runtime executable folder). While the game process is alive, this supervisor watches
//! all candidate roots (`runtime_dir`, `game_dir`, `game_dir/bin`, live loader runtime dirs, and
//! `viper_home`), resolves the requested producer (`cef`, `servo`, `android-emulator`, or any
//! custom `surface.toml` producer under `surfaces/`), auto-downloads the Chromium CEF host on
//! first use into `<viper_home>/surfaces/cef/` if needed, launches it with no console window, and
//! cleanly terminates the entire process tree when the game or launcher exits.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// Published Chromium CEF 3D phone surface host archive (one-time auto-download).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const CEF_HOST_URL: &str =
    "https://viper-mods.com/releases/phone-surface/v1/cef-host-v1.zip";
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const CEF_HOST_SIZE: u64 = 180_231_854;
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const CEF_HOST_SHA256: &str =
    "acaa9052a28787b9be2d1ea2f99027a00f59989b65f072d0c360587cb29fde59";

const DOWNLOAD_BACKOFF: Duration = Duration::from_secs(60);
const RESPAWN_BACKOFF: Duration = Duration::from_secs(2);

/// `viper-surface` shared-memory header layout (`surface/PROTOCOL.md`):
/// - byte 0..4:    `"VSRF"` magic
/// - byte 140..144: `producer_state` (`u32` LE; `1 = RUNNING`)
/// - byte 144..148: `producer_pid` (`u32` LE)
/// - byte 152..160: `producer_heartbeat_ms` (`u64` LE)
/// - byte 160..168: `consumer_heartbeat_ms` (`u64` LE)
const SHM_MAGIC: [u8; 4] = *b"VSRF";
const SHM_PRODUCER_STATE_OFFSET: usize = 140;
const SHM_PRODUCER_PID_OFFSET: usize = 144;
const SHM_PRODUCER_HB_OFFSET: usize = 152;
const SHM_CONSUMER_HB_OFFSET: usize = 160;
const SHM_HEADER_READ_LEN: usize = SHM_CONSUMER_HB_OFFSET + 8;
const PRODUCER_STATE_RUNNING: u32 = 1;

/// Maximum time a consumer or external producer heartbeat may remain unchanged before we treat
/// that peer as gone (matches `cef-host` / `servo-host`'s 3 s stale-heartbeat exit timeout).
const CONSUMER_STALE_TIMEOUT: Duration = Duration::from_secs(3);
const PRODUCER_STALE_TIMEOUT: Duration = Duration::from_secs(3);
/// Brief grace window when first seeing a `RUNNING` external `producer_pid` so we can verify
/// whether its `producer_heartbeat_ms` is actively ticking before deciding it is stale.
const PRODUCER_PROBE_GRACE: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VsrfHeaderSnapshot {
    producer_state: u32,
    producer_pid: u32,
    producer_hb: u64,
    consumer_hb: u64,
}

/// Reads producer/consumer liveness fields from a `VSRF` shared-memory surface file.
/// Returns `None` if the file cannot be read or does not carry the `VSRF` header magic.
fn read_vsrf_header(region_path: &Path) -> Option<VsrfHeaderSnapshot> {
    use std::io::Read;
    let mut f = std::fs::File::open(region_path).ok()?;
    let mut buf = [0u8; SHM_HEADER_READ_LEN];
    f.read_exact(&mut buf).ok()?;
    if buf[0..4] != SHM_MAGIC {
        return None;
    }
    let u32_at = |off: usize| -> Option<u32> {
        Some(u32::from_le_bytes(buf[off..off + 4].try_into().ok()?))
    };
    let u64_at = |off: usize| -> Option<u64> {
        Some(u64::from_le_bytes(buf[off..off + 8].try_into().ok()?))
    };
    Some(VsrfHeaderSnapshot {
        producer_state: u32_at(SHM_PRODUCER_STATE_OFFSET)?,
        producer_pid: u32_at(SHM_PRODUCER_PID_OFFSET)?,
        producer_hb: u64_at(SHM_PRODUCER_HB_OFFSET)?,
        consumer_hb: u64_at(SHM_CONSUMER_HB_OFFSET)?,
    })
}

/// Normalizes a region path and builds a deterministic per-region Windows kernel mutex name
/// (`Local\VIperSurfaceHost_<16hex>`) so two `viper.exe` instances (desktop launcher, `--overlay`,
/// `--attach`) can never spawn competing `viper-cef-host.exe` processes against the same SHM file.
pub(crate) fn region_lock_name(region_path: &Path) -> String {
    let resolved = std::fs::canonicalize(region_path).unwrap_or_else(|_| region_path.to_path_buf());
    let raw = resolved.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let normalized = stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    let hash = blake3::hash(normalized.as_bytes());
    let bytes = hash.as_bytes();
    format!(
        "Local\\VIperSurfaceHost_{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]
    )
}

/// Cross-process single-owner lock for a given `phone_surface.shm` path.
/// On Windows, backed by a named kernel mutex (`CreateMutexW` + non-blocking `WaitForSingleObject`)
/// so crashing/exiting owners automatically release it (`WAIT_ABANDONED`) with zero lock files.
#[cfg(windows)]
pub(crate) struct RegionOwnerLock {
    handle: windows_sys::Win32::Foundation::HANDLE,
    lock_name: String,
}

#[cfg(windows)]
impl RegionOwnerLock {
    pub(crate) fn try_acquire(region_path: &Path) -> Option<Self> {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

        let lock_name = region_lock_name(region_path);
        let wide: Vec<u16> = lock_name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        let wait = unsafe { WaitForSingleObject(handle, 0) };
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            Some(Self { handle, lock_name })
        } else {
            unsafe {
                CloseHandle(handle);
            }
            None
        }
    }

    pub(crate) fn matches_region(&self, region_path: &Path) -> bool {
        self.lock_name == region_lock_name(region_path)
    }
}

#[cfg(windows)]
impl Drop for RegionOwnerLock {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::ReleaseMutex;
        unsafe {
            ReleaseMutex(self.handle);
            CloseHandle(self.handle);
        }
    }
}

#[cfg(not(windows))]
pub(crate) struct RegionOwnerLock {
    lock_name: String,
}

#[cfg(not(windows))]
static HELD_REGION_LOCKS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

#[cfg(not(windows))]
impl RegionOwnerLock {
    pub(crate) fn try_acquire(region_path: &Path) -> Option<Self> {
        let lock_name = region_lock_name(region_path);
        let set = HELD_REGION_LOCKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
        let mut guard = set.lock().unwrap_or_else(|e| e.into_inner());
        if guard.insert(lock_name.clone()) {
            Some(Self { lock_name })
        } else {
            None
        }
    }

    pub(crate) fn matches_region(&self, region_path: &Path) -> bool {
        self.lock_name == region_lock_name(region_path)
    }
}

#[cfg(not(windows))]
impl Drop for RegionOwnerLock {
    fn drop(&mut self) {
        if let Some(set) = HELD_REGION_LOCKS.get() {
            set.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.lock_name);
        }
    }
}

#[derive(Clone, Debug)]
struct ObservedRegion {
    first_seen: Instant,
    last_hb: u64,
    changed_at: Instant,
    ever_advanced: bool,
    last_prod_state: u32,
    last_prod_pid: u32,
    last_prod_hb: u64,
    prod_changed_at: Instant,
    prod_ever_advanced: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RegionLivenessStatus {
    /// True when the in-game consumer (phone mod) is live in the current session.
    pub consumer_live: bool,
    /// True when another live producer (not our own child PID) is already heartbeating this SHM.
    pub external_producer_live: bool,
}

/// Tracks per-region consumer and producer heartbeat liveness so [`SurfaceSupervisor`]:
/// 1. Never boot-loops `viper-cef-host.exe` on stale `active_phone.toml` + `phone_surface.shm`
///    left over from a previous game session (while GTA VI is loading or after mod unload).
/// 2. Never spawns a duplicate `viper-cef-host.exe` when another healthy producer is already
///    actively heartbeating the same `phone_surface.shm`.
#[derive(Default)]
pub(crate) struct ConsumerLiveness {
    seen: HashMap<PathBuf, ObservedRegion>,
}

impl ConsumerLiveness {
    pub(crate) fn observe(
        &mut self,
        region_path: &Path,
        manifest_mtime: SystemTime,
        supervisor_started: SystemTime,
        my_child_pid: Option<u32>,
        now: Instant,
    ) -> RegionLivenessStatus {
        let Some(hdr) = read_vsrf_header(region_path) else {
            return RegionLivenessStatus {
                consumer_live: manifest_mtime >= supervisor_started,
                external_producer_live: false,
            };
        };

        let entry = self
            .seen
            .entry(region_path.to_path_buf())
            .or_insert(ObservedRegion {
                first_seen: now,
                last_hb: hdr.consumer_hb,
                changed_at: now,
                ever_advanced: false,
                last_prod_state: hdr.producer_state,
                last_prod_pid: hdr.producer_pid,
                last_prod_hb: hdr.producer_hb,
                prod_changed_at: now,
                prod_ever_advanced: false,
            });

        if hdr.consumer_hb != entry.last_hb {
            entry.last_hb = hdr.consumer_hb;
            entry.changed_at = now;
            if hdr.consumer_hb != 0 {
                entry.ever_advanced = true;
            }
        }

        if hdr.producer_pid != entry.last_prod_pid {
            entry.last_prod_pid = hdr.producer_pid;
            entry.last_prod_state = hdr.producer_state;
            entry.last_prod_hb = hdr.producer_hb;
            entry.prod_changed_at = now;
            // A brand-new non-zero RUNNING producer PID appearing after we began watching is
            // freshly active.
            entry.prod_ever_advanced =
                hdr.producer_state == PRODUCER_STATE_RUNNING && hdr.producer_pid != 0 && hdr.producer_hb != 0;
        } else {
            entry.last_prod_state = hdr.producer_state;
            if hdr.producer_hb != entry.last_prod_hb {
                entry.last_prod_hb = hdr.producer_hb;
                entry.prod_changed_at = now;
                if hdr.producer_hb != 0 {
                    entry.prod_ever_advanced = true;
                }
            }
        }

        let consumer_live = if entry.ever_advanced {
            now.saturating_duration_since(entry.changed_at) <= CONSUMER_STALE_TIMEOUT
        } else {
            hdr.consumer_hb == 0 && manifest_mtime >= supervisor_started
        };

        let is_external_running = hdr.producer_state == PRODUCER_STATE_RUNNING
            && hdr.producer_pid != 0
            && my_child_pid != Some(hdr.producer_pid);
        let external_producer_live = if !is_external_running {
            false
        } else if entry.prod_ever_advanced {
            now.saturating_duration_since(entry.prod_changed_at) <= PRODUCER_STALE_TIMEOUT
        } else {
            // Wait briefly on first observation of an existing RUNNING external PID to confirm
            // whether its heartbeat is actually advancing (or stale from an earlier crash).
            hdr.producer_hb != 0 && now.saturating_duration_since(entry.first_seen) < PRODUCER_PROBE_GRACE
        };

        RegionLivenessStatus {
            consumer_live,
            external_producer_live,
        }
    }

    #[cfg(test)]
    pub(crate) fn observe_and_check(
        &mut self,
        region_path: &Path,
        manifest_mtime: SystemTime,
        supervisor_started: SystemTime,
        now: Instant,
    ) -> bool {
        self.observe(region_path, manifest_mtime, supervisor_started, None, now)
            .consumer_live
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActivePhoneManifest {
    pub id: String,
    pub title: String,
    pub producer: String,
    pub region: String,
    pub width: u32,
    pub height: u32,
    pub app_dir: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProducerSpec {
    pub id: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

/// Parses a flat key/value TOML file (our `active_phone.toml` or `surface.toml` subset).
fn parse_kv(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_string();
        let val = unquote(v.trim());
        map.insert(key, val);
    }
    map
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => break,
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        s.to_string()
    }
}

/// Parses a TOML string array `["--region", "{region}", ...]`.
fn parse_string_array(raw: &str) -> Vec<String> {
    let s = raw.trim();
    let Some(inner) = s.strip_prefix('[').and_then(|x| x.strip_suffix(']')) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    let mut esc = false;
    for ch in inner.chars() {
        if in_quote {
            if esc {
                cur.push(ch);
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_quote = false;
                out.push(std::mem::take(&mut cur));
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            in_quote = true;
        }
    }
    out
}

pub(crate) fn parse_active_manifest(text: &str) -> Option<ActivePhoneManifest> {
    let kv = parse_kv(text);
    let id = kv.get("id")?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    Some(ActivePhoneManifest {
        id,
        title: kv.get("title").cloned().unwrap_or_default(),
        producer: kv
            .get("producer")
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| "cef".to_string()),
        region: kv
            .get("region")
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| "phone_surface.shm".to_string()),
        width: kv.get("width").and_then(|s| s.parse().ok()).unwrap_or(512),
        height: kv.get("height").and_then(|s| s.parse().ok()).unwrap_or(1024),
        app_dir: kv.get("app_dir").filter(|s| !s.trim().is_empty()).cloned(),
        url: kv.get("url").filter(|s| !s.trim().is_empty()).cloned(),
    })
}

/// Discovers `surface.toml` producer descriptors in `<dir>/surfaces/*/surface.toml`.
pub(crate) fn discover_producers(roots: &[&Path]) -> Vec<ProducerSpec> {
    let mut found = Vec::new();
    for root in roots {
        let surfaces = root.join("surfaces");
        let Ok(entries) = std::fs::read_dir(&surfaces) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            let manifest = dir.join("surface.toml");
            let Ok(text) = std::fs::read_to_string(&manifest) else {
                continue;
            };
            let kv = parse_kv(&text);
            let Some(id) = kv.get("id").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(cmd_raw) = kv.get("command").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                continue;
            };
            let cmd_path = PathBuf::from(cmd_raw);
            let command = if cmd_path.is_absolute() {
                cmd_path
            } else {
                dir.join(cmd_path)
            };
            let args = kv
                .get("args")
                .map(|a| parse_string_array(a))
                .unwrap_or_default();
            if !found.iter().any(|p: &ProducerSpec| p.id.eq_ignore_ascii_case(id)) {
                found.push(ProducerSpec {
                    id: id.to_string(),
                    command,
                    args,
                    cwd: dir,
                });
            }
        }
    }
    found
}

fn resolve_rel(base: &Path, path: &str) -> PathBuf {
    let p = PathBuf::from(path);
    if p.is_absolute() { p } else { base.join(p) }
}

fn expand_arg(template: &str, m: &ActivePhoneManifest, active_root: &Path) -> Option<String> {
    let region_path = resolve_rel(active_root, &m.region);
    let app_dir_path = m.app_dir.as_ref().map(|d| resolve_rel(active_root, d));
    if template.contains("{app_dir}") && app_dir_path.is_none() {
        return None;
    }
    if template.contains("{url}") && m.url.is_none() {
        return None;
    }
    let mut s = template.to_string();
    s = s.replace("{id}", &m.id);
    s = s.replace("{region}", &region_path.to_string_lossy());
    s = s.replace("{width}", &m.width.to_string());
    s = s.replace("{height}", &m.height.to_string());
    if let Some(ref d) = app_dir_path {
        s = s.replace("{app_dir}", &d.to_string_lossy());
    }
    if let Some(ref u) = m.url {
        s = s.replace("{url}", u);
    }
    Some(s)
}

fn dedup_roots<'a>(roots: &'a [&'a Path]) -> Vec<&'a Path> {
    let mut out: Vec<&'a Path> = Vec::with_capacity(roots.len());
    for &r in roots {
        if !r.as_os_str().is_empty() && !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

pub(crate) fn build_producer_command(
    m: &ActivePhoneManifest,
    active_root: &Path,
    game_dir: &Path,
    program_dir: &Path,
    viper_home: &Path,
    override_producer: Option<&str>,
) -> Option<Command> {
    let want = override_producer
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(m.producer.as_str());

    let raw_roots = [active_root, game_dir, program_dir, viper_home];
    let roots = dedup_roots(&raw_roots);
    let discovered = discover_producers(&roots);
    if let Some(spec) = discovered.iter().find(|p| p.id.eq_ignore_ascii_case(want)) {
        if spec.command.exists() {
            let mut cmd = Command::new(&spec.command);
            cmd.current_dir(&spec.cwd);
            for a in &spec.args {
                if let Some(exp) = expand_arg(a, m, active_root) {
                    cmd.arg(exp);
                }
            }
            // Packaged `surface.toml` (e.g. cef-host-v1.zip) may omit `{app_dir}`, `{url}`, or
            // `--fps`; always forward them from the active phone manifest so the host loads the
            // app instead of `about:blank`.
            let has_app_dir = spec.args.iter().any(|a| a.contains("{app_dir}"));
            let has_url = spec.args.iter().any(|a| a.contains("{url}"));
            let has_fps = spec
                .args
                .iter()
                .any(|a| a == "--fps" || a.starts_with("--fps="));
            if !has_app_dir {
                if let Some(ref d) = m.app_dir {
                    cmd.arg("--app-dir").arg(resolve_rel(active_root, d));
                }
            }
            if !has_url {
                if let Some(ref u) = m.url {
                    cmd.arg("--url").arg(u);
                }
            }
            if !has_fps {
                cmd.arg("--fps").arg("30");
            }
            return Some(cmd);
        }
    }

    // Fallback to standard bundled CEF / Servo host executable locations.
    let exe_names: &[&str] = if want.eq_ignore_ascii_case("servo") {
        &["viper-servo-host.exe", "viper-cef-host.exe"]
    } else {
        &["viper-cef-host.exe", "viper-servo-host.exe"]
    };
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    for r in &roots {
        search_dirs.push(r.join("surfaces").join("cef"));
        search_dirs.push(r.join("surfaces").join("servo"));
    }
    search_dirs.push(program_dir.to_path_buf());
    search_dirs.push(game_dir.to_path_buf());
    search_dirs.push(viper_home.to_path_buf());

    for exe_name in exe_names {
        for dir in &search_dirs {
            let bin = dir.join(exe_name);
            if bin.is_file() {
                let mut cmd = Command::new(&bin);
                cmd.current_dir(dir);
                cmd.arg("--region").arg(resolve_rel(active_root, &m.region));
                if let Some(ref d) = m.app_dir {
                    cmd.arg("--app-dir").arg(resolve_rel(active_root, d));
                }
                if let Some(ref u) = m.url {
                    cmd.arg("--url").arg(u);
                }
                cmd.arg("--width").arg(m.width.to_string());
                cmd.arg("--height").arg(m.height.to_string());
                cmd.arg("--fps").arg("30");
                return Some(cmd);
            }
        }
    }
    None
}

/// Reads `viper.phone_surface_producer` from `<viper_home>/viper.toml` (0.3 unified config) first,
/// falling back to `<game_dir>/viper.toml`.
pub(crate) fn read_producer_override(viper_home: &Path, game_dir: &Path) -> Option<String> {
    for dir in [viper_home, game_dir] {
        let Ok(text) = std::fs::read_to_string(dir.join("viper.toml")) else {
            continue;
        };
        let (cfg, _) = viper_rt::config::Config::parse(&text);
        if let Some(val) = cfg
            .get("viper.phone_surface_producer")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            return Some(val);
        }
    }
    None
}

/// Builds the deduplicated list of candidate directories where the in-game runtime may write
/// `surfaces/active_phone.toml` and `phone_surface.shm` (`sys::exe_dir()` in the game/runtime).
pub(crate) fn candidate_manifest_roots(
    game_dir: &Path,
    viper_home: &Path,
    runtime_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !roots.contains(&p) {
            roots.push(p);
        }
    };
    if let Some(rt) = runtime_dir {
        push_unique(rt.to_path_buf());
    }
    push_unique(game_dir.to_path_buf());
    push_unique(game_dir.join("bin"));
    // Live runtime processes recorded by viper-core (`%LOCALAPPDATA%\VIper\status\*.json`):
    // their `runtime_exe` parent is the exact `sys::exe_dir()` for VODKA, Clancy, LARP, VIctory, etc.
    for st in viper_patch::loader::statuses(viper_home) {
        if !st.live {
            continue;
        }
        if let Some(dir) = Path::new(&st.runtime_exe).parent() {
            push_unique(dir.to_path_buf());
        }
        if let Some(dir) = Path::new(&st.game_exe).parent() {
            push_unique(dir.to_path_buf());
            push_unique(dir.join("bin"));
        }
    }
    push_unique(viper_home.to_path_buf());
    roots
}

/// Scans `roots` for an active phone surface (`<root>/surfaces/active_phone.toml` AND
/// `<root>/<region>` both exist). When multiple roots match, picks the newest manifest by mtime.
#[cfg(test)]
pub(crate) fn find_active_manifest(roots: &[PathBuf]) -> Option<(PathBuf, String, ActivePhoneManifest)> {
    find_active_manifest_with_mtime(roots).map(|(root, raw, m, _)| (root, raw, m))
}

pub(crate) fn find_active_manifest_with_mtime(
    roots: &[PathBuf],
) -> Option<(PathBuf, String, ActivePhoneManifest, SystemTime)> {
    let mut best: Option<(SystemTime, PathBuf, String, ActivePhoneManifest)> = None;
    for root in roots {
        let manifest_path = root.join("surfaces").join("active_phone.toml");
        let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Some(m) = parse_active_manifest(&raw) else {
            continue;
        };
        let region_path = resolve_rel(root, &m.region);
        if !region_path.exists() {
            continue;
        }
        let mtime = manifest_path
            .metadata()
            .and_then(|md| md.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let is_newer = best.as_ref().is_none_or(|(b, _, _, _)| mtime > *b);
        if is_newer {
            best = Some((mtime, root.clone(), raw, m));
        }
    }
    best.map(|(mtime, root, raw, m)| (root, raw, m, mtime))
}

/// Downloads and extracts the official CEF 3D phone surface host into `<viper_home>/surfaces/cef/`
/// on first use, verifying exact byte size and SHA-256 before moving from staging into place.
#[cfg(windows)]
fn ensure_cef_host_installed(viper_home: &Path, abort: &viper_patch::fetch::Abort) -> Result<PathBuf, String> {
    use std::io::Read;

    let surfaces_dir = viper_home.join("surfaces");
    let dest = surfaces_dir.join("cef");
    if dest.join("viper-cef-host.exe").is_file() {
        return Ok(dest);
    }

    println!("phone surface  downloading 3D phone host (172 MB, one-time)...");
    let bytes = viper_patch::fetch::get_checked_abort(CEF_HOST_URL, CEF_HOST_SIZE, CEF_HOST_SHA256, abort)?;

    let staging = surfaces_dir.join("cef.staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot create {}: {e}", staging.display()))?;

    let extract_res: Result<(), String> = (|| {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes))
            .map_err(|e| format!("invalid CEF host zip: {e}"))?;
        for i in 0..archive.len() {
            if abort.is_aborted() {
                return Err("aborted while extracting 3D phone host".into());
            }
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("cannot read zip entry {i}: {e}"))?;
            let Some(rel) = entry.enclosed_name().map(PathBuf::from) else {
                continue;
            };
            if entry.is_dir() {
                continue;
            }
            let out_path = staging.join(&rel);
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            let mut data = Vec::with_capacity(entry.size() as usize);
            entry
                .read_to_end(&mut data)
                .map_err(|e| format!("cannot extract {}: {e}", rel.display()))?;
            std::fs::write(&out_path, &data)
                .map_err(|e| format!("cannot write {}: {e}", out_path.display()))?;
        }
        if !staging.join("viper-cef-host.exe").is_file() {
            return Err("CEF host archive is missing viper-cef-host.exe".into());
        }
        Ok(())
    })();

    if let Err(e) = extract_res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    if dest.exists() {
        let _ = std::fs::remove_dir_all(&dest);
    }
    std::fs::rename(&staging, &dest).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("cannot install 3D phone host into {}: {e}", dest.display())
    })?;
    println!("phone surface  3D phone host installed to {}", dest.display());
    Ok(dest)
}

#[cfg(not(windows))]
fn ensure_cef_host_installed(_viper_home: &Path, _abort: &viper_patch::fetch::Abort) -> Result<PathBuf, String> {
    Err("3D phone host auto-download is Windows-only".into())
}

/// Kills the surface host child and (on Windows) any Chromium renderer/GPU subprocesses so zero
/// zombie CEF processes ever linger after game or launcher exit.
fn kill_child_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let pid = child.id().to_string();
        let mut tk = Command::new("taskkill");
        tk.args(["/F", "/T", "/PID", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let _ = tk.status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Handle to the running surface supervisor thread. Call [`SurfaceSupervisor::stop`] once the game
/// exits (also stops automatically on [`Drop`]).
pub(crate) struct SurfaceSupervisor {
    stop_flag: Arc<AtomicBool>,
    abort: Arc<viper_patch::fetch::Abort>,
    handle: Option<JoinHandle<()>>,
}

impl SurfaceSupervisor {
    pub(crate) fn start(
        game_dir: PathBuf,
        program_dir: PathBuf,
        viper_home: PathBuf,
        runtime_dir: Option<PathBuf>,
        offline_mode: bool,
    ) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let abort = Arc::new(viper_patch::fetch::Abort::default());
        let flag = stop_flag.clone();
        let dl_abort = abort.clone();

        let handle = std::thread::spawn(move || {
            let started_at = SystemTime::now();
            let mut liveness = ConsumerLiveness::default();
            let mut active_key: Option<(PathBuf, String)> = None;
            let mut child: Option<Child> = None;
            let mut owned_lock: Option<RegionOwnerLock> = None;
            let mut last_download_fail: Option<Instant> = None;
            let mut respawn_after: Option<Instant> = None;

            while !flag.load(Ordering::Acquire) {
                // Reap exited child if any.
                if let Some(c) = child.as_mut() {
                    if let Ok(Some(_)) = c.try_wait() {
                        child = None;
                        active_key = None;
                        owned_lock = None;
                        respawn_after = Some(Instant::now() + RESPAWN_BACKOFF);
                    }
                }

                let now = Instant::now();
                let can_spawn = respawn_after.is_none_or(|t| now >= t);
                let roots = candidate_manifest_roots(&game_dir, &viper_home, runtime_dir.as_deref());
                if let Some((active_root, raw, m, manifest_mtime)) =
                    find_active_manifest_with_mtime(&roots)
                {
                    let region_path = resolve_rel(&active_root, &m.region);
                    let my_child_pid = child.as_ref().map(|c| c.id());
                    let status = liveness.observe(
                        &region_path,
                        manifest_mtime,
                        started_at,
                        my_child_pid,
                        now,
                    );
                    if !status.consumer_live && child.is_none() {
                        owned_lock = None;
                    }
                    if can_spawn && status.consumer_live && !status.external_producer_live {
                        let key = (active_root.clone(), raw);
                        if active_key.as_ref() != Some(&key) {
                            // Acquire cross-process single-owner lock for this SHM region before
                            // downloading or spawning so desktop `viper.exe` and `--overlay` can
                            // never launch competing `viper-cef-host.exe` processes.
                            let have_lock = owned_lock
                                .as_ref()
                                .is_some_and(|l| l.matches_region(&region_path));
                            if !have_lock {
                                owned_lock = None;
                                owned_lock = RegionOwnerLock::try_acquire(&region_path);
                            }
                            if owned_lock.is_none() {
                                std::thread::sleep(Duration::from_millis(500));
                                continue;
                            }
                            if let Some(mut old) = child.take() {
                                kill_child_tree(&mut old);
                            }
                            let ov = read_producer_override(&viper_home, &game_dir);
                            let want = ov
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or(m.producer.as_str());

                            let mut cmd = build_producer_command(
                                &m,
                                &active_root,
                                &game_dir,
                                &program_dir,
                                &viper_home,
                                ov.as_deref(),
                            );

                            // Auto-download the CEF host on first use when a phone app actually
                            // requests `cef` and `phone_surface.shm` is live.
                            if cmd.is_none() && want.eq_ignore_ascii_case("cef") {
                                if offline_mode {
                                    println!("phone surface  offline mode is on; skipping automatic 3D phone host download");
                                    active_key = Some(key.clone());
                                } else if last_download_fail
                                    .is_none_or(|t| t.elapsed() >= DOWNLOAD_BACKOFF)
                                {
                                    match ensure_cef_host_installed(&viper_home, &dl_abort) {
                                        Ok(_) => {
                                            last_download_fail = None;
                                            cmd = build_producer_command(
                                                &m,
                                                &active_root,
                                                &game_dir,
                                                &program_dir,
                                                &viper_home,
                                                ov.as_deref(),
                                            );
                                        }
                                        Err(e) => {
                                            if !flag.load(Ordering::Acquire) {
                                                eprintln!("phone surface  failed to install 3D phone host: {e}");
                                            }
                                            last_download_fail = Some(Instant::now());
                                        }
                                    }
                                }
                            }

                            if let Some(mut cmd) = cmd {
                                cmd.stdin(Stdio::null())
                                    .stdout(Stdio::null())
                                    .stderr(Stdio::null());
                                #[cfg(windows)]
                                {
                                    use std::os::windows::process::CommandExt;
                                    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                                }
                                match cmd.spawn() {
                                    Ok(c) => {
                                        println!(
                                            "phone surface  launched {} for app '{}' ({}x{}) from {}",
                                            want,
                                            m.id,
                                            m.width,
                                            m.height,
                                            active_root.display()
                                        );
                                        child = Some(c);
                                        active_key = Some(key);
                                        respawn_after = None;
                                    }
                                    Err(e) => {
                                        eprintln!("phone surface  failed to launch {want}: {e}");
                                        active_key = Some(key);
                                        owned_lock = None;
                                    }
                                }
                            } else {
                                // No producer binary ready yet (e.g. offline/download backoff):
                                // release lock until we actually launch one.
                                owned_lock = None;
                            }
                        }
                    }
                }

                std::thread::sleep(Duration::from_millis(500));
            }

            if let Some(mut c) = child.take() {
                kill_child_tree(&mut c);
            }
            drop(owned_lock);
        });

        Self {
            stop_flag,
            abort,
            handle: Some(handle),
        }
    }

    pub(crate) fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        self.abort.abort();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for SurfaceSupervisor {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "viper-surface-test-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_active_phone_manifest_and_string_arrays() {
        let toml = r#"
# Managed by VIper
id = "crime_syndicate"
title = "Crime Syndicate"
producer = "cef"
region = "phone_surface.shm"
width = 512
height = 1024
app_dir = "surfaces/apps/crime_syndicate"
"#;
        let m = parse_active_manifest(toml).unwrap();
        assert_eq!(m.id, "crime_syndicate");
        assert_eq!(m.title, "Crime Syndicate");
        assert_eq!(m.producer, "cef");
        assert_eq!(m.region, "phone_surface.shm");
        assert_eq!(m.width, 512);
        assert_eq!(m.height, 1024);
        assert_eq!(m.app_dir.as_deref(), Some("surfaces/apps/crime_syndicate"));
        assert_eq!(m.url, None);

        let args = parse_string_array(r#"["--region", "{region}", "--width", "{width}"]"#);
        assert_eq!(args, vec!["--region", "{region}", "--width", "{width}"]);
    }

    #[test]
    fn discovers_producers_across_game_program_and_viper_home() {
        let base = temp_test_dir("discover");
        let game = base.join("game");
        let prog = base.join("prog");
        let home = base.join("viper_home");

        let home_cef = home.join("surfaces").join("cef");
        let prog_servo = prog.join("surfaces").join("servo");
        let game_custom = game.join("surfaces").join("custom");
        std::fs::create_dir_all(&home_cef).unwrap();
        std::fs::create_dir_all(&prog_servo).unwrap();
        std::fs::create_dir_all(&game_custom).unwrap();

        std::fs::write(
            home_cef.join("surface.toml"),
            "id = \"cef\"\ncommand = \"viper-cef-host.exe\"\nargs = [\"--region\", \"{region}\", \"--width\", \"{width}\", \"--height\", \"{height}\"]\n",
        )
        .unwrap();
        std::fs::write(
            prog_servo.join("surface.toml"),
            "id = \"servo\"\ncommand = \"viper-servo-host.exe\"\nargs = [\"--region\", \"{region}\"]\n",
        )
        .unwrap();
        std::fs::write(
            game_custom.join("surface.toml"),
            "id = \"android-emulator\"\ncommand = \"emu-bridge.exe\"\nargs = [\"--region\", \"{region}\"]\n",
        )
        .unwrap();

        let found = discover_producers(&[game.as_path(), prog.as_path(), home.as_path()]);
        let ids: Vec<&str> = found.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["android-emulator", "servo", "cef"]);
        assert_eq!(found[2].command, home_cef.join("viper-cef-host.exe"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn build_producer_command_appends_app_dir_url_and_fps_when_surface_toml_omits_them() {
        let base = temp_test_dir("cmd-append");
        let game = base.join("game");
        let prog = base.join("prog");
        let home = base.join("viper_home");
        let cef_dir = home.join("surfaces").join("cef");
        std::fs::create_dir_all(&cef_dir).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&prog).unwrap();

        // Exact packaged surface.toml inside cef-host-v1.zip (omits {app_dir}, {url}, and --fps).
        std::fs::write(
            cef_dir.join("surface.toml"),
            "id = \"cef\"\ncommand = \"viper-cef-host.exe\"\nargs = [\"--region\", \"{region}\", \"--width\", \"{width}\", \"--height\", \"{height}\"]\n",
        )
        .unwrap();
        std::fs::write(cef_dir.join("viper-cef-host.exe"), b"MZ").unwrap();

        let m = ActivePhoneManifest {
            id: "crime_syndicate".into(),
            title: "Crime Syndicate".into(),
            producer: "cef".into(),
            region: "phone_surface.shm".into(),
            width: 512,
            height: 1024,
            app_dir: Some("surfaces/apps/crime_syndicate".into()),
            url: Some("https://example.invalid/phone".into()),
        };

        let cmd = build_producer_command(&m, &game, &game, &prog, &home, None).expect("command built");
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();

        assert_eq!(
            args,
            vec![
                "--region".to_string(),
                game.join("phone_surface.shm").to_string_lossy().into_owned(),
                "--width".to_string(),
                "512".to_string(),
                "--height".to_string(),
                "1024".to_string(),
                "--app-dir".to_string(),
                game.join("surfaces/apps/crime_syndicate")
                    .to_string_lossy()
                    .into_owned(),
                "--url".to_string(),
                "https://example.invalid/phone".to_string(),
                "--fps".to_string(),
                "30".to_string(),
            ]
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn build_producer_command_does_not_duplicate_app_dir_or_fps_when_already_in_surface_toml() {
        let base = temp_test_dir("cmd-nodup");
        let game = base.join("game");
        let prog = base.join("prog");
        let home = base.join("viper_home");
        let cef_dir = home.join("surfaces").join("cef");
        std::fs::create_dir_all(&cef_dir).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&prog).unwrap();

        std::fs::write(
            cef_dir.join("surface.toml"),
            "id = \"cef\"\ncommand = \"viper-cef-host.exe\"\nargs = [\"--region\", \"{region}\", \"--app-dir\", \"{app_dir}\", \"--fps\", \"60\"]\n",
        )
        .unwrap();
        std::fs::write(cef_dir.join("viper-cef-host.exe"), b"MZ").unwrap();

        let m = ActivePhoneManifest {
            id: "crime_syndicate".into(),
            title: "Crime Syndicate".into(),
            producer: "cef".into(),
            region: "phone_surface.shm".into(),
            width: 512,
            height: 1024,
            app_dir: Some("surfaces/apps/crime_syndicate".into()),
            url: None,
        };

        let cmd = build_producer_command(&m, &game, &game, &prog, &home, None).expect("command built");
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args.iter().filter(|a| a.as_str() == "--app-dir").count(), 1);
        assert_eq!(args.iter().filter(|a| a.as_str() == "--fps").count(), 1);
        assert!(args.contains(&"60".to_string()));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn multi_root_watching_resolves_game_dir_bin_and_requires_shm_file() {
        let base = temp_test_dir("multi-root");
        let game = base.join("game");
        let game_bin = game.join("bin");
        let prog = base.join("prog");
        let home = base.join("viper_home");
        std::fs::create_dir_all(game_bin.join("surfaces")).unwrap();
        std::fs::create_dir_all(home.join("surfaces").join("cef")).unwrap();
        std::fs::create_dir_all(&prog).unwrap();
        std::fs::write(home.join("surfaces").join("cef").join("viper-cef-host.exe"), b"MZ").unwrap();

        let toml = "id = \"crime_syndicate\"\nproducer = \"cef\"\nregion = \"phone_surface.shm\"\nwidth = 512\nheight = 1024\napp_dir = \"surfaces/apps/crime_syndicate\"\n";
        std::fs::write(game_bin.join("surfaces").join("active_phone.toml"), toml).unwrap();

        let roots = candidate_manifest_roots(&game, &home, None);
        assert!(roots.contains(&game));
        assert!(roots.contains(&game_bin));
        assert!(roots.contains(&home));

        // Without phone_surface.shm, find_active_manifest returns None (no premature download).
        assert!(find_active_manifest(&roots).is_none());

        // Once phone_surface.shm appears inside game/bin, find_active_manifest returns game/bin
        // and build_producer_command resolves region & app_dir relative to game/bin.
        std::fs::write(game_bin.join("phone_surface.shm"), b"shm").unwrap();
        let (active_root, _raw, m) = find_active_manifest(&roots).expect("manifest found in bin");
        assert_eq!(active_root, game_bin);

        let cmd = build_producer_command(&m, &active_root, &game, &prog, &home, None).expect("fallback cef found in viper_home");
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&game_bin.join("phone_surface.shm").to_string_lossy().into_owned()));
        assert!(args.contains(
            &game_bin
                .join("surfaces/apps/crime_syndicate")
                .to_string_lossy()
                .into_owned()
        ));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn read_producer_override_prefers_viper_home_then_game_dir() {
        let base = temp_test_dir("override");
        let home = base.join("viper_home");
        let game = base.join("game");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&game).unwrap();

        std::fs::write(game.join("viper.toml"), "[viper]\nphone_surface_producer = \"servo\"\n").unwrap();
        assert_eq!(read_producer_override(&home, &game).as_deref(), Some("servo"));

        std::fs::write(home.join("viper.toml"), "[viper]\nphone_surface_producer = \"cef\"\n").unwrap();
        assert_eq!(read_producer_override(&home, &game).as_deref(), Some("cef"));

        let _ = std::fs::remove_dir_all(&base);
    }

    fn write_vsrf_shm(path: &Path, consumer_hb: u64) {
        write_vsrf_shm_full(path, 0, 0, 0, consumer_hb);
    }

    fn write_vsrf_shm_full(
        path: &Path,
        prod_state: u32,
        prod_pid: u32,
        prod_hb: u64,
        consumer_hb: u64,
    ) {
        let mut hdr = [0u8; SHM_HEADER_READ_LEN];
        hdr[0..4].copy_from_slice(&SHM_MAGIC);
        hdr[4..8].copy_from_slice(&1u32.to_le_bytes());
        hdr[SHM_PRODUCER_STATE_OFFSET..SHM_PRODUCER_STATE_OFFSET + 4]
            .copy_from_slice(&prod_state.to_le_bytes());
        hdr[SHM_PRODUCER_PID_OFFSET..SHM_PRODUCER_PID_OFFSET + 4]
            .copy_from_slice(&prod_pid.to_le_bytes());
        hdr[SHM_PRODUCER_HB_OFFSET..SHM_PRODUCER_HB_OFFSET + 8]
            .copy_from_slice(&prod_hb.to_le_bytes());
        hdr[SHM_CONSUMER_HB_OFFSET..SHM_HEADER_READ_LEN]
            .copy_from_slice(&consumer_hb.to_le_bytes());
        std::fs::write(path, &hdr).unwrap();
    }

    #[test]
    fn consumer_liveness_ignores_stale_shm_until_heartbeat_advances_then_times_out() {
        let base = temp_test_dir("liveness");
        let shm = base.join("phone_surface.shm");
        let started = SystemTime::now();
        let old_mtime = started - Duration::from_secs(3600);
        let t0 = Instant::now();

        // Stale SHM left from previous session (non-zero frozen heartbeat, old manifest mtime).
        write_vsrf_shm(&shm, 987_654);
        let mut tracker = ConsumerLiveness::default();
        assert!(!tracker.observe_and_check(&shm, old_mtime, started, t0));
        // Still frozen 10 seconds later while GTA VI boots -> must remain false (no CEF boot loop).
        assert!(!tracker.observe_and_check(&shm, old_mtime, started, t0 + Duration::from_secs(10)));

        // Consumer attaches and bumps heartbeat (even if manifest mtime predated supervisor,
        // e.g. late attach) -> immediately live!
        write_vsrf_shm(&shm, 100);
        assert!(tracker.observe_and_check(&shm, old_mtime, started, t0 + Duration::from_secs(11)));

        // Still live within CONSUMER_STALE_TIMEOUT while ticking.
        write_vsrf_shm(&shm, 250);
        assert!(tracker.observe_and_check(&shm, old_mtime, started, t0 + Duration::from_secs(12)));
        assert!(tracker.observe_and_check(&shm, old_mtime, started, t0 + Duration::from_secs(14)));

        // Stops advancing for > 3s (e.g. mod unloaded) -> goes stale so supervisor stops respawning.
        assert!(!tracker.observe_and_check(&shm, old_mtime, started, t0 + Duration::from_secs(16)));

        // Mod hot-reloaded later and heartbeat advances again -> live again!
        write_vsrf_shm(&shm, 500);
        assert!(tracker.observe_and_check(&shm, old_mtime, started, t0 + Duration::from_secs(17)));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn consumer_liveness_allows_fresh_zero_hb_and_non_vsrf_fallback() {
        let base = temp_test_dir("liveness-fresh");
        let shm = base.join("phone_surface.shm");
        let started = SystemTime::now();
        let old_mtime = started - Duration::from_secs(60);
        let fresh_mtime = started + Duration::from_secs(1);
        let t0 = Instant::now();

        let mut tracker = ConsumerLiveness::default();
        // Zero-heartbeat VSRF from an old session is NOT live.
        write_vsrf_shm(&shm, 0);
        assert!(!tracker.observe_and_check(&shm, old_mtime, started, t0));
        // Zero-heartbeat VSRF written in this session IS live (cef-host waits safely on hb == 0).
        assert!(tracker.observe_and_check(&shm, fresh_mtime, started, t0));

        // Non-VSRF custom producer falls back to manifest_mtime >= supervisor_started.
        let custom = base.join("custom.shm");
        std::fs::write(&custom, b"custom").unwrap();
        assert!(!tracker.observe_and_check(&custom, old_mtime, started, t0));
        assert!(tracker.observe_and_check(&custom, fresh_mtime, started, t0));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn external_producer_liveness_blocks_duplicate_spawn_until_stale_or_exited() {
        let base = temp_test_dir("ext-prod");
        let shm = base.join("phone_surface.shm");
        let started = SystemTime::now();
        let fresh_mtime = started + Duration::from_secs(1);
        let t0 = Instant::now();

        let mut tracker = ConsumerLiveness::default();
        // Consumer is live, and external producer PID 25200 is RUNNING with ticking heartbeat.
        write_vsrf_shm_full(&shm, PRODUCER_STATE_RUNNING, 25200, 1000, 500);
        let s0 = tracker.observe(&shm, fresh_mtime, started, None, t0);
        assert!(s0.external_producer_live, "probing active RUNNING external producer");

        write_vsrf_shm_full(&shm, PRODUCER_STATE_RUNNING, 25200, 1500, 1000);
        let s1 = tracker.observe(&shm, fresh_mtime, started, None, t0 + Duration::from_millis(500));
        assert!(s1.consumer_live);
        assert!(s1.external_producer_live, "advancing external producer must block duplicate spawn");

        // If PID 25200 is OUR OWN child, external_producer_live is false (so app switch works).
        let s_own = tracker.observe(&shm, fresh_mtime, started, Some(25200), t0 + Duration::from_millis(600));
        assert!(!s_own.external_producer_live);

        // If external producer stops heartbeating for > 3 s while consumer keeps ticking -> stale!
        write_vsrf_shm_full(&shm, PRODUCER_STATE_RUNNING, 25200, 1500, 5000);
        let s_stale = tracker.observe(&shm, fresh_mtime, started, None, t0 + Duration::from_secs(4));
        assert!(s_stale.consumer_live);
        assert!(!s_stale.external_producer_live, "stale external producer allows takeover");

        // If external producer cleanly marks EXITED (state = 2), allow immediate spawn.
        write_vsrf_shm_full(&shm, 2, 25200, 6000, 6000);
        let s_exited = tracker.observe(&shm, fresh_mtime, started, None, t0 + Duration::from_secs(5));
        assert!(s_exited.consumer_live);
        assert!(!s_exited.external_producer_live);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn region_owner_lock_is_mutually_exclusive_and_normalizes_paths() {
        let base = temp_test_dir("region-lock");
        let shm = base.join("phone_surface.shm");
        std::fs::write(&shm, b"VSRF").unwrap();

        let n1 = region_lock_name(Path::new(r"\\?\V:\GTA VI\phone_surface.shm"));
        let n2 = region_lock_name(Path::new("v:/gta vi/phone_surface.shm"));
        assert_eq!(n1, n2);
        assert!(n1.starts_with("Local\\VIperSurfaceHost_"));

        let lock1 = RegionOwnerLock::try_acquire(&shm).expect("first acquire succeeds");
        assert!(lock1.matches_region(&shm));
        assert!(RegionOwnerLock::try_acquire(&shm).is_none(), "second acquire must fail while held");
        drop(lock1);
        let lock2 = RegionOwnerLock::try_acquire(&shm).expect("re-acquire succeeds after drop");
        drop(lock2);

        let _ = std::fs::remove_dir_all(&base);
    }
}
