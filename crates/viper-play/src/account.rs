//! The player's viper-mods.com account (username + password) and the paid mods it owns.
//!
//! Signing in or creating an account gives a session token. It is kept in the Windows Credential
//! Manager (generic credential `VIper/account-session`), like the developer token in
//! `dev_account`: never in the VIper folder, never sent to the UI and never logged. It goes to
//! viper-mods.com only, in an `Authorization: Bearer` header that curl reads from stdin, so it is
//! never on a command line either (nor is the password).
//!
//! Paid mods: the public purchase catalog says which store mods cost money and where to buy them.
//! A paid mod's DLL comes from `/api/mods/<id>/file` with the token, never from its public URL or
//! a mirror, and is still checked against the size and SHA-256 the store catalog gives.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// viper-mods.com.
pub const SITE: &str = "https://viper-mods.com";
#[cfg(windows)]
const TARGET: &str = "VIper/account-session";
/// Largest paid DLL accepted.
const MAX_MOD: u64 = 64 << 20;

/// The signed-in account, as the server describes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    #[serde(default)]
    pub id: Value,
    pub username: String,
    #[serde(default)]
    pub created_at: Value,
}

/// A store mod that costs money (`/api/purchases/catalog`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaidMod {
    pub id: String,
    /// Display text such as "$4.99" (may be empty).
    #[serde(default)]
    pub price_label: String,
    #[serde(default)]
    pub purchase_url: String,
}

/// A companion asset file bundled with a targeted player drop (placed under `mods/<path>`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerDropAsset {
    pub path: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub sha256: String,
}

/// A private mod build or unlisted pre-release sent specifically to this signed-in account (`/api/player-drops/mine`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerDrop {
    pub id: String,
    pub mod_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author_name: String,
    #[serde(default)]
    pub prerelease: bool,
    pub file: String,
    pub version: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub has_ui: bool,
    #[serde(default)]
    pub has_thumbnail: bool,
    /// Authenticated thumbnail fetched in Rust and encoded as a `data:` URI (never leaks a public URL).
    #[serde(default)]
    pub thumbnail_data_url: Option<String>,
    /// Optional companion files placed under `mods/<asset.path>` when installing this drop.
    #[serde(default)]
    pub assets: Vec<PlayerDropAsset>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub expires_at: String,
    #[serde(default)]
    pub downloaded_at: Option<String>,
}

/// Validates a companion asset relative path for a player drop:
/// non-empty, <= 200 bytes, forward slashes only, no leading/trailing `/`, no `.` or `..`
/// segments, no `\`, no `:`, no control characters, and only `[A-Za-z0-9._/-]`.
pub fn is_safe_asset_rel_path(rel: &str) -> bool {
    if rel.is_empty() || rel.len() > 200 {
        return false;
    }
    if rel.starts_with('/') || rel.ends_with('/') || rel.contains('\\') || rel.contains(':') {
        return false;
    }
    if !rel
        .bytes()
        .all(|b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'/' | b'-'))
    {
        return false;
    }
    rel.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// Whether `t` can be a session token (printable ASCII, no spaces, sane length): anything else
/// would break the header or the config line it is written into.
pub fn is_token(t: &str) -> bool {
    (8..=1024).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The saved session token, if any.
#[cfg(windows)]
pub fn load_token() -> Option<String> {
    use windows_sys::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};
    let target = wide(TARGET);
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `target` is NUL-terminated; on success `cred` is a valid allocation freed below.
    unsafe {
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 || cred.is_null() {
            return None;
        }
        let c = &*cred;
        let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
        CredFree(cred as *const _);
        String::from_utf8(blob).ok().filter(|t| is_token(t))
    }
}

#[cfg(not(windows))]
pub fn load_token() -> Option<String> {
    None
}

/// Saves the session token for this Windows user.
#[cfg(windows)]
pub fn save_token(token: &str) -> Result<(), String> {
    use windows_sys::Win32::Security::Credentials::{CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};
    if !is_token(token) {
        return Err(tr!("native.account.badReply"));
    }
    let mut target = wide(TARGET);
    let mut user = wide("account");
    let mut blob = token.as_bytes().to_vec();
    // SAFETY: every pointer refers to a live buffer for the duration of the call.
    let ok = unsafe {
        let mut cred: CREDENTIALW = std::mem::zeroed();
        cred.Type = CRED_TYPE_GENERIC;
        cred.TargetName = target.as_mut_ptr();
        cred.UserName = user.as_mut_ptr();
        cred.CredentialBlobSize = blob.len() as u32;
        cred.CredentialBlob = blob.as_mut_ptr();
        cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
        CredWriteW(&cred, 0)
    };
    if ok == 0 {
        return Err(tr!("native.account.saveFailed", error = std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn save_token(_token: &str) -> Result<(), String> {
    Ok(())
}

/// Forgets the saved session token.
#[cfg(windows)]
pub fn clear_token() {
    use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
    let target = wide(TARGET);
    // SAFETY: `target` is NUL-terminated.
    unsafe {
        CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
    }
}

#[cfg(not(windows))]
pub fn clear_token() {}

/// `s` as a double-quoted value of a curl config file (`-K`).
fn config_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `s` as one URL path segment or query value.
pub fn url_component(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// One HTTPS request to viper-mods.com: the status and at most `max` bytes of body. The token and
/// the JSON body go to curl through a config on stdin, so neither is ever on a command line.
fn request(method: &str, url: &str, token: Option<&str>, json: Option<&Value>, max: u64) -> Result<(u16, Vec<u8>), String> {
    let mut config = String::new();
    if let Some(t) = token {
        if !is_token(t) {
            return Err(tr!("native.account.signInRequired"));
        }
        config.push_str(&format!("header = {}\n", config_quote(&format!("Authorization: Bearer {t}"))));
    }
    if let Some(body) = json {
        config.push_str("header = \"Content-Type: application/json\"\n");
        config.push_str(&format!("data-binary = {}\n", config_quote(&body.to_string())));
    }
    let mut cmd = Command::new("curl");
    #[cfg(windows)]
    cmd.arg("--ssl-revoke-best-effort");
    cmd.args(["-sS", "--proto", "=https", "--tlsv1.2", "--connect-timeout", "15", "--max-time", "300"])
        .args(["--max-filesize", &max.to_string()])
        .args(["-X", method])
        .args(["-K", "-"])
        .args(["-w", "\n%{http_code}"]);
    cmd.arg("--").arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| tr!("native.devAccount.curlFailed", error = e))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(config.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(tr!("native.devAccount.unreachable", error = String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(split_status(&out.stdout))
}

/// Splits curl's output (body, then `\n<status>` from `-w`) into the status and the body.
fn split_status(out: &[u8]) -> (u16, Vec<u8>) {
    match out.iter().rposition(|&b| b == b'\n') {
        Some(i) => {
            let status = std::str::from_utf8(&out[i + 1..]).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            (status, out[..i].to_vec())
        }
        None => (0, out.to_vec()),
    }
}

/// The server's human-readable `message` (else its `error` code) from a JSON error body.
fn server_message(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    v.get("message")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| v.get("error").and_then(Value::as_str))
        .map(str::to_string)
}

fn json_reply(status: u16, body: &[u8]) -> Result<Value, String> {
    if (200..300).contains(&status) {
        serde_json::from_slice(body).map_err(|_| tr!("native.devAccount.unexpectedReply", status = status))
    } else {
        Err(server_message(body).unwrap_or_else(|| tr!("native.devAccount.unexpectedReply", status = status)))
    }
}

/// The account and token of a sign-in or sign-up reply.
fn session(v: Value) -> Result<(Account, String), String> {
    let token = v.get("token").and_then(Value::as_str).filter(|t| is_token(t)).map(str::to_string);
    let account = v.get("account").cloned().and_then(|a| serde_json::from_value::<Account>(a).ok());
    match (account, token) {
        (Some(a), Some(t)) => Ok((a, t)),
        _ => Err(tr!("native.account.badReply")),
    }
}

/// Signs in. Returns the account and its new session token.
pub fn sign_in(username: &str, password: &str) -> Result<(Account, String), String> {
    let body = serde_json::json!({ "username": username, "password": password, "client": "launcher" });
    let (status, reply) = request("POST", &format!("{SITE}/api/account/login"), None, Some(&body), 1 << 20)?;
    session(json_reply(status, &reply)?)
}

/// Creates an account (and signs in). Returns the account and its session token.
pub fn sign_up(username: &str, password: &str, repeat_password: &str) -> Result<(Account, String), String> {
    let body = serde_json::json!({
        "username": username, "password": password, "repeatPassword": repeat_password, "client": "launcher",
    });
    let (status, reply) = request("POST", &format!("{SITE}/api/account/signup"), None, Some(&body), 1 << 20)?;
    session(json_reply(status, &reply)?)
}

/// The account behind `token`; `None` when the session expired or was revoked.
pub fn me(token: &str) -> Result<Option<Account>, String> {
    let (status, reply) = request("GET", &format!("{SITE}/api/account/me"), Some(token), None, 1 << 20)?;
    if status == 401 {
        return Ok(None);
    }
    let v = json_reply(status, &reply)?;
    if v.get("authenticated").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    v.get("account")
        .cloned()
        .and_then(|a| serde_json::from_value(a).ok())
        .map(Some)
        .ok_or_else(|| tr!("native.account.badReply"))
}

/// Ends the session on the server (best effort: the caller drops the token either way).
pub fn sign_out(token: &str) {
    let _ = request("POST", &format!("{SITE}/api/account/logout"), Some(token), None, 1 << 16);
}

/// The paid mods (public).
pub fn fetch_catalog() -> Result<Vec<PaidMod>, String> {
    #[derive(Deserialize)]
    struct Catalog {
        #[serde(default)]
        mods: Vec<PaidMod>,
    }
    let (status, reply) = request("GET", &format!("{SITE}/api/purchases/catalog"), None, None, 4 << 20)?;
    let v = json_reply(status, &reply)?;
    let c: Catalog = serde_json::from_value(v).map_err(|_| tr!("native.account.badReply"))?;
    let mods: Vec<PaidMod> = c.mods.into_iter().filter(|m| !m.id.trim().is_empty()).collect();
    set_catalog(&mods);
    Ok(mods)
}

/// The ids of the mods the account owns; `None` when the session is no longer valid.
pub fn fetch_owned(token: &str) -> Result<Option<Vec<String>>, String> {
    #[derive(Deserialize)]
    struct Mine {
        #[serde(default)]
        owned: Vec<String>,
    }
    let (status, reply) = request("GET", &format!("{SITE}/api/purchases/mine"), Some(token), None, 4 << 20)?;
    if status == 401 {
        return Ok(None);
    }
    let v = json_reply(status, &reply)?;
    let m: Mine = serde_json::from_value(v).map_err(|_| tr!("native.account.badReply"))?;
    Ok(Some(m.owned))
}

/// The last purchase catalog read this session (`None`: not read yet).
static CATALOG: Mutex<Option<Vec<PaidMod>>> = Mutex::new(None);

fn set_catalog(mods: &[PaidMod]) {
    *CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(mods.to_vec());
}

/// `id`'s entry in `catalog`, when that store mod costs money.
pub fn find_paid<'a>(catalog: &'a [PaidMod], id: &str) -> Option<&'a PaidMod> {
    catalog.iter().find(|m| m.id == id)
}

/// Whether store mod `id` is paid. Reads the purchase catalog first when this session has not.
/// When it can't be read, it is not tried again for a minute (offline, every install would wait).
pub fn is_paid(id: &str) -> bool {
    static FAILED: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let cached = CATALOG.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let catalog = match cached {
        Some(c) => c,
        None => {
            let mut failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
            if failed.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(60)) {
                return false;
            }
            match fetch_catalog() {
                Ok(c) => c,
                Err(e) => {
                    *failed = Some(std::time::Instant::now());
                    eprintln!("VIper: could not read the paid mods list: {e}");
                    return false;
                }
            }
        }
    };
    find_paid(&catalog, id).is_some()
}

/// Where to buy: `purchase_url` with `viper_user=<username>` added, so the store knows whose
/// account gets the mod.
pub fn purchase_link(purchase_url: &str, username: &str) -> String {
    let (base, fragment) = match purchase_url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (purchase_url, None),
    };
    let sep = if !base.contains('?') {
        "?"
    } else if base.ends_with('?') || base.ends_with('&') {
        ""
    } else {
        "&"
    };
    let mut out = format!("{base}{sep}viper_user={}", url_component(username));
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// Whether `url` may be opened in the browser: plain https, nothing a shell could read as more.
pub fn openable(url: &str) -> bool {
    url.starts_with("https://") && !url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"' || c == '\'')
}

/// The player's message for a failed paid download (HTTP `status`, JSON error `body`).
pub fn download_error(status: u16, body: &[u8]) -> String {
    let code = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    match (status, code.as_str()) {
        (401, _) | (_, "sign_in_required") => tr!("native.account.signInRequired"),
        (403, _) | (_, "not_owned") => tr!("native.account.notOwned"),
        (404, _) | (_, "not_found") => tr!("native.account.fileNotFound"),
        _ => server_message(body).unwrap_or_else(|| tr!("native.devAccount.unexpectedReply", status = status)),
    }
}

/// Active targeted mod builds sent to this account; `None` when the session is no longer valid.
pub fn fetch_player_drops(token: &str) -> Result<Option<Vec<PlayerDrop>>, String> {
    #[derive(Deserialize)]
    struct Reply {
        #[serde(default)]
        drops: Vec<PlayerDrop>,
    }
    let (status, reply) = request("GET", &format!("{SITE}/api/player-drops/mine"), Some(token), None, 4 << 20)?;
    if status == 401 {
        return Ok(None);
    }
    let v = json_reply(status, &reply)?;
    let mut r: Reply = serde_json::from_value(v).map_err(|_| tr!("native.account.badReply"))?;
    for d in &mut r.drops {
        if d.has_thumbnail {
            if let Ok(Some(data_url)) = download_player_drop_thumbnail_with(token, &d.id) {
                d.thumbnail_data_url = Some(data_url);
            }
        }
    }
    Ok(Some(r.drops))
}

/// Downloads a private pre-release thumbnail with the authenticated session and encodes it as a data URI.
fn download_player_drop_thumbnail_with(token: &str, drop_id: &str) -> Result<Option<String>, String> {
    let url = format!("{SITE}/api/player-drops/{}/thumbnail", url_component(drop_id));
    let (status, body) = request("GET", &url, Some(token), None, 2 << 20)?;
    if status != 200 || body.is_empty() {
        return Ok(None);
    }
    let mime = if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if body.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if body.len() >= 12 && &body[..4] == b"RIFF" && &body[8..12] == b"WEBP" {
        "image/webp"
    } else {
        return Ok(None);
    };
    Ok(Some(format!("data:{mime};base64,{}", encode_base64(&body))))
}

fn encode_base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Downloads a targeted player drop DLL with the saved session and checks exact size + SHA-256.
pub fn download_player_drop(drop_id: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    let token = load_token().ok_or_else(|| tr!("native.account.signInRequired"))?;
    if size == 0 || size > MAX_MOD || sha256.is_empty() {
        return Err(tr!("native.store.missingDownload", id = drop_id));
    }
    let url = format!("{SITE}/api/player-drops/{}/file", url_component(drop_id));
    let (status, body) = request("GET", &url, Some(&token), None, size)?;
    if status != 200 {
        return Err(download_error(status, &body));
    }
    if body.len() as u64 != size || !viper_patch::signed::sha256_hex(&body).eq_ignore_ascii_case(sha256) {
        return Err(tr!("native.account.fileMismatch", id = drop_id));
    }
    Ok(body)
}

/// Builds the authenticated download URL for a companion asset on a targeted player drop,
/// percent-encoding each path segment cleanly.
pub fn player_drop_asset_url(drop_id: &str, rel_path: &str) -> Result<String, String> {
    if !is_safe_asset_rel_path(rel_path) {
        return Err(format!("Refusing unsafe companion asset path: {rel_path}"));
    }
    let encoded_rel: String = rel_path
        .split('/')
        .map(url_component)
        .collect::<Vec<_>>()
        .join("/");
    Ok(format!("{SITE}/api/player-drops/{}/asset/{encoded_rel}", url_component(drop_id)))
}

/// Downloads a companion asset for a targeted player drop with the saved session and checks
/// exact byte length + lowercase SHA-256.
pub fn download_player_drop_asset(
    drop_id: &str,
    rel_path: &str,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<Vec<u8>, String> {
    let token = load_token().ok_or_else(|| tr!("native.account.signInRequired"))?;
    let url = player_drop_asset_url(drop_id, rel_path)?;
    if expected_size == 0 || expected_size > MAX_MOD || expected_sha256.is_empty() {
        return Err(tr!("native.store.missingDownload", id = format!("{drop_id}/{rel_path}")));
    }
    let (status, body) = request("GET", &url, Some(&token), None, expected_size)?;
    if status != 200 {
        return Err(download_error(status, &body));
    }
    if body.len() as u64 != expected_size || !viper_patch::signed::sha256_hex(&body).eq_ignore_ascii_case(expected_sha256) {
        return Err(tr!("native.account.fileMismatch", id = format!("{drop_id}/{rel_path}")));
    }
    Ok(body)
}

/// Validates every companion asset in `assets` up front, then downloads (via `fetch`), verifies
/// exact byte length + SHA-256, and atomically writes each file under `mods_dir/<asset.path>`.
/// Files already on disk with the exact expected size and SHA-256 are skipped without re-downloading.
pub fn install_player_drop_assets_with<F>(
    mods_dir: &std::path::Path,
    assets: &[PlayerDropAsset],
    mut fetch: F,
) -> Result<Vec<String>, String>
where
    F: FnMut(&PlayerDropAsset) -> Result<Vec<u8>, String>,
{
    let mut seen = std::collections::HashSet::with_capacity(assets.len());
    let mut targets = Vec::with_capacity(assets.len());
    for a in assets {
        if !is_safe_asset_rel_path(&a.path) {
            return Err(format!("Refusing unsafe companion asset path: {}", a.path));
        }
        if a.size == 0 || a.size > MAX_MOD || a.sha256.is_empty() {
            return Err(format!("Invalid companion asset metadata for {}", a.path));
        }
        let lower = a.path.to_ascii_lowercase();
        if !seen.insert(lower) {
            return Err(format!("Duplicate companion asset path: {}", a.path));
        }
        let mut dest = mods_dir.to_path_buf();
        for seg in a.path.split('/') {
            dest.push(seg);
        }
        targets.push((a, dest));
    }

    let mut installed = Vec::with_capacity(targets.len());
    for (a, dest) in targets {
        let already_valid = std::fs::metadata(&dest)
            .ok()
            .filter(|m| m.is_file() && m.len() == a.size)
            .and_then(|_| std::fs::read(&dest).ok())
            .is_some_and(|existing| viper_patch::signed::sha256_hex(&existing).eq_ignore_ascii_case(&a.sha256));
        if !already_valid {
            let bytes = fetch(a)?;
            if bytes.len() as u64 != a.size || !viper_patch::signed::sha256_hex(&bytes).eq_ignore_ascii_case(&a.sha256) {
                return Err(tr!("native.account.fileMismatch", id = a.path));
            }
            viper_patch::fetch::write_atomic(&dest, &bytes)?;
        }
        installed.push(a.path.clone());
    }
    Ok(installed)
}

/// Downloads an optional custom `.ui.html` attached to a targeted player drop.
pub fn download_player_drop_ui(drop_id: &str) -> Result<Vec<u8>, String> {
    let token = load_token().ok_or_else(|| tr!("native.account.signInRequired"))?;
    let url = format!("{SITE}/api/player-drops/{}/ui", url_component(drop_id));
    let (status, body) = request("GET", &url, Some(&token), None, 4 << 20)?;
    if status != 200 {
        return Err(download_error(status, &body));
    }
    Ok(body)
}

/// Dismisses a targeted player drop from the player's launcher banner.
pub fn dismiss_player_drop(token: &str, drop_id: &str) -> Result<(), String> {
    let url = format!("{SITE}/api/player-drops/{}/dismiss", url_component(drop_id));
    let (status, reply) = request("POST", &url, Some(token), None, 1 << 16)?;
    let _ = json_reply(status, &reply)?;
    Ok(())
}

/// Downloads paid mod `id` at `version` with the saved session, and checks it is `size` bytes with
/// SHA-256 `sha256` (as the store catalog says). Never from a mirror.
pub fn download_mod(id: &str, version: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    let token = load_token().ok_or_else(|| tr!("native.account.signInRequired"))?;
    if size == 0 || size > MAX_MOD || sha256.is_empty() {
        return Err(tr!("native.store.missingDownload", id = id));
    }
    let url = format!("{SITE}/api/mods/{}/file?v={}", url_component(id), url_component(version));
    let (status, body) = request("GET", &url, Some(&token), None, size)?;
    if status != 200 {
        return Err(download_error(status, &body));
    }
    if body.len() as u64 != size || !viper_patch::signed::sha256_hex(&body).eq_ignore_ascii_case(sha256) {
        return Err(tr!("native.account.fileMismatch", id = id));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purchase_links() {
        assert_eq!(purchase_link("https://shop.example/p/1", "ann"), "https://shop.example/p/1?viper_user=ann");
        assert_eq!(purchase_link("https://shop.example/p?x=1", "ann"), "https://shop.example/p?x=1&viper_user=ann");
        assert_eq!(purchase_link("https://shop.example/p?", "ann"), "https://shop.example/p?viper_user=ann");
        assert_eq!(purchase_link("https://shop.example/p#buy", "a b&c"), "https://shop.example/p?viper_user=a%20b%26c#buy");
    }

    #[test]
    fn paid_lookup() {
        let catalog: Vec<PaidMod> = serde_json::from_str::<Value>(
            r#"{"mods":[{"id":"pro-pack","priceLabel":"$4.99","purchaseUrl":"https://shop.example/p"},{"id":"free-ish"}]}"#,
        )
        .ok()
        .and_then(|v| serde_json::from_value(v["mods"].clone()).ok())
        .unwrap();
        assert_eq!(find_paid(&catalog, "pro-pack").map(|m| m.price_label.as_str()), Some("$4.99"));
        assert_eq!(find_paid(&catalog, "free-ish").map(|m| m.price_label.as_str()), Some(""));
        assert!(find_paid(&catalog, "other").is_none());
    }

    #[test]
    fn download_errors() {
        assert_eq!(download_error(401, br#"{"error":"sign_in_required"}"#), tr!("native.account.signInRequired"));
        assert_eq!(download_error(403, br#"{"error":"not_owned","purchaseUrl":"https://x"}"#), tr!("native.account.notOwned"));
        assert_eq!(download_error(404, b""), tr!("native.account.fileNotFound"));
        assert_eq!(download_error(500, br#"{"error":"boom","message":"Server is down"}"#), "Server is down");
        assert_ne!(tr!("native.account.notOwned"), "native.account.notOwned");
    }

    #[test]
    fn curl_output() {
        assert_eq!(split_status(b"{\"a\":1}\n200"), (200, b"{\"a\":1}".to_vec()));
        assert_eq!(split_status(b"MZ\n\x00\n\n403"), (403, b"MZ\n\x00\n".to_vec()));
        assert_eq!(split_status(b"oops"), (0, b"oops".to_vec()));
    }

    #[test]
    fn config_values() {
        assert_eq!(config_quote(r#"{"p":"a\"b\\c"}"#), r#""{\"p\":\"a\\\"b\\\\c\"}""#);
        assert!(is_token("abcDEF123_-.~xyz"));
        assert!(!is_token("short"));
        assert!(!is_token("has space in it"));
        assert!(!is_token("quote\"inside1"));
    }

    #[test]
    fn sessions() {
        let v = serde_json::json!({"ok": true, "account": {"id": "u1", "username": "ann", "createdAt": 1}, "token": "tok_0123456789"});
        let (a, t) = session(v).unwrap();
        assert_eq!((a.username.as_str(), t.as_str()), ("ann", "tok_0123456789"));
        assert!(session(serde_json::json!({"ok": true})).is_err());
        assert_eq!(json_reply(409, br#"{"error":"taken","message":"That username is taken."}"#), Err("That username is taken.".into()));
    }

    #[test]
    fn player_drop_parse() {
        // Legacy payload without `assets` still parses cleanly for backward compatibility.
        let d: PlayerDrop = serde_json::from_str(
            r#"{"id":"pd_abc12345","modId":"secret-mod","name":"Secret Pre-Release","description":"Early build","authorName":"VIper","prerelease":true,"file":"viper_secret_mod.dll","version":"0.1.0-pre.1","size":1024,"sha256":"deadbeef","notes":"Test fix","hasUi":true,"hasThumbnail":true,"createdAt":"2026-12-13T17:00:00Z","expiresAt":"2026-12-20T17:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(d.mod_id, "secret-mod");
        assert_eq!(d.version, "0.1.0-pre.1");
        assert!(d.prerelease);
        assert!(d.has_ui);
        assert!(d.has_thumbnail);
        assert_eq!(d.description, "Early build");
        assert!(d.assets.is_empty());
        assert_eq!(encode_base64(b"hello"), "aGVsbG8=");
        assert_eq!(encode_base64(b"hi"), "aGk=");
        assert_eq!(encode_base64(b"a"), "YQ==");

        // Payload with companion `assets[]` deserializes paths, sizes, and hashes cleanly.
        let with_assets: PlayerDrop = serde_json::from_str(
            r#"{"id":"pd_mp123456","modId":"multiplayer","file":"viper_multiplayer.dll","version":"0.5.0","size":2048,"sha256":"abcd","assets":[{"path":"multiplayer/mp-link.exe","size":4096,"sha256":"1111"},{"path":"mp-ui/ui/index.html","size":512,"sha256":"2222"}]}"#,
        )
        .unwrap();
        assert_eq!(with_assets.assets.len(), 2);
        assert_eq!(with_assets.assets[0].path, "multiplayer/mp-link.exe");
        assert_eq!(with_assets.assets[0].size, 4096);
        assert_eq!(with_assets.assets[0].sha256, "1111");
        assert_eq!(with_assets.assets[1].path, "mp-ui/ui/index.html");
    }

    #[test]
    fn player_drop_asset_paths_and_urls() {
        assert!(is_safe_asset_rel_path("multiplayer/mp-link.exe"));
        assert!(is_safe_asset_rel_path("multiplayer/mp-server.exe"));
        assert!(is_safe_asset_rel_path("mp-ui/mp-ui.exe"));
        assert!(is_safe_asset_rel_path("mp-ui/WebView2Loader.dll"));
        assert!(is_safe_asset_rel_path("mp-ui/ui/index.html"));

        for bad in [
            "",
            "/leading/slash.exe",
            "trailing/slash/",
            "../escape.exe",
            "multiplayer/../escape.exe",
            "./dot.exe",
            "multiplayer/./dot.exe",
            "multiplayer//double.exe",
            "multiplayer\\backslash.exe",
            "C:/drive.exe",
            "has space.exe",
            "ctrl\x07.exe",
            &"a".repeat(201),
        ] {
            assert!(!is_safe_asset_rel_path(bad), "expected unsafe asset path to be rejected: {bad:?}");
            assert!(player_drop_asset_url("pd_abc12345", bad).is_err());
        }

        assert_eq!(
            player_drop_asset_url("pd_abc12345", "mp-ui/ui/index.html").unwrap(),
            "https://viper-mods.com/api/player-drops/pd_abc12345/asset/mp-ui/ui/index.html"
        );
    }

    #[test]
    fn player_drop_asset_placement_and_verification() {
        let dir = std::env::temp_dir().join(format!("viper-pda-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let files: Vec<(&str, &[u8])> = vec![
            ("multiplayer/mp-link.exe", b"fake-mp-link-exe"),
            ("multiplayer/mp-server.exe", b"fake-mp-server-exe"),
            ("mp-ui/mp-ui.exe", b"fake-mp-ui-exe"),
            ("mp-ui/WebView2Loader.dll", b"fake-webview2-loader"),
            ("mp-ui/ui/index.html", b"<!doctype html><html>mp-ui</html>"),
        ];
        let assets: Vec<PlayerDropAsset> = files
            .iter()
            .map(|(p, bytes)| PlayerDropAsset {
                path: (*p).to_string(),
                size: bytes.len() as u64,
                sha256: viper_patch::signed::sha256_hex(bytes),
            })
            .collect();

        // First install downloads and places all nested files atomically.
        let mut fetched = 0usize;
        let placed = install_player_drop_assets_with(&dir, &assets, |a| {
            fetched += 1;
            let bytes = files.iter().find(|(p, _)| *p == a.path).unwrap().1;
            Ok(bytes.to_vec())
        })
        .unwrap();
        assert_eq!(fetched, 5);
        assert_eq!(placed.len(), 5);
        for (rel, expected) in &files {
            assert_eq!(std::fs::read(dir.join(rel)).unwrap(), *expected);
        }

        // Second install skips already-verified files without re-downloading.
        let mut fetched_again = 0usize;
        install_player_drop_assets_with(&dir, &assets, |_| {
            fetched_again += 1;
            Ok(Vec::new())
        })
        .unwrap();
        assert_eq!(fetched_again, 0);

        // Unsafe path aborts up front before calling fetch or touching disk.
        let bad_assets = vec![
            assets[0].clone(),
            PlayerDropAsset {
                path: "../outside.exe".into(),
                size: 4,
                sha256: viper_patch::signed::sha256_hex(b"evil"),
            },
        ];
        let mut called = false;
        assert!(install_player_drop_assets_with(&dir, &bad_assets, |_| {
            called = true;
            Ok(b"evil".to_vec())
        })
        .is_err());
        assert!(!called, "unsafe asset list must fail validation before fetching");

        // SHA-256 mismatch is rejected before writing.
        let mismatch = vec![PlayerDropAsset {
            path: "mp-ui/tampered.bin".into(),
            size: 4,
            sha256: viper_patch::signed::sha256_hex(b"good"),
        }];
        assert!(install_player_drop_assets_with(&dir, &mismatch, |_| Ok(b"evil".to_vec())).is_err());
        assert!(!dir.join("mp-ui/tampered.bin").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn openable_urls() {
        assert!(openable("https://shop.example/p?x=1&viper_user=ann"));
        assert!(!openable("http://shop.example/p"));
        assert!(!openable("https://a b"));
        assert!(!openable("file:///c:/x"));
    }
}
