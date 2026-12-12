//! Automatic anonymized session/crash log upload for Beta Testers (24-hour server retention,
//! hard 256 KB server cap). Runs best-effort after the game exits; never blocks or fails launch.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};

const UPLOAD_URL: &str = "https://viper-mods.com/api/beta-logs";
const MAX_VIPER_LOG_BYTES: usize = 96 * 1024;
const MAX_MOD_LOG_BYTES: usize = 16 * 1024;
const MAX_LAUNCHER_LOG_BYTES: usize = 40 * 1024;
const MAX_JSON_BODY_BYTES: usize = 240 * 1024;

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
        // Drop partial leading line after seeking into the middle of a file.
        if let Some(nl) = text.find('\n') {
            text = text[nl + 1..].to_string();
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
        for sub in ["victory", "revictory", "foxhound", "darner", "larp", "Leila"] {
            v.push(l.join(sub).join("data"));
        }
    }
    if let Some(a) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
        v.push(a.join("app.skuza.vodka").join("data"));
    }
    for st in viper_patch::loader::statuses(viper_home) {
        if let Some(dir) = Path::new(&st.runtime_exe).parent() {
            v.push(dir.join("data"));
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
    let tail = read_tail(&p, 16 * 1024);
    (!tail.is_empty()).then_some((p, tail))
}

/// Collects `game_dir/viper.log` plus tails of any per-mod `game_dir/mods/*.log` files
/// (since VIper splits logs into `mods/<name>.log` when multiple mods are loaded).
fn collect_viper_and_mod_logs(game_dir: &Path) -> String {
    let game_dir = &mods_base(game_dir);
    let mut out = String::new();
    // The loader's own log (which runtime, the build check, which mods loaded).
    let core = read_tail(&game_dir.join("logs").join("viper-core.log"), 64 * 1024);
    if !core.is_empty() {
        out.push_str("--- viper-core.log ---\n");
        out.push_str(&core);
        out.push('\n');
    }
    // The runtime's own crash record (VODKA, LARP, VIctory, Darner write `crashes.log` in their
    // data folder), when one was written this session.
    if let Some((path, tail)) = newest_crash_log(&crash_log_folders(game_dir), std::time::Duration::from_secs(2 * 3600)) {
        out.push_str(&format!("--- runtime crash log: {} ---\n", path.display()));
        out.push_str(&tail);
        out.push('\n');
    }
    let main_log = read_tail(&game_dir.join("viper.log"), MAX_VIPER_LOG_BYTES);
    if !main_log.is_empty() {
        out.push_str(&main_log);
    }
    if let Ok(rd) = std::fs::read_dir(game_dir.join("mods")) {
        let mut logs: Vec<(std::time::SystemTime, String, std::path::PathBuf)> = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.to_ascii_lowercase().ends_with(".log") {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                logs.push((mtime, name, entry.path()));
            }
        }
        // Newest mod logs first so the most relevant session logs fit inside the cap.
        logs.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, name, path) in logs.into_iter().take(8) {
            if out.len() >= MAX_VIPER_LOG_BYTES + 32 * 1024 {
                break;
            }
            let tail = read_tail(&path, MAX_MOD_LOG_BYTES);
            if tail.is_empty() {
                continue;
            }
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&format!("\n=== mods/{name} ===\n"));
            out.push_str(&tail);
        }
    }
    redact_log(&out)
}

/// Best-effort upload of the session's redacted `viper.log` + per-mod `mods/*.log` +
/// `%LOCALAPPDATA%\VIper\launcher.log` tail for Beta Testers.
/// Returns the server's short log ID (e.g. `bl_...`) on success.
pub fn upload_session_logs(
    program_dir: &Path,
    game_dir: &Path,
    runtime_label: &str,
    exit_code: i32,
) -> Option<String> {
    let mut viper_log = collect_viper_and_mod_logs(game_dir);
    let mut launcher_log = redact_log(&read_tail(&launcher_log_path(), MAX_LAUNCHER_LOG_BYTES));
    if viper_log.is_empty() && launcher_log.is_empty() {
        return None;
    }

    let cid = client_id(program_dir);
    let mods = installed_mod_names(game_dir);
    let mut body = serde_json::to_vec(&serde_json::json!({
        "clientId": cid,
        "viperVersion": env!("CARGO_PKG_VERSION"),
        "runtime": runtime_label,
        "exitCode": exit_code,
        "mods": mods,
        "viperLog": viper_log,
        "launcherLog": launcher_log,
    }))
    .ok()?;

    // Ensure JSON-escaped body always fits comfortably under the server's 256 KB hard cap.
    if body.len() > MAX_JSON_BODY_BYTES {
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
        viper_log = trim_tail(&viper_log, 64 * 1024);
        launcher_log = trim_tail(&launcher_log, 24 * 1024);
        body = serde_json::to_vec(&serde_json::json!({
            "clientId": cid,
            "viperVersion": env!("CARGO_PKG_VERSION"),
            "runtime": runtime_label,
            "exitCode": exit_code,
            "mods": mods,
            "viperLog": viper_log,
            "launcherLog": launcher_log,
        }))
        .ok()?;
    }

    let tmp_path = std::env::temp_dir().join(format!("viper-betalog-{}.json", std::process::id()));
    std::fs::write(&tmp_path, &body).ok()?;

    let mut cmd = Command::new("curl");
    cmd.args([
        "-fsS",
        "--max-time",
        "6",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "--data-binary",
    ])
    .arg(format!("@{}", tmp_path.display()))
    .arg(UPLOAD_URL)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let output = cmd.output().ok();
    let _ = std::fs::remove_file(&tmp_path);
    let out = output?;
    if !out.status.success() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    parsed.get("id").and_then(|v| v.as_str()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Users", split so this file holds no literal user-profile path.
    const U: &str = concat!("Use", "rs");

    #[test]
    fn redacts_windows_usernames_and_dev_tokens() {
        let token = format!("vpr_{}", "a".repeat(64));
        let raw = format!(
            "Loading C:\\{U}\\Alice\\Desktop\\GTA6\\mods\\foo.dll with token {token} and D:/{U}/Bob/test"
        );
        let cleaned = redact_log(&raw);
        assert!(!cleaned.contains("Alice"));
        assert!(!cleaned.contains("Bob"));
        assert!(!cleaned.contains(&token));
        assert!(cleaned.contains(&format!("C:\\{U}\\<user>\\Desktop\\GTA6\\mods\\foo.dll")));
        assert!(cleaned.contains("vpr_<redacted>"));
        assert!(cleaned.contains(&format!("D:/{U}/<user>/test")));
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
        assert!(tail.len() <= 16 * 1024 && tail.contains("unhandled exception 0xc0000005"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn collects_viper_and_per_mod_logs_redacted() {
        let dir = std::env::temp_dir().join(format!("viper-modlogs-test-{}", std::process::id()));
        let mods_dir = dir.join("mods");
        std::fs::create_dir_all(&mods_dir).unwrap();
        std::fs::write(dir.join("viper.log"), format!("boot C:\\{U}\\Bob\\game\n")).unwrap();
        std::fs::write(mods_dir.join("npc_slot_unequip.log"), "stripped 4 peds\n").unwrap();
        let out = collect_viper_and_mod_logs(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(out.contains(&format!("boot C:\\{U}\\<user>\\game")));
        assert!(out.contains("=== mods/npc_slot_unequip.log ==="));
        assert!(out.contains("stripped 4 peds"));
    }
}
