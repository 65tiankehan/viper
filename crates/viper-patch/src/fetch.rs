//! Downloads, through the `curl` that ships with Windows 10 and later (and with macOS and most
//! Linux systems), over https or plain http. Nothing downloaded is trusted for how it arrived:
//! signed documents are checked against the release keys and files against the SHA-256 the signed
//! document gives, so the transport only has to deliver bytes. https (what VIper's own addresses
//! use) adds privacy and makes withholding new documents harder; the documents' expiry covers that
//! on plain http.

use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::signed::sha256_hex;

/// Abandons a group of downloads: [`Abort::abort`] kills every `curl` of the group still running
/// (its download then fails at once) and makes new ones fail without starting.
#[derive(Default)]
pub struct Abort {
    aborted: AtomicBool,
    running: Mutex<Vec<Arc<Mutex<Child>>>>,
}

impl Abort {
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
        let running = std::mem::take(&mut *self.running.lock().unwrap_or_else(|e| e.into_inner()));
        for c in running {
            let _ = c.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    fn register(&self, child: &Arc<Mutex<Child>>) {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).push(child.clone());
        // Aborted while it was starting: `abort` may have missed it.
        if self.is_aborted() {
            let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
    }
}

/// Where big downloads report how far they got: `Some((received, total))` while one runs (`total`
/// when the size is known up front), `None` once it ended. Set once by the launcher.
pub type ProgressSink = dyn Fn(Option<(u64, Option<u64>)>) + Send + Sync;

static PROGRESS: Mutex<Option<Arc<ProgressSink>>> = Mutex::new(None);

/// Downloads under this size don't report progress (manifests, small mods).
const PROGRESS_MIN: u64 = 1 << 20;

/// Sends the progress of every download larger than 1 MiB to `sink` (`None` stops it).
pub fn set_progress_sink(sink: Option<Arc<ProgressSink>>) {
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = sink;
}

/// The big download in progress, whoever listens: (bytes so far, size or 0 when unknown).
static CURRENT: Mutex<Option<(u64, u64)>> = Mutex::new(None);

/// How far the big download in progress got (bytes so far, size or 0 when unknown); `None` when
/// none runs. The install funnel reports it when the launcher is closed during a download.
pub fn progress() -> Option<(u64, u64)> {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner())
}

fn progress_sink() -> Option<Arc<ProgressSink>> {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What a download error says when it was abandoned through an [`Abort`].
const ABANDONED: &str = "abandoned: too slow";

/// Downloads `url` (http or https) into memory, refusing more than `max` bytes. The limit holds
/// while the data arrives (a server that never stops sending can't fill memory or disk), and a
/// transfer that stalls (under 1 KiB/s for 30 s) is abandoned.
pub fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    curl_to_memory(url, &[], max, None, None)
}

/// [`get`] for a small file that must arrive within `limit` (no retries), and that `abort` can
/// abandon sooner.
pub fn get_within(url: &str, max: u64, limit: Duration, abort: &Abort) -> Result<Vec<u8>, String> {
    let secs = seconds(limit);
    curl_to_memory(url, &["--connect-timeout", &secs, "--max-time", &secs, "--retry", "0"], max, Some(abort), None)
}

/// `d` as curl takes a time: seconds, with a decimal part.
fn seconds(d: Duration) -> String {
    format!("{:.1}", d.as_secs_f64().max(0.1))
}

/// Downloads a signed document at `url` and its `.sig` file next to it.
pub fn get_signed(url: &str, max_doc: u64, max_sig: u64) -> Result<(Vec<u8>, Vec<u8>), String> {
    let doc = get(url, max_doc)?;
    let sig = get(&format!("{url}.sig"), max_sig)?;
    Ok((doc, sig))
}

/// Runs curl for `url`. Options in `extra` come after the defaults, so they override them (curl takes
/// the last of a repeated option).
/// `expected` is the file's size when it is known (a signed file): progress then shows a total.
fn curl_to_memory(url: &str, extra: &[&str], max: u64, abort: Option<&Abort>, expected: Option<u64>) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::process::Stdio;
    if !is_web_url(url) {
        return Err(format!("{url}: only http and https URLs are fetched"));
    }
    if abort.is_some_and(Abort::is_aborted) {
        return Err(format!("{url}: {ABANDONED}"));
    }
    let mut cmd = Command::new(curl());
    cmd.args(["--fail", "--silent", "--show-error", "--location", "--max-redirs", "5"])
        .args(["--proto", "=http,https", "--proto-redir", "=http,https", "--tlsv1.2"]);
    // Windows Schannel fails with CRYPT_E_NO_REVOCATION_CHECK (0x80092012) when an ISP/firewall/AV
    // blocks OCSP/CRL checks; best-effort still verifies the full cert chain & hostname.
    #[cfg(windows)]
    cmd.arg("--ssl-revoke-best-effort");
    let mut child = cmd
        .args(["--connect-timeout", "15", "--max-time", "900", "--retry", "2"])
        .args(["--speed-limit", "1024", "--speed-time", "30"])
        .args(["--max-filesize", &max.to_string()])
        .args(extra)
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_window()
        .spawn()
        .map_err(|e| format!("cannot run curl ({e}); it comes with Windows 10 and later"))?;
    let (Some(mut stdout), stderr) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("curl: no output pipe".into());
    };
    let child = Arc::new(Mutex::new(child));
    if let Some(a) = abort {
        a.register(&child);
    }
    let lock = || child.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    let read = read_reporting(&mut (&mut stdout).take(max + 1), &mut out, expected);
    if out.len() as u64 > max {
        let _ = lock().kill();
        let _ = lock().wait();
        return Err(format!("{url}: larger than {max} bytes; refusing it"));
    }
    drop(stdout);
    let mut err = String::new();
    if let Some(mut e) = stderr {
        let _ = e.read_to_string(&mut err);
    }
    let status = lock().wait().map_err(|e| format!("curl: {e}"))?;
    if abort.is_some_and(Abort::is_aborted) && !status.success() {
        return Err(format!("{url}: {ABANDONED}"));
    }
    read.map_err(|e| format!("download of {url} failed: {e}"))?;
    if !status.success() {
        if err.contains("returned error: 404") {
            return Err(format!("{url}: {NOT_FOUND}"));
        }
        return Err(format!("download of {url} failed: {}", err.trim()));
    }
    Ok(out)
}

/// Reads `r` to its end into `out`, telling the progress sink how far it got (at most every
/// 200 ms, and only once more than [`PROGRESS_MIN`] arrived or `expected` says the file is that big).
fn read_reporting(r: &mut impl std::io::Read, out: &mut Vec<u8>, expected: Option<u64>) -> std::io::Result<usize> {
    let sink = progress_sink();
    let mut buf = vec![0u8; 256 * 1024];
    let mut last = std::time::Instant::now();
    let mut reported = false;
    let result = loop {
        match r.read(&mut buf) {
            Ok(0) => break Ok(out.len()),
            Ok(n) => {
                out.extend_from_slice(&buf[..n]);
                let got = out.len() as u64;
                let big = got > PROGRESS_MIN || expected.is_some_and(|e| e > PROGRESS_MIN);
                if big {
                    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some((got, expected.unwrap_or(0)));
                }
                if let Some(s) = &sink {
                    if big && (!reported || last.elapsed() >= Duration::from_millis(200)) {
                        s(Some((got, expected)));
                        reported = true;
                        last = std::time::Instant::now();
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => break Err(e),
        }
    };
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if reported {
        if let Some(s) = &sink {
            s(None);
        }
    }
    result
}

/// What a download error says when the server answered 404: the file isn't published.
const NOT_FOUND: &str = "not published (404)";

/// Whether `err`, from [`get`], means the server answered 404 (reachable, but no such file).
pub fn is_not_found(err: &str) -> bool {
    err.ends_with(NOT_FOUND)
}

/// Whether `url` is an http or https URL.
pub fn is_web_url(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.starts_with("https://") || u.starts_with("http://")
}

/// Downloads a file that must be exactly `size` bytes with SHA-256 `sha256`.
pub fn get_checked(url: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    get_checked_inner(url, size, sha256, None)
}

/// [`get_checked`] that can be abandoned early via `abort` (kills `curl` immediately).
pub fn get_checked_abort(url: &str, size: u64, sha256: &str, abort: &Abort) -> Result<Vec<u8>, String> {
    get_checked_inner(url, size, sha256, Some(abort))
}

fn get_checked_inner(url: &str, size: u64, sha256: &str, abort: Option<&Abort>) -> Result<Vec<u8>, String> {
    let data = curl_to_memory(url, &[], size, abort, Some(size))?;
    if data.len() as u64 != size || !sha256_hex(&data).eq_ignore_ascii_case(sha256) {
        return Err(format!(
            "{url}: the download is not the file that was signed (size or SHA-256 differs)"
        ));
    }
    Ok(data)
}

fn curl() -> std::ffi::OsString {
    // Windows' own copy, so a curl.exe dropped into the game folder is never the one that runs.
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let p = Path::new(&root).join("System32").join("curl.exe");
            if p.exists() {
                return p.into_os_string();
            }
        }
    }
    "curl".into()
}

/// Takes `member` out of the zip `archive` (already checked), which must be exactly `size` bytes
/// with SHA-256 `sha256`. Reads at most `size + 1` bytes of it, so a zip bomb can't fill memory.
pub fn zip_member(archive: &[u8], member: &str, size: u64, sha256: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|e| format!("the release zip: {e}"))?;
    let mut f = z.by_name(member).map_err(|e| format!("the release zip has no {member}: {e}"))?;
    let mut out = Vec::with_capacity(size.min(64 << 20) as usize);
    (&mut f)
        .take(size + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("the release zip's {member}: {e}"))?;
    if out.len() as u64 != size || !sha256_hex(&out).eq_ignore_ascii_case(sha256) {
        return Err(format!(
            "{member} in the release zip is not the file that was signed (size or SHA-256 differs)"
        ));
    }
    Ok(out)
}

/// Whether `err` is a permission-denied error (`ErrorKind::PermissionDenied`, or Windows error 5
/// `ERROR_ACCESS_DENIED`).
pub fn is_permission_denied(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::PermissionDenied
        || (cfg!(windows) && err.raw_os_error() == Some(5))
}

/// Formats a filesystem I/O error with an actionable hint when Windows blocks writing to a
/// protected directory such as `Program Files (x86)`.
pub fn format_io_error(action: &str, path: &Path, err: &std::io::Error) -> String {
    let base = format!("{action} {}: {err}", path.display());
    if is_permission_denied(err) {
        format!(
            "{base}. Windows blocked writing to this folder — right-click viper.exe and choose \"Run as administrator\", or move your GTA VI folder out of Program Files (x86) (for example to C:\\Games\\GTA VI)."
        )
    } else {
        base
    }
}

/// Writes `data` to `path` through a temporary file beside it, so a failure never leaves half a
/// file. Creates the parent folder.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format_io_error("cannot create", parent, &e))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".download");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, data).map_err(|e| format_io_error("cannot write", &tmp, &e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format_io_error("cannot replace", path, &e)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn big_downloads_report_progress_then_end() {
        let seen: Arc<Mutex<Vec<Option<(u64, Option<u64>)>>>> = Arc::default();
        let log = seen.clone();
        set_progress_sink(Some(Arc::new(move |p| log.lock().unwrap().push(p))));
        let data = vec![7u8; 3 << 20];
        let mut out = Vec::new();
        let n = read_reporting(&mut std::io::Cursor::new(&data), &mut out, Some(data.len() as u64)).unwrap();
        // A small file reports nothing.
        let mut small = Vec::new();
        read_reporting(&mut std::io::Cursor::new(&data[..1000]), &mut small, None).unwrap();
        set_progress_sink(None);
        assert_eq!((n, out.len()), (data.len(), data.len()));
        let seen = seen.lock().unwrap();
        assert!(seen.len() >= 2, "{seen:?}");
        assert_eq!(seen.first().unwrap().unwrap().1, Some(data.len() as u64));
        assert_eq!(*seen.last().unwrap(), None, "a finished download clears the bar");
        let got: Vec<u64> = seen.iter().flatten().map(|p| p.0).collect();
        assert!(got.windows(2).all(|w| w[0] <= w[1]));
    }

    use super::*;

    fn zip_of(name: &str, data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(data).unwrap();
        w.finish().unwrap().into_inner()
    }

    #[test]
    #[ignore = "needs the network"]
    fn a_missing_file_is_not_found() {
        let e = get(
            "https://gitlab.com/viper-mods-group/viper/-/releases/v0.0.0-none/downloads/update-v1.toml",
            1 << 20,
        )
        .unwrap_err();
        assert!(is_not_found(&e), "{e}");
        assert!(!is_not_found("download of x failed: Could not resolve host"));
    }

    /// A server that accepts connections and never answers.
    fn silent_server() -> (std::net::TcpListener, String) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/update-v1.toml", l.local_addr().unwrap());
        (l, url)
    }

    #[test]
    fn a_silent_server_is_given_up_on() {
        let (_l, url) = silent_server();
        let t = std::time::Instant::now();
        let e = get_within(&url, 1024, Duration::from_millis(500), &Abort::default()).unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(3), "{e} after {:?}", t.elapsed());
    }

    #[test]
    fn abort_kills_running_downloads() {
        let (_l, url) = silent_server();
        let abort = Abort::default();
        let t = std::time::Instant::now();
        std::thread::scope(|s| {
            let jobs: Vec<_> = (0..3).map(|_| s.spawn(|| get_within(&url, 1024, Duration::from_secs(60), &abort))).collect();
            std::thread::sleep(Duration::from_millis(300));
            abort.abort();
            for j in jobs {
                let e = j.join().unwrap().unwrap_err();
                assert!(e.ends_with(ABANDONED), "{e}");
            }
        });
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(get_within(&url, 1024, Duration::from_secs(60), &abort).unwrap_err().ends_with(ABANDONED), "none start after");
    }

    #[test]
    fn members_come_out_checked() {
        let z = zip_of("viper.exe", b"program bytes");
        let sha = sha256_hex(b"program bytes");
        assert_eq!(zip_member(&z, "viper.exe", 13, &sha).unwrap(), b"program bytes");
        assert!(zip_member(&z, "viper.exe", 13, &sha256_hex(b"other")).is_err(), "wrong hash");
        assert!(zip_member(&z, "viper.exe", 5, &sha).is_err(), "bigger than signed");
        assert!(zip_member(&z, "other.exe", 13, &sha).is_err(), "missing");
        assert!(zip_member(b"not a zip", "viper.exe", 13, &sha).is_err());
    }

    #[test]
    fn permission_denied_error_includes_actionable_hint() {
        let err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Access is denied.");
        assert!(is_permission_denied(&err));
        let msg = format_io_error(
            "cannot write",
            Path::new(r"C:\Program Files (x86)\GTA VI\mods\viper_kbm.dll.download"),
            &err,
        );
        assert!(msg.contains("cannot write"), "{msg}");
        assert!(msg.contains("Run as administrator"), "{msg}");
        assert!(msg.contains("Program Files (x86)"), "{msg}");

        let other = std::io::Error::new(std::io::ErrorKind::NotFound, "not found");
        assert!(!is_permission_denied(&other));
        let plain = format_io_error("cannot write", Path::new("foo.dll.download"), &other);
        assert!(!plain.contains("Run as administrator"), "{plain}");
    }
}

/// Starts a console program without a console window: VIper is a windowed program, and each `curl`
/// would otherwise flash one up on the player's screen.
trait NoWindow {
    fn no_window(&mut self) -> &mut Self;
}

impl NoWindow for Command {
    #[cfg(windows)]
    fn no_window(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        self.creation_flags(CREATE_NO_WINDOW)
    }
    #[cfg(not(windows))]
    fn no_window(&mut self) -> &mut Self {
        self
    }
}
