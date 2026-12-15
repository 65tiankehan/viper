//! Periodic 60 s in-game beta log uploader inside `viper_core.dll`.
//!
//! Because `viper_core.dll` is loaded into the game process for *every* launch path — direct
//! `viper.exe` Play, VODKA Launcher, Clancy, AmerLauncher, LARP, Darner, Leila, VIctory, or CLI,
//! even if `viper.exe` was closed or never opened — running the live 60 s uploader here guarantees
//! continuous in-game beta telemetry everywhere.
//!
//! Uses dynamically loaded `winhttp.dll` and `advapi32.dll` (`CredReadW`) so `viper_core.dll`
//! keeps zero extra load-time DLL imports, spawns no child processes, and writes no temp files.

use super::*;

const PERIODIC_INTERVAL_MS: u32 = 60_000;
const MAX_CORE_LOG_BYTES: usize = 1024 * 1024;
const MAX_OVERLAY_LOG_BYTES: usize = 1024 * 1024;
const MAX_VIPER_LOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_LEGACY_LOG_BYTES: usize = 1024 * 1024;
const MAX_MOD_LOG_BYTES: usize = 1024 * 1024;
const MAX_MOD_LOG_FILES: usize = 64;
const MAX_COLLECTED_VIPER_BYTES: usize = 6 * 1024 * 1024;
const MAX_LAUNCHER_LOG_BYTES: usize = 1024 * 1024;
const MAX_JSON_BODY_BYTES: usize = 7 * 1024 * 1024;

const CRED_TYPE_GENERIC: u32 = 1;
const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

#[repr(C)]
struct CredentialW {
    flags: u32,
    typ: u32,
    target_name: *const u16,
    comment: *const u16,
    last_written_low: u32,
    last_written_high: u32,
    credential_blob_size: u32,
    credential_blob: *const u8,
    persist: u32,
    attribute_count: u32,
    attributes: *const c_void,
    target_alias: *const u16,
    user_name: *const u16,
}

type FnCredReadW = unsafe extern "system" fn(*const u16, u32, u32, *mut *mut CredentialW) -> i32;
type FnCredFree = unsafe extern "system" fn(*const c_void);

type FnWinHttpOpen = unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> H;
type FnWinHttpSetTimeouts = unsafe extern "system" fn(H, i32, i32, i32, i32) -> i32;
type FnWinHttpConnect = unsafe extern "system" fn(H, *const u16, u16, u32) -> H;
type FnWinHttpOpenRequest =
    unsafe extern "system" fn(H, *const u16, *const u16, *const u16, *const u16, *const *const u16, u32) -> H;
type FnWinHttpSendRequest = unsafe extern "system" fn(H, *const u16, u32, *const u8, u32, u32, usize) -> i32;
type FnWinHttpReceiveResponse = unsafe extern "system" fn(H, H) -> i32;
type FnWinHttpQueryHeaders = unsafe extern "system" fn(H, u32, *const u16, *mut c_void, *mut u32, *mut u32) -> i32;
type FnWinHttpCloseHandle = unsafe extern "system" fn(H) -> i32;

struct WorkerConfig {
    home: String,
    game_dir: String,
    runtime_label: String,
    mods: Vec<String>,
    session_id: String,
}

/// Generates a unique 16-char lowercase hex session ID shared between `viper_core.dll` (via
/// `status/<pid>.json`) and `viper.exe` so periodic live snapshots and the final exit upload
/// coalesce into one server entry.
pub fn new_session_id(pid: u32, started_at: u64) -> String {
    let mut ft = 0u64;
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    let seed = vl::mix64(ft ^ ((pid as u64) << 32) ^ started_at ^ now_ms());
    let mut buf = [0u8; 16];
    vl::format_hex_u64(seed, &mut buf);
    String::from(core::str::from_utf8(&buf).unwrap_or("0000000000000000"))
}

/// Spawns the low-overhead background thread that uploads deduplicated live Beta Tester log
/// snapshots every 60 s while this game process is alive.
pub fn start(home: String, game_exe: &str, runtime_exe: &str, mods: Vec<String>, session_id: String) {
    let game_dir = parent_dir(game_exe).unwrap_or_default();
    let runtime_label = file_name(runtime_exe).unwrap_or("runtime");
    let cfg = alloc::boxed::Box::new(WorkerConfig {
        home,
        game_dir,
        runtime_label: String::from(runtime_label),
        mods,
        session_id,
    });
    let raw = alloc::boxed::Box::into_raw(cfg) as H;
    let h = unsafe { CreateThread(core::ptr::null_mut(), 0, worker_entry, raw, 0, core::ptr::null_mut()) };
    if !h.is_null() {
        unsafe { CloseHandle(h) };
    } else {
        // SAFETY: thread never started, reclaim box.
        unsafe { drop(alloc::boxed::Box::from_raw(raw as *mut WorkerConfig)) };
    }
}

extern "system" fn worker_entry(arg: H) -> u32 {
    // SAFETY: ownership transferred from `start`.
    let cfg = unsafe { alloc::boxed::Box::from_raw(arg as *mut WorkerConfig) };
    let mut last_hash: Option<[u64; 2]> = None;

    loop {
        unsafe { Sleep(PERIODIC_INTERVAL_MS) };
        if !beta_uploads_enabled(&cfg.home) {
            continue;
        }
        let viper_log = collect_logs(&cfg.home, &cfg.game_dir);
        let launcher_log = redact_log(&read_tail(&format!("{}\\launcher.log", cfg.home), MAX_LAUNCHER_LOG_BYTES));
        if viper_log.is_empty() && launcher_log.is_empty() {
            continue;
        }
        let hash = vl::snapshot_hash_128(viper_log.as_bytes(), launcher_log.as_bytes());
        if last_hash == Some(hash) {
            continue;
        }
        let cid = load_or_create_client_id(&cfg.home);
        let body = build_payload(
            &cid,
            &cfg.session_id,
            &cfg.runtime_label,
            &cfg.mods,
            viper_log,
            launcher_log,
        );
        let token = load_cred_token();
        if http_post_json(&body, token.as_deref()) {
            last_hash = Some(hash);
            log!(
                "beta logs: uploaded live snapshot (session {}, auth={})",
                cfg.session_id,
                if token.is_some() { "yes" } else { "no" }
            );
        }
    }
}

fn parent_dir(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    let idx = trimmed.rfind(['\\', '/'])?;
    if idx == 0 {
        return None;
    }
    Some(String::from(&trimmed[..idx]))
}

fn file_name(path: &str) -> Option<&str> {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    let name = trimmed.rsplit(['\\', '/']).next().unwrap_or("");
    (!name.is_empty()).then_some(name)
}

fn launcher_program_dir(home: &str) -> Option<String> {
    let raw = read_file(&format!("{home}\\launcher.txt"), 4096)?;
    let exe = String::from_utf8_lossy(&raw);
    parent_dir(exe.trim())
}

fn beta_uploads_enabled(home: &str) -> bool {
    if let Some(v) = env("VIPER_OFFLINE") {
        let t = v.trim();
        if !t.is_empty() && t != "0" && !t.eq_ignore_ascii_case("false") {
            return false;
        }
    }
    let mut dirs = Vec::new();
    if let Some(prog) = launcher_program_dir(home) {
        dirs.push(prog);
    }
    dirs.push(String::from(home));
    for dir in dirs {
        if let Some(bytes) = read_file(&format!("{dir}\\.viper-update-state.toml"), 128 * 1024) {
            let text = String::from_utf8_lossy(&bytes);
            let (upload_enabled, offline) = vl::parse_update_state_flags(&text);
            return upload_enabled && !offline;
        }
    }
    false
}

fn valid_client_id(s: &str) -> Option<String> {
    let t = s.trim();
    if t.len() == 8 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut lower = String::with_capacity(8);
        for b in t.bytes() {
            lower.push((b as char).to_ascii_lowercase());
        }
        return Some(lower);
    }
    None
}

fn load_or_create_client_id(home: &str) -> String {
    let prog = launcher_program_dir(home);
    if let Some(ref dir) = prog {
        if let Some(bytes) = read_file(&format!("{dir}\\.viper-beta-id"), 128) {
            if let Some(id) = valid_client_id(&String::from_utf8_lossy(&bytes)) {
                return id;
            }
        }
    }
    if let Some(bytes) = read_file(&format!("{home}\\.viper-beta-id"), 128) {
        if let Some(id) = valid_client_id(&String::from_utf8_lossy(&bytes)) {
            return id;
        }
    }
    let mut ft = 0u64;
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    let pid = unsafe { GetCurrentProcessId() } as u64;
    let mixed = vl::mix64(ft ^ (pid << 32) ^ 0x5649_5045_5200_0001);
    let mut hex = [0u8; 16];
    vl::format_hex_u64(mixed, &mut hex);
    let id = String::from(core::str::from_utf8(&hex[..8]).unwrap_or("00000000"));
    let target_dir = prog.as_deref().unwrap_or(home);
    let _ = write_file(&format!("{target_dir}\\.viper-beta-id"), format!("{id}\n").as_bytes());
    id
}

/// Reads at most the last `max_bytes` of `path` using shared-read flags so active mod log writers
/// are never blocked.
fn read_tail(path: &str, max_bytes: usize) -> String {
    let p = wide(path);
    let h = unsafe {
        CreateFileW(
            p.as_ptr(),
            0x8000_0000, // GENERIC_READ
            1 | 2 | 4,   // FILE_SHARE_READ | WRITE | DELETE
            core::ptr::null_mut(),
            3,    // OPEN_EXISTING
            0x80, // FILE_ATTRIBUTE_NORMAL
            core::ptr::null_mut(),
        )
    };
    if h as isize == -1 {
        return String::new();
    }
    let mut size = 0i64;
    let ok = unsafe { GetFileSizeEx(h, &mut size) } != 0 && size > 0;
    let mut buf = Vec::new();
    let mut sought = false;
    if ok {
        let len = size as u64;
        let start = len.saturating_sub(max_bytes as u64);
        if start > 0 {
            let mut new_pos = 0i64;
            if unsafe { SetFilePointerEx(h, start as i64, &mut new_pos, 0) } != 0 {
                sought = true;
            }
        }
        let want = (len - if sought { start } else { 0 }).min(max_bytes as u64) as usize;
        buf.resize(want, 0);
        let mut at = 0usize;
        while at < buf.len() {
            let mut n = 0u32;
            let chunk = (buf.len() - at).min(64 * 1024) as u32;
            if unsafe { ReadFile(h, buf.as_mut_ptr().add(at), chunk, &mut n, core::ptr::null_mut()) } == 0 || n == 0 {
                break;
            }
            at += n as usize;
        }
        buf.truncate(at);
    }
    unsafe { CloseHandle(h) };
    if buf.is_empty() {
        return String::new();
    }
    let mut text = String::from(String::from_utf8_lossy(&buf).as_ref());
    if sought {
        if let Some(nl) = text.find('\n') {
            if nl + 1 < text.len() {
                text = String::from(&text[nl + 1..]);
            }
        }
    }
    text
}

fn same_dir_ci(a: &str, b: &str) -> bool {
    a.trim_end_matches(['\\', '/']).eq_ignore_ascii_case(b.trim_end_matches(['\\', '/']))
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

fn list_mod_logs_newest_first(mods_dir: &str) -> Vec<(u64, String)> {
    let pat = wide(&format!("{mods_dir}\\*.log"));
    let mut d: FindData = unsafe { core::mem::zeroed() };
    let h = unsafe { FindFirstFileW(pat.as_ptr(), &mut d) };
    let mut out = Vec::new();
    if h as isize == -1 {
        return out;
    }
    loop {
        if d.attrs & 0x10 == 0 {
            let name = narrow(&d.name);
            if !name.is_empty() && name != "." && name != ".." {
                // FindData.times = [ftCreationLow, ftCreationHigh, ftAccessLow, ftAccessHigh, ftWriteLow, ftWriteHigh]
                let mtime = ((d.times[5] as u64) << 32) | (d.times[4] as u64);
                out.push((mtime, name));
            }
        }
        if unsafe { FindNextFileW(h, &mut d) } == 0 {
            break;
        }
    }
    unsafe { FindClose(h) };
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

fn collect_logs(home: &str, game_dir: &str) -> String {
    let mut out = String::new();
    let core = read_tail(&format!("{home}\\logs\\viper-core.log"), MAX_CORE_LOG_BYTES);
    if !core.is_empty() {
        out.push_str("--- viper-core.log ---\n");
        out.push_str(&core);
        out.push('\n');
    }
    let overlay = read_tail(&format!("{home}\\logs\\overlay.log"), MAX_OVERLAY_LOG_BYTES);
    if !overlay.is_empty() {
        out.push_str("--- overlay.log ---\n");
        out.push_str(&overlay);
        out.push('\n');
    }
    let main_log = read_tail(&format!("{home}\\viper.log"), MAX_VIPER_LOG_BYTES);
    if !main_log.is_empty() {
        out.push_str(&main_log);
    }
    if out.len() < MAX_COLLECTED_VIPER_BYTES {
        let base_mp = read_tail(&format!("{home}\\multiplayer.log"), MAX_LEGACY_LOG_BYTES);
        append_section(&mut out, "\n=== multiplayer.log ===\n", &base_mp);
    }
    if !game_dir.is_empty() && !same_dir_ci(game_dir, home) {
        if out.len() < MAX_COLLECTED_VIPER_BYTES {
            let legacy_mp = read_tail(&format!("{game_dir}\\multiplayer.log"), MAX_LEGACY_LOG_BYTES);
            append_section(&mut out, "\n=== game/multiplayer.log ===\n", &legacy_mp);
        }
        if out.len() < MAX_COLLECTED_VIPER_BYTES {
            let legacy_viper = read_tail(&format!("{game_dir}\\viper.log"), MAX_LEGACY_LOG_BYTES);
            append_section(&mut out, "\n=== game/viper.log ===\n", &legacy_viper);
        }
    }
    let mods_dir = format!("{home}\\mods");
    for (_, name) in list_mod_logs_newest_first(&mods_dir).into_iter().take(MAX_MOD_LOG_FILES) {
        if out.len() >= MAX_COLLECTED_VIPER_BYTES {
            break;
        }
        let tail = read_tail(&format!("{mods_dir}\\{name}"), MAX_MOD_LOG_BYTES);
        if tail.is_empty() {
            continue;
        }
        append_section(&mut out, &format!("\n=== mods/{name} ===\n"), &tail);
    }
    redact_log(&out)
}

/// Redacts local usernames in Windows/Unix paths and strips `vpr_<64 hex>` developer tokens.
fn redact_log(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 68 <= bytes.len()
            && &bytes[i..i + 4] == b"vpr_"
            && bytes[i + 4..i + 68].iter().all(|b| b.is_ascii_hexdigit())
        {
            out.push_str("vpr_<redacted>");
            i += 68;
            continue;
        }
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
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn trim_tail(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return String::from(s);
    }
    let mut start = s.len() - max_bytes;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    String::from(&s[start..])
}

fn build_json(
    cid: &str,
    session_id: &str,
    runtime_label: &str,
    mods: &[String],
    viper_log: &str,
    launcher_log: &str,
) -> Vec<u8> {
    let mut o = String::with_capacity(viper_log.len() + launcher_log.len() + 512);
    o.push_str("{\"clientId\":");
    json_str(&mut o, cid);
    o.push_str(",\"sessionId\":");
    json_str(&mut o, session_id);
    o.push_str(",\"live\":true,\"viperVersion\":");
    json_str(&mut o, vl::VIPER_VERSION);
    o.push_str(",\"runtime\":");
    json_str(&mut o, runtime_label);
    o.push_str(",\"exitCode\":null,\"mods\":[");
    for (i, m) in mods.iter().take(64).enumerate() {
        if i > 0 {
            o.push(',');
        }
        json_str(&mut o, m);
    }
    o.push_str("],\"viperLog\":");
    json_str(&mut o, viper_log);
    o.push_str(",\"launcherLog\":");
    json_str(&mut o, launcher_log);
    o.push('}');
    o.into_bytes()
}

fn build_payload(
    cid: &str,
    session_id: &str,
    runtime_label: &str,
    mods: &[String],
    viper_log: String,
    launcher_log: String,
) -> Vec<u8> {
    let body = build_json(cid, session_id, runtime_label, mods, &viper_log, &launcher_log);
    if body.len() <= MAX_JSON_BODY_BYTES {
        return body;
    }
    let v_trim = trim_tail(&viper_log, 5 * 1024 * 1024);
    let l_trim = trim_tail(&launcher_log, 1024 * 1024);
    build_json(cid, session_id, runtime_label, mods, &v_trim, &l_trim)
}

unsafe fn load_proc(module: usize, name: &[u8]) -> Option<*const c_void> {
    let p = GetProcAddress(module as H, name.as_ptr());
    (!p.is_null()).then_some(p)
}

use core::sync::atomic::AtomicUsize;

static ADVAPI_MOD: AtomicUsize = AtomicUsize::new(0);
static WINHTTP_MOD: AtomicUsize = AtomicUsize::new(0);

fn load_system_dll(slot: &AtomicUsize, name: &str) -> usize {
    let cached = slot.load(Ordering::Acquire);
    if cached != 0 {
        return cached;
    }
    let dll = wide(name);
    let m = unsafe { LoadLibraryExW(dll.as_ptr(), core::ptr::null_mut(), 0) };
    if m != 0 {
        slot.store(m, Ordering::Release);
    }
    m
}

/// Reads the player's `viper-mods.com` session token from Windows Credential Manager
/// (`VIper/account-session`), dynamically loading `advapi32.dll` once.
fn load_cred_token() -> Option<String> {
    let m = load_system_dll(&ADVAPI_MOD, "advapi32.dll");
    if m == 0 {
        return None;
    }
    unsafe {
        let cred_read: FnCredReadW = core::mem::transmute(load_proc(m, b"CredReadW\0")?);
        let cred_free: FnCredFree = core::mem::transmute(load_proc(m, b"CredFree\0")?);
        let target = wide("VIper/account-session");
        let mut cred: *mut CredentialW = core::ptr::null_mut();
        if cred_read(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 || cred.is_null() {
            return None;
        }
        let c = &*cred;
        let out = if !c.credential_blob.is_null() && c.credential_blob_size > 0 && c.credential_blob_size <= 1024 {
            let slice = core::slice::from_raw_parts(c.credential_blob, c.credential_blob_size as usize);
            core::str::from_utf8(slice)
                .ok()
                .filter(|t| vl::is_valid_session_token(t))
                .map(String::from)
        } else {
            None
        };
        cred_free(cred as *const c_void);
        out
    }
}

/// Sends an HTTPS `POST https://viper-mods.com/api/beta-logs` via dynamically loaded `winhttp.dll`.
fn http_post_json(body: &[u8], token: Option<&str>) -> bool {
    let m = load_system_dll(&WINHTTP_MOD, "winhttp.dll");
    if m == 0 {
        return false;
    }
    unsafe {
        let (Some(p_open), Some(p_timeouts), Some(p_connect), Some(p_req), Some(p_send), Some(p_recv), Some(p_query), Some(p_close)) = (
            load_proc(m, b"WinHttpOpen\0"),
            load_proc(m, b"WinHttpSetTimeouts\0"),
            load_proc(m, b"WinHttpConnect\0"),
            load_proc(m, b"WinHttpOpenRequest\0"),
            load_proc(m, b"WinHttpSendRequest\0"),
            load_proc(m, b"WinHttpReceiveResponse\0"),
            load_proc(m, b"WinHttpQueryHeaders\0"),
            load_proc(m, b"WinHttpCloseHandle\0"),
        ) else {
            return false;
        };
        let winhttp_open: FnWinHttpOpen = core::mem::transmute(p_open);
        let winhttp_set_timeouts: FnWinHttpSetTimeouts = core::mem::transmute(p_timeouts);
        let winhttp_connect: FnWinHttpConnect = core::mem::transmute(p_connect);
        let winhttp_open_request: FnWinHttpOpenRequest = core::mem::transmute(p_req);
        let winhttp_send_request: FnWinHttpSendRequest = core::mem::transmute(p_send);
        let winhttp_receive_response: FnWinHttpReceiveResponse = core::mem::transmute(p_recv);
        let winhttp_query_headers: FnWinHttpQueryHeaders = core::mem::transmute(p_query);
        let winhttp_close: FnWinHttpCloseHandle = core::mem::transmute(p_close);

        let agent = wide(&format!("VIperCore/{}", vl::VIPER_VERSION));
        let mut h_session = winhttp_open(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            core::ptr::null(),
            core::ptr::null(),
            0,
        );
        if h_session.is_null() {
            h_session = winhttp_open(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                core::ptr::null(),
                core::ptr::null(),
                0,
            );
        }
        if h_session.is_null() {
            return false;
        }
        let _ = winhttp_set_timeouts(h_session, 5000, 5000, 6000, 6000);

        let host = wide("viper-mods.com");
        let h_connect = winhttp_connect(h_session, host.as_ptr(), 443, 0);
        if h_connect.is_null() {
            let _ = winhttp_close(h_session);
            return false;
        }

        let verb = wide("POST");
        let path = wide("/api/beta-logs");
        let h_req = winhttp_open_request(
            h_connect,
            verb.as_ptr(),
            path.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
            core::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if h_req.is_null() {
            let _ = winhttp_close(h_connect);
            let _ = winhttp_close(h_session);
            return false;
        }

        let mut hdr_str = String::from("Content-Type: application/json\r\n");
        if let Some(t) = token.filter(|t| vl::is_valid_session_token(t)) {
            hdr_str.push_str("Authorization: Bearer ");
            hdr_str.push_str(t);
            hdr_str.push_str("\r\n");
        }
        let headers = wide(&hdr_str);
        let hdr_len = headers.len().saturating_sub(1) as u32;
        let body_len = body.len() as u32;

        let mut ok = false;
        if winhttp_send_request(h_req, headers.as_ptr(), hdr_len, body.as_ptr(), body_len, body_len, 0) != 0
            && winhttp_receive_response(h_req, core::ptr::null_mut()) != 0
        {
            let mut status: u32 = 0;
            let mut status_len: u32 = core::mem::size_of::<u32>() as u32;
            if winhttp_query_headers(
                h_req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                core::ptr::null(),
                &mut status as *mut u32 as *mut c_void,
                &mut status_len,
                core::ptr::null_mut(),
            ) != 0
            {
                ok = (200..300).contains(&status);
            }
        }

        let _ = winhttp_close(h_req);
        let _ = winhttp_close(h_connect);
        let _ = winhttp_close(h_session);
        ok
    }
}
