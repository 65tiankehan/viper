//! `viper-release`: the maintainer's side of signed updates and the mod store.
//!
//! ```text
//! viper-release keygen                          new key pair: secret (hex) on stdout, public key to keys/update.pub
//! viper-release update-manifest --version V --zip viper-V-windows.zip --zip-url URL --out update-v1.toml
//! viper-release add-test --groups 0000-3fff --release test.toml update-v1.toml
//!                                               offer the release in test.toml to some A/B test groups
//! viper-release store-index --source store/mods.toml --tag TAG --out store-v1.toml
//! viper-release renew <file>...                 push a document's expiry out again (then sign it)
//! viper-release sign <file>...                  writes <file>.sig with the key(s) in $VIPER_SIGNING_KEY
//! viper-release verify <file>...                checks <file>.sig against the built-in public keys
//! ```
//!
//! Update manifests take only the release keys (`keys/update.pub`). Store indexes also take the
//! store-only keys (`keys/store.pub`, held by the marketplace server); `sign` refuses to sign an
//! update manifest with a store-only key.
//!
//! The secret key is read only from the `VIPER_SIGNING_KEY` environment variable (64 hex digits;
//! several, comma-separated, to sign with each while rotating keys), so it never has to sit in a
//! file. Documents expire ([`DEFAULT_EXPIRY_DAYS`] unless `--expires-days` says otherwise) so an
//! old copy can't be served forever; renew and re-sign them before then. See `docs/releasing.md`.

use std::path::{Path, PathBuf};
use std::process::exit;

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use serde::Deserialize;
use viper_patch::signed::{
    self, hex, sha256_hex, unhex, FileEntry, StoreIndex, StoreMod, UpdateManifest, KIND_STORE, KIND_UPDATE, PLATFORM,
};

const HELP: &str = "\
viper-release: sign VIper updates and the mod store index

  viper-release keygen [--public FILE]          new key pair; the secret key (hex) goes to stdout,
                                                the public key to FILE (default keys/update.pub)
  viper-release update-manifest --version V --zip ZIP --zip-url URL --out FILE [--expires-days N]
                                                (or --base-url URL <package-dir>: one asset per file)
  viper-release add-test --groups RANGES --release TEST FILE
  viper-release mark-bad FILE VERSION...   add known-bad launcher versions (they move to a newer good
                                           release at start; update-manifest keeps them with --keep-bad-from)
                                                add the release of manifest TEST to manifest FILE as a
                                                test release for ab_group RANGES (hex, comma-separated:
                                                0000-3fff,a7c0); then sign FILE
  viper-release store-index --source FILE --tag TAG --out FILE [--expires-days N]
  viper-release renew [--expires-days N] FILE...  move a document's expiry to N days from now
  viper-release sign FILE...                    sign with the key(s) in $VIPER_SIGNING_KEY
                                                (a store-only key from keys/store.pub signs only
                                                store indexes)
  viper-release verify FILE...                  check FILE.sig with the built-in public keys
";

/// How long a document stays valid unless `--expires-days` says otherwise.
const DEFAULT_EXPIRY_DAYS: u64 = 180;

/// Files in a package that belong to the user once installed.
const USER_FILES: &[&str] = &["viper.toml"];

fn fail(m: impl std::fmt::Display) -> ! {
    eprintln!("viper-release: {m}");
    exit(1)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        print!("{HELP}");
        exit(2)
    };
    let rest = &args[1..];
    match cmd.as_str() {
        "keygen" => keygen(rest),
        "update-manifest" => update_manifest(rest),
        "add-test" => add_test(rest),
        "mark-bad" => mark_bad(rest),
        "store-index" => store_index(rest),
        "renew" => renew(rest),
        "sign" => rest.iter().for_each(|f| sign(Path::new(f))),
        "verify" => rest.iter().for_each(|f| verify(Path::new(f))),
        "-h" | "--help" => print!("{HELP}"),
        c => fail(format!("unknown command {c}\n\n{HELP}")),
    }
}

/// `--name value` options, and the positional arguments.
fn options(args: &[String], names: &[&str]) -> (Vec<(String, String)>, Vec<String>) {
    let (mut opts, mut pos) = (Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if let Some(n) = a.strip_prefix("--") {
            if !names.contains(&n) {
                fail(format!("unknown option --{n}"));
            }
            let v = it.next().unwrap_or_else(|| fail(format!("--{n} needs a value")));
            opts.push((n.to_string(), v.clone()));
        } else {
            pos.push(a.clone());
        }
    }
    (opts, pos)
}

fn opt<'a>(opts: &'a [(String, String)], n: &str) -> Option<&'a str> {
    opts.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str())
}

fn need<'a>(opts: &'a [(String, String)], n: &str) -> &'a str {
    opt(opts, n).unwrap_or_else(|| fail(format!("--{n} is required")))
}

fn keygen(args: &[String]) {
    let (opts, _) = options(args, &["public"]);
    let public = PathBuf::from(opt(&opts, "public").unwrap_or("keys/update.pub"));
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).unwrap_or_else(|e| fail(format!("no system randomness: {e}")));
    let key = SigningKey::from_bytes(&seed);
    std::fs::write(&public, format!("{}\n", hex(key.verifying_key().as_bytes())))
        .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", public.display())));
    println!("{}", hex(&seed));
    eprintln!(
        "viper-release: public key written to {}; the secret key is on stdout: store it somewhere safe, never in the repository",
        public.display()
    );
}

/// The `kind` a document names, if it is TOML with one.
fn doc_kind(doc: &[u8]) -> Option<String> {
    let v = toml::from_str::<toml::Value>(std::str::from_utf8(doc).ok()?).ok()?;
    v.get("kind").and_then(|k| k.as_str()).map(str::to_string)
}

/// The public keys installed copies accept for a document of `kind`.
fn trusted_keys(kind: Option<&str>) -> Vec<VerifyingKey> {
    match kind {
        Some(KIND_STORE) => signed::store_keys(),
        _ => signed::release_keys(),
    }
}

/// Checks that every key may sign a document of `kind`: release keys sign anything, store-only
/// keys sign store indexes only.
fn check_signing_keys(keys: &[SigningKey], kind: Option<&str>) -> Result<(), String> {
    let release = signed::release_keys();
    let store_only = signed::store_only_keys();
    for k in keys {
        let public = k.verifying_key();
        if release.contains(&public) {
            continue;
        }
        if store_only.contains(&public) {
            if kind == Some(KIND_STORE) {
                continue;
            }
            return Err("VIPER_SIGNING_KEY holds the store-only key (keys/store.pub): it signs store indexes only, \
                        never an update manifest; use a release key"
                .into());
        }
        return Err("VIPER_SIGNING_KEY holds a key that is in neither keys/update.pub nor keys/store.pub, \
                    which installed copies trust"
            .into());
    }
    Ok(())
}

fn signing_keys() -> Vec<SigningKey> {
    let text = std::env::var("VIPER_SIGNING_KEY").unwrap_or_else(|_| fail("VIPER_SIGNING_KEY is not set"));
    text.split(',')
        .map(|t| {
            let seed: [u8; 32] = unhex(t)
                .ok()
                .and_then(|b| b.try_into().ok())
                .unwrap_or_else(|| fail("VIPER_SIGNING_KEY must be 64 hex digits (several: comma-separated)"));
            SigningKey::from_bytes(&seed)
        })
        .collect()
}

fn expiry(opts: &[(String, String)]) -> u64 {
    let days = opt(opts, "expires-days").map_or(DEFAULT_EXPIRY_DAYS, |d| {
        d.parse()
            .ok()
            .filter(|&d| (1..=3650).contains(&d))
            .unwrap_or_else(|| fail("--expires-days takes 1 to 3650"))
    });
    signed::now() + days * 86_400
}

fn renew(args: &[String]) {
    let (opts, files) = options(args, &["expires-days"]);
    let expires = expiry(&opts);
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap_or_else(|e| fail(format!("cannot read {f}: {e}")));
        let mut v: toml::Table = toml::from_str(&text).unwrap_or_else(|e| fail(format!("{f}: {e}")));
        if v.get("expires").is_none() {
            fail(format!("{f} has no `expires`"));
        }
        v.insert("expires".into(), toml::Value::Integer(expires as i64));
        if v.get("kind").and_then(|k| k.as_str()) == Some(signed::KIND_UPDATE) {
            // A renewed manifest is newer than the one it replaces, even for the same version.
            v.insert("issued".into(), toml::Value::Integer(signed::now() as i64));
        }
        if let Some(serial) = v.get("serial").and_then(|s| s.as_integer()) {
            // A renewed store index is a new index: it must not be older than the one it replaces.
            v.insert("serial".into(), toml::Value::Integer(serial.max(signed::now() as i64)));
        }
        std::fs::write(&f, toml::to_string(&v).unwrap_or_else(|e| fail(e))).unwrap_or_else(|e| fail(format!("cannot write {f}: {e}")));
        eprintln!("renewed {f}; sign it again");
    }
}

fn sig_path(f: &Path) -> PathBuf {
    let mut s = f.as_os_str().to_owned();
    s.push(".sig");
    PathBuf::from(s)
}

fn sign(f: &Path) {
    let keys = signing_keys();
    let doc = std::fs::read(f).unwrap_or_else(|e| fail(format!("cannot read {}: {e}", f.display())));
    check_signing_keys(&keys, doc_kind(&doc).as_deref()).unwrap_or_else(|e| fail(format!("{}: {e}", f.display())));
    let sig: String = keys.iter().map(|k| format!("{}\n", hex(&k.sign(&doc).to_bytes()))).collect();
    // Check it the way viper-patch will, including the document's own rules.
    let parsed = match toml::from_str::<toml::Value>(std::str::from_utf8(&doc).unwrap_or("")) {
        Ok(v) => v.get("kind").and_then(|k| k.as_str()).map(str::to_string),
        Err(_) => None,
    };
    let checked = match parsed.as_deref() {
        Some(KIND_UPDATE) => {
            signed::parse_update(&doc, sig.as_bytes(), &signed::release_keys(), signed::now()).and_then(|m| {
                if m.notes.trim().is_empty() {
                    return Err("update manifest `notes` is empty; add a `## v<version>` entry to CHANGELOG.md (or pass --notes)".into());
                }
                for t in &m.tests {
                    if t.notes.trim().is_empty() {
                        return Err(format!("test release `{}` has empty `notes`; add a `## v{}` entry to CHANGELOG.md", t.version, t.version));
                    }
                }
                Ok(())
            })
        }
        Some(KIND_STORE) => signed::parse_store(&doc, sig.as_bytes(), &signed::store_keys(), signed::now()).map(|_| ()),
        _ => Err(format!("{} is neither an update manifest nor a store index", f.display())),
    };
    checked.unwrap_or_else(|e| fail(format!("{}: {e}", f.display())));
    std::fs::write(sig_path(f), sig).unwrap_or_else(|e| fail(format!("cannot write the signature: {e}")));
    eprintln!("signed {}", f.display());
}

fn verify(f: &Path) {
    let doc = std::fs::read(f).unwrap_or_else(|e| fail(format!("cannot read {}: {e}", f.display())));
    let sig = std::fs::read(sig_path(f)).unwrap_or_else(|e| fail(format!("cannot read the signature: {e}")));
    let keys = trusted_keys(doc_kind(&doc).as_deref());
    signed::verify(&doc, &sig, &keys).unwrap_or_else(|e| fail(format!("{}: {e}", f.display())));
    println!("{}: good signature", f.display());
}

/// The release asset name of a package file: its file name (assets are flat).
fn asset_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| fail(format!("cannot list {}: {e}", dir.display())))
        .map(|e| e.unwrap_or_else(|e| fail(e)))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if e.path().is_dir() {
            walk(&e.path(), &r, out);
        } else {
            out.push((r, e.path()));
        }
    }
}

fn extract_changelog_section(changelog: &str, version: &str) -> Option<String> {
    let target = format!("## v{version}");
    let mut lines = changelog.lines();
    let mut found = false;
    for line in &mut lines {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(&target) {
            if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('-') || rest.starts_with('–') {
                found = true;
                break;
            }
        }
    }
    if !found {
        return None;
    }
    let mut section = Vec::new();
    let mut summary = Vec::new();
    for line in lines {
        if line.trim_start().starts_with("## ") {
            break;
        }
        // `> ...` lines are the short release summary shown in the launcher's
        // update card; prefer it over the detailed bullets when present.
        if let Some(rest) = line.trim().strip_prefix('>') {
            let rest = rest.trim().replace("**", "");
            if !rest.is_empty() {
                summary.push(rest);
            }
            continue;
        }
        let cleaned = line
            .trim()
            .trim_start_matches('-')
            .trim()
            .replace("**", "");
        if !cleaned.is_empty() {
            section.push(cleaned);
        }
    }
    if !summary.is_empty() {
        Some(summary.join(" "))
    } else if section.is_empty() {
        None
    } else {
        Some(section.join(" "))
    }
}

fn require_changelog_notes(version: &str, changelog_opt: Option<&str>) -> String {
    let path = changelog_opt
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("CHANGELOG.md"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        fail(format!(
            "cannot read {} ({e}); every release must document `## v{version}` in CHANGELOG.md",
            path.display()
        ))
    });
    extract_changelog_section(&text, version).unwrap_or_else(|| {
        fail(format!(
            "{} is missing a non-empty `## v{version}` section; add one before building a release manifest",
            path.display()
        ))
    })
}

fn update_manifest(args: &[String]) {
    let (opts, pos) = options(
        args,
        &["version", "base-url", "zip", "zip-url", "out", "notes", "changelog", "expires-days", "bad", "keep-bad-from"],
    );
    let version = need(&opts, "version");
    semver::Version::parse(version).unwrap_or_else(|e| fail(format!("--version {version}: {e}")));
    let changelog_notes = require_changelog_notes(version, opt(&opts, "changelog"));
    let notes = opt(&opts, "notes")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or(changelog_notes);
    let entry = |rel: String, data: &[u8], url: String| {
        signed::check_rel_path(&rel).unwrap_or_else(|e| fail(e));
        FileEntry {
            url,
            sha256: sha256_hex(data),
            size: data.len() as u64,
            keep: USER_FILES.contains(&rel.as_str()),
            optional: rel.starts_with("mods/"),
            path: rel,
            member: None,
            archive_sha256: None,
            archive_size: None,
        }
    };
    let mut entries = Vec::new();
    match (opt(&opts, "zip"), pos.as_slice()) {
        // The release download: every file in the zip, taken out of it by the updater.
        (Some(zip_path), []) => {
            use std::io::Read;
            let url = need(&opts, "zip-url").to_string();
            let zip = std::fs::read(zip_path).unwrap_or_else(|e| fail(format!("cannot read {zip_path}: {e}")));
            let mut z = zip::ZipArchive::new(std::io::Cursor::new(&zip)).unwrap_or_else(|e| fail(format!("{zip_path}: {e}")));
            for i in 0..z.len() {
                let mut f = z.by_index(i).unwrap_or_else(|e| fail(format!("{zip_path}: {e}")));
                if f.is_dir() {
                    continue;
                }
                let name = f.name().replace('\\', "/");
                let mut data = Vec::new();
                f.read_to_end(&mut data)
                    .unwrap_or_else(|e| fail(format!("{zip_path}: {name}: {e}")));
                let mut e = entry(name.clone(), &data, url.clone());
                e.member = Some(name);
                e.archive_sha256 = Some(sha256_hex(&zip));
                e.archive_size = Some(zip.len() as u64);
                entries.push(e);
            }
        }
        // A folder laid out like an install, each file its own release asset.
        (None, [dir]) => {
            let base = need(&opts, "base-url").trim_end_matches('/');
            let mut files = Vec::new();
            walk(Path::new(dir), "", &mut files);
            let mut assets = std::collections::BTreeSet::new();
            for (rel, path) in files {
                if !assets.insert(asset_name(&rel).to_ascii_lowercase()) {
                    fail(format!("two package files would share the release asset name {}", asset_name(&rel)));
                }
                let data = std::fs::read(&path).unwrap_or_else(|e| fail(format!("cannot read {}: {e}", path.display())));
                let url = format!("{base}/{}", asset_name(&rel));
                entries.push(entry(rel, &data, url));
            }
        }
        _ => fail("give either --zip FILE --zip-url URL, or --base-url URL and one package folder"),
    }
    let m = UpdateManifest {
        kind: KIND_UPDATE.into(),
        format: signed::FORMAT,
        expires: expiry(&opts),
        issued: signed::now(),
        version: version.into(),
        platform: PLATFORM.into(),
        abi: viper_layout::ABI_VERSION,
        notes,
        bad: bad_list(&opts),
        files: entries,
        tests: Vec::new(),
    };
    if m.is_bad(&m.version) {
        fail(format!("{} is in the known-bad list: it can't be released", m.version));
    }
    write_toml(Path::new(need(&opts, "out")), &m);
}

/// The known-bad list for a new manifest: `--keep-bad-from FILE` (the live manifest it replaces,
/// so regenerating never drops the list) plus `--bad V[,V...]`.
fn bad_list(opts: &[(String, String)]) -> Vec<String> {
    let mut bad: Vec<String> = opt(opts, "keep-bad-from").map(|f| read_manifest(f).bad).unwrap_or_default();
    if let Some(list) = opt(opts, "bad") {
        bad.extend(list.split(',').map(|v| v.trim().to_string()).filter(|v| !v.is_empty()));
    }
    normalize_bad(bad)
}

fn normalize_bad(mut bad: Vec<String>) -> Vec<String> {
    for v in &bad {
        semver::Version::parse(v).unwrap_or_else(|e| fail(format!("known-bad version {v}: {e}")));
    }
    bad.sort_by(|a, b| semver::Version::parse(a).unwrap().cmp(&semver::Version::parse(b).unwrap()));
    bad.dedup();
    bad
}

/// `mark-bad FILE VERSION...`: adds versions to a manifest's known-bad list (sign it afterwards).
/// Copies running one of them move to the newest good release for their channel at start.
fn mark_bad(args: &[String]) {
    let [file, versions @ ..] = args else {
        fail("give the manifest and the versions to mark as known-bad")
    };
    if versions.is_empty() {
        fail("give at least one version to mark as known-bad");
    }
    let mut m = read_manifest(file);
    let before = m.bad.len();
    m.bad.extend(versions.iter().cloned());
    m.bad = normalize_bad(std::mem::take(&mut m.bad));
    if m.is_bad(&m.version) || m.tests.iter().any(|t| m.is_bad(&t.version)) {
        fail("a release this manifest offers would be known-bad: publish a fixed one first");
    }
    write_toml(Path::new(file), &m);
    println!("{file}: known-bad {:?} ({} added); sign it before uploading", m.bad, m.bad.len() - before);
}

fn read_manifest(f: &str) -> UpdateManifest {
    let text = std::fs::read_to_string(f).unwrap_or_else(|e| fail(format!("cannot read {f}: {e}")));
    toml::from_str(&text).unwrap_or_else(|e| fail(format!("{f}: {e}")))
}

/// Adds the release of one manifest (written with `update-manifest`) to another as a test release.
fn add_test(args: &[String]) {
    let (opts, pos) = options(args, &["groups", "release"]);
    let [file] = pos.as_slice() else {
        fail("give one manifest to add the test release to")
    };
    let groups: Vec<String> = need(&opts, "groups")
        .split(',')
        .map(|g| g.trim().to_ascii_lowercase())
        .collect();
    for g in &groups {
        viper_patch::ab::parse_range(g).unwrap_or_else(|e| fail(e));
    }
    let t = read_manifest(need(&opts, "release"));
    let mut m = read_manifest(file);
    if !t.tests.is_empty() {
        fail("the test release's manifest has test releases of its own");
    }
    if !signed::is_newer(&t.version, &m.version) {
        fail(format!(
            "test release {} is not newer than {}, the release for everyone: no copy would take it",
            t.version, m.version
        ));
    }
    // Replacing a test release of the same version (to change its groups) is fine.
    m.tests.retain(|x| x.version != t.version);
    m.tests.push(signed::TestRelease {
        groups,
        version: t.version,
        abi: t.abi,
        notes: t.notes,
        files: t.files,
    });
    write_toml(Path::new(file), &m);
}

/// A store entry as kept in the repository: either complete, or with `path` (a file built with
/// the release), from which `sha256` and `size` are filled in and `{tag}` in `url` is replaced.
#[derive(Deserialize)]
struct SourceMod {
    id: String,
    name: String,
    version: String,
    author: String,
    description: String,
    file: String,
    url: String,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    abi: u32,
    #[serde(default)]
    framework: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    license: String,
    /// A beta build for players who opted in (`signed::StoreMod::beta`).
    #[serde(default)]
    beta: Option<signed::BetaBuild>,
}

#[derive(Deserialize)]
struct Source {
    #[serde(default, rename = "mod")]
    mods: Vec<SourceMod>,
    #[serde(default, rename = "vise_mod")]
    vise_mods: Vec<SourceMod>,
    #[serde(default)]
    revoked: Vec<signed::Revoked>,
    /// Mods merged into another one (`[[replaced]]`, see `signed::Replaced`).
    #[serde(default)]
    replaced: Vec<signed::Replaced>,
}

fn store_index(args: &[String]) {
    let (opts, _) = options(args, &["source", "tag", "out", "expires-days"]);
    let src_path = need(&opts, "source");
    let tag = need(&opts, "tag");
    let text = std::fs::read_to_string(src_path).unwrap_or_else(|e| fail(format!("cannot read {src_path}: {e}")));
    let src: Source = toml::from_str(&text).unwrap_or_else(|e| fail(format!("{src_path}: {e}")));
    let base = Path::new(src_path).parent().unwrap_or(Path::new("."));
    let convert = |m: SourceMod, force_vise: bool| {
        let (sha256, size) = match (&m.path, m.sha256, m.size) {
            (Some(p), _, _) => {
                let p = if p.is_relative() { base.join("..").join(p) } else { p.clone() };
                let data = std::fs::read(&p).unwrap_or_else(|e| fail(format!("{}: cannot read {}: {e}", m.id, p.display())));
                (sha256_hex(&data), data.len() as u64)
            }
            (None, Some(s), Some(n)) => (s, n),
            _ => fail(format!("{}: give either `path` or both `sha256` and `size`", m.id)),
        };
        let framework = if force_vise || m.framework.eq_ignore_ascii_case("vise") {
            "vise".to_string()
        } else {
            "viper".to_string()
        };
        StoreMod {
            id: m.id,
            name: m.name,
            version: m.version,
            author: m.author,
            description: m.description,
            file: m.file,
            url: m.url.replace("{tag}", tag),
            sha256,
            size,
            abi: if framework == "vise" { 0 } else { m.abi },
            framework,
            source: m.source,
            license: m.license,
            beta: m.beta.map(|b| signed::BetaBuild { url: b.url.replace("{tag}", tag), ..b }),
        }
    };
    let mut mods = Vec::new();
    let mut vise_mods = Vec::new();
    for m in src.mods {
        let sm = convert(m, false);
        if sm.is_vise() {
            vise_mods.push(sm);
        } else {
            mods.push(sm);
        }
    }
    for m in src.vise_mods {
        vise_mods.push(convert(m, true));
    }
    write_toml(
        Path::new(need(&opts, "out")),
        &StoreIndex {
            kind: KIND_STORE.into(),
            format: signed::FORMAT,
            expires: expiry(&opts),
            // The time: always newer than any index before it (and never far ahead of it, which
            // would lock out the indexes after it).
            serial: signed::now(),
            mods,
            vise_mods,
            revoked: src.revoked,
            replaced: src.replaced,
        },
    );
}

fn write_toml<T: serde::Serialize>(out: &Path, v: &T) {
    let text = toml::to_string(v).unwrap_or_else(|e| fail(e));
    std::fs::write(out, text).unwrap_or_else(|e| fail(format!("cannot write {}: {e}", out.display())));
    eprintln!("wrote {}", out.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_changelog_section_and_rejects_missing_or_empty() {
        let md = "# Changelog\n\n## v0.2.15 - 2026-11-29\n- **VIctory Version Picker**: Pick any upstream release.\n- Cached in one request.\n\n## v0.2.14 - 2026-11-29\n\n## v0.2.13 - 2026-11-29\n- Older entry.\n";
        assert_eq!(
            extract_changelog_section(md, "0.2.15").as_deref(),
            Some("VIctory Version Picker: Pick any upstream release. Cached in one request.")
        );
        assert_eq!(extract_changelog_section(md, "0.2.14"), None);
        assert_eq!(extract_changelog_section(md, "0.2.1"), None);
        assert_eq!(extract_changelog_section(md, "0.2.13").as_deref(), Some("Older entry."));
    }
}

#[cfg(test)]
mod key_tests {
    use super::*;

    #[test]
    fn store_only_keys_never_sign_update_manifests() {
        // A key that is in neither list is refused for everything.
        let stranger = SigningKey::from_bytes(&[3u8; 32]);
        assert!(check_signing_keys(&[stranger.clone()], Some(KIND_STORE)).is_err());
        assert!(check_signing_keys(&[stranger], Some(KIND_UPDATE)).is_err());
        assert!(check_signing_keys(&[], Some(KIND_UPDATE)).is_ok());
    }

    #[test]
    fn trusted_keys_by_kind() {
        assert_eq!(trusted_keys(Some(KIND_UPDATE)), signed::release_keys());
        assert_eq!(trusted_keys(None), signed::release_keys());
        assert_eq!(trusted_keys(Some(KIND_STORE)), signed::store_keys());
        for k in signed::store_only_keys() {
            assert!(!trusted_keys(Some(KIND_UPDATE)).contains(&k));
        }
        assert_eq!(doc_kind(b"kind = \"viper-store\"\n").as_deref(), Some(KIND_STORE));
        assert_eq!(doc_kind(b"not toml ["), None);
    }
}
