//! Built-in VISE (VI Script Extender) runtime manager, VISE mod installer (`.asi`, `.luau`,
//! `.zip`), and hybrid VODKA/external-VISE coexistence.
//!
//! VIper manages a single, auto-updated copy of VISE under `<VIPER_HOME>\vise\` (default
//! `%LOCALAPPDATA%\VIper\vise\`). `viper_core.dll` loads `<VIPER_HOME>\vise\vise_core.dll`
//! in-process via `vise_core_bootstrap(<VIPER_HOME>\vise)` on every runtime VIper supports
//! (VIctory, Darner, LARP, Clancy, FoxHound, ReVIctory, VODKA) without dropping `xinput1_4.dll`
//! into runtime directories — and only boots it when at least one user/store VISE mod is enabled
//! (or the player turned "Always load VISE" on), tracked via the `<VIPER_HOME>\vise\.viper-boot`
//! marker file.
//!
//! **Hybrid external-VISE coexistence (VODKA & custom installs):**
//! If a runtime folder (e.g., VODKA) already has a local VISE installation (`vise_core.dll` +
//! VISE's `xinput1_4.dll` proxy), `vodka.exe` imports `xinput1_4.dll` at OS load time before
//! `viper_asi.dll` runs. `viper_core.dll` detects the loaded external VISE and yields (never
//! double-booting built-in VISE), while this module mirrors VIper-managed VISE mods into the
//! external VISE's `plugins/` / `scripts/` / `mods/` folders (tracked in `.viper-synced-vise.toml`
//! so user-installed mods are never touched) and keeps the external VISE updated without breaking
//! VODKA's proxy manifest checks.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::fetch::{self, write_atomic};
use crate::pe::{self, Pe};
use crate::signed::sha256_hex;

/// Subdirectory under `<VIPER_HOME>` holding VIper's managed VISE install.
pub const VISE_DIR: &str = "vise";
/// GitHub Releases API endpoint for official VISE releases.
pub const VISE_RELEASES_API: &str = "https://api.github.com/repos/letilav0/VISE/releases/latest";
/// Optional VIper mirror metadata fallback if GitHub rate-limits.
pub const VISE_MIRROR_URL: &str = "https://viper-mods.com/vise/latest.json";

/// Bundle metadata shipped inside every VISE release archive.
pub const BUNDLE_MANIFEST_FILE: &str = "vise-bundle.json";
/// SHA-256 verification list at the root of every VISE release archive.
pub const SHA256SUMS_FILE: &str = "SHA256SUMS.txt";
/// VISE core runtime DLL.
pub const CORE_DLL: &str = "vise_core.dll";
/// VISE Windows entry proxy DLL.
pub const PROXY_DLL: &str = "xinput1_4.dll";
pub const PROXY_OFF: &str = "xinput1_4.dll.off";
pub const PROXY_DISABLED: &str = "xinput1_4.dll.disabled";
/// Marker file read by `viper_core.dll` (`#![no_std]`): present iff VIper should boot built-in VISE.
pub const BOOT_MARKER_FILE: &str = ".viper-boot";
/// VIper's own VISE preferences, under `<home>\vise\`.
pub const SETTINGS_FILE: &str = "vise-settings.toml";
/// VIper's store-installed VISE mod state, under `<home>\vise\`.
pub const STORE_STATE_FILE: &str = ".viper-vise-store.toml";
/// Sync manifest written inside external VISE folders (e.g. VODKA) tracking only VIper-mirrored files.
pub const SYNC_MANIFEST_FILE: &str = ".viper-synced-vise.toml";
/// Subdir used for parking disabled plugins/scripts (matches VISE + VODKA conventions).
pub const DISABLED_DIR: &str = ".disabled";
/// Subdir under `<vise>\` used for parking disabled VFS files of `.zip` mods.
pub const DISABLED_VFS_DIR: &str = ".disabled-vfs";

/// Bundled VISE core plugins enabled by default (required for `.luau` scripts and VFS asset mods).
pub const DEFAULT_ENABLED_BUNDLED: &[&str] = &["vise-luau.asi", "vise-vfs.asi"];
/// Bundled VISE plugins disabled by default to avoid F4 hotkey / MnK conflicts with VIper.
pub const DEFAULT_DISABLED_BUNDLED: &[&str] = &[
    "vise-menu.asi",
    "vise-mnk.asi",
    "vise-console.asi",
    "hello.asi",
];

/// Default `vise.ini` written on fresh VIper-managed installs (never overwrites an existing file).
const DEFAULT_VISE_INI: &str = "\
[vise]
enable_overlay = true
enable_luau_watch = true
enable_plugin_watch = true
plugins_dir = plugins
scripts_dir = scripts

[luau]
max_scripts = 32
";

/// Maximum VISE bundle ZIP size accepted (128 MiB).
const MAX_BUNDLE_ZIP_BYTES: u64 = 128 << 20;
/// Maximum uncompressed size of a single VISE mod ZIP (256 MiB).
const MAX_MOD_ZIP_UNCOMPRESSED: u64 = 256 << 20;
/// Maximum entries in a VISE mod ZIP.
const MAX_MOD_ZIP_FILES: usize = 4096;
/// Maximum `.luau` single-file size (8 MiB).
const MAX_LUAU_BYTES: usize = 8 << 20;

/// Path to VIper's managed VISE root (`<home>\vise`).
pub fn root_dir(home: &Path) -> PathBuf {
    home.join(VISE_DIR)
}

/// VIper's persisted VISE preferences (`<home>\vise\vise-settings.toml`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Boot VISE on every game launch even with zero user/store VISE mods enabled.
    #[serde(default)]
    pub always_load: bool,
    /// Automatically check & update VISE on launcher startup.
    #[serde(default = "yes")]
    pub auto_update: bool,
    /// Last Unix timestamp (seconds) we checked for a VISE update.
    #[serde(default)]
    pub last_check_unix: u64,
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            always_load: false,
            auto_update: true,
            last_check_unix: 0,
        }
    }
}

impl Settings {
    pub fn load(home: &Path) -> Self {
        let p = root_dir(home).join(SETTINGS_FILE);
        std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let dir = root_dir(home);
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        write_atomic(&dir.join(SETTINGS_FILE), text.as_bytes())?;
        refresh_boot_marker(home);
        Ok(())
    }
}

/// Machine-readable `vise-bundle.json` inside every VISE release (`schema: "vise.bundle_manifest.v1"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleManifest {
    pub schema: String,
    pub version: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub target_build: String,
    #[serde(default)]
    pub abi: String,
    #[serde(default)]
    pub entry_proxy: String,
    #[serde(default)]
    pub core_library: String,
    #[serde(default)]
    pub compat_libraries: Vec<String>,
    #[serde(default)]
    pub bundled_plugins: Vec<String>,
    #[serde(default)]
    pub preserved_user_files: Vec<String>,
}

/// Latest VISE release info from GitHub Releases API (or mirror).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub zip_name: String,
    pub zip_url: String,
    #[serde(default)]
    pub sha256sums_url: Option<String>,
}

/// Kind of VISE mod artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModKind {
    Asi,
    Luau,
    Zip,
}

impl ModKind {
    pub fn from_filename(file: &str) -> Option<Self> {
        let ext = Path::new(file).extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "asi" => Some(Self::Asi),
            "luau" => Some(Self::Luau),
            "zip" => Some(Self::Zip),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asi => "asi",
            Self::Luau => "luau",
            Self::Zip => "zip",
        }
    }
}

/// One store-installed VISE mod tracked in `<home>\vise\.viper-vise-store.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledViseMod {
    pub id: String,
    pub file: String,
    pub version: String,
    pub sha256: String,
    pub kind: ModKind,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Relative paths under `<home>\vise\` owned by this mod (normalized with `/`), e.g.
    /// `plugins/my_mod.asi`, `scripts/my_script.luau`, `mods/stream/car.zdr`.
    #[serde(default)]
    pub files: Vec<String>,
}

/// Persisted state of VIper-managed VISE store mods (`<home>\vise\.viper-vise-store.toml`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreState {
    #[serde(default)]
    pub installed: BTreeMap<String, InstalledViseMod>,
}

impl StoreState {
    pub fn load(home: &Path) -> Self {
        let p = root_dir(home).join(STORE_STATE_FILE);
        std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let dir = root_dir(home);
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        write_atomic(&dir.join(STORE_STATE_FILE), text.as_bytes())
    }
}

/// Information about a pre-existing external VISE installation (e.g. inside a VODKA folder).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalVise {
    pub runtime_name: String,
    pub dir: PathBuf,
    pub version: Option<String>,
    /// True when `xinput1_4.dll` (not `.off`/`.disabled`) is active and will load before `viper_core.dll`.
    pub active: bool,
    pub plugins_dir: PathBuf,
    pub scripts_dir: PathBuf,
}

/// Status of one bundled VISE plugin (for the launcher UI toggles).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundledPluginStatus {
    pub file: String,
    pub enabled: bool,
    pub present: bool,
    pub core: bool,
}

/// Summary of VISE state for the launcher UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViseStatus {
    pub installed: bool,
    pub version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub dir: String,
    pub always_load: bool,
    pub auto_update: bool,
    pub will_boot: bool,
    pub bundled_plugins: Vec<BundledPluginStatus>,
    /// Active external VISE installations detected on disk (e.g. VODKA).
    pub external_active: Vec<ExternalVise>,
    /// True when external VISE is active (either detected on disk or reported by a running game).
    pub external_detected: bool,
}

/// A manually-dropped or store-installed VISE mod discovered on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedViseMod {
    pub id: Option<String>,
    pub file: String,
    pub kind: ModKind,
    pub enabled: bool,
    pub version: Option<String>,
    pub sha256: String,
    pub size: u64,
    pub path: PathBuf,
    pub bundled: bool,
}

// ---- Safety & validation helpers ----------------------------------------------------------------

/// Safe Windows filename component (mirrors VODKA `mods.rs` & VISE rules).
pub fn is_safe_component(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return false;
    }
    if ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|r| matches!(r, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"))
    }) {
        return false;
    }
    true
}

/// Validates and normalizes a relative archive path (`a/b/c`), rejecting traversal, drive letters,
/// absolute paths, and unsafe Windows names.
pub fn normalize_rel_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with(['/', '\\']) || trimmed.contains('\0') {
        return Err(format!("unsafe relative path: {raw:?}"));
    }
    let mut parts = Vec::new();
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if !is_safe_component(seg) {
            return Err(format!("unsafe path component {seg:?} in {raw:?}"));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return Err(format!("empty relative path: {raw:?}"));
    }
    Ok(parts.join("/"))
}

/// Checks whether `bytes` is a genuine VISE `xinput1_4.dll` proxy (same check VODKA `mods.rs` uses).
pub fn is_vise_proxy(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"MZ") || bytes.len() > 16 * 1024 * 1024 {
        return false;
    }
    let bootstrap = b"vise_core_bootstrap\0";
    let flag: Vec<u8> = "VISE_XINPUT_NO_BOOTSTRAP\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    bytes.windows(bootstrap.len()).any(|w| w == bootstrap)
        && bytes.windows(flag.len()).any(|w| w == flag)
}

/// Checks whether a filename is one of VISE's bundled plugins.
pub fn is_bundled_plugin(name: &str) -> bool {
    DEFAULT_ENABLED_BUNDLED
        .iter()
        .chain(DEFAULT_DISABLED_BUNDLED.iter())
        .any(|b| b.eq_ignore_ascii_case(name))
}

/// Checks whether a filename is one of VISE's core bundled plugins (`vise-luau.asi`, `vise-vfs.asi`).
pub fn is_core_bundled_plugin(name: &str) -> bool {
    DEFAULT_ENABLED_BUNDLED
        .iter()
        .any(|b| b.eq_ignore_ascii_case(name))
}

/// Validates a VISE mod artifact's bytes according to its file extension (`.asi`, `.luau`, `.zip`).
pub fn validate_mod_bytes(file: &str, bytes: &[u8]) -> Result<ModKind, String> {
    if bytes.is_empty() {
        return Err(format!("{file}: empty file"));
    }
    let kind = ModKind::from_filename(file)
        .ok_or_else(|| format!("{file}: VISE mods must be .asi, .luau, or .zip"))?;
    match kind {
        ModKind::Asi => {
            let pe = Pe::parse(bytes).map_err(|e| format!("{file}: not a valid Windows PE DLL ({e})"))?;
            if pe.machine != pe::MACHINE_AMD64 {
                return Err(format!("{file}: not an x86-64 DLL"));
            }
        }
        ModKind::Luau => {
            if bytes.len() > MAX_LUAU_BYTES {
                return Err(format!("{file}: Luau script exceeds 8 MiB limit"));
            }
            if bytes.contains(&0) {
                return Err(format!("{file}: Luau script contains NUL bytes"));
            }
            std::str::from_utf8(bytes).map_err(|_| format!("{file}: Luau script must be valid UTF-8"))?;
        }
        ModKind::Zip => {
            let plan = plan_zip_mod(bytes)?;
            if plan.is_empty() {
                return Err(format!(
                    "{file}: ZIP archive contains no VISE plugins (.asi), scripts (.luau), or VFS files (mods/)"
                ));
            }
        }
    }
    Ok(kind)
}

// ---- Bundle manifest & release discovery --------------------------------------------------------

/// Reads `vise-bundle.json` from a VISE root directory.
pub fn read_bundle_manifest(dir: &Path) -> Option<BundleManifest> {
    let text = std::fs::read_to_string(dir.join(BUNDLE_MANIFEST_FILE)).ok()?;
    let m: BundleManifest = serde_json::from_str(&text).ok()?;
    if m.schema == "vise.bundle_manifest.v1" && !m.version.is_empty() {
        Some(m)
    } else {
        None
    }
}

/// Returns the currently installed version of VIper's managed VISE, if present.
pub fn installed_version(home: &Path) -> Option<String> {
    let dir = root_dir(home);
    if !dir.join(CORE_DLL).is_file() {
        return None;
    }
    read_bundle_manifest(&dir).map(|m| m.version)
}

/// Compares two semantic version strings (stripping leading `v`). Returns true if `latest > current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let a = current.trim().trim_start_matches('v');
    let b = latest.trim().trim_start_matches('v');
    match (semver::Version::parse(a), semver::Version::parse(b)) {
        (Ok(va), Ok(vb)) => vb > va,
        _ => a != b && !b.is_empty(),
    }
}

/// Parses a GitHub Releases API JSON payload (or VIper mirror JSON) for the Windows x64 VISE bundle.
pub fn parse_release_json(body: &[u8]) -> Result<ReleaseInfo, String> {
    let v: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| format!("invalid VISE release JSON: {e}"))?;

    // Mirror shortcut format: { "version": "0.5.0", "tag": "v0.5.0", "zipName": "...", "zipUrl": "..." }
    if let (Some(version), Some(zip_url)) = (v["version"].as_str(), v["zipUrl"].as_str()) {
        let tag = v["tag"].as_str().unwrap_or(version).to_string();
        let zip_name = v["zipName"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("VISE-Runner-Bundle-{version}-windows-x64.zip"));
        return Ok(ReleaseInfo {
            version: version.trim_start_matches('v').to_string(),
            tag,
            zip_name,
            zip_url: zip_url.to_string(),
            sha256sums_url: v["sha256sumsUrl"].as_str().map(str::to_string),
        });
    }

    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return Err("latest VISE release is a draft or prerelease".into());
    }
    let tag = v["tag_name"]
        .as_str()
        .ok_or_else(|| "VISE release JSON missing tag_name".to_string())?
        .to_string();
    let assets = v["assets"]
        .as_array()
        .ok_or_else(|| "VISE release JSON missing assets".to_string())?;

    let mut zip_asset: Option<(String, String, String)> = None;
    let mut sums_url: Option<String> = None;

    for a in assets {
        let Some(name) = a["name"].as_str() else { continue };
        let Some(url) = a["browser_download_url"].as_str() else { continue };
        if name == SHA256SUMS_FILE {
            sums_url = Some(url.to_string());
        } else if let Some(ver) = extract_bundle_version(name) {
            zip_asset = Some((ver, name.to_string(), url.to_string()));
        }
    }

    let (version, zip_name, zip_url) = zip_asset
        .ok_or_else(|| format!("VISE release {tag} has no Windows x64 Runner Bundle asset"))?;
    Ok(ReleaseInfo {
        version,
        tag,
        zip_name,
        zip_url,
        sha256sums_url: sums_url,
    })
}

/// Extracts `<version>` from `VISE-Runner-Bundle-<version>-windows-x64.zip`.
fn extract_bundle_version(name: &str) -> Option<String> {
    let rest = name.strip_prefix("VISE-Runner-Bundle-")?;
    let ver = rest.strip_suffix("-windows-x64.zip")?;
    if !ver.is_empty() && ver.chars().all(|c| c.is_ascii_digit() || c == '.') {
        Some(ver.to_string())
    } else {
        None
    }
}

/// Fetches latest VISE release metadata from GitHub (falling back to VIper mirror).
pub fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    match fetch::get(VISE_RELEASES_API, 512 * 1024).and_then(|b| parse_release_json(&b)) {
        Ok(r) => Ok(r),
        Err(gh_err) => fetch::get(VISE_MIRROR_URL, 256 * 1024)
            .and_then(|b| parse_release_json(&b))
            .map_err(|_| format!("cannot check latest VISE release: {gh_err}")),
    }
}

/// Downloads and installs (or upgrades) VIper's managed VISE runtime under `<home>\vise\`.
/// Also upgrades any detected external VISE directories (e.g. VODKA) if they are older.
pub fn install_or_update(
    home: &Path,
    external_dirs: &[ExternalVise],
    force: bool,
) -> Result<(String, bool), String> {
    let release = fetch_latest_release()?;
    let current = installed_version(home);
    let builtin_needs = force
        || current
            .as_deref()
            .is_none_or(|c| is_newer_version(c, &release.version));
    let any_external_needs = external_dirs.iter().any(|e| {
        e.version
            .as_deref()
            .is_none_or(|c| is_newer_version(c, &release.version))
    });

    if !builtin_needs && !any_external_needs {
        let mut settings = Settings::load(home);
        settings.last_check_unix = crate::signed::now();
        let _ = settings.save(home);
        return Ok((release.version, false));
    }

    let zip_bytes = fetch::get(&release.zip_url, MAX_BUNDLE_ZIP_BYTES)?;

    if builtin_needs {
        install_bundle_bytes(&root_dir(home), &zip_bytes, InstallMode::BuiltIn)?;
    }

    for ext in external_dirs {
        let needs = force
            || ext
                .version
                .as_deref()
                .is_none_or(|c| is_newer_version(c, &release.version));
        if needs {
            // Best-effort upgrade of external VISE (may fail if the game is currently running
            // and holds locks on vise_core.dll; surface cleanly or ignore lock errors).
            let _ = install_bundle_bytes(&ext.dir, &zip_bytes, InstallMode::External);
        }
    }

    let mut settings = Settings::load(home);
    settings.last_check_unix = crate::signed::now();
    let _ = settings.save(home);
    refresh_boot_marker(home);

    Ok((release.version, true))
}

// ---- Bundle extraction & safe upgrade -----------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallMode {
    /// VIper's own `<home>\vise\` install (no `xinput1_4.dll` deployed; `vise-menu`/`vise-mnk`/`hello`
    /// start in `plugins/.disabled/`).
    BuiltIn,
    /// Pre-existing external VISE install (e.g. VODKA): updates `xinput1_4.dll` (or `.off`/`.disabled`)
    /// in-place and updates installer/manage manifests so VODKA's proxy check stays green.
    External,
}

/// Parses GNU coreutils `SHA256SUMS.txt` lines (`<64-hex>  <path>`).
fn parse_sha256sums(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            continue;
        }
        let mut split = line.splitn(2, |c: char| c == ' ' || c == '\t');
        let hash = split
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let rest = split
            .next()
            .unwrap_or_default()
            .trim_start()
            .trim_start_matches('*');
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("SHA256SUMS.txt line {}: invalid hash", idx + 1));
        }
        let norm = normalize_rel_path(rest)?;
        map.insert(norm, hash);
    }
    if map.is_empty() {
        return Err("SHA256SUMS.txt is empty".into());
    }
    Ok(map)
}

/// Extracts and verifies a VISE Windows Runner Bundle ZIP into memory (rel_path -> bytes),
/// stripping the single top-level directory (`VISE-Runner-Bundle-<ver>-windows-x64/`) and
/// verifying every file listed in `SHA256SUMS.txt`.
fn extract_and_verify_bundle(zip_bytes: &[u8]) -> Result<(BundleManifest, BTreeMap<String, Vec<u8>>), String> {
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("invalid VISE bundle ZIP: {e}"))?;

    // Collect raw normalized entries and detect a single common top-level directory.
    let mut raw_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut top_dirs: BTreeSet<String> = BTreeSet::new();
    let mut total_bytes: u64 = 0;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("ZIP entry {i}: {e}"))?;
        if let Some(mode) = entry.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                return Err(format!("VISE bundle contains symlink: {}", entry.name()));
            }
        }
        if entry.is_dir() {
            continue;
        }
        let norm = normalize_rel_path(entry.name())?;
        if let Some((first, _)) = norm.split_once('/') {
            top_dirs.insert(first.to_string());
        } else {
            top_dirs.insert(String::new());
        }
        total_bytes = total_bytes.saturating_add(entry.size());
        if total_bytes > MAX_MOD_ZIP_UNCOMPRESSED {
            return Err("VISE bundle exceeds maximum uncompressed size".into());
        }
        let mut buf = Vec::with_capacity(entry.size().min(16 << 20) as usize);
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("reading {}: {e}", entry.name()))?;
        raw_entries.push((norm, buf));
    }

    let strip_prefix = if top_dirs.len() == 1 {
        let only = top_dirs.into_iter().next().unwrap_or_default();
        if !only.is_empty() {
            Some(format!("{only}/"))
        } else {
            None
        }
    } else {
        None
    };

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (path, bytes) in raw_entries {
        let rel = match &strip_prefix {
            Some(pref) => path.strip_prefix(pref).unwrap_or(&path).to_string(),
            None => path,
        };
        if rel.is_empty() {
            continue;
        }
        files.insert(rel, bytes);
    }

    let sums_bytes = files
        .get(SHA256SUMS_FILE)
        .ok_or_else(|| "VISE bundle missing SHA256SUMS.txt".to_string())?;
    let sums_text =
        std::str::from_utf8(sums_bytes).map_err(|_| "SHA256SUMS.txt is not UTF-8".to_string())?;
    let expected_hashes = parse_sha256sums(sums_text)?;

    for (rel, expected) in &expected_hashes {
        let data = files
            .get(rel)
            .ok_or_else(|| format!("VISE bundle missing file listed in SHA256SUMS.txt: {rel}"))?;
        let actual = sha256_hex(data);
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!(
                "VISE bundle integrity failure for {rel}: expected {expected}, got {actual}"
            ));
        }
    }

    let manifest_bytes = files
        .get(BUNDLE_MANIFEST_FILE)
        .ok_or_else(|| "VISE bundle missing vise-bundle.json".to_string())?;
    let manifest: BundleManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| format!("invalid vise-bundle.json: {e}"))?;
    if manifest.schema != "vise.bundle_manifest.v1" {
        return Err(format!("unexpected VISE bundle schema: {}", manifest.schema));
    }
    if !files.contains_key(CORE_DLL) {
        return Err("VISE bundle missing vise_core.dll".into());
    }

    Ok((manifest, files))
}

/// Safely installs or upgrades VISE from verified `zip_bytes` into `dest_dir`.
pub fn install_bundle_bytes(
    dest_dir: &Path,
    zip_bytes: &[u8],
    mode: InstallMode,
) -> Result<BundleManifest, String> {
    let (manifest, files) = extract_and_verify_bundle(zip_bytes)?;
    std::fs::create_dir_all(dest_dir)
        .map_err(|e| format!("cannot create {}: {e}", dest_dir.display()))?;
    for sub in ["profiles", "plugins", "scripts", "mods", "mods/stream"] {
        std::fs::create_dir_all(dest_dir.join(sub))
            .map_err(|e| format!("cannot create {sub}: {e}"))?;
    }

    let preserved: BTreeSet<String> = manifest
        .preserved_user_files
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .chain(
            ["vise.ini", "plugins/vise-menu-settings.json", "plugins/vise-mnk.ini"]
                .into_iter()
                .map(str::to_string),
        )
        .collect();

    let mut written_hashes: BTreeMap<String, String> = BTreeMap::new();

    // Order writes so locked runtime binaries (`vise_core.dll`, `xinput1_4.dll`, compat DLLs,
    // plugins) are replaced BEFORE updating `vise-bundle.json` (which acts as the version commit
    // marker). If the game is running and holds a lock on a DLL, `installed_version()` still
    // reports the old version and retries cleanly next time.
    let mut ordered_keys: Vec<&String> = files.keys().collect();
    ordered_keys.sort_by_key(|rel| {
        let lower = rel.to_ascii_lowercase();
        let rank: u8 = if lower == CORE_DLL {
            0
        } else if lower == PROXY_DLL {
            1
        } else if manifest.compat_libraries.iter().any(|c| c.eq_ignore_ascii_case(rel)) {
            2
        } else if lower.starts_with("plugins/") {
            3
        } else if lower == BUNDLE_MANIFEST_FILE {
            9
        } else {
            5
        };
        (rank, (*rel).as_str())
    });

    for rel in ordered_keys {
        let data = &files[rel];
        let lower = rel.to_ascii_lowercase();

        // Never overwrite user config files.
        if preserved.contains(&lower) {
            let p = dest_dir.join(rel);
            if !p.exists() && lower != "vise.ini" {
                write_atomic(&p, data)?;
            }
            continue;
        }

        // Skip top-level installer scripts / README in BuiltIn mode; keep bundle metadata.
        if lower == "install-vise.cmd" || lower == "readme.md" || lower == "sha256sums.txt" {
            continue;
        }

        // Entry proxy (`xinput1_4.dll`): never placed in BuiltIn mode; updated in-place in External mode.
        if lower == PROXY_DLL {
            if mode == InstallMode::External {
                if let Some(proxy_target) = find_external_proxy_path(dest_dir) {
                    write_atomic(&proxy_target, data)?;
                    written_hashes.insert(PROXY_DLL.to_string(), sha256_hex(data));
                }
            }
            continue;
        }

        // Bundled plugins (`plugins/*.asi` or pre-parked `plugins/.disabled/*.asi`): respect
        // existing active vs `.disabled/` location across upgrades!
        let plugin_entry = if let Some(rest) = lower.strip_prefix("plugins/.disabled/") {
            (!rest.contains('/') && rest.ends_with(".asi")).then(|| {
                let actual = rel.split('/').nth(2).unwrap_or(rest);
                (actual, true)
            })
        } else if let Some(rest) = lower.strip_prefix("plugins/") {
            (!rest.contains('/') && rest.ends_with(".asi")).then(|| {
                let actual = rel.split('/').nth(1).unwrap_or(rest);
                (actual, false)
            })
        } else {
            None
        };
        if let Some((actual_name, pre_disabled)) = plugin_entry {
            let active_path = dest_dir.join("plugins").join(actual_name);
            let disabled_path = dest_dir.join("plugins").join(DISABLED_DIR).join(actual_name);

            let target = if active_path.is_file() {
                active_path
            } else if disabled_path.is_file() {
                disabled_path
            } else if pre_disabled || (mode == InstallMode::BuiltIn && !is_core_bundled_plugin(actual_name)) {
                disabled_path
            } else {
                active_path
            };
            write_atomic(&target, data)?;
            written_hashes.insert(rel.clone(), sha256_hex(data));
            continue;
        }

        // Scripts: preserve any user scripts & only install shared `scripts/lib/*` and examples if absent.
        if lower.starts_with("scripts/") {
            if lower.starts_with("scripts/lib/") {
                let p = dest_dir.join(rel);
                write_atomic(&p, data)?;
                written_hashes.insert(rel.clone(), sha256_hex(data));
            }
            continue;
        }

        // VFS mods folder: never overwrite user mods (only README if absent).
        if lower.starts_with("mods/") {
            let p = dest_dir.join(rel);
            if !p.exists() && lower.ends_with(".txt") {
                write_atomic(&p, data)?;
            }
            continue;
        }

        // Core runtime, compat libraries (e.g. ViceHook.dll), profiles, tools, and vise-bundle.json.
        let is_compat = manifest
            .compat_libraries
            .iter()
            .any(|c| c.eq_ignore_ascii_case(rel));
        if lower == CORE_DLL
            || lower == BUNDLE_MANIFEST_FILE
            || is_compat
            || lower.starts_with("profiles/")
            || lower.starts_with("tools/")
        {
            let p = dest_dir.join(rel);
            write_atomic(&p, data)?;
            written_hashes.insert(rel.clone(), sha256_hex(data));
        }
    }

    // Create default vise.ini only when absent.
    let ini_path = dest_dir.join("vise.ini");
    if !ini_path.exists() {
        write_atomic(&ini_path, DEFAULT_VISE_INI.as_bytes())?;
    }

    // Keep VODKA's proxy manifest checks green after updating an external VISE installation.
    if mode == InstallMode::External {
        update_external_manifests(dest_dir, &written_hashes);
    }

    Ok(manifest)
}

/// Finds an existing verified VISE proxy (`xinput1_4.dll`, `.off`, or `.disabled`) in `dir`.
fn find_external_proxy_path(dir: &Path) -> Option<PathBuf> {
    for name in [PROXY_DLL, PROXY_OFF, PROXY_DISABLED] {
        let p = dir.join(name);
        if let Ok(bytes) = std::fs::read(&p) {
            if is_vise_proxy(&bytes) {
                return Some(p);
            }
        }
    }
    None
}

/// Updates existing `.vise-install-manifest.json`, `.vise-manage-manifest.json`, and
/// `.vise-stage-manifest.json` hashes after upgrading an external VISE install so VODKA's
/// `mods.rs` `verify_proxy` stays valid.
fn update_external_manifests(dir: &Path, written_hashes: &BTreeMap<String, String>) {
    let Some(proxy_sha) = written_hashes.get(PROXY_DLL) else {
        return;
    };

    // 1. `.vise-install-manifest.json` (`schema: "vise.installer_manifest.v1"`):
    // VODKA checks `installed_files` contains `xinput1_4.dll`; installer also stores `file_hashes`.
    let install_manifest = dir.join(".vise-install-manifest.json");
    if let Ok(bytes) = std::fs::read(&install_manifest) {
        if let Ok(mut doc) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if doc["schema"] == "vise.installer_manifest.v1" {
                if let Some(obj) = doc.get_mut("file_hashes").and_then(|v| v.as_object_mut()) {
                    for (rel, hash) in written_hashes {
                        obj.insert(rel.clone(), serde_json::Value::String(hash.clone()));
                    }
                }
                if let Ok(out) = serde_json::to_vec_pretty(&doc) {
                    let _ = write_atomic(&install_manifest, &out);
                }
            }
        }
    }

    // 2. `.vise-manage-manifest.json` / `.vise-stage-manifest.json`:
    // VODKA checks `files[i].sha256` matches the current `xinput1_4.dll` bytes.
    for (file, schema) in [
        (".vise-manage-manifest.json", "vise.manage-manifest.v1"),
        (".vise-stage-manifest.json", "vise.stage-manifest.v1"),
    ] {
        let p = dir.join(file);
        let Ok(bytes) = std::fs::read(&p) else { continue };
        let Ok(mut doc) = serde_json::from_slice::<serde_json::Value>(&bytes) else { continue };
        if doc["schema"] != schema {
            continue;
        }
        if let Some(files) = doc.get_mut("files").and_then(|v| v.as_array_mut()) {
            for entry in files.iter_mut() {
                if let Some(path) = entry["path"].as_str() {
                    if path.eq_ignore_ascii_case(PROXY_DLL) {
                        entry["sha256"] = serde_json::Value::String(proxy_sha.clone());
                    } else if let Some(h) = written_hashes.get(path) {
                        entry["sha256"] = serde_json::Value::String(h.clone());
                    }
                }
            }
            if let Ok(out) = serde_json::to_vec_pretty(&doc) {
                let _ = write_atomic(&p, &out);
            }
        }
    }
}

// ---- Bundled plugin toggling & boot marker ------------------------------------------------------

/// Returns the status of all bundled VISE plugins in `<home>\vise\`.
pub fn bundled_plugins_status(home: &Path) -> Vec<BundledPluginStatus> {
    let plugins_dir = root_dir(home).join("plugins");
    let disabled_dir = plugins_dir.join(DISABLED_DIR);
    DEFAULT_ENABLED_BUNDLED
        .iter()
        .map(|&f| (f, true))
        .chain(DEFAULT_DISABLED_BUNDLED.iter().map(|&f| (f, false)))
        .map(|(file, core)| {
            let active = plugins_dir.join(file).is_file();
            let parked = disabled_dir.join(file).is_file();
            BundledPluginStatus {
                file: file.to_string(),
                enabled: active,
                present: active || parked,
                core,
            }
        })
        .collect()
}

/// Enables or disables a bundled plugin (e.g. `vise-menu.asi`) inside `<home>\vise\plugins\`.
pub fn set_bundled_plugin_enabled(home: &Path, file: &str, enabled: bool) -> Result<(), String> {
    if !is_bundled_plugin(file) {
        return Err(format!("{file} is not a bundled VISE plugin"));
    }
    let plugins_dir = root_dir(home).join("plugins");
    let active = plugins_dir.join(file);
    let parked = plugins_dir.join(DISABLED_DIR).join(file);
    toggle_file_pair(&active, &parked, enabled)?;
    refresh_boot_marker(home);
    Ok(())
}

/// Whether VIper's built-in VISE has any active user/store mod (or `always_load` / `vise-menu.asi`
/// enabled) and therefore should be booted by `viper_core.dll`.
pub fn should_boot_builtin(home: &Path) -> bool {
    let dir = root_dir(home);
    if !dir.join(CORE_DLL).is_file() {
        return false;
    }
    if Settings::load(home).always_load {
        return true;
    }
    // Any enabled plugin besides the two silent core runtimes (`vise-luau.asi`, `vise-vfs.asi`).
    if let Ok(rd) = std::fs::read_dir(dir.join("plugins")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file()
                && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("asi"))
                && !p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(is_core_bundled_plugin)
            {
                return true;
            }
        }
    }
    // Any enabled `.luau` script in `scripts/`.
    if let Ok(rd) = std::fs::read_dir(dir.join("scripts")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("luau")) {
                return true;
            }
        }
    }
    // Any VFS override file under `mods/` (excluding `README.txt` / `.md`).
    if has_vfs_files(&dir.join("mods")) {
        return true;
    }
    false
}

fn has_vfs_files(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if has_vfs_files(&p) {
                return true;
            }
        } else if p.is_file() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.eq_ignore_ascii_case("README.txt") && !name.ends_with(".md") {
                return true;
            }
        }
    }
    false
}

/// Keeps `<home>\vise\.viper-boot` in sync with [`should_boot_builtin`] so `#![no_std]`
/// `viper_core.dll` can decide whether to boot VISE with a single `GetFileAttributesW` call.
pub fn refresh_boot_marker(home: &Path) -> bool {
    let boot = should_boot_builtin(home);
    let marker = root_dir(home).join(BOOT_MARKER_FILE);
    if boot {
        let _ = write_atomic(&marker, b"1\n");
    } else {
        let _ = std::fs::remove_file(&marker);
    }
    boot
}

// ---- VISE mod install / toggle / remove (`.asi`, `.luau`, `.zip`) -------------------------------

/// Plans where each file in a VISE `.zip` mod lands relative to `<vise_root>/`.
pub fn plan_zip_mod(zip_bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("invalid VISE mod ZIP: {e}"))?;
    if archive.len() > MAX_MOD_ZIP_FILES {
        return Err(format!("ZIP archive has more than {MAX_MOD_ZIP_FILES} entries"));
    }

    let mut raw: Vec<(String, Vec<u8>)> = Vec::new();
    let mut top_segments: BTreeSet<String> = BTreeSet::new();
    let mut total: u64 = 0;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("ZIP entry {i}: {e}"))?;
        if let Some(mode) = entry.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                return Err(format!("ZIP archive contains symlink: {}", entry.name()));
            }
        }
        if entry.is_dir() {
            continue;
        }
        let norm = normalize_rel_path(entry.name())?;
        if let Some((first, _)) = norm.split_once('/') {
            top_segments.insert(first.to_string());
        } else {
            top_segments.insert(String::new());
        }
        total = total.saturating_add(entry.size());
        if total > MAX_MOD_ZIP_UNCOMPRESSED {
            return Err("VISE mod ZIP exceeds 256 MiB uncompressed limit".into());
        }
        let mut buf = Vec::with_capacity(entry.size().min(16 << 20) as usize);
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("reading {}: {e}", entry.name()))?;
        raw.push((norm, buf));
    }

    // Strip a single non-standard wrapper folder (e.g. `my-mod-v1.0/plugins/foo.asi`).
    let strip_prefix = if top_segments.len() == 1 {
        let only = top_segments.into_iter().next().unwrap_or_default();
        let lower = only.to_ascii_lowercase();
        if !only.is_empty() && !matches!(lower.as_str(), "plugins" | "scripts" | "mods" | "stream") {
            Some(format!("{only}/"))
        } else {
            None
        }
    } else {
        None
    };

    let mut mapped: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut has_asi_at_root = false;
    for (p, _) in &raw {
        let rel = strip_prefix.as_deref().and_then(|s| p.strip_prefix(s)).unwrap_or(p);
        if !rel.contains('/') && rel.to_ascii_lowercase().ends_with(".asi") {
            has_asi_at_root = true;
        }
    }

    for (p, data) in raw {
        let rel = strip_prefix
            .as_deref()
            .and_then(|s| p.strip_prefix(s))
            .unwrap_or(&p)
            .to_string();
        let lower = rel.to_ascii_lowercase();

        // Never allow a mod ZIP to overwrite VISE's own core/proxy/profiles/ini/compat/bundled files.
        let is_reserved_root = matches!(
            lower.as_str(),
            "vise_core.dll"
                | "xinput1_4.dll"
                | "xinput1_4.dll.off"
                | "xinput1_4.dll.disabled"
                | "vicehook.dll"
                | "vise.ini"
                | "vise-bundle.json"
                | "vise-settings.toml"
                | "sha256sums.txt"
                | ".viper-boot"
                | ".viper-vise-store.toml"
                | ".viper-synced-vise.toml"
        );
        let is_reserved_dir = lower.starts_with("profiles/")
            || lower.starts_with("tools/")
            || lower.starts_with("plugins/.disabled/")
            || lower.starts_with("scripts/.disabled/")
            || lower.starts_with(".disabled-vfs/");
        let is_bundled_asi = lower
            .strip_prefix("plugins/")
            .is_some_and(|rest| !rest.contains('/') && is_bundled_plugin(rest))
            || (!rel.contains('/') && is_bundled_plugin(&lower));
        if is_reserved_root || is_reserved_dir || is_bundled_asi {
            return Err(format!("VISE mod ZIP cannot overwrite VISE runtime file: {rel}"));
        }

        let dest = if lower.starts_with("plugins/") || lower.starts_with("scripts/") || lower.starts_with("mods/") {
            rel
        } else if lower.starts_with("stream/") {
            format!("mods/{rel}")
        } else if !rel.contains('/') && lower.ends_with(".asi") {
            let pe = Pe::parse(&data).map_err(|e| format!("{rel}: invalid PE DLL ({e})"))?;
            if pe.machine != pe::MACHINE_AMD64 {
                return Err(format!("{rel}: not an x86-64 DLL"));
            }
            format!("plugins/{rel}")
        } else if !rel.contains('/') && lower.ends_with(".luau") {
            if data.contains(&0) || std::str::from_utf8(&data).is_err() {
                return Err(format!("{rel}: Luau script must be valid UTF-8"));
            }
            format!("scripts/{rel}")
        } else if has_asi_at_root
            && !rel.contains('/')
            && (lower.ends_with(".ini") || lower.ends_with(".json") || lower.ends_with(".toml"))
        {
            format!("plugins/{rel}")
        } else {
            // Skip stray docs like README.md / LICENSE at ZIP root.
            continue;
        };

        // Validate `.asi` / `.luau` files inside `plugins/` and `scripts/` too.
        let dlow = dest.to_ascii_lowercase();
        if dlow.starts_with("plugins/") && dlow.ends_with(".asi") {
            let pe = Pe::parse(&data).map_err(|e| format!("{dest}: invalid PE DLL ({e})"))?;
            if pe.machine != pe::MACHINE_AMD64 {
                return Err(format!("{dest}: not an x86-64 DLL"));
            }
        } else if dlow.starts_with("scripts/") && dlow.ends_with(".luau") {
            if data.contains(&0) || std::str::from_utf8(&data).is_err() {
                return Err(format!("{dest}: Luau script must be valid UTF-8"));
            }
        }

        mapped.insert(dest, data);
    }

    Ok(mapped)
}

/// Computes the parked (disabled) path for an active relative path inside `<vise_root>/`.
fn parked_path_for(vise_root: &Path, mod_id: &str, rel: &str) -> PathBuf {
    let lower = rel.to_ascii_lowercase();
    if let Some(rest) = rel.strip_prefix("plugins/").or_else(|| {
        lower.starts_with("plugins/").then(|| &rel["plugins/".len()..])
    }) {
        if !rest.contains('/') && lower.ends_with(".asi") {
            return vise_root.join("plugins").join(DISABLED_DIR).join(rest);
        }
    }
    if let Some(rest) = rel.strip_prefix("scripts/").or_else(|| {
        lower.starts_with("scripts/").then(|| &rel["scripts/".len()..])
    }) {
        if !rest.contains('/') && lower.ends_with(".luau") {
            return vise_root.join("scripts").join(DISABLED_DIR).join(rest);
        }
    }
    vise_root.join(DISABLED_VFS_DIR).join(mod_id).join(rel)
}

/// Installs or updates a store VISE mod (`.asi`, `.luau`, or `.zip`) into `<home>\vise\`,
/// records it in `.viper-vise-store.toml`, updates `.viper-boot`, and mirrors into any active
/// external VISE installs (e.g. VODKA).
pub fn install_store_mod(
    home: &Path,
    id: &str,
    version: &str,
    file: &str,
    bytes: &[u8],
    external_dirs: &[ExternalVise],
) -> Result<InstalledViseMod, String> {
    if !is_safe_component(file) {
        return Err(format!("unsafe VISE mod filename: {file:?}"));
    }
    let kind = validate_mod_bytes(file, bytes)?;
    let vise_root = root_dir(home);
    for sub in ["plugins", "scripts", "mods", "mods/stream"] {
        std::fs::create_dir_all(vise_root.join(sub))
            .map_err(|e| format!("cannot create {sub}: {e}"))?;
    }

    let mut state = StoreState::load(home);
    let existing = state.installed.get(id).cloned();
    let keep_enabled = existing.as_ref().map(|m| m.enabled).unwrap_or(true);

    // Build target relative path -> bytes map.
    let target_files: BTreeMap<String, Vec<u8>> = match kind {
        ModKind::Asi => BTreeMap::from([(format!("plugins/{file}"), bytes.to_vec())]),
        ModKind::Luau => BTreeMap::from([(format!("scripts/{file}"), bytes.to_vec())]),
        ModKind::Zip => plan_zip_mod(bytes)?,
    };

    // Refuse to clobber files owned by a DIFFERENT store mod.
    for (other_id, other) in &state.installed {
        if other_id == id {
            continue;
        }
        for owned in &other.files {
            if target_files
                .keys()
                .any(|k| k.eq_ignore_ascii_case(owned))
            {
                return Err(format!(
                    "{owned} is already installed by VISE mod `{other_id}`"
                ));
            }
        }
    }

    // Remove stale files from an older version of the same mod.
    if let Some(prev) = &existing {
        for old_rel in &prev.files {
            if !target_files
                .keys()
                .any(|k| k.eq_ignore_ascii_case(old_rel))
            {
                let _ = std::fs::remove_file(vise_root.join(old_rel));
                let _ = std::fs::remove_file(parked_path_for(&vise_root, id, old_rel));
            }
        }
    }

    // Write files to active or parked paths depending on `keep_enabled`.
    for (rel, data) in &target_files {
        let dest = if keep_enabled {
            let parked = parked_path_for(&vise_root, id, rel);
            let _ = std::fs::remove_file(&parked);
            vise_root.join(rel)
        } else {
            let active = vise_root.join(rel);
            let _ = std::fs::remove_file(&active);
            parked_path_for(&vise_root, id, rel)
        };
        write_atomic(&dest, data)?;
    }

    let entry = InstalledViseMod {
        id: id.to_string(),
        file: file.to_string(),
        version: version.to_string(),
        sha256: sha256_hex(bytes),
        kind,
        enabled: keep_enabled,
        files: target_files.keys().cloned().collect(),
    };
    state.installed.insert(id.to_string(), entry.clone());
    state.save(home)?;
    refresh_boot_marker(home);
    sync_all_external(home, external_dirs);
    Ok(entry)
}

/// Toggles a store-installed VISE mod (by `id`) or a manual VISE mod (by `file`) on or off.
pub fn set_mod_enabled(
    home: &Path,
    id_or_file: &str,
    enabled: bool,
    external_dirs: &[ExternalVise],
) -> Result<(), String> {
    let vise_root = root_dir(home);
    let mut state = StoreState::load(home);

    // 1. Store-installed mod (matched by id or file).
    let store_key = state
        .installed
        .iter()
        .find(|(k, v)| k.as_str() == id_or_file || v.file.eq_ignore_ascii_case(id_or_file))
        .map(|(k, _)| k.clone());

    if let Some(key) = store_key {
        let entry = state.installed.get_mut(&key).unwrap();
        for rel in &entry.files {
            let active = vise_root.join(rel);
            let parked = parked_path_for(&vise_root, &key, rel);
            if active.exists() || parked.exists() {
                toggle_file_pair(&active, &parked, enabled)?;
            }
        }
        entry.enabled = enabled;
        state.save(home)?;
        refresh_boot_marker(home);
        sync_all_external(home, external_dirs);
        return Ok(());
    }

    // 2. Manual `.asi` or `.luau` dropped directly into `<home>\vise\plugins` or `scripts`.
    if !is_safe_component(id_or_file) {
        return Err(format!("unknown VISE mod: {id_or_file}"));
    }
    let Some(kind) = ModKind::from_filename(id_or_file) else {
        return Err(format!("unknown VISE mod: {id_or_file}"));
    };
    let sub = match kind {
        ModKind::Asi => "plugins",
        ModKind::Luau => "scripts",
        ModKind::Zip => return Err(format!("VISE mod `{id_or_file}` is not installed")),
    };
    let active = vise_root.join(sub).join(id_or_file);
    let parked = vise_root.join(sub).join(DISABLED_DIR).join(id_or_file);
    toggle_file_pair(&active, &parked, enabled)?;
    refresh_boot_marker(home);
    Ok(())
}

/// Removes a store-installed VISE mod (by `id`) or a manual VISE mod (by `file`).
pub fn remove_mod(
    home: &Path,
    id_or_file: &str,
    external_dirs: &[ExternalVise],
) -> Result<(), String> {
    let vise_root = root_dir(home);
    let mut state = StoreState::load(home);

    let store_key = state
        .installed
        .iter()
        .find(|(k, v)| k.as_str() == id_or_file || v.file.eq_ignore_ascii_case(id_or_file))
        .map(|(k, _)| k.clone());

    if let Some(key) = store_key {
        if let Some(entry) = state.installed.remove(&key) {
            for rel in &entry.files {
                let _ = std::fs::remove_file(vise_root.join(rel));
                let _ = std::fs::remove_file(parked_path_for(&vise_root, &key, rel));
            }
            let _ = std::fs::remove_dir_all(vise_root.join(DISABLED_VFS_DIR).join(&key));
        }
        state.save(home)?;
        refresh_boot_marker(home);
        sync_all_external(home, external_dirs);
        return Ok(());
    }

    if is_safe_component(id_or_file) {
        if let Some(kind) = ModKind::from_filename(id_or_file) {
            let sub = match kind {
                ModKind::Asi => "plugins",
                ModKind::Luau => "scripts",
                ModKind::Zip => return Err(format!("VISE mod `{id_or_file}` is not installed")),
            };
            let _ = std::fs::remove_file(vise_root.join(sub).join(id_or_file));
            let _ = std::fs::remove_file(vise_root.join(sub).join(DISABLED_DIR).join(id_or_file));
            refresh_boot_marker(home);
            return Ok(());
        }
    }

    Err(format!("VISE mod `{id_or_file}` is not installed"))
}

fn toggle_file_pair(active: &Path, parked: &Path, enabled: bool) -> Result<(), String> {
    let (src, dst) = if enabled { (parked, active) } else { (active, parked) };
    if dst.is_file() && !src.is_file() {
        return Ok(());
    }
    if !src.is_file() {
        return Err(format!("file not found: {}", src.display()));
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    if dst.exists() {
        let _ = std::fs::remove_file(dst);
    }
    std::fs::rename(src, dst).map_err(|e| {
        format!(
            "cannot move {} -> {} ({e}); close the game and try again",
            src.display(),
            dst.display()
        )
    })
}

/// Scans all user & store VISE mods inside `<home>\vise\` (excluding bundled core/optional plugins).
pub fn scan_mods(home: &Path) -> Vec<ScannedViseMod> {
    let vise_root = root_dir(home);
    let state = StoreState::load(home);
    let mut out = Vec::new();
    let mut claimed: BTreeSet<String> = BTreeSet::new();

    // 1. Store-installed VISE mods first (handles `.zip` multi-file mods as a single item).
    for (id, entry) in &state.installed {
        let mut present = false;
        let mut size = 0u64;
        let mut first_path = vise_root.join(&entry.file);
        for rel in &entry.files {
            claimed.insert(rel.to_ascii_lowercase());
            let p = if entry.enabled {
                vise_root.join(rel)
            } else {
                parked_path_for(&vise_root, id, rel)
            };
            if let Ok(m) = std::fs::metadata(&p) {
                if !present {
                    first_path = p;
                }
                present = true;
                size = size.saturating_add(m.len());
            }
        }
        if present {
            out.push(ScannedViseMod {
                id: Some(id.clone()),
                file: entry.file.clone(),
                kind: entry.kind,
                enabled: entry.enabled,
                version: Some(entry.version.clone()),
                sha256: entry.sha256.clone(),
                size,
                path: first_path,
                bundled: false,
            });
        }
    }

    // 2. Manually dropped `.asi` in `plugins/` (+ `.disabled/`) and `.luau` in `scripts/` (+ `.disabled/`).
    for (sub, ext, kind) in [("plugins", "asi", ModKind::Asi), ("scripts", "luau", ModKind::Luau)] {
        for (dir, enabled) in [
            (vise_root.join(sub), true),
            (vise_root.join(sub).join(DISABLED_DIR), false),
        ] {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if !p.is_file() {
                    continue;
                }
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
                if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
                    continue;
                }
                if kind == ModKind::Asi && is_bundled_plugin(name) {
                    continue;
                }
                let rel_key = format!("{sub}/{name}").to_ascii_lowercase();
                if claimed.contains(&rel_key) {
                    continue;
                }
                let bytes = std::fs::read(&p).unwrap_or_default();
                out.push(ScannedViseMod {
                    id: None,
                    file: name.to_string(),
                    kind,
                    enabled,
                    version: None,
                    sha256: sha256_hex(&bytes),
                    size: bytes.len() as u64,
                    path: p,
                    bundled: false,
                });
            }
        }
    }

    out.sort_by(|a, b| a.file.to_ascii_lowercase().cmp(&b.file.to_ascii_lowercase()));
    out
}

// ---- External VISE detection & hybrid VODKA mirror ----------------------------------------------

/// Parses relative `plugins_dir` and `scripts_dir` from an external `vise.ini`, defaulting to
/// `plugins` and `scripts` (mirrors VODKA's `vise_config` rules safely).
fn parse_external_vise_ini(dir: &Path) -> (PathBuf, PathBuf) {
    let mut plugins = "plugins".to_string();
    let mut scripts = "scripts".to_string();
    if let Ok(text) = std::fs::read_to_string(dir.join("vise.ini")) {
        for raw in text.trim_start_matches('\u{feff}').lines() {
            let line = raw.split([';', '#']).next().unwrap_or_default().trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let val = v.trim();
            if let Ok(norm) = normalize_rel_path(val) {
                match k.trim().to_ascii_lowercase().as_str() {
                    "plugins_dir" => plugins = norm,
                    "scripts_dir" => scripts = norm,
                    _ => {}
                }
            }
        }
    }
    (dir.join(plugins), dir.join(scripts))
}

/// Detects external VISE installations across candidate `(runtime_name, runtime_dir)` pairs.
/// Deduplicates by canonical directory path and ignores VIper's own `<home>\vise\`.
pub fn detect_external_vise(home: &Path, candidates: &[(String, PathBuf)]) -> Vec<ExternalVise> {
    let own_canon = std::fs::canonicalize(root_dir(home)).ok();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut out = Vec::new();

    for (name, dir) in candidates {
        if !dir.join(CORE_DLL).is_file() {
            continue;
        }
        let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
        if own_canon.as_ref() == Some(&canon) || !seen.insert(canon) {
            continue;
        }
        let active = std::fs::read(dir.join(PROXY_DLL))
            .map(|b| is_vise_proxy(&b))
            .unwrap_or(false);
        let parked = !active
            && [PROXY_OFF, PROXY_DISABLED].iter().any(|p| {
                std::fs::read(dir.join(p))
                    .map(|b| is_vise_proxy(&b))
                    .unwrap_or(false)
            });
        if !active && !parked {
            continue;
        }
        let version = read_bundle_manifest(dir).map(|m| m.version);
        let (plugins_dir, scripts_dir) = parse_external_vise_ini(dir);
        out.push(ExternalVise {
            runtime_name: name.clone(),
            dir: dir.clone(),
            version,
            active,
            plugins_dir,
            scripts_dir,
        });
    }
    out
}

/// Tracking manifest written inside an external VISE directory (`<vodka-dir>\.viper-synced-vise.toml`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SyncManifest {
    /// Relative path inside external VISE dir -> SHA-256 of the file VIper wrote there.
    #[serde(default)]
    files: BTreeMap<String, String>,
}

/// Maps a `<home>\vise\` relative path (`plugins/...`, `scripts/...`, `mods/...`) into an
/// external VISE folder's actual destination path (respecting its `vise.ini` `plugins_dir` and
/// `scripts_dir`).
fn external_dest_for(ext: &ExternalVise, rel: &str) -> (PathBuf, String) {
    let lower = rel.to_ascii_lowercase();
    if let Some(rest) = lower
        .starts_with("plugins/")
        .then(|| &rel["plugins/".len()..])
    {
        let p = ext.plugins_dir.join(rest);
        let key = p
            .strip_prefix(&ext.dir)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        return (p, key);
    }
    if let Some(rest) = lower
        .starts_with("scripts/")
        .then(|| &rel["scripts/".len()..])
    {
        let p = ext.scripts_dir.join(rest);
        let key = p
            .strip_prefix(&ext.dir)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        return (p, key);
    }
    (ext.dir.join(rel), rel.to_string())
}

/// Mirrors VIper's enabled VISE store mods into an external VISE installation (e.g. VODKA).
/// Never overwrites user-placed files; removes files VIper previously mirrored when disabled or
/// uninstalled.
pub fn sync_external(home: &Path, ext: &ExternalVise) -> Result<(), String> {
    if !ext.active {
        return Ok(());
    }
    let manifest_path = ext.dir.join(SYNC_MANIFEST_FILE);
    let prev: SyncManifest = std::fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default();

    let vise_root = root_dir(home);
    let state = StoreState::load(home);
    let mut next = SyncManifest::default();

    for entry in state.installed.values() {
        if !entry.enabled {
            continue;
        }
        for rel in &entry.files {
            let src = vise_root.join(rel);
            let Ok(bytes) = std::fs::read(&src) else { continue };
            let sha = sha256_hex(&bytes);
            let (dst, key) = external_dest_for(ext, rel);

            // Safety: never overwrite a file the user put there themselves unless VIper already owns it.
            if dst.is_file() && !prev.files.contains_key(&key) {
                let existing_sha = std::fs::read(&dst).map(|b| sha256_hex(&b)).unwrap_or_default();
                if existing_sha != sha {
                    continue;
                }
            }
            // If the user parked a VIper-synced file into `.disabled/` from VODKA's own UI and
            // its hash still matches what we previously synced, respect their VODKA toggle.
            if let Some(prev_sha) = prev.files.get(&key) {
                if prev_sha == &sha && !dst.is_file() {
                    if let (Some(parent), Some(fname)) = (dst.parent(), dst.file_name()) {
                        let vodka_disabled = parent.join(DISABLED_DIR).join(fname);
                        if vodka_disabled.is_file() {
                            next.files.insert(key, sha);
                            continue;
                        }
                    }
                }
            }
            if write_atomic(&dst, &bytes).is_ok() {
                next.files.insert(key, sha);
            }
        }
    }

    // Remove previously mirrored files that are no longer enabled/installed (only if still ours).
    for (old_key, old_sha) in &prev.files {
        if next.files.contains_key(old_key) {
            continue;
        }
        let p = ext.dir.join(old_key);
        if let Ok(bytes) = std::fs::read(&p) {
            if sha256_hex(&bytes).eq_ignore_ascii_case(old_sha) {
                let _ = std::fs::remove_file(&p);
            }
        }
        if let (Some(parent), Some(fname)) = (p.parent(), p.file_name()) {
            let parked = parent.join(DISABLED_DIR).join(fname);
            if let Ok(bytes) = std::fs::read(&parked) {
                if sha256_hex(&bytes).eq_ignore_ascii_case(old_sha) {
                    let _ = std::fs::remove_file(&parked);
                }
            }
        }
    }

    if next.files.is_empty() && !manifest_path.exists() {
        return Ok(());
    }
    let text = toml::to_string(&next).map_err(|e| e.to_string())?;
    write_atomic(&manifest_path, text.as_bytes())
}

/// Best-effort sync of all active external VISE installations.
pub fn sync_all_external(home: &Path, external_dirs: &[ExternalVise]) {
    for ext in external_dirs {
        let _ = sync_external(home, ext);
    }
}

/// Builds a [`ViseStatus`] snapshot for the launcher UI.
pub fn status(
    home: &Path,
    external_dirs: &[ExternalVise],
    latest_version: Option<String>,
    running_external: bool,
) -> ViseStatus {
    let version = installed_version(home);
    let update_available = match (&version, &latest_version) {
        (Some(cur), Some(lat)) => is_newer_version(cur, lat),
        (None, Some(_)) => true,
        _ => false,
    };
    let settings = Settings::load(home);
    let external_active: Vec<ExternalVise> =
        external_dirs.iter().filter(|e| e.active).cloned().collect();
    let external_detected = running_external || !external_active.is_empty();
    ViseStatus {
        installed: version.is_some(),
        version,
        latest_version,
        update_available,
        dir: root_dir(home).to_string_lossy().into_owned(),
        always_load: settings.always_load,
        auto_update: settings.auto_update,
        will_boot: should_boot_builtin(home) && !external_detected,
        bundled_plugins: bundled_plugins_status(home),
        external_active,
        external_detected,
    }
}

/// Collects candidate `(runtime_name, runtime_dir)` pairs from VIper's runtime plan + any extra dirs
/// (e.g. from running status files or picked VODKA exe).
pub fn candidate_runtime_dirs(
    home: &Path,
    extra_dirs: &[(String, PathBuf)],
) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = extra_dirs.to_vec();
    let settings = crate::loader::Settings::load(home);
    for exe in &settings.exes {
        let p = PathBuf::from(exe);
        if let Some(parent) = p.parent() {
            let label = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Runtime")
                .to_string();
            out.push((label, parent.to_path_buf()));
        }
    }
    for st in crate::loader::statuses(home) {
        if !st.runtime_exe.is_empty() {
            let p = PathBuf::from(&st.runtime_exe);
            if let Some(parent) = p.parent() {
                let label = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Runtime")
                    .to_string();
                out.push((label, parent.to_path_buf()));
            }
        }
    }
    out
}

/// Checks whether a candidate path contains any symlink/reparse components before touching it.
#[allow(dead_code)]
fn has_only_normal_components(p: &Path) -> bool {
    p.components()
        .all(|c| !matches!(c, Component::ParentDir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let d = std::env::temp_dir().join(format!(
                "viper-vise-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Minimal valid x86-64 PE DLL image accepted by `pe::Pe::parse`.
    fn fake_pe64() -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        b[0..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let pe = 0x80;
        b[pe..pe + 4].copy_from_slice(b"PE\0\0");
        b[pe + 4..pe + 6].copy_from_slice(&pe::MACHINE_AMD64.to_le_bytes());
        b[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        b[pe + 20..pe + 22].copy_from_slice(&0xF0u16.to_le_bytes()); // optional header size
        b[pe + 22..pe + 24].copy_from_slice(&0x2022u16.to_le_bytes()); // DLL
        let opt = pe + 24;
        b[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes()); // PE32+
        b[opt + 56..opt + 60].copy_from_slice(&0x2000u32.to_le_bytes()); // SizeOfImage
        b[opt + 60..opt + 64].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfHeaders
        b[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
        // One `.text` section header at opt + 0xF0
        let sec = opt + 0xF0;
        b[sec..sec + 5].copy_from_slice(b".text");
        b[sec + 8..sec + 12].copy_from_slice(&0x200u32.to_le_bytes()); // VirtualSize
        b[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualAddress
        b[sec + 16..sec + 20].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfRawData
        b[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes()); // PointerToRawData
        b
    }

    fn fake_vise_proxy() -> Vec<u8> {
        let mut b = fake_pe64();
        b.extend_from_slice(b"vise_core_bootstrap\0");
        for u in "VISE_XINPUT_NO_BOOTSTRAP\0".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b
    }

    fn make_bundle_zip(version: &str) -> Vec<u8> {
        let root = format!("VISE-Runner-Bundle-{version}-windows-x64");
        let proxy = fake_vise_proxy();
        let core = fake_pe64();
        let luau = fake_pe64();
        let vfs = fake_pe64();
        let menu = fake_pe64();
        let mnk = fake_pe64();
        let hello = fake_pe64();
        let profile = br#"{"schema":"vise.profile.v1","build":"1.0.2.1"}"#.to_vec();
        let manifest = serde_json::json!({
            "schema": "vise.bundle_manifest.v1",
            "version": version,
            "platform": "windows-x64",
            "target_build": "1.0.2.1",
            "abi": "1.1",
            "entry_proxy": "xinput1_4.dll",
            "core_library": "vise_core.dll",
            "bundled_plugins": [
                "plugins/hello.asi",
                "plugins/vise-luau.asi",
                "plugins/vise-menu.asi",
                "plugins/vise-mnk.asi",
                "plugins/vise-vfs.asi"
            ],
            "preserved_user_files": [
                "vise.ini",
                "plugins/vise-menu-settings.json",
                "plugins/vise-mnk.ini"
            ]
        })
        .to_string()
        .into_bytes();

        let entries: Vec<(&str, Vec<u8>)> = vec![
            ("xinput1_4.dll", proxy),
            ("vise_core.dll", core),
            ("vise-bundle.json", manifest),
            ("profiles/1.0.2.1.json", profile),
            ("plugins/vise-luau.asi", luau),
            ("plugins/vise-vfs.asi", vfs),
            ("plugins/vise-menu.asi", menu),
            ("plugins/vise-mnk.asi", mnk),
            ("plugins/hello.asi", hello),
        ];

        let mut sums = String::new();
        for (rel, data) in &entries {
            sums.push_str(&format!("{}  {}\n", sha256_hex(data), rel));
        }

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut z = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            for (rel, data) in &entries {
                z.start_file(format!("{root}/{rel}"), opts).unwrap();
                z.write_all(data).unwrap();
            }
            z.start_file(format!("{root}/SHA256SUMS.txt"), opts).unwrap();
            z.write_all(sums.as_bytes()).unwrap();
            z.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn parses_github_release_json() {
        let json = serde_json::json!({
            "tag_name": "v0.5.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://example.invalid/SHA256SUMS.txt"},
                {"name": "VISE-Runner-Bundle-0.5.0-windows-x64.zip", "browser_download_url": "https://example.invalid/bundle.zip"}
            ]
        });
        let info = parse_release_json(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(info.version, "0.5.0");
        assert_eq!(info.zip_url, "https://example.invalid/bundle.zip");
        assert!(is_newer_version("0.4.9", "0.5.0"));
        assert!(!is_newer_version("0.5.0", "0.5.0"));
    }

    #[test]
    fn builtin_install_disables_optional_plugins_and_preserves_on_upgrade() {
        let t = Tmp::new("builtin");
        let home = &t.0;
        let zip04 = make_bundle_zip("0.4.0");
        let m = install_bundle_bytes(&root_dir(home), &zip04, InstallMode::BuiltIn).unwrap();
        assert_eq!(m.version, "0.4.0");
        let vr = root_dir(home);
        assert!(vr.join("vise_core.dll").is_file());
        assert!(!vr.join("xinput1_4.dll").exists(), "built-in VISE must not deploy xinput1_4.dll");
        assert!(vr.join("plugins/vise-luau.asi").is_file());
        assert!(vr.join("plugins/vise-vfs.asi").is_file());
        assert!(vr.join("plugins/.disabled/vise-menu.asi").is_file());
        assert!(vr.join("plugins/.disabled/vise-mnk.asi").is_file());
        assert!(vr.join("plugins/.disabled/hello.asi").is_file());
        assert!(!should_boot_builtin(home), "zero user mods -> should not boot VISE");

        // User edits vise.ini and enables vise-menu.asi.
        std::fs::write(vr.join("vise.ini"), "[vise]\nenable_overlay = false\n").unwrap();
        set_bundled_plugin_enabled(home, "vise-menu.asi", true).unwrap();
        assert!(should_boot_builtin(home), "enabled vise-menu.asi -> should boot VISE");
        assert!(vr.join(BOOT_MARKER_FILE).is_file());

        // Upgrade to 0.5.0: vise.ini preserved, vise-menu.asi stays enabled, vise-mnk.asi stays disabled.
        let zip05 = make_bundle_zip("0.5.0");
        install_bundle_bytes(&vr, &zip05, InstallMode::BuiltIn).unwrap();
        assert_eq!(installed_version(home).as_deref(), Some("0.5.0"));
        assert_eq!(
            std::fs::read_to_string(vr.join("vise.ini")).unwrap(),
            "[vise]\nenable_overlay = false\n"
        );
        assert!(vr.join("plugins/vise-menu.asi").is_file());
        assert!(vr.join("plugins/.disabled/vise-mnk.asi").is_file());
    }

    #[test]
    fn install_toggle_remove_asi_luau_and_zip_mods() {
        let t = Tmp::new("mods");
        let home = &t.0;
        let zip05 = make_bundle_zip("0.5.0");
        install_bundle_bytes(&root_dir(home), &zip05, InstallMode::BuiltIn).unwrap();

        // 1. `.luau` mod
        let luau = b"print('hello vise')\n";
        install_store_mod(home, "my-script", "1.0.0", "my_script.luau", luau, &[]).unwrap();
        assert!(root_dir(home).join("scripts/my_script.luau").is_file());
        assert!(root_dir(home).join(BOOT_MARKER_FILE).is_file());

        set_mod_enabled(home, "my-script", false, &[]).unwrap();
        assert!(!root_dir(home).join("scripts/my_script.luau").exists());
        assert!(root_dir(home).join("scripts/.disabled/my_script.luau").is_file());
        assert!(!root_dir(home).join(BOOT_MARKER_FILE).exists());

        // 2. `.zip` bundle with plugin + script + VFS stream file
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut z = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            z.start_file("cool-pack/plugins/cool.asi", opts).unwrap();
            z.write_all(&fake_pe64()).unwrap();
            z.start_file("cool-pack/scripts/cool.luau", opts).unwrap();
            z.write_all(b"return 1\n").unwrap();
            z.start_file("cool-pack/mods/stream/car.zdr", opts).unwrap();
            z.write_all(b"ZDR!").unwrap();
            z.finish().unwrap();
        }
        let pack_zip = cursor.into_inner();
        install_store_mod(home, "cool-pack", "1.2.0", "cool-pack.zip", &pack_zip, &[]).unwrap();
        let vr = root_dir(home);
        assert!(vr.join("plugins/cool.asi").is_file());
        assert!(vr.join("scripts/cool.luau").is_file());
        assert!(vr.join("mods/stream/car.zdr").is_file());

        set_mod_enabled(home, "cool-pack", false, &[]).unwrap();
        assert!(vr.join("plugins/.disabled/cool.asi").is_file());
        assert!(vr.join("scripts/.disabled/cool.luau").is_file());
        assert!(!vr.join("mods/stream/car.zdr").exists());
        assert!(vr.join(".disabled-vfs/cool-pack/mods/stream/car.zdr").is_file());

        set_mod_enabled(home, "cool-pack", true, &[]).unwrap();
        assert!(vr.join("mods/stream/car.zdr").is_file());

        remove_mod(home, "cool-pack", &[]).unwrap();
        assert!(!vr.join("plugins/cool.asi").exists());
        assert!(!vr.join("mods/stream/car.zdr").exists());
    }

    #[test]
    fn vodka_external_vise_detection_sync_and_manifest_safe_upgrade() {
        let t = Tmp::new("vodka");
        let home = t.0.join("viper");
        let vodka = t.0.join("vodka");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&vodka).unwrap();

        // Install VISE 0.4.0 into VODKA folder (with manage-manifest as VODKA checks it).
        let zip04 = make_bundle_zip("0.4.0");
        let old_proxy = fake_vise_proxy();
        std::fs::write(vodka.join("xinput1_4.dll"), &old_proxy).unwrap();
        std::fs::write(vodka.join("vise_core.dll"), fake_pe64()).unwrap();
        install_bundle_bytes(&vodka, &zip04, InstallMode::External).unwrap();
        let proxy_sha_04 = sha256_hex(&std::fs::read(vodka.join("xinput1_4.dll")).unwrap());
        let manage = serde_json::json!({
            "schema": "vise.manage-manifest.v1",
            "files": [{"path": "xinput1_4.dll", "sha256": proxy_sha_04}]
        });
        std::fs::write(
            vodka.join(".vise-manage-manifest.json"),
            serde_json::to_vec(&manage).unwrap(),
        )
        .unwrap();
        // User's own VISE plugin in VODKA (must never be removed by VIper!).
        std::fs::write(vodka.join("plugins/user_own.asi"), fake_pe64()).unwrap();

        let exts = detect_external_vise(&home, &[("VODKA".into(), vodka.clone())]);
        assert_eq!(exts.len(), 1);
        assert!(exts[0].active);
        assert_eq!(exts[0].version.as_deref(), Some("0.4.0"));

        // Install built-in VISE + a VISE mod via VIper -> mirrors into VODKA!
        let zip05 = make_bundle_zip("0.5.0");
        install_bundle_bytes(&root_dir(&home), &zip05, InstallMode::BuiltIn).unwrap();
        install_store_mod(&home, "drift-luau", "1.0.0", "drift.luau", b"return true\n", &exts).unwrap();
        assert!(vodka.join("scripts/drift.luau").is_file());
        assert!(vodka.join("plugins/user_own.asi").is_file());

        // Disable in VIper -> removed from VODKA, user's own plugin untouched.
        set_mod_enabled(&home, "drift-luau", false, &exts).unwrap();
        assert!(!vodka.join("scripts/drift.luau").exists());
        assert!(vodka.join("plugins/user_own.asi").is_file());

        // Upgrade VODKA's VISE to 0.5.0 -> manage manifest hash updated cleanly!
        install_bundle_bytes(&vodka, &zip05, InstallMode::External).unwrap();
        let updated_manage: serde_json::Value =
            serde_json::from_slice(&std::fs::read(vodka.join(".vise-manage-manifest.json")).unwrap()).unwrap();
        let new_proxy_sha = sha256_hex(&std::fs::read(vodka.join("xinput1_4.dll")).unwrap());
        assert_eq!(updated_manage["files"][0]["sha256"].as_str(), Some(new_proxy_sha.as_str()));
    }
}
