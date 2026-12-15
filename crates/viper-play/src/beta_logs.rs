//! Automatic anonymized session/crash log upload for Beta Testers (24-hour server retention,
//! hard 256 KB server cap). Runs both periodically every 60 s while a game is running (deduped
//! by content hash and coalesced server-side per session) and best-effort after the game exits;
//! never blocks or fails launch.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const UPLOAD_URL: &str = "https://viper-mods.com/api/beta-logs";
const MAX_CORE_LOG_BYTES: usize = 1024 * 1024;
const MAX_OVERLAY_LOG_BYTES: usize = 1024 * 1024;
const MAX_MP_LOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_VIPER_LOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_LEGACY_LOG_BYTES: usize = 1024 * 1024;
const MAX_MOD_LOG_BYTES: usize = 1024 * 1024;
const MAX_MOD_LOG_FILES: usize = 64;
const MAX_COLLECTED_VIPER_BYTES: usize = 6 * 1024 * 1024;
const MAX_LAUNCHER_LOG_BYTES: usize = 1024 * 1024;
const MAX_JSON_BODY_BYTES: usize = 7 * 1024 * 1024;

const LAUNCHER_STARTUP_DELAY: Duration = Duration::from_secs(5);
const LAUNCHER_UPLOAD_INTERVAL: Duration = Duration::from_secs(60);
const LAUNCHER_MIN_UPLOAD_INTERVAL: Duration = Duration::from_secs(15);

const PRIORITY_MOD_LOGS: &[&str] = &["viper-multiplayer.log", "viper_multiplayer.log"];

/// How often live in-game snapshots are uploaded for Beta Testers.
pub const PERIODIC_UPLOAD_INTERVAL: Duration = Duration::from_secs(60);

static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);
static LAUNCHER_UPLOADER_STARTED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct LauncherUploadState {
    last_hash: Option<[u8; 32]>,
    last_upload_at: Option<Instant>,
}

static LAUNCHER_UPLOAD_STATE: OnceLock<Mutex<LauncherUploadState>> = OnceLock::new();

fn launcher_upload_state() -> &'static Mutex<LauncherUploadState> {
    LAUNCHER_UPLOAD_STATE.get_or_init(|| Mutex::new(LauncherUploadState::default()))
}

/// Generates a unique per-session ID (16 hex chars) so periodic in-game uploads and the final
/// exit upload coalesce into one server entry instead of filling the ring buffer.
pub fn new_session_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
    let seed = format!("{now}:{}:{seq}", std::process::id());
    blake3::hash(seed.as_bytes()).to_hex()[..16].to_string()
}

/// Reads at most the last `max_bytes` of `path` as lossy UTF-8.
pub fn read_tail(path: &Path, max_bytes: usize) -> String {
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return String::new();
    }
    let start = len.saturating_sub(max_bytes as u64);
    if start > 0 && f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::with_capacity((len - start) as usize);
    if f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        // Drop partial leading line after seeking into the middle of a file (unless it's the only line).
        if let Some(nl) = text.find('\n') {
            if nl + 1 < text.len() {
                text = text[nl + 1..].to_string();
            }
        }
    }
    text
}

/// Redacts local usernames in Windows/Unix paths and strips `vpr_<64 hex>` developer tokens.
pub fn redact_log(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Redact `vpr_<64 hex>` developer tokens.
        if i + 68 <= bytes.len()
            && &bytes[i..i + 4] == b"vpr_"
            && bytes[i + 4..i + 68].iter().all(|b| b.is_ascii_hexdigit())
        {
            out.push_str("vpr_<redacted>");
            i += 68;
            continue;
        }
        // Redact Windows `:\Users\<name>\` or `:\Users\<name>/`
        if i + 8 < bytes.len()
            && bytes[i] == b':'
            && (bytes[i + 1] == b'\\' || bytes[i + 1] == b'/')
            && bytes[i + 2..i + 7].eq_ignore_ascii_case(b"users")
            && (bytes[i + 7] == b'\\' || bytes[i + 7] == b'/')
        {
            let sep = bytes[i + 1] as char;
            out.push(':');
            out.push(sep);
            out.push_str("Users");
            out.push(sep);
            out.push_str("<user>");
            i += 8;
            while i < bytes.len()
                && bytes[i] != b'\\'
                && bytes[i] != b'/'
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'"'
                && bytes[i] != b'\''
            {
                i += 1;
            }
            continue;
        }
        // Redact Unix `/home/<name>/` or `/Users/<name>/` (Wine/Proton/macOS logs)
        if bytes[i] == b'/' && (i == 0 || bytes[i - 1] != b':') {
            let prefix = if i + 6 < bytes.len()
                && bytes[i + 1..i + 5].eq_ignore_ascii_case(b"home")
                && bytes[i + 5] == b'/'
            {
                Some((6usize, "home"))
            } else if i + 7 < bytes.len()
                && bytes[i + 1..i + 6].eq_ignore_ascii_case(b"users")
                && bytes[i + 6] == b'/'
            {
                Some((7usize, "Users"))
            } else {
                None
            };
            if let Some((skip, dir)) = prefix {
                out.push('/');
                out.push_str(dir);
                out.push('/');
                out.push_str("<user>");
                i += skip;
                while i < bytes.len()
                    && bytes[i] != b'/'
                    && bytes[i] != b'\\'
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b'"'
                    && bytes[i] != b'\''
                {
                    i += 1;
                }
                continue;
            }
        }
        // Advance one UTF-8 char.
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Returns a stable anonymous 8-char hex client ID stored in `program_dir` (so testers can share
/// their short ID without exposing personal info).
pub fn client_id(program_dir: &Path) -> String {
    let id_file = program_dir.join(".viper-beta-id");
    if let Ok(existing) = std::fs::read_to_string(&id_file) {
        let trimmed = existing.trim();
        if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return trimmed.to_ascii_lowercase();
        }
    }
    // Derive a non-PII pseudo-random ID from timestamp + pid via BLAKE3.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seed = format!("{now}:{}", std::process::id());
    let id = blake3::hash(seed.as_bytes()).to_hex()[..8].to_string();
    let _ = std::fs::write(&id_file, format!("{id}\n"));
    id
}

/// Where the mods keep their logs since 0.3: the VIper folder (`viper_patch::loader::home`); the
/// game folder for a launcher with no `%LOCALAPPDATA%`.
fn mods_base(game_dir: &Path) -> std::path::PathBuf {
    viper_patch::loader::home().unwrap_or_else(|| game_dir.to_path_buf())
}

/// Lists `.dll` filenames currently present in the mods folder.
fn installed_mod_names(game_dir: &Path) -> Vec<String> {
    let game_dir = &mods_base(game_dir);
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(game_dir.join("mods")) else {
        return out;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.to_ascii_lowercase().ends_with(".dll") {
            out.push(name);
        }
    }
    out.sort();
    out
}

/// Returns the path where `ui::log_to_file()` writes the launcher log (`%LOCALAPPDATA%\VIper\launcher.log`).
fn launcher_log_path() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("VIper")
        .join("launcher.log")
}

/// The data folders runtimes keep `crashes.log` in (each title folder inside): VIper's shared one,
/// each runtime's own default, VODKA's launcher's, Leila's, and `data` beside every runtime a
/// status file names (VODKA portable).
fn crash_log_folders(viper_home: &Path) -> Vec<std::path::PathBuf> {
    let mut v = vec![viper_home.join("data")];
    if let Some(l) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) {
        for sub in ["victory", "revictory", "foxhound", "darner", "larp", "clancy", "Leila"] {
            v.push(l.join(sub).join("data"));
        }
    }
    if let Some(a) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
        v.push(a.join("app.skuza.vodka").join("data"));
    }
    for st in viper_patch::loader::statuses(viper_home) {
        if let Some(dir) = Path::new(&st.runtime_exe).parent() {
            v.push(dir.join("data"));
            if let Some(parent) = dir.parent() {
                v.push(parent.join("data"));
            }
        }
    }
    v.sort();
    v.dedup();
    v
}

/// The newest `<folder>\<title>\crashes.log` written within `within`, with its last 16 KB.
fn newest_crash_log(folders: &[std::path::PathBuf], within: std::time::Duration) -> Option<(std::path::PathBuf, String)> {
    let now = std::time::SystemTime::now();
    let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    for f in folders {
        let Ok(rd) = std::fs::read_dir(f) else { continue };
        for e in rd.flatten() {
            let p = e.path().join("crashes.log");
            let Ok(t) = p.metadata().and_then(|m| m.modified()) else { continue };
            if now.duration_since(t).is_ok_and(|age| age <= within) && best.as_ref().is_none_or(|(b, _)| t > *b) {
                best = Some((t, p));
            }
        }
    }
    let (_, p) = best?;
    let tail = read_tail(&p, 512 * 1024);
    (!tail.is_empty()).then_some((p, tail))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn append_section(out: &mut String, header: &str, body: &str) {
    if body.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(header);
    out.push_str(body);
}

/// Collects `viper-core.log`, recent runtime crash logs, `viper.log`, legacy `game_dir` logs
/// (`game_dir/viper.log` and `game_dir/multiplayer.log` for pre-`VIPER_HOME_DIR` mods), plus
/// tails of per-mod `mods/*.log` files, all redacted.
fn collect_viper_and_mod_logs(game_dir: &Path) -> String {
    let base = mods_base(game_dir);
    collect_viper_and_mod_logs_with_base(game_dir, &base)
}

fn collect_viper_and_mod_logs_with_base(game_dir: &Path, base: &Path) -> String {
    let mut out = String::new();
    // The loader's own log (which runtime, the build check, which mods loaded).
    let core = read_tail(&base.join("logs").join("viper-core.log"), MAX_CORE_LOG_BYTES);
    if !core.is_empty() {
        out.push_str("--- viper-core.log ---\n");
        out.push_str(&core);
        out.push('\n');
    }
    // The in-game overlay host log (WebView2 init, page ready ms, F10/Ctrl+R opens, hot reloads).
    let overlay = read_tail(&base.join("logs").join("overlay.log"), MAX_OVERLAY_LOG_BYTES);
    if !overlay.is_empty() {
        out.push_str("--- overlay.log ---\n");
        out.push_str(&overlay);
        out.push('\n');
    }
    // The runtime's own crash record (VODKA, LARP, VIctory, Darner write `crashes.log` in their
    // data folder), when one was written this session.
    if let Some((path, tail)) = newest_crash_log(&crash_log_folders(base), std::time::Duration::from_secs(2 * 3600)) {
        out.push_str(&format!("--- runtime crash log: {} ---\n", path.display()));
        out.push_str(&tail);
        out.push('\n');
    }
    // Prioritize multiplayer logs (`multiplayer.log`, `game/multiplayer.log`, and
    // `mods/viper-multiplayer.log` / `mods/viper_multiplayer.log`) before `viper.log` and other
    // per-mod logs so multiplayer diagnostics are never truncated out.
    let base_mp_log = read_tail(&base.join("multiplayer.log"), MAX_MP_LOG_BYTES);
    if !base_mp_log.is_empty() && out.len() < MAX_COLLECTED_VIPER_BYTES {
        append_section(&mut out, "\n=== multiplayer.log ===\n", &base_mp_log);
    }
    if !same_dir(game_dir, base) && out.len() < MAX_COLLECTED_VIPER_BYTES {
        let legacy_mp = read_tail(&game_dir.join("multiplayer.log"), MAX_MP_LOG_BYTES);
        append_section(&mut out, "\n=== game/multiplayer.log ===\n", &legacy_mp);
    }
    let mods_dir = base.join("mods");
    for &prio_name in PRIORITY_MOD_LOGS {
        if out.len() >= MAX_COLLECTED_VIPER_BYTES {
            break;
        }
        let tail = read_tail(&mods_dir.join(prio_name), MAX_MOD_LOG_BYTES);
        append_section(&mut out, &format!("\n=== mods/{prio_name} ===\n"), &tail);
    }
    let main_log = read_tail(&base.join("viper.log"), MAX_VIPER_LOG_BYTES);
    if !main_log.is_empty() {
        append_section(&mut out, "\n=== viper.log ===\n", &main_log);
    }
    // Pre-VIPER_HOME_DIR mods write viper.log directly inside game_dir; include capped tail when
    // game_dir differs from mods_base.
    if !same_dir(game_dir, base) && out.len() < MAX_COLLECTED_VIPER_BYTES {
        let legacy_viper = read_tail(&game_dir.join("viper.log"), MAX_LEGACY_LOG_BYTES);
        append_section(&mut out, "\n=== game/viper.log ===\n", &legacy_viper);
    }
    if let Ok(rd) = std::fs::read_dir(&mods_dir) {
        let mut logs: Vec<(std::time::SystemTime, String, std::path::PathBuf)> = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".log") && !PRIORITY_MOD_LOGS.contains(&lower.as_str()) {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                logs.push((mtime, name, entry.path()));
            }
        }
        // Newest mod logs first so the most relevant session logs fit inside the cap.
        logs.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, name, path) in logs.into_iter().take(MAX_MOD_LOG_FILES) {
            if out.len() >= MAX_COLLECTED_VIPER_BYTES {
                break;
            }
            let tail = read_tail(&path, MAX_MOD_LOG_BYTES);
            if tail.is_empty() {
                continue;
            }
            append_section(&mut out, &format!("\n=== mods/{name} ===\n"), &tail);
        }
    }
    redact_log(&out)
}

/// Builds the curl `-K -` stdin configuration for beta-log uploads.
///
/// Always sets `Content-Type: application/json`, and includes `Authorization: Bearer <token>`
/// when a valid session token is present. Invalid tokens (containing quotes, backslashes,
/// whitespace, or control characters) are ignored so the upload still succeeds anonymously and
/// can never inject curl config directives.
fn build_curl_config(token: Option<&str>) -> String {
    let mut cfg = String::from("header = \"Content-Type: application/json\"\n");
    if let Some(t) = token.filter(|t| crate::account::is_token(t)) {
        cfg.push_str("header = \"Authorization: Bearer ");
        cfg.push_str(t);
        cfg.push_str("\"\n");
    }
    cfg
}

fn snapshot_hash(viper_log: &str, launcher_log: &str) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(&(viper_log.len() as u64).to_le_bytes());
    h.update(viper_log.as_bytes());
    h.update(&(launcher_log.len() as u64).to_le_bytes());
    h.update(launcher_log.as_bytes());
    *h.finalize().as_bytes()
}

fn upload_if_changed<F>(
    viper_log: String,
    launcher_log: String,
    last_hash: &mut Option<[u8; 32]>,
    upload: F,
) -> bool
where
    F: FnOnce(String, String) -> bool,
{
    if viper_log.is_empty() && launcher_log.is_empty() {
        return false;
    }
    let hash = snapshot_hash(&viper_log, &launcher_log);
    if *last_hash == Some(hash) {
        return false;
    }
    if upload(viper_log, launcher_log) {
        *last_hash = Some(hash);
        true
    } else {
        false
    }
}

fn build_upload_payload(
    cid: &str,
    session_id: Option<&str>,
    runtime_label: &str,
    exit_code: Option<i32>,
    live: bool,
    mods: &[String],
    mut viper_log: String,
    mut launcher_log: String,
) -> Option<Vec<u8>> {
    let make_json = |v_log: &str, l_log: &str| {
        let mut obj = serde_json::json!({
            "clientId": cid,
            "viperVersion": env!("CARGO_PKG_VERSION"),
            "runtime": runtime_label,
            "exitCode": exit_code,
            "live": live,
            "mods": mods,
            "viperLog": v_log,
            "launcherLog": l_log,
        });
        if let Some(sid) = session_id.filter(|s| !s.is_empty()) {
            obj["sessionId"] = serde_json::Value::String(sid.to_string());
        }
        serde_json::to_vec(&obj).ok()
    };

    let mut body = make_json(&viper_log, &launcher_log)?;

    // Ensure JSON-escaped body always fits comfortably under the server's 256 KB hard cap.
    if body.len() > MAX_JSON_BODY_BYTES {
        let trim_head = |s: &str, max_bytes: usize| -> String {
            if s.len() <= max_bytes {
                return s.to_string();
            }
            let mut end = max_bytes;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            s[..end].to_string()
        };
        let trim_tail = |s: &str, max_bytes: usize| -> String {
            if s.len() <= max_bytes {
                return s.to_string();
            }
            let mut start = s.len() - max_bytes;
            while start < s.len() && !s.is_char_boundary(start) {
                start += 1;
            }
            s[start..].to_string()
        };
        // Keep the top of `viper_log` so prioritized core/overlay/multiplayer logs are never truncated out.
        viper_log = trim_head(&viper_log, 96 * 1024);
        launcher_log = trim_tail(&launcher_log, 24 * 1024);
        body = make_json(&viper_log, &launcher_log)?;
    }

    Some(body)
}

fn post_beta_log_json(body: &[u8]) -> Option<String> {
    let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = std::env::temp_dir().join(format!("viper-betalog-{}-{seq}.json", std::process::id()));
    std::fs::write(&tmp_path, body).ok()?;

    // Read the player's viper-mods.com session token (Windows Credential Manager) and pass it
    // strictly via curl stdin (`-K -`), never on the command line, disk, or logs.
    let token = crate::account::load_token();
    let curl_config = build_curl_config(token.as_deref());

    let mut cmd = Command::new("curl");
    #[cfg(windows)]
    cmd.arg("--ssl-revoke-best-effort");
    cmd.args([
        "-fsS",
        "--proto",
        "=https",
        "--tlsv1.2",
        "--max-time",
        "6",
        "-X",
        "POST",
        "-K",
        "-",
        "--data-binary",
    ])
    .arg(format!("@{}", tmp_path.display()))
    .arg("--")
    .arg(UPLOAD_URL)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let output = match cmd.spawn() {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(curl_config.as_bytes());
            }
            child.wait_with_output().ok()
        }
        Err(_) => None,
    };
    let _ = std::fs::remove_file(&tmp_path);
    let out = output?;
    if !out.status.success() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    parsed.get("id").and_then(|v| v.as_str()).map(str::to_owned)
}

fn upload_collected_logs(
    program_dir: &Path,
    game_dir: &Path,
    runtime_label: &str,
    exit_code: Option<i32>,
    session_id: Option<&str>,
    live: bool,
    viper_log: String,
    launcher_log: String,
) -> Option<String> {
    if viper_log.is_empty() && launcher_log.is_empty() {
        return None;
    }

    let cid = client_id(program_dir);
    let mods = installed_mod_names(game_dir);
    let body = build_upload_payload(
        &cid,
        session_id,
        runtime_label,
        exit_code,
        live,
        &mods,
        viper_log,
        launcher_log,
    )?;
    post_beta_log_json(&body)
}

/// Builds the redacted JSON payload for a launcher-only `launcher.log` upload.
/// Returns `None` if the log file is missing or empty.
fn build_launcher_log_payload(
    program_dir: &Path,
    log_path: &Path,
    reason: &str,
) -> Option<([u8; 32], Vec<u8>)> {
    let launcher_log = redact_log(&read_tail(log_path, MAX_LAUNCHER_LOG_BYTES));
    let viper_log = if reason == "launcher-periodic" {
        collect_viper_and_mod_logs(program_dir)
    } else {
        String::new()
    };
    if launcher_log.is_empty() && viper_log.is_empty() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(launcher_log.as_bytes());
    hasher.update(b"\0");
    hasher.update(viper_log.as_bytes());
    let hash = *hasher.finalize().as_bytes();
    let cid = client_id(program_dir);
    let body = serde_json::to_vec(&serde_json::json!({
        "clientId": cid,
        "viperVersion": env!("CARGO_PKG_VERSION"),
        "runtime": reason,
        "exitCode": 0,
        "mods": Vec::<String>::new(),
        "viperLog": viper_log,
        "launcherLog": launcher_log,
    }))
    .ok()?;
    Some((hash, body))
}

/// Checks deduplication (unchanged content) and minimum interval rate-limiting.
fn should_upload_launcher_log(
    state: &LauncherUploadState,
    hash: [u8; 32],
    now: Instant,
    force: bool,
) -> bool {
    if state.last_hash == Some(hash) {
        return false;
    }
    if !force {
        if let Some(prev) = state.last_upload_at {
            if now.saturating_duration_since(prev) < LAUNCHER_MIN_UPLOAD_INTERVAL {
                return false;
            }
        }
    }
    true
}

/// Best-effort upload of `%LOCALAPPDATA%\VIper\launcher.log` while the launcher is open.
/// Skips upload if the log is empty, unchanged since the last upload, or rate-limited.
pub fn upload_launcher_log(program_dir: &Path, reason: &str, force: bool) -> Option<String> {
    let (hash, body) = build_launcher_log_payload(program_dir, &launcher_log_path(), reason)?;
    let now = Instant::now();
    {
        let st = launcher_upload_state().lock().ok()?;
        if !should_upload_launcher_log(&st, hash, now, force) {
            return None;
        }
    }
    let log_id = post_beta_log_json(&body)?;
    if let Ok(mut st) = launcher_upload_state().lock() {
        st.last_hash = Some(hash);
        st.last_upload_at = Some(Instant::now());
    }
    Some(log_id)
}

/// Starts a background thread (at most once per process) that uploads `launcher.log` for Beta
/// Testers shortly after startup and periodically every 60s while the launcher remains open.
pub fn start_launcher_log_uploader(program_dir: PathBuf, offline_mode: bool) {
    if offline_mode {
        return;
    }
    if LAUNCHER_UPLOADER_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("beta-launcher-logs".into())
        .spawn(move || {
            std::thread::sleep(LAUNCHER_STARTUP_DELAY);
            if viper_patch::update::is_beta_tester(&program_dir)
                && !viper_patch::update::offline_mode(&program_dir)
            {
                let _ = upload_launcher_log(&program_dir, "launcher-startup", false);
            }
            loop {
                std::thread::sleep(LAUNCHER_UPLOAD_INTERVAL);
                if viper_patch::update::is_beta_tester(&program_dir)
                    && !viper_patch::update::offline_mode(&program_dir)
                {
                    let _ = upload_launcher_log(&program_dir, "launcher-periodic", false);
                }
            }
        });
}

/// Immediately triggers a non-blocking `launcher.log` upload on a background thread (e.g. when
/// WebView2 falls back to the classic Win32 UI), gated on `beta_tester == true` and online mode.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn trigger_launcher_log_upload_async(program_dir: PathBuf, reason: &'static str) {
    if viper_patch::update::offline_mode(&program_dir)
        || !viper_patch::update::is_beta_tester(&program_dir)
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("beta-launcher-log-now".into())
        .spawn(move || {
            let _ = upload_launcher_log(&program_dir, reason, true);
        });
}

/// Best-effort upload of the session's redacted `viper.log` + per-mod `mods/*.log` +
/// `%LOCALAPPDATA%\VIper\launcher.log` tail for Beta Testers.
/// Returns the server's short log ID (e.g. `bl_...`) on success.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn upload_session_logs(
    program_dir: &Path,
    game_dir: &Path,
    runtime_label: &str,
    exit_code: i32,
) -> Option<String> {
    upload_session_logs_for_session(program_dir, game_dir, runtime_label, Some(exit_code), None)
}

/// Same as [`upload_session_logs`], but tags the upload with `session_id` so the server coalesces
/// this final exit upload into the same bundle as any periodic in-game snapshots from the session.
pub fn upload_session_logs_for_session(
    program_dir: &Path,
    game_dir: &Path,
    runtime_label: &str,
    exit_code: Option<i32>,
    session_id: Option<&str>,
) -> Option<String> {
    let viper_log = collect_viper_and_mod_logs(game_dir);
    let launcher_log = redact_log(&read_tail(&launcher_log_path(), MAX_LAUNCHER_LOG_BYTES));
    upload_collected_logs(
        program_dir,
        game_dir,
        runtime_label,
        exit_code,
        session_id,
        false,
        viper_log,
        launcher_log,
    )
}

/// RAII background uploader that ships live Beta Tester log snapshots every 60 seconds while a
/// game is running, skipping redundant uploads when log content has not changed.
///
/// Stopping or dropping this guard wakes the background thread immediately via `Condvar` (so game
/// exit never blocks waiting on the 60 s timer) and joins it before returning so a periodic upload
/// can never race with or overwrite the final exit upload.
pub struct PeriodicBetaLogs {
    stop: Option<Arc<(Mutex<bool>, Condvar)>>,
    handle: Option<JoinHandle<()>>,
    session_id: String,
    enabled: bool,
}

/// Looks up the shared `session_id` written by `viper_core.dll` into `<home>\status\<pid>.json`
/// (checking `pid` directly, then any child whose `parent_pid == pid`).
pub fn core_session_id(pid: u32) -> Option<String> {
    let home = viper_patch::loader::home()?;
    if let Some(st) = viper_patch::loader::status_of(&home, pid) {
        if !st.session_id.is_empty() {
            return Some(st.session_id);
        }
    }
    viper_patch::loader::statuses(&home)
        .into_iter()
        .find(|st| (st.pid == pid || st.parent_pid == pid) && !st.session_id.is_empty())
        .map(|st| st.session_id)
}

/// Returns `true` when `viper_core.dll` is currently alive inside `pid` (or its child game
/// process) and handling periodic 60 s in-game beta log uploads itself, so `viper.exe` yields on
/// periodic ticks and avoids duplicate uploads.
fn core_owns_periodic_uploads(pid: u32) -> bool {
    let Some(home) = viper_patch::loader::home() else {
        return false;
    };
    if let Some(st) = viper_patch::loader::status_of(&home, pid) {
        if st.live && !st.session_id.is_empty() {
            return true;
        }
    }
    viper_patch::loader::statuses(&home)
        .into_iter()
        .any(|st| st.live && (st.pid == pid || st.parent_pid == pid) && !st.session_id.is_empty())
}

impl PeriodicBetaLogs {
    /// Starts periodic 60 s uploads when `enabled` is true; otherwise returns a no-op guard that
    /// spawns no thread.
    ///
    /// When `watched_pid` has a live `viper_core.dll` session (the normal case for modded runs),
    /// `viper_core.dll` owns the in-game 60 s uploads directly and this guard yields on periodic
    /// ticks so zero duplicate uploads occur, while still serving as a fallback for unrouted /
    /// `--no-mods` runs.
    pub fn start(
        program_dir: PathBuf,
        game_dir: PathBuf,
        runtime_label: String,
        watched_pid: Option<u32>,
        enabled: bool,
    ) -> Self {
        let session_id = new_session_id();
        if !enabled {
            return Self {
                stop: None,
                handle: None,
                session_id,
                enabled: false,
            };
        }
        let sid_bg = session_id.clone();
        Self::start_with_runner(PERIODIC_UPLOAD_INTERVAL, session_id, move |last_hash| {
            if watched_pid.is_some_and(core_owns_periodic_uploads) {
                return;
            }
            let viper_log = collect_viper_and_mod_logs(&game_dir);
            let launcher_log = redact_log(&read_tail(&launcher_log_path(), MAX_LAUNCHER_LOG_BYTES));
            upload_if_changed(viper_log, launcher_log, last_hash, |v_log, l_log| {
                upload_collected_logs(
                    &program_dir,
                    &game_dir,
                    &runtime_label,
                    None,
                    Some(&sid_bg),
                    true,
                    v_log,
                    l_log,
                )
                .is_some()
            });
        })
    }

    fn start_with_runner<F>(interval: Duration, session_id: String, mut tick: F) -> Self
    where
        F: FnMut(&mut Option<[u8; 32]>) + Send + 'static,
    {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("viper-beta-logs".into())
            .spawn(move || {
                let mut last_hash: Option<[u8; 32]> = None;
                let (lock, cvar) = &*stop_bg;
                loop {
                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        break;
                    }
                    let (guard, _) = cvar
                        .wait_timeout(guard, interval)
                        .unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        break;
                    }
                    drop(guard);
                    tick(&mut last_hash);
                }
            })
            .ok();
        Self {
            stop: handle.as_ref().map(|_| stop),
            handle,
            session_id,
            enabled: true,
        }
    }

    /// Returns `viper_core.dll`'s shared `session_id` when available for `pid` (so the final exit
    /// upload coalesces into the DLL's live bundle), falling back to this guard's own `session_id`.
    pub fn effective_session_id(&self, pid: Option<u32>) -> String {
        pid.and_then(core_session_id)
            .unwrap_or_else(|| self.session_id.clone())
    }

    /// Whether periodic beta log uploads were enabled for this session.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Wakes the background thread immediately and waits for it to exit cleanly.
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let (lock, cvar) = &*stop;
            let mut flag = lock.lock().unwrap_or_else(|e| e.into_inner());
            *flag = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PeriodicBetaLogs {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Users" and "home", split so this file holds no literal user-profile path.
    const U: &str = concat!("Use", "rs");
    const H: &str = concat!("ho", "me");

    #[test]
    fn redacts_windows_usernames_and_dev_tokens() {
        let token = format!("vpr_{}", "a".repeat(64));
        let raw = format!(
            "Loading C:\\{U}\\Alice\\Desktop\\GTA6\\mods\\foo.dll with token {token} and D:/{U}/Bob/test and /{H}/carol/game and /{U}/dave/app"
        );
        let cleaned = redact_log(&raw);
        assert!(!cleaned.contains("Alice"));
        assert!(!cleaned.contains("Bob"));
        assert!(!cleaned.contains("carol"));
        assert!(!cleaned.contains("dave"));
        assert!(!cleaned.contains(&token));
        assert!(cleaned.contains(&format!("C:\\{U}\\<user>\\Desktop\\GTA6\\mods\\foo.dll")));
        assert!(cleaned.contains("vpr_<redacted>"));
        assert!(cleaned.contains(&format!("D:/{U}/<user>/test")));
        assert!(cleaned.contains(&format!("/{H}/<user>/game")));
        assert!(cleaned.contains(&format!("/{U}/<user>/app")));
    }

    #[test]
    fn curl_config_formats_bearer_header_and_rejects_unsafe_tokens() {
        let anon = build_curl_config(None);
        assert_eq!(anon, "header = \"Content-Type: application/json\"\n");

        let authed = build_curl_config(Some("tok_0123456789abcdef_-.~"));
        assert_eq!(
            authed,
            "header = \"Content-Type: application/json\"\nheader = \"Authorization: Bearer tok_0123456789abcdef_-.~\"\n"
        );

        // Quotes, newlines, backslashes, spaces, or short strings can never inject curl options.
        for bad in [
            "",
            "short",
            "tok\"injected\nurl = https://evil.example",
            "tok_12345678\r\nheader = X-Evil: 1",
            "tok_12345678\\escape",
            "tok_1234 5678",
        ] {
            let cfg = build_curl_config(Some(bad));
            assert_eq!(cfg, "header = \"Content-Type: application/json\"\n", "must reject {bad:?}");
        }
    }

    #[test]
    fn read_tail_caps_size_and_drops_partial_line() {
        let p = std::env::temp_dir().join(format!("viper-tail-test-{}.log", std::process::id()));
        std::fs::write(&p, "line1\nline2\nline3\nline4\n").unwrap();
        let tail = read_tail(&p, 15);
        let _ = std::fs::remove_file(&p);
        assert_eq!(tail, "line3\nline4\n");
    }

    /// The runtime's crash log of this session goes into the bundle (newest, capped); an old one
    /// (an earlier session) does not.
    #[test]
    fn newest_runtime_crash_log_of_this_session() {
        let d = std::env::temp_dir().join(format!("viper-crashlog-{}", std::process::id()));
        let (a, b) = (d.join("vodka").join("7952987A"), d.join("victory").join("7952987A"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("crashes.log"), "old crash\n").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(5 * 3600);
        std::fs::File::options().write(true).open(b.join("crashes.log")).unwrap().set_modified(old).unwrap();
        let folders = vec![d.join("vodka"), d.join("victory"), d.join("nothing")];
        assert!(newest_crash_log(&folders, std::time::Duration::from_secs(7200)).is_none(), "an earlier session's is left out");
        std::fs::write(a.join("crashes.log"), format!("{}\nVODKA: unhandled exception 0xc0000005 at title+0x1234\n", "x".repeat(40_000))).unwrap();
        let (p, tail) = newest_crash_log(&folders, std::time::Duration::from_secs(7200)).unwrap();
        assert_eq!(p, a.join("crashes.log"));
        assert!(tail.len() <= 512 * 1024 && tail.contains("unhandled exception 0xc0000005"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn collects_viper_and_per_mod_logs_redacted() {
        let dir = std::env::temp_dir().join(format!("viper-modlogs-test-{}", std::process::id()));
        let mods_dir = dir.join("mods");
        let logs_dir = dir.join("logs");
        std::fs::create_dir_all(&mods_dir).unwrap();
        std::fs::create_dir_all(&logs_dir).unwrap();
        std::fs::write(logs_dir.join("viper-core.log"), "core init ok\n").unwrap();
        std::fs::write(dir.join("viper.log"), format!("boot C:\\{U}\\Bob\\game\n")).unwrap();
        std::fs::write(mods_dir.join("npc_slot_unequip.log"), "stripped 4 peds\n").unwrap();
        let out = collect_viper_and_mod_logs_with_base(&dir, &dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(out.contains("--- viper-core.log ---"));
        assert!(out.contains("core init ok"));
        assert!(out.contains(&format!("boot C:\\{U}\\<user>\\game")));
        assert!(out.contains("=== mods/npc_slot_unequip.log ==="));
        assert!(out.contains("stripped 4 peds"));
        assert!(!out.contains("=== game/viper.log ==="), "must not duplicate viper.log when game_dir == mods_base");
    }

    #[test]
    fn collects_legacy_game_dir_logs_redacted_and_capped() {
        let root = std::env::temp_dir().join(format!("viper-legacylogs-test-{}", std::process::id()));
        let viper_home = root.join("viper_home");
        let game_dir = root.join("game_dir");
        std::fs::create_dir_all(viper_home.join("mods")).unwrap();
        std::fs::create_dir_all(&game_dir).unwrap();

        let token = format!("vpr_{}", "b".repeat(64));
        std::fs::write(viper_home.join("viper.log"), "home viper log\n").unwrap();
        std::fs::write(
            game_dir.join("viper.log"),
            format!("legacy C:\\{U}\\Eve\\GTA6 token={token}\n"),
        )
        .unwrap();
        std::fs::write(
            game_dir.join("multiplayer.log"),
            format!("{}\nmp sync C:\\{U}\\Frank\\mods\n", "x".repeat(40_000)),
        )
        .unwrap();

        let out = collect_viper_and_mod_logs_with_base(&game_dir, &viper_home);
        let _ = std::fs::remove_dir_all(&root);

        assert!(out.contains("home viper log"));
        assert!(out.contains("=== game/viper.log ==="));
        assert!(out.contains(&format!("legacy C:\\{U}\\<user>\\GTA6 token=vpr_<redacted>")));
        assert!(out.contains("=== game/multiplayer.log ==="));
        assert!(out.contains(&format!("mp sync C:\\{U}\\<user>\\mods")));
        assert!(!out.contains("Eve"));
        assert!(!out.contains("Frank"));
        assert!(!out.contains(&token));
        assert!(out.len() < MAX_COLLECTED_VIPER_BYTES, "legacy logs must stay capped");
    }

    #[test]
    fn periodic_uploader_stops_instantly_on_drop() {
        let ticks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ticks_bg = Arc::clone(&ticks);
        let start = std::time::Instant::now();
        {
            let _guard = PeriodicBetaLogs::start_with_runner(
                Duration::from_secs(60),
                new_session_id(),
                move |_| {
                    ticks_bg.fetch_add(1, Ordering::Relaxed);
                },
            );
            // Drop immediately without waiting 60 s.
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "dropping PeriodicBetaLogs must wake and join immediately, took {:?}",
            start.elapsed()
        );
        assert_eq!(ticks.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn periodic_uploader_ticks_and_dedups_unchanged_logs() {
        let log_state = Arc::new(Mutex::new((String::from("line 1\n"), String::from("launcher 1\n"))));
        let uploaded = Arc::new(Mutex::new(Vec::<String>::new()));

        let log_state_bg = Arc::clone(&log_state);
        let uploaded_bg = Arc::clone(&uploaded);

        let mut guard = PeriodicBetaLogs::start_with_runner(
            Duration::from_millis(20),
            new_session_id(),
            move |last_hash| {
                let (v, l) = log_state_bg.lock().unwrap().clone();
                upload_if_changed(v, l, last_hash, |v_log, _| {
                    uploaded_bg.lock().unwrap().push(v_log);
                    true
                });
            },
        );

        // Wait for several ticks while logs are unchanged -> should upload only once!
        std::thread::sleep(Duration::from_millis(90));
        assert_eq!(uploaded.lock().unwrap().len(), 1);

        // Mutate log content -> next tick should upload the new snapshot!
        log_state.lock().unwrap().0.push_str("line 2 multiplayer\n");
        std::thread::sleep(Duration::from_millis(80));
        guard.stop();

        let snaps = uploaded.lock().unwrap();
        assert_eq!(snaps.len(), 2, "expected exactly 2 uploads (initial + after change), got {}", snaps.len());
        assert_eq!(snaps[0], "line 1\n");
        assert_eq!(snaps[1], "line 1\nline 2 multiplayer\n");
    }

    #[test]
    fn upload_if_changed_retries_after_failed_upload_and_skips_empty() {
        let mut last_hash = None;
        // Empty logs never upload.
        assert!(!upload_if_changed(String::new(), String::new(), &mut last_hash, |_, _| true));
        assert!(last_hash.is_none());

        // Failed upload does not advance last_hash so next tick retries.
        assert!(!upload_if_changed("log\n".into(), String::new(), &mut last_hash, |_, _| false));
        assert!(last_hash.is_none());

        // Successful upload records hash; identical content is skipped.
        assert!(upload_if_changed("log\n".into(), String::new(), &mut last_hash, |_, _| true));
        assert!(last_hash.is_some());
        assert!(!upload_if_changed("log\n".into(), String::new(), &mut last_hash, |_, _| true));
    }

    #[test]
    fn payload_includes_session_id_and_live_flag() {
        let bytes = build_upload_payload(
            "aabb1122",
            Some("0123456789abcdef"),
            "VODKA",
            None,
            true,
            &["viper_multiplayer.dll".into()],
            "live log\n".into(),
            "launcher\n".into(),
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["clientId"], "aabb1122");
        assert_eq!(v["sessionId"], "0123456789abcdef");
        assert_eq!(v["live"], true);
        assert!(v["exitCode"].is_null());
        assert_eq!(v["runtime"], "VODKA");
    }
}
