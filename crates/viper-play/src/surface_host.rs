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
/// `"VSRF"` magic at byte 0 and `consumer_heartbeat_ms` (`u64` LE) at byte offset 160.
const SHM_MAGIC: [u8; 4] = *b"VSRF";
const SHM_CONSUMER_HB_OFFSET: usize = 160;
const SHM_HEADER_READ_LEN: usize = SHM_CONSUMER_HB_OFFSET + 8;

/// Maximum time a consumer heartbeat may remain unchanged before we treat the consumer as gone
/// (matches `cef-host` / `servo-host`'s 3 s stale-heartbeat exit timeout).
const CONSUMER_STALE_TIMEOUT: Duration = Duration::from_secs(3);

/// Reads `consumer_heartbeat_ms` from a `VSRF` shared-memory surface file.
/// Returns `None` if the file cannot be read or does not carry the `VSRF` header magic.
fn read_vsrf_consumer_hb(region_path: &Path) -> Option<u64> {
    use std::io::Read;
    let mut f = std::fs::File::open(region_path).ok()?;
    let mut buf = [0u8; SHM_HEADER_READ_LEN];
    f.read_exact(&mut buf).ok()?;
    if buf[0..4] != SHM_MAGIC {
        return None;
    }
    let bytes: [u8; 8] = buf[SHM_CONSUMER_HB_OFFSET..SHM_HEADER_READ_LEN]
        .try_into()
        .ok()?;
    Some(u64::from_le_bytes(bytes))
}

#[derive(Clone, Debug)]
struct ObservedRegion {
    last_hb: u64,
    changed_at: Instant,
    ever_advanced: bool,
}

/// Tracks per-region consumer heartbeat liveness so [`SurfaceSupervisor`] never boot-loops
/// `viper-cef-host.exe` on stale `active_phone.toml` + `phone_surface.shm` left over from a
/// previous game session (while GTA VI is still loading or after a phone mod is unloaded/disabled).
#[derive(Default)]
pub(crate) struct ConsumerLiveness {
    seen: HashMap<PathBuf, ObservedRegion>,
}

impl ConsumerLiveness {
    pub(crate) fn observe_and_check(
        &mut self,
        region_path: &Path,
        manifest_mtime: SystemTime,
        supervisor_started: SystemTime,
        now: Instant,
    ) -> bool {
        let Some(hb) = read_vsrf_consumer_hb(region_path) else {
            return manifest_mtime >= supervisor_started;
        };

        let entry = self
            .seen
            .entry(region_path.to_path_buf())
            .or_insert(ObservedRegion {
                last_hb: hb,
                changed_at: now,
                ever_advanced: false,
            });

        if hb != entry.last_hb {
            entry.last_hb = hb;
            entry.changed_at = now;
            if hb != 0 {
                entry.ever_advanced = true;
            }
        }

        if entry.ever_advanced {
            now.saturating_duration_since(entry.changed_at) <= CONSUMER_STALE_TIMEOUT
        } else {
            hb == 0 && manifest_mtime >= supervisor_started
        }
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
            let mut last_download_fail: Option<Instant> = None;
            let mut respawn_after: Option<Instant> = None;

            while !flag.load(Ordering::Acquire) {
                // Reap exited child if any.
                if let Some(c) = child.as_mut() {
                    if let Ok(Some(_)) = c.try_wait() {
                        child = None;
                        active_key = None;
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
                    let consumer_live = liveness.observe_and_check(
                        &region_path,
                        manifest_mtime,
                        started_at,
                        now,
                    );
                    if can_spawn && consumer_live {
                        let key = (active_root.clone(), raw);
                        if active_key.as_ref() != Some(&key) {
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
                                    }
                                }
                            }
                        }
                    }
                }

                std::thread::sleep(Duration::from_millis(500));
            }

            if let Some(mut c) = child.take() {
                kill_child_tree(&mut c);
            }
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
        let mut hdr = [0u8; SHM_HEADER_READ_LEN];
        hdr[0..4].copy_from_slice(&SHM_MAGIC);
        hdr[4..8].copy_from_slice(&1u32.to_le_bytes());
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
}
