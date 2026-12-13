//! Signed documents: the update manifest (`update-v1.toml`) and the mod store index (`store-v1.toml`).
//!
//! Both are TOML files published next to a detached Ed25519 signature (`<file>.sig`: one 64-byte
//! signature in hex per line). The signature covers the file's exact bytes. The public keys that
//! check them are built into `viper-patch` from `keys/update.pub` (one per line, so the key can be
//! rotated: a release trusting both the old and the new key is signed with the old one, everything
//! after it with the new one); the private keys never enter the repository (`docs/releasing.md`).
//! The store index may also be signed with a store-only key (`keys/store.pub`), which the
//! marketplace server holds so it can publish mod updates; that key is never accepted for an update
//! manifest, so a stolen store key can't ship a launcher.
//!
//! Against the usual attacks on update systems:
//! * **Forged or changed documents**: the signature is checked over the raw bytes before anything
//!   is parsed, and nothing is used when it doesn't match (no fallback of any kind).
//! * **Substitution**: each document names its `kind` and `format`, so a store index can't pass
//!   for an update manifest, nor a document of a format this program doesn't know for one it does.
//! * **Freeze** (serving an old but validly signed document forever, so new releases and
//!   revocations never arrive): every document `expires`, and an expired one is refused.
//! * **Rollback**: releases install only when newer than what runs; store indexes carry a
//!   `serial` that may never go down (checked by the store).
//! * **Mix-and-match and tampered downloads**: every file a document points at carries its size and
//!   SHA-256, so a download is used only when it is exactly the file that was signed. That holds
//!   over plain http too: the transport is not trusted for anything.
//! * **Path tricks**: install paths must stay inside the VIper folder.
//!
//! A manifest may also list test releases (`[[test]]`) for some A/B test groups only; each copy
//! works out its own group and picks its release itself (see [`crate::ab`]), so the same signed
//! document goes to everyone and no copy reports its group.

use std::path::{Component, Path};

use ed25519_dalek::{Signature, VerifyingKey, PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The trusted release public keys, hex, one per line (`#` comments allowed): `keys/update.pub`.
pub const PUBLIC_KEYS_TEXT: &str = include_str!("../../../keys/update.pub");
/// The store-only public keys (same format): `keys/store.pub`. Trusted for `store-v1.toml` only.
pub const STORE_KEYS_TEXT: &str = include_str!("../../../keys/store.pub");
/// The document format this program reads. A format change is published under a new file name
/// (`update-v2.toml`), while the old name keeps describing a release whose updater reads the new
/// one, so every installed copy can still update itself.
pub const FORMAT: u32 = 1;

/// `kind` of an update manifest.
pub const KIND_UPDATE: &str = "viper-update";
/// `kind` of a store index.
pub const KIND_STORE: &str = "viper-store";
/// The platform the release packages are built for.
pub const PLATFORM: &str = "windows-x86_64";
/// Largest signed document accepted.
pub const MAX_DOC: u64 = 1 << 20;

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Result<Vec<u8>, String> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return Err("odd number of hex digits".into());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2).ok_or("not hex")?, 16).map_err(|_| "not hex".to_string()))
        .collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// A public key from its hex form.
pub fn public_key(hex_key: &str) -> Result<VerifyingKey, String> {
    let b: [u8; PUBLIC_KEY_LENGTH] = unhex(hex_key)?
        .try_into()
        .map_err(|_| format!("a public key is {PUBLIC_KEY_LENGTH} bytes"))?;
    VerifyingKey::from_bytes(&b).map_err(|e| format!("bad public key: {e}"))
}

/// Parses a key list: one hex key per line, blank lines and `#` comments ignored.
pub fn parse_keys(text: &str) -> Result<Vec<VerifyingKey>, String> {
    let keys = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(public_key)
        .collect::<Result<Vec<_>, _>>()?;
    if keys.is_empty() {
        return Err("no public key".into());
    }
    Ok(keys)
}

/// The built-in trusted release keys: the only keys accepted for update manifests.
pub fn release_keys() -> Vec<VerifyingKey> {
    parse_keys(PUBLIC_KEYS_TEXT).expect("keys/update.pub holds valid keys")
}

/// The store-only keys (`keys/store.pub`), without the release keys.
pub fn store_only_keys() -> Vec<VerifyingKey> {
    parse_keys(STORE_KEYS_TEXT).expect("keys/store.pub holds valid keys")
}

/// The keys accepted for a store index (and nothing else): the store-only keys plus the release
/// keys, so indexes signed either way are good.
pub fn store_keys() -> Vec<VerifyingKey> {
    let mut keys = store_only_keys();
    keys.extend(release_keys());
    keys
}

/// Checks `sig_text` (a `.sig` file: hex signatures, one per line) over `doc`: at least one must be
/// a valid signature by one of `keys`.
pub fn verify(doc: &[u8], sig_text: &[u8], keys: &[VerifyingKey]) -> Result<(), String> {
    let text = std::str::from_utf8(sig_text).map_err(|_| "the signature file is not text")?;
    let mut any = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        any = true;
        let Ok(b) = unhex(line) else { continue };
        let Ok(b) = <[u8; SIGNATURE_LENGTH]>::try_from(b) else { continue };
        let sig = Signature::from_bytes(&b);
        if keys.iter().any(|k| k.verify_strict(doc, &sig).is_ok()) {
            return Ok(());
        }
    }
    Err(if any {
        "the signature does not match: the file was not signed with a VIper release key, or was changed".into()
    } else {
        "the signature file is empty".into()
    })
}

/// Seconds since the Unix epoch, now.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn check_header(what: &str, format: u32, expires: u64, now: u64) -> Result<(), String> {
    if format != FORMAT {
        return Err(format!("{what}: format {format}; this VIper reads format {FORMAT}"));
    }
    if now > expires {
        return Err(format!(
            "{what}: expired {} days ago, so it may be an old copy kept from you (or this computer's clock is wrong); nothing installed",
            (now - expires) / 86_400
        ));
    }
    Ok(())
}

/// One file of a release.
///
/// `sha256` and `size` are always the installed file's. It is downloaded from `url` directly, or,
/// with `member`, taken out of the zip at `url` (the release download itself), whose own size and
/// SHA-256 are `archive_size` and `archive_sha256`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Where it goes, relative to the VIper folder (the game folder), with `/` separators.
    pub path: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// The file's name inside the zip at `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_size: Option<u64>,
    /// The user's own file (settings): only written when it doesn't exist yet.
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep: bool,
    /// Only updated where it is installed: deleting it (a bundled mod, say) is respected.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `update-v1.toml`: a VIper release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub kind: String,
    pub format: u32,
    /// Unix seconds after which the manifest is refused.
    pub expires: u64,
    /// Unix seconds when it was written or last renewed. Signed like the rest, it orders two
    /// manifests of the same version (see [`newer_manifest`]). 0 in manifests from before it.
    #[serde(default)]
    pub issued: u64,
    pub version: String,
    pub platform: String,
    /// The link ABI of the mods this release links (`viper_layout::ABI_VERSION`).
    pub abi: u32,
    #[serde(default)]
    pub notes: String,
    /// Known-bad launcher versions (exact versions). A copy running one of them moves to the newest
    /// good release for its channel at start, without a click; none of them is ever offered.
    /// Signed with the rest of the manifest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bad: Vec<String>,
    #[serde(rename = "file")]
    pub files: Vec<FileEntry>,
    /// Releases for some A/B test groups only (see [`crate::ab`]).
    #[serde(default, rename = "test", skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<TestRelease>,
}

/// `[[test]]` in `update-v1.toml`: a release only copies in `groups` take.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRelease {
    /// Hex ranges of A/B test groups (`"0000-3fff"`, both ends included) or single groups (`"a7c0"`).
    pub groups: Vec<String>,
    pub version: String,
    pub abi: u32,
    #[serde(default)]
    pub notes: String,
    #[serde(rename = "file")]
    pub files: Vec<FileEntry>,
}

/// The release of a manifest a copy takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Release<'a> {
    pub version: &'a str,
    pub abi: u32,
    pub notes: &'a str,
    pub files: &'a [FileEntry],
    /// The groups, for a test release.
    pub groups: Option<&'a [String]>,
}

impl UpdateManifest {
    /// Whether `version` is listed as known-bad.
    pub fn is_bad(&self, version: &str) -> bool {
        self.bad.iter().any(|b| b.trim() == version)
    }

    /// The newest release for a copy: the release for everyone, or — when `group` is `Some`
    /// (beta opt-in enabled) — a newer `[[test]]` release that names `group`.
    pub fn release_for(&self, group: Option<u16>) -> Release<'_> {
        let mut best = Release {
            version: &self.version,
            abi: self.abi,
            notes: &self.notes,
            files: &self.files,
            groups: None,
        };
        if let Some(group) = group {
            for t in &self.tests {
                if crate::ab::in_ranges(&t.groups, group) && is_newer(&t.version, best.version) && !self.is_bad(&t.version) {
                    best = Release {
                        version: &t.version,
                        abi: t.abi,
                        notes: &t.notes,
                        files: &t.files,
                        groups: Some(&t.groups),
                    };
                }
            }
        }
        best
    }
}

fn check_files(what: &str, files: &[FileEntry]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for f in files {
        check_rel_path(&f.path)?;
        check_entry(&f.url, &f.sha256)?;
        if let Some(member) = &f.member {
            check_rel_path(member)?;
            match (&f.archive_sha256, f.archive_size) {
                (Some(s), Some(_)) => check_entry(&f.url, s)?,
                _ => return Err(format!("{what}: {} comes from a zip without the zip's sha256 and size", f.path)),
            }
        }
        if !seen.insert(f.path.to_ascii_lowercase()) {
            return Err(format!("{what}: {} is listed twice", f.path));
        }
    }
    Ok(())
}

/// One mod in the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreMod {
    /// Short, unique, lower-case name (`a-z`, `0-9`, `-`).
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// The file name (`.dll` in `mods/` for VIper; `.asi`, `.luau`, or `.zip` for VISE).
    pub file: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// The link ABI it was built for (`0` for VISE mods).
    #[serde(default)]
    pub abi: u32,
    /// `"viper"` (default when omitted) or `"vise"`.
    #[serde(default = "default_framework", skip_serializing_if = "is_default_framework")]
    pub framework: String,
    /// Where its source is.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub license: String,
    /// A newer test build for players who asked for beta versions of this mod (`beta = { ... }`).
    /// Its version is newer than `version` (usually a SemVer pre-release, `0.4.17-beta.1`); once a
    /// stable release reaches it, it is ignored. Launchers from before this key skip it, so stable
    /// players never see a beta build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beta: Option<BetaBuild>,
}

fn default_framework() -> String {
    "viper".into()
}

fn is_default_framework(s: &str) -> bool {
    s.is_empty() || s.eq_ignore_ascii_case("viper")
}

/// The beta build of a store mod ([`StoreMod::beta`]): same id and file, another version and bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BetaBuild {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// The link ABI it was built for (the stable build's when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<u32>,
}

impl StoreMod {
    /// Whether this entry targets VISE (`.asi` / `.luau` / `.zip`) instead of VIper (`.dll`).
    pub fn is_vise(&self) -> bool {
        self.framework.eq_ignore_ascii_case("vise")
    }

    /// The beta build, when there is one newer than the stable build.
    pub fn live_beta(&self) -> Option<&BetaBuild> {
        self.beta.as_ref().filter(|b| is_newer(&b.version, &self.version))
    }

    /// This mod as a player on the beta channel (`beta`) or the stable one gets it: the beta
    /// build's version, URL, hash, size and ABI in place of the stable ones when `beta` and
    /// [`Self::live_beta`]. Everything else (id, file, name) stays.
    pub fn on_channel(&self, beta: bool) -> StoreMod {
        let mut m = self.clone();
        if let Some(b) = beta.then(|| self.live_beta()).flatten() {
            m.version = b.version.clone();
            m.url = b.url.clone();
            m.sha256 = b.sha256.clone();
            m.size = b.size;
            m.abi = b.abi.unwrap_or(self.abi);
        }
        m
    }
}

/// A mod build that must not run (malicious or badly broken): every copy with this SHA-256 that
/// the store installed is disabled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revoked {
    pub sha256: String,
    pub reason: String,
}

/// A mod that is no longer in the store because another mod took it over (two mods merged into
/// one): `[[replaced]]`. A copy the store published (one of `sha256s`) is swapped for `replaced_by`
/// (see `store::apply_replaced`); a DLL with any other SHA-256 is the user's own and left alone.
///
/// Launchers from before this table ignore it (unknown tables and keys are skipped), so for them
/// the mod just stops being listed and an installed copy keeps working as it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replaced {
    pub id: String,
    /// Its store name, for the notice ("Partner Slap is now part of Partner Loot").
    #[serde(default)]
    pub name: String,
    /// Its DLL's file name in `mods/`.
    pub file: String,
    /// The id of the listed mod that took it over.
    pub replaced_by: String,
    /// Every build of it the store published.
    pub sha256s: Vec<String>,
    #[serde(default)]
    pub reason: String,
    /// Its `[keys]` actions that have another name in `replaced_by` (old -> new; to `""`: not
    /// carried over). Bindings of the other actions are carried over under their own names.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keys: std::collections::BTreeMap<String, String>,
}

/// `store-v1.toml`: the mod store index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreIndex {
    pub kind: String,
    pub format: u32,
    /// Unix seconds after which the index is refused.
    pub expires: u64,
    /// Grows with every published index; an older one than already seen is refused.
    pub serial: u64,
    #[serde(default, rename = "mod")]
    pub mods: Vec<StoreMod>,
    /// VISE mods (`.asi`, `.luau`, `.zip`) kept in a separate array so older VIper launchers
    /// (`<= v0.3.7`, which require `.dll` in `[[mod]]`) safely ignore them instead of rejecting
    /// the whole signed index.
    #[serde(default, rename = "vise_mod", skip_serializing_if = "Vec::is_empty")]
    pub vise_mods: Vec<StoreMod>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revoked: Vec<Revoked>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaced: Vec<Replaced>,
}

/// Parses and checks a signed update manifest, at time `now` (Unix seconds).
pub fn parse_update(doc: &[u8], sig: &[u8], keys: &[VerifyingKey], now: u64) -> Result<UpdateManifest, String> {
    verify(doc, sig, keys)?;
    let m: UpdateManifest =
        toml::from_str(std::str::from_utf8(doc).map_err(|_| "manifest is not UTF-8")?).map_err(|e| format!("manifest: {e}"))?;
    if m.kind != KIND_UPDATE {
        return Err(format!("manifest: kind is `{}`, expected `{KIND_UPDATE}`", m.kind));
    }
    check_header("manifest", m.format, m.expires, now)?;
    semver::Version::parse(&m.version).map_err(|e| format!("manifest: version {}: {e}", m.version))?;
    check_files("manifest", &m.files)?;
    for b in &m.bad {
        semver::Version::parse(b.trim()).map_err(|e| format!("manifest: bad version {b}: {e}"))?;
    }
    // Every release in it has its own version: one version is always the same files.
    let mut versions = std::collections::BTreeSet::from([semver::Version::parse(&m.version).map_err(|e| e.to_string())?]);
    for t in &m.tests {
        let what = format!("manifest: test release {}", t.version);
        let v = semver::Version::parse(&t.version).map_err(|e| format!("{what}: {e}"))?;
        if !versions.insert(v) {
            return Err(format!("{what}: the version is used twice"));
        }
        if t.groups.is_empty() {
            return Err(format!("{what}: names no A/B test groups"));
        }
        for g in &t.groups {
            crate::ab::parse_range(g).map_err(|e| format!("{what}: {e}"))?;
        }
        check_files(&what, &t.files)?;
    }
    Ok(m)
}

/// Parses and checks a signed store index, at time `now` (Unix seconds).
pub fn parse_store(doc: &[u8], sig: &[u8], keys: &[VerifyingKey], now: u64) -> Result<StoreIndex, String> {
    verify(doc, sig, keys)?;
    let mut s: StoreIndex =
        toml::from_str(std::str::from_utf8(doc).map_err(|_| "store index is not UTF-8")?).map_err(|e| format!("store index: {e}"))?;
    if s.kind != KIND_STORE {
        return Err(format!("store index: kind is `{}`, expected `{KIND_STORE}`", s.kind));
    }
    check_header("store index", s.format, s.expires, now)?;
    for r in &s.revoked {
        if r.sha256.len() != 64 || unhex(&r.sha256).is_err() {
            return Err(format!("store index: bad revoked sha256 `{}`", r.sha256));
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut files = std::collections::BTreeSet::new();
    for m in &s.mods {
        if !is_mod_id(&m.id) {
            return Err(format!("store index: bad mod id `{}`", m.id));
        }
        check_mod_file(&m.file)?;
        semver::Version::parse(&m.version).map_err(|e| format!("store index: {} version {}: {e}", m.id, m.version))?;
        check_entry(&m.url, &m.sha256)?;
        if let Some(b) = &m.beta {
            semver::Version::parse(&b.version).map_err(|e| format!("store index: {} beta version {}: {e}", m.id, b.version))?;
            check_entry(&b.url, &b.sha256)?;
        }
        if !ids.insert(m.id.clone()) || !files.insert(m.file.to_ascii_lowercase()) {
            return Err(format!("store index: {} or its file is listed twice", m.id));
        }
    }
    for m in &mut s.vise_mods {
        m.framework = "vise".into();
        if !is_mod_id(&m.id) {
            return Err(format!("store index: bad VISE mod id `{}`", m.id));
        }
        check_vise_mod_file(&m.file)?;
        semver::Version::parse(&m.version).map_err(|e| format!("store index: {} version {}: {e}", m.id, m.version))?;
        check_entry(&m.url, &m.sha256)?;
        if let Some(b) = &m.beta {
            semver::Version::parse(&b.version).map_err(|e| format!("store index: {} beta version {}: {e}", m.id, b.version))?;
            check_entry(&b.url, &b.sha256)?;
        }
        if !ids.insert(m.id.clone()) || !files.insert(format!("vise:{}", m.file.to_ascii_lowercase())) {
            return Err(format!("store index: VISE mod {} or its file is listed twice", m.id));
        }
    }
    let mut gone = std::collections::BTreeSet::new();
    for r in &s.replaced {
        let what = format!("store index: replaced mod `{}`", r.id);
        if !is_mod_id(&r.id) || !is_mod_id(&r.replaced_by) || r.id == r.replaced_by {
            return Err(format!("{what}: bad id or replacement `{}`", r.replaced_by));
        }
        check_mod_file(&r.file)?;
        // Its file is deleted on every copy: it must never be the file of a listed mod.
        if ids.contains(&r.id) || files.contains(&r.file.to_ascii_lowercase()) || !gone.insert(r.id.clone()) {
            return Err(format!("{what}: it or its file is still listed"));
        }
        if r.sha256s.is_empty() || r.sha256s.iter().any(|h| h.len() != 64 || unhex(h).is_err()) {
            return Err(format!("{what}: bad sha256s"));
        }
    }
    Ok(s)
}

fn is_mod_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn check_entry(url: &str, sha: &str) -> Result<(), String> {
    if !crate::fetch::is_web_url(url) {
        return Err(format!("{url}: only http and https URLs are used"));
    }
    if sha.len() != 64 || unhex(sha).is_err() {
        return Err(format!("{url}: bad sha256"));
    }
    Ok(())
}

/// A path inside the VIper folder: relative, `/`-separated, no `..`, no drive or stream names.
pub fn check_rel_path(p: &str) -> Result<(), String> {
    let bad = || Err(format!("refusing the path `{p}`: files must stay inside the VIper folder"));
    if p.is_empty() || p.contains('\\') || p.contains(':') || p.starts_with('/') || p.contains('\0') {
        return bad();
    }
    // Windows drops trailing dots and spaces from names, so `..` hides as `.. ` or `...` too.
    if p.split('/')
        .any(|seg| seg.is_empty() || seg.trim_end_matches(['.', ' ']).is_empty() || seg != seg.trim_end_matches(['.', ' ']))
    {
        return bad();
    }
    if Path::new(p).components().any(|c| !matches!(c, Component::Normal(_))) {
        return bad();
    }
    // Windows device names, which open a device instead of a file whatever the extension.
    for seg in p.split('/') {
        let stem = seg.split('.').next().unwrap_or("").to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
        if device {
            return bad();
        }
    }
    Ok(())
}

/// A mod's file name: `<name>.dll` with no directory part.
pub fn check_mod_file(f: &str) -> Result<(), String> {
    check_rel_path(f)?;
    if f.contains('/') || !f.to_ascii_lowercase().ends_with(".dll") || f.starts_with('.') {
        return Err(format!("`{f}` is not a mod file name (`name.dll`)"));
    }
    Ok(())
}

/// A VISE mod's file name: `<name>.asi`, `<name>.luau`, or `<name>.zip` with no directory part.
pub fn check_vise_mod_file(f: &str) -> Result<(), String> {
    check_rel_path(f)?;
    let lower = f.to_ascii_lowercase();
    let ok_ext = lower.ends_with(".asi") || lower.ends_with(".luau") || lower.ends_with(".zip");
    if f.contains('/') || !ok_ext || f.starts_with('.') {
        return Err(format!("`{f}` is not a VISE mod file name (`.asi`, `.luau`, or `.zip`)"));
    }
    Ok(())
}

/// Whether manifest `a` is newer than `b` for a copy with active A/B test group `group` (`None`
/// when beta opt-in is off): its release is a higher version, or the same version issued (then
/// expiring) later.
pub fn newer_manifest(a: &UpdateManifest, b: &UpdateManifest, group: Option<u16>) -> bool {
    let (va, vb) = (a.release_for(group).version, b.release_for(group).version);
    if is_newer(va, vb) {
        return true;
    }
    !is_newer(vb, va) && (a.issued, a.expires) > (b.issued, b.expires)
}

/// Whether a mod installed at `installed` should be offered (or given) the catalog's `store`
/// version: only a strictly newer one when both are SemVer, so a copy newer than the catalog's
/// (a bundled build ahead of the store) is never "updated" back down. A label that isn't SemVer
/// ("outdated") counts as needing the catalog version whenever it differs.
pub fn wants_update(installed: &str, store: &str) -> bool {
    match (semver::Version::parse(installed), semver::Version::parse(store)) {
        (Ok(have), Ok(want)) => want > have,
        _ => installed != store,
    }
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (semver::Version::parse(candidate), semver::Version::parse(current)) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const NOW: u64 = 1_800_000_000;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn keys() -> Vec<VerifyingKey> {
        vec![key().verifying_key()]
    }

    fn sign(doc: &str) -> String {
        hex(&key().sign(doc.as_bytes()).to_bytes())
    }

    #[test]
    fn newer_manifests() {
        let m = |version: &str, issued: u64, expires: u64| UpdateManifest {
            kind: KIND_UPDATE.into(),
            format: FORMAT,
            expires,
            issued,
            version: version.into(),
            platform: PLATFORM.into(),
            abi: 1,
            notes: String::new(),
            bad: Vec::new(),
            files: Vec::new(),
            tests: Vec::new(),
        };
        assert!(newer_manifest(&m("0.2.0", 1, 1), &m("0.1.9", 9, 9), Some(0)), "version first");
        assert!(!newer_manifest(&m("0.1.9", 9, 9), &m("0.2.0", 1, 1), Some(0)));
        assert!(
            newer_manifest(&m("0.2.0", 2, 1), &m("0.2.0", 1, 9), Some(0)),
            "then the signed issue time"
        );
        assert!(newer_manifest(&m("0.2.0", 1, 2), &m("0.2.0", 1, 1), Some(0)), "then expiry");
        assert!(!newer_manifest(&m("0.2.0", 1, 1), &m("0.2.0", 1, 1), Some(0)), "equal is not newer");
        assert!(
            newer_manifest(&m("0.2.0", 5, 5), &m("0.2.0", 0, 9), Some(0)),
            "older manifests have issued = 0"
        );
        assert!(newer_manifest(&m("0.2.0", 1, 1), &m("0.1.9", 9, 9), None));
    }

    const MANIFEST: &str = r#"kind = "viper-update"
format = 1
expires = 1900000000
version = "0.2.0"
platform = "windows-x86_64"
abi = 2

[[file]]
path = "viper.exe"
url = "https://example.invalid/viper.exe"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
size = 3
"#;

    const STORE: &str = "kind = \"viper-store\"\nformat = 1\nexpires = 1900000000\nserial = 1\n";

    #[test]
    fn a_signed_bad_list_parses_and_a_forged_one_is_refused() {
        let doc = MANIFEST.replace("abi = 2\n", "abi = 2\nbad = [\"0.1.9-beta.3\"]\n");
        let m = parse_update(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).unwrap();
        assert!(m.is_bad("0.1.9-beta.3") && !m.is_bad("0.2.0"));
        // Adding a version to the list after signing breaks the signature.
        let forged = doc.replace("[\"0.1.9-beta.3\"]", "[\"0.1.9-beta.3\", \"0.2.0\"]");
        assert!(parse_update(forged.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).is_err());
        // And an unsigned list is no list.
        assert!(parse_update(doc.as_bytes(), b"", &keys(), NOW).is_err());
        // Entries are exact versions.
        let junk = MANIFEST.replace("abi = 2\n", "abi = 2\nbad = [\"not a version\"]\n");
        assert!(parse_update(junk.as_bytes(), sign(&junk).as_bytes(), &keys(), NOW).is_err());
    }

    #[test]
    fn signed_manifest_parses() {
        let m = parse_update(MANIFEST.as_bytes(), sign(MANIFEST).as_bytes(), &keys(), NOW).unwrap();
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.files.len(), 1);
    }

    #[test]
    fn tampering_is_refused() {
        let sig = sign(MANIFEST);
        let changed = MANIFEST.replace("0.2.0", "9.9.9");
        assert!(parse_update(changed.as_bytes(), sig.as_bytes(), &keys(), NOW).is_err());
        let other = SigningKey::from_bytes(&[8u8; 32]).verifying_key();
        assert!(parse_update(MANIFEST.as_bytes(), sig.as_bytes(), &[other], NOW).is_err());
        assert!(parse_update(MANIFEST.as_bytes(), b"", &keys(), NOW).is_err());
        assert!(parse_update(MANIFEST.as_bytes(), b"zz\n", &keys(), NOW).is_err());
    }

    #[test]
    fn any_trusted_key_and_any_signature_line_will_do() {
        let other = SigningKey::from_bytes(&[8u8; 32]);
        let both = [other.verifying_key(), key().verifying_key()];
        let sigs = format!("{}\n{}\n", hex(&other.sign(b"x").to_bytes()), sign(MANIFEST));
        assert!(parse_update(MANIFEST.as_bytes(), sigs.as_bytes(), &both, NOW).is_ok());
        assert!(parse_update(MANIFEST.as_bytes(), sigs.as_bytes(), &keys(), NOW).is_ok());
        assert!(parse_keys("# rotated 2026\n\n").is_err());
        assert_eq!(parse_keys(PUBLIC_KEYS_TEXT).unwrap().len(), release_keys().len());
    }

    #[test]
    fn the_store_key_signs_store_indexes_only() {
        let store = store_only_keys();
        assert!(!store.is_empty());
        for k in &store {
            assert!(!release_keys().contains(k), "a store-only key must not be a release key");
            assert!(store_keys().contains(k));
        }
        for k in release_keys() {
            assert!(store_keys().contains(&k), "release keys still sign store indexes");
        }
        // With a store key standing in for the built-in one: good for the index, not for a manifest.
        let store_only = vec![key().verifying_key()];
        let release = vec![SigningKey::from_bytes(&[9u8; 32]).verifying_key()];
        let mut for_store = store_only.clone();
        for_store.extend(release.iter().copied());
        assert!(parse_store(STORE.as_bytes(), sign(STORE).as_bytes(), &for_store, NOW).is_ok());
        assert!(parse_update(MANIFEST.as_bytes(), sign(MANIFEST).as_bytes(), &release, NOW).is_err());
    }

    #[test]
    fn expired_documents_are_refused() {
        assert!(parse_update(MANIFEST.as_bytes(), sign(MANIFEST).as_bytes(), &keys(), 1_900_000_001).is_err());
        assert!(parse_store(STORE.as_bytes(), sign(STORE).as_bytes(), &keys(), 1_900_000_001).is_err());
    }

    #[test]
    fn unknown_formats_are_refused() {
        let v2 = MANIFEST.replace("format = 1", "format = 2");
        assert!(parse_update(v2.as_bytes(), sign(&v2).as_bytes(), &keys(), NOW).is_err());
    }

    #[test]
    fn a_store_index_is_not_a_manifest() {
        assert!(parse_update(STORE.as_bytes(), sign(STORE).as_bytes(), &keys(), NOW).is_err());
        assert!(parse_store(STORE.as_bytes(), sign(STORE).as_bytes(), &keys(), NOW).is_ok());
        assert!(parse_store(MANIFEST.as_bytes(), sign(MANIFEST).as_bytes(), &keys(), NOW).is_err());
    }

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn store_with_beta(stable: &str, beta: &str) -> String {
        format!(
            "{STORE}\n[[mod]]\nid = \"m\"\nname = \"M\"\nversion = \"{stable}\"\nauthor = \"a\"\ndescription = \"\"\nfile = \"m.dll\"\n\
             url = \"https://example.com/m.dll\"\nsha256 = \"{SHA_A}\"\nsize = 3\nabi = 2\n\
             beta = {{ version = \"{beta}\", url = \"https://example.com/beta/m.dll\", sha256 = \"{SHA_B}\", size = 4 }}\n"
        )
    }

    #[test]
    fn beta_builds_go_only_to_the_beta_channel() {
        let doc = store_with_beta("0.4.16", "0.4.17-beta.1");
        let s = parse_store(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).unwrap();
        let m = &s.mods[0];
        let stable = m.on_channel(false);
        assert_eq!((stable.version.as_str(), stable.sha256.as_str(), stable.size), ("0.4.16", SHA_A, 3));
        let beta = m.on_channel(true);
        assert_eq!((beta.version.as_str(), beta.sha256.as_str(), beta.size, beta.abi), ("0.4.17-beta.1", SHA_B, 4, 2));
        assert_eq!(beta.file, "m.dll");
        // X.Y.Z-beta.N < X.Y.Z: once the stable release is out, beta players get it too.
        let doc = store_with_beta("0.4.17", "0.4.17-beta.1");
        let s = parse_store(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).unwrap();
        assert!(s.mods[0].live_beta().is_none());
        assert_eq!(s.mods[0].on_channel(true).version, "0.4.17");
        // A beta with a bad hash or version refuses the index, like any entry.
        let doc = store_with_beta("0.4.16", "next");
        assert!(parse_store(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).is_err());
        // Round trip through the index writer keeps it.
        let text = toml::to_string(&s).unwrap();
        assert!(text.contains("[mod.beta]") || text.contains("beta ="), "{text}");
    }

    #[test]
    fn paths_stay_inside() {
        for ok in ["viper.exe", "mods/viper_trainer.dll", "console.txt"] {
            assert!(check_rel_path(ok).is_ok(), "{ok}");
        }
        for bad in [
            "../x",
            "/etc/x",
            "C:/x",
            "a\\b",
            "mods/../../x",
            "a/./b",
            "x:stream",
            "",
            "a//b",
            "mods/.. ",
            "x...",
            "NUL",
            "con.txt",
            "mods/COM1.dll",
            "lpt9",
        ] {
            assert!(check_rel_path(bad).is_err(), "{bad}");
        }
        assert!(check_mod_file("a.dll").is_ok());
        assert!(check_mod_file("mods/a.dll").is_err());
        assert!(check_mod_file("a.exe").is_err());
    }

    #[test]
    fn versions() {
        assert!(wants_update("0.2.41", "0.2.42"));
        assert!(!wants_update("0.2.42", "0.2.41"), "never offer a downgrade");
        assert!(!wants_update("0.2.42", "0.2.42"));
        assert!(wants_update("0.2.41-old", "0.2.41"), "a republished copy is behind its release");
        assert!(wants_update("outdated", "0.2.41"));
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("junk", "0.1.0"));
    }

    fn with_tests(tests: &str) -> String {
        let file = "path = \"viper.exe\"\nurl = \"https://example.invalid/t.exe\"\nsha256 = \"1111111111111111111111111111111111111111111111111111111111111111\"\nsize = 4\n";
        let mut s = MANIFEST.to_string();
        for (groups, version) in tests.split(';').filter(|t| !t.is_empty()).map(|t| t.split_once(' ').unwrap()) {
            s.push_str(&format!(
                "\n[[test]]\ngroups = {groups}\nversion = \"{version}\"\nabi = 2\n\n[[test.file]]\n{file}"
            ));
        }
        s
    }

    #[test]
    fn test_releases_go_to_their_groups() {
        let doc = with_tests(r#"["0000-3fff"] 0.3.0-beta.1;["3000-3fff","c000"] 0.3.0-beta.2"#);
        let m = parse_update(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).unwrap();
        assert_eq!(m.tests.len(), 2);
        assert_eq!(m.release_for(Some(0x0000)).version, "0.3.0-beta.1");
        assert_eq!(m.release_for(Some(0x0000)).files[0].url, "https://example.invalid/t.exe");
        assert_eq!(m.release_for(Some(0x3500)).version, "0.3.0-beta.2", "the newest the group may take");
        assert_eq!(m.release_for(Some(0xc000)).version, "0.3.0-beta.2");
        let everyone = m.release_for(Some(0x4000));
        assert_eq!((everyone.version, everyone.groups), ("0.2.0", None));
        assert_eq!(everyone.files[0].url, "https://example.invalid/viper.exe");

        // When beta opt-in is off (None), ab_group-exclusive test releases are ignored.
        let non_beta = m.release_for(None);
        assert_eq!((non_beta.version, non_beta.groups), ("0.2.0", None));

        // A test release older than the one for everyone is not taken.
        let doc = with_tests(r#"["0000-ffff"] 0.1.5"#);
        let m = parse_update(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).unwrap();
        assert_eq!(m.release_for(Some(0x1000)).version, "0.2.0");

        // Written and read back the same.
        let again = toml::to_string(&m).unwrap();
        assert_eq!(parse_update(again.as_bytes(), sign(&again).as_bytes(), &keys(), NOW).unwrap(), m);
    }

    #[test]
    fn bad_test_releases_are_refused() {
        for bad in [
            r#"[] 0.3.0"#,
            r#"["3fff-0000"] 0.3.0"#,
            r#"["00-3f"] 0.3.0"#,
            r#"["0x10"] 0.3.0"#,
            r#"["0000-3fff"] 0.2.0"#,
            r#"["0000"] 0.3.0;["0001"] 0.3.0"#,
            r#"["0000"] three"#,
        ] {
            let doc = with_tests(bad);
            assert!(parse_update(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).is_err(), "{bad}");
        }
    }

    const LISTED: &str = "\n[[mod]]\nid = \"partner-loot\"\nname = \"Partner Loot\"\nversion = \"0.2.0\"\nauthor = \"a\"\ndescription = \"d\"\nfile = \"viper_partner_loot.dll\"\nurl = \"https://example.invalid/l.dll\"\nsha256 = \"1111111111111111111111111111111111111111111111111111111111111111\"\nsize = 1\nabi = 2\n";

    fn replaced(file: &str, by: &str) -> String {
        format!(
            "{STORE}{LISTED}\n[[replaced]]\nid = \"partner-slap\"\nname = \"Partner Slap\"\nfile = \"{file}\"\nreplaced_by = \"{by}\"\nsha256s = [\"2222222222222222222222222222222222222222222222222222222222222222\"]\nreason = \"merged\"\nkeys = {{ menu = \"slap_menu\" }}\n"
        )
    }

    #[test]
    fn replaced_mods_parse_and_round_trip() {
        let doc = replaced("viper_partner_slap.dll", "partner-loot");
        let s = parse_store(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).unwrap();
        assert_eq!(s.replaced.len(), 1);
        assert_eq!(
            (s.replaced[0].id.as_str(), s.replaced[0].replaced_by.as_str()),
            ("partner-slap", "partner-loot")
        );
        let again = toml::to_string(&s).unwrap();
        assert_eq!(parse_store(again.as_bytes(), sign(&again).as_bytes(), &keys(), NOW).unwrap(), s);
        // Without the table, nothing is written for it.
        let plain = parse_store(STORE.as_bytes(), sign(STORE).as_bytes(), &keys(), NOW).unwrap();
        assert!(!toml::to_string(&plain).unwrap().contains("replaced"));
    }

    #[test]
    fn bad_replaced_entries_are_refused() {
        for doc in [
            replaced("viper_partner_loot.dll", "partner-loot"), // the listed mod's file
            replaced("../x.dll", "partner-loot"),
            replaced("viper_partner_slap.dll", "Partner Loot"),
            replaced("viper_partner_slap.dll", "partner-slap"),
            replaced("viper_partner_slap.dll", "partner-loot").replace("\"2222", "\"22"),
            replaced("viper_partner_slap.dll", "partner-loot").replace("id = \"partner-slap\"", "id = \"partner-loot\""),
        ] {
            assert!(parse_store(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).is_err(), "{doc}");
        }
    }

    /// `StoreIndex` as every launcher up to 0.2.24 has it (no `replaced`): an index with
    /// `[[replaced]]` (and extra keys anywhere) still parses there, and the mod is just not listed.
    #[test]
    fn launchers_without_replaced_ignore_it() {
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OldIndex {
            kind: String,
            format: u32,
            expires: u64,
            serial: u64,
            #[serde(default, rename = "mod")]
            mods: Vec<StoreMod>,
            #[serde(default)]
            revoked: Vec<Revoked>,
        }
        let doc = replaced("viper_partner_slap.dll", "partner-loot").replace("[[replaced]]", "[[revoked]]\nsha256 = \"3333333333333333333333333333333333333333333333333333333333333333\"\nreason = \"r\"\nreplaced_by = \"x\"\n\n[[replaced]]");
        let old: OldIndex = toml::from_str(&doc).unwrap();
        assert_eq!(old.mods.len(), 1);
        assert_eq!(old.revoked.len(), 1);
        assert!(parse_store(doc.as_bytes(), sign(&doc).as_bytes(), &keys(), NOW).is_ok());
    }

    #[test]
    fn built_in_keys_are_valid() {
        assert!(!release_keys().is_empty());
    }
}
