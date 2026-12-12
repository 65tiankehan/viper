//! Loader mode "asi": VIper without patching the game.
//!
//! The runtimes VIper starts load the DLLs in a mods folder of their own (`%LOCALAPPDATA%\victory\mods`
//! for VIctory and FoxHound, `%LOCALAPPDATA%\darner\mods` for Darner with `DARNER_MODS=1`,
//! `%LOCALAPPDATA%\larp\mods` for LARP and LARP (AMD)). In this mode the launcher puts
//! `viper_asi.dll` ([`STUB_FILE`]) into each of them and `viper_core.dll` into the VIper folder's
//! `core` folder ([`install`]), stages what it would have linked into the VIper folder's `mods`
//! folder ([`stage`]), and starts the runtime on the game's own, untouched executable. In the game,
//! the stub starts the core, which links the staged mods into the running game
//! (`loader/core`, `docs/architecture.md`, "Without patching").
//!
//! The game executable is never written, so a runtime that checks its hash (VIctory's
//! `RETAIL_BUILD`) runs it as it is. Nothing here changes the patcher's own path: the mode is off
//! unless [`enabled`].

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::mods::{self, ModFile};

/// What a runtime's mods folder gets. A `.dll` name: FoxHound loads only `*.dll` from its folder.
pub const STUB_FILE: &str = "viper_asi.dll";
/// The core, in `<VIper folder>\core`.
pub const CORE_FILE: &str = "viper_core.dll";
/// For a runtime without a mods folder that imports XInput (ReVIctory, VIctory-xmem, VODKA): this
/// DLL beside its executable forwards XInput to the system's and starts VIper (`loader/proxy`).
pub const PROXY_FILE: &str = "xinput1_4.dll";
/// `<VIper folder>\loader.txt` holding `asi` turns the mode on (as `VIPER_LOADER=asi` does).
pub const MODE_FILE: &str = "loader.txt";

/// `viper_asi.dll`, when it was built before this patcher (`build.sh`).
#[cfg(viper_asi_stub)]
pub fn stub() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_ASI_STUB_PATH")))
}
#[cfg(not(viper_asi_stub))]
pub fn stub() -> Option<&'static [u8]> {
    None
}

/// `viper_core.dll`, when it was built before this patcher (`build.sh`).
#[cfg(viper_asi_core)]
pub fn core() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_ASI_CORE_PATH")))
}
#[cfg(not(viper_asi_core))]
pub fn core() -> Option<&'static [u8]> {
    None
}

/// The `xinput1_4.dll` proxy, when it was built before this patcher (`build.sh`).
#[cfg(viper_asi_proxy)]
pub fn proxy() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_ASI_PROXY_PATH")))
}
#[cfg(not(viper_asi_proxy))]
pub fn proxy() -> Option<&'static [u8]> {
    None
}

/// The VIper folder: `%VIPER_HOME%`, else `%LOCALAPPDATA%\VIper` (where the stub looks too).
pub fn home() -> Option<PathBuf> {
    home_from(&|k| std::env::var_os(k))
}

fn home_from(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(h) = env("VIPER_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(h));
    }
    env("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|l| PathBuf::from(l).join("VIper"))
}

/// Whether the launcher uses loader mode "asi": `VIPER_LOADER=asi`, or [`MODE_FILE`] in the VIper
/// folder says `asi`. `VIPER_LOADER=patch` turns it off whatever the file says.
pub fn enabled() -> bool {
    enabled_from(&|k| std::env::var_os(k), home().as_deref())
}

fn enabled_from(env: &dyn Fn(&str) -> Option<OsString>, home: Option<&Path>) -> bool {
    match env("VIPER_LOADER").map(|v| v.to_string_lossy().trim().to_ascii_lowercase()) {
        Some(v) if v == "asi" => return true,
        Some(v) if v == "patch" => return false,
        _ => {}
    }
    home.and_then(|h| std::fs::read_to_string(h.join(MODE_FILE)).ok())
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("asi"))
}

/// The runtimes' mods folders the stub goes into: VIctory's (`%VICTORY_HOME%` or
/// `%LOCALAPPDATA%\victory`), Darner's (`%DARNER_HOME%` or `%LOCALAPPDATA%\darner`) and LARP's
/// (`%LOCALAPPDATA%\larp`), each `\mods`. A folder that is a link to another (VIctory's and Darner's
/// often are) is listed once.
pub fn runtime_mod_dirs() -> Vec<PathBuf> {
    runtime_mod_dirs_from(&|k| std::env::var_os(k))
}

fn runtime_mod_dirs_from(env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let local = env("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut out: Vec<PathBuf> = Vec::new();
    for (home_var, name) in [
        ("VICTORY_HOME", Some("victory")),
        ("DARNER_HOME", Some("darner")),
        ("", Some("larp")),
    ] {
        let root = env(home_var)
            .filter(|v| !home_var.is_empty() && !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| Some(local.as_ref()?.join(name?)));
        let Some(root) = root else { continue };
        let dir = root.join("mods");
        let same = |a: &Path, b: &Path| match (
            std::fs::canonicalize(a.parent().unwrap_or(a)),
            std::fs::canonicalize(b.parent().unwrap_or(b)),
        ) {
            (Ok(x), Ok(y)) => x == y,
            _ => a == b,
        };
        if !out.iter().any(|o| same(o, &dir)) {
            out.push(dir);
        }
    }
    out
}

/// Strings only a runtime that loads a mods folder carries (its log lines about loading one):
/// VIctory's `(victory\mods)`, Darner's `(darner\mods)`, LARP's `larp::mods`.
const MODS_FOLDER_MARKERS: [&[u8]; 3] = [b"(victory\\mods)", b"(darner\\mods)", b"larp::mods"];

/// Whether the runtime executable `bytes` loads DLLs from a mods folder (so the stub can start
/// VIper in it). ReVIctory 0.2.0 and VIctory-xmem 0.1.0 don't.
pub fn runtime_loads_mods(bytes: &[u8]) -> bool {
    MODS_FOLDER_MARKERS.iter().any(|m| bytes.windows(m.len()).any(|w| w == *m))
}

/// Whether the runtime executable `bytes` imports `xinput1_4.dll` (so [`PROXY_FILE`] beside it is
/// loaded with it).
pub fn runtime_imports_xinput(bytes: &[u8]) -> bool {
    crate::pe::Pe::parse(bytes)
        .and_then(|pe| pe.imports(bytes))
        .is_ok_and(|imps| imps.iter().any(|(dll, _, _)| dll.eq_ignore_ascii_case(PROXY_FILE)))
}

/// Whether `bytes` is VIper's proxy (any version): it names `viper_core_start`.
pub fn is_our_proxy(bytes: &[u8]) -> bool {
    const MARK: &[u8] = b"viper_core_start\0";
    bytes.windows(MARK.len()).any(|w| w == MARK)
}

/// Puts the proxy beside `runtime_exe`. Refuses to replace an `xinput1_4.dll` that is not VIper's
/// (a player's own, a controller fix): the caller patches the game instead.
pub fn install_proxy(runtime_exe: &Path, proxy: &[u8]) -> Result<PathBuf, String> {
    let dir = runtime_exe.parent().ok_or("the runtime has no folder")?;
    let dest = dir.join(PROXY_FILE);
    if let Ok(have) = std::fs::read(&dest) {
        if !is_our_proxy(&have) {
            return Err(format!("{} is somebody else's; VIper leaves it alone", dest.display()));
        }
    }
    put(&dest, proxy)?;
    Ok(dest)
}

/// What the runtime is started with in this mode, on top of what it gets anyway: Darner loads
/// its mods folder only with `DARNER_MODS=1` (the others always do).
pub fn runtime_env() -> Vec<(&'static str, &'static str)> {
    vec![("DARNER_MODS", "1")]
}

/// Writes `bytes` to `path` unless it holds them already (beside it, then renamed over it).
/// `Ok(false)`: unchanged.
fn put(path: &Path, bytes: &[u8]) -> Result<bool, String> {
    if std::fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(false);
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| crate::fetch::format_io_error("cannot create", p, &e))?;
    }
    let tmp = path.with_extension("viper.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| crate::fetch::format_io_error("cannot write", &tmp, &e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        crate::fetch::format_io_error("cannot write", path, &e)
    })?;
    Ok(true)
}

/// What [`install`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Installed {
    /// The core's path, and whether it was written now.
    pub core: PathBuf,
    pub core_written: bool,
    /// Each runtime mods folder's stub, and whether it was written now.
    pub stubs: Vec<(PathBuf, bool)>,
    /// Folders the stub could not be put into (a runtime still running has it open), with why.
    pub failed: Vec<(PathBuf, String)>,
}

/// Puts `core` into `<home>\core` and `stub` into each of `dirs`. A stub that can't be replaced
/// (a running game has it loaded) is reported in [`Installed::failed`]; the old one still starts
/// the new core, which is what changes.
pub fn install(home: &Path, dirs: &[PathBuf], core: &[u8], stub: &[u8]) -> Result<Installed, String> {
    let core_path = home.join("core").join(CORE_FILE);
    let core_written = put(&core_path, core)?;
    let mut out = Installed {
        core: core_path,
        core_written,
        ..Default::default()
    };
    for d in dirs {
        let p = d.join(STUB_FILE);
        match put(&p, stub) {
            Ok(w) => out.stubs.push((p, w)),
            Err(e) => out.failed.push((d.clone(), e)),
        }
    }
    Ok(out)
}

/// Stages what `viper-patch` would link for the game in `game_dir` ([`mods::to_link`]: the mods
/// folder, seeded with the built-in mods, the hot-reload host when the game has a `hotreload`
/// folder, native DLLs and the mods hot reload runs left out) into `staged`: each as
/// `NN_<name>.dll` with its checked settings as `NN_<name>.toml`, `NN` its place in the chain.
/// Other `.dll`/`.toml` files there are removed. Returns the staged mods' names, in order.
pub fn stage(game_dir: &Path, staged: &Path) -> Result<Vec<String>, String> {
    let link = mods::to_link(game_dir)?;
    stage_files(&link, staged)
}

fn stage_files(link: &[ModFile], staged: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(staged).map_err(|e| crate::fetch::format_io_error("cannot create", staged, &e))?;
    let mut keep = Vec::new();
    for (i, m) in link.iter().enumerate() {
        let stem = format!("{i:02}_{}", m.name);
        put(&staged.join(format!("{stem}.dll")), &m.dll)?;
        put(&staged.join(format!("{stem}.toml")), m.config.as_bytes())?;
        keep.push(format!("{stem}.dll").to_ascii_lowercase());
        keep.push(format!("{stem}.toml").to_ascii_lowercase());
    }
    if let Ok(rd) = std::fs::read_dir(staged) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            let ours = n.ends_with(".dll") || n.ends_with(".toml");
            if ours && e.path().is_file() && !keep.contains(&n) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(link.iter().map(|m| m.name.clone()).collect())
}

/// Empties the staged mods folder, so a stub left in a runtime's mods folder (or the proxy beside
/// it) finds nothing to link: the launcher does this whenever it starts a game any other way
/// (patched, or without mods). Returns how many files it removed.
pub fn unstage() -> usize {
    let Some(home) = home() else { return 0 };
    unstage_dir(&home.join("mods"))
}

fn unstage_dir(staged: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(staged) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if (name.ends_with(".dll") || name.ends_with(".toml")) && e.path().is_file() && std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// Everything the launcher does before it starts the runtime in this mode: the core and stubs
/// installed, the mods staged into `<VIper folder>\mods`. Returns a line for the log.
pub fn prepare(game_dir: &Path) -> Result<String, String> {
    let home = home().ok_or("no %LOCALAPPDATA% to keep VIper's loader in")?;
    let (Some(core), Some(stub)) = (core(), stub()) else {
        return Err("this VIper was built without its runtime loader (viper_asi.dll, viper_core.dll)".into());
    };
    let dirs = runtime_mod_dirs();
    let inst = install(&home, &dirs, core, stub)?;
    let staged = stage(game_dir, &home.join("mods"))?;
    let mut line = format!(
        "loader         asi: {} mod(s) staged in {}, core {}, stub in {}",
        staged.len(),
        home.join("mods").display(),
        if inst.core_written { "updated" } else { "up to date" },
        inst.stubs
            .iter()
            .map(|(p, _)| p.parent().unwrap_or(p).display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (d, e) in &inst.failed {
        line.push_str(&format!("\nloader         could not put the stub into {}: {e}", d.display()));
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("viper-asi-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn home_and_mode() {
        assert_eq!(
            home_from(&env_of(&[("LOCALAPPDATA", "C:\\L")])),
            Some(PathBuf::from("C:\\L").join("VIper"))
        );
        assert_eq!(
            home_from(&env_of(&[("LOCALAPPDATA", "C:\\L"), ("VIPER_HOME", "D:\\V")])),
            Some(PathBuf::from("D:\\V"))
        );
        assert_eq!(home_from(&env_of(&[])), None);
        let d = tmp("mode");
        assert!(!enabled_from(&env_of(&[]), Some(&d)), "off by default");
        assert!(enabled_from(&env_of(&[("VIPER_LOADER", "ASI")]), Some(&d)));
        std::fs::write(d.join(MODE_FILE), "asi\n").unwrap();
        assert!(enabled_from(&env_of(&[]), Some(&d)), "the file turns it on");
        assert!(!enabled_from(&env_of(&[("VIPER_LOADER", "patch")]), Some(&d)), "the variable wins");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn runtime_folders() {
        let d = runtime_mod_dirs_from(&env_of(&[("LOCALAPPDATA", "/nowhere-l")]));
        assert_eq!(
            d,
            [
                PathBuf::from("/nowhere-l/victory/mods"),
                PathBuf::from("/nowhere-l/darner/mods"),
                PathBuf::from("/nowhere-l/larp/mods")
            ]
        );
        let d = runtime_mod_dirs_from(&env_of(&[("LOCALAPPDATA", "/nowhere-l"), ("DARNER_HOME", "/nowhere-d")]));
        assert_eq!(d[1], PathBuf::from("/nowhere-d/mods"), "a runtime home of its own");
        assert!(runtime_mod_dirs_from(&env_of(&[])).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_runtime_folder_is_listed_once() {
        let d = tmp("link");
        std::fs::create_dir_all(d.join("darner")).unwrap();
        std::os::unix::fs::symlink(d.join("darner"), d.join("victory")).unwrap();
        let s = d.to_string_lossy().into_owned();
        let env = move |k: &str| (k == "LOCALAPPDATA").then(|| OsString::from(&s));
        let dirs = runtime_mod_dirs_from(&env);
        assert_eq!(dirs.len(), 2, "victory is darner: {dirs:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn runtimes_with_a_mods_folder() {
        assert!(runtime_loads_mods(b"..Mod \x00 loaded (victory\\mods)\x00.."));
        assert!(runtime_loads_mods(b"INFO mod (darner\\mods): loaded"));
        assert!(runtime_loads_mods(b"apps\\larp\\src\\mods.rs larp::mods message"));
        assert!(!runtime_loads_mods(b"VICTORY_DATA_DIR mods"), "a bare word is not enough");
    }

    #[test]
    fn proxy_beside_the_runtime_but_never_over_somebody_elses() {
        let d = tmp("proxy");
        let rt = d.join("viper-revictory.exe");
        let ours = b"MZ..viper_core_start\0..v1".to_vec();
        assert_eq!(install_proxy(&rt, &ours).unwrap(), d.join(PROXY_FILE));
        let newer = b"MZ..viper_core_start\0..v2".to_vec();
        install_proxy(&rt, &newer).unwrap();
        assert_eq!(std::fs::read(d.join(PROXY_FILE)).unwrap(), newer, "ours is updated");
        std::fs::write(d.join(PROXY_FILE), b"MZ someone's controller fix").unwrap();
        assert!(install_proxy(&rt, &ours).unwrap_err().contains("somebody else's"));
        assert_eq!(std::fs::read(d.join(PROXY_FILE)).unwrap(), b"MZ someone's controller fix");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn unstaging_leaves_nothing_to_link() {
        let d = tmp("unstage");
        std::fs::write(d.join("00_a.dll"), b"a").unwrap();
        std::fs::write(d.join("00_a.toml"), b"").unwrap();
        std::fs::write(d.join("notes.txt"), b"x").unwrap();
        assert_eq!(unstage_dir(&d), 2);
        assert!(d.join("notes.txt").exists());
        assert_eq!(unstage_dir(&d.join("missing")), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn installs_and_leaves_unchanged_files_alone() {
        let d = tmp("install");
        let dirs = [d.join("victory").join("mods"), d.join("larp").join("mods")];
        let a = install(&d.join("VIper"), &dirs, b"core1", b"stub1").unwrap();
        assert!(a.core_written && a.stubs.iter().all(|(_, w)| *w) && a.failed.is_empty());
        assert_eq!(std::fs::read(d.join("VIper").join("core").join(CORE_FILE)).unwrap(), b"core1");
        assert_eq!(std::fs::read(dirs[1].join(STUB_FILE)).unwrap(), b"stub1");
        let b = install(&d.join("VIper"), &dirs, b"core1", b"stub1").unwrap();
        assert!(
            !b.core_written && b.stubs.iter().all(|(_, w)| !*w),
            "nothing to write the second time"
        );
        let c = install(&d.join("VIper"), &dirs, b"core2", b"stub1").unwrap();
        assert!(c.core_written);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn stages_in_chain_order_and_removes_the_rest() {
        let d = tmp("stage");
        let staged = d.join("mods");
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("00_gone.dll"), b"old").unwrap();
        std::fs::write(staged.join("00_gone.toml"), b"old").unwrap();
        std::fs::write(staged.join("readme.txt"), b"kept").unwrap();
        let m = |name: &str, dll: &[u8], config: &str| ModFile {
            path: PathBuf::from(name),
            name: name.into(),
            dll: dll.to_vec(),
            config: config.into(),
        };
        let names = stage_files(&[m("zeta", b"z", "[keys]\nmenu = \"F5\"\n"), m("alpha", b"a", "")], &staged).unwrap();
        assert_eq!(names, ["zeta", "alpha"]);
        assert_eq!(
            std::fs::read(staged.join("00_zeta.dll")).unwrap(),
            b"z",
            "the chain order, not the name order"
        );
        assert_eq!(
            std::fs::read_to_string(staged.join("00_zeta.toml")).unwrap(),
            "[keys]\nmenu = \"F5\"\n"
        );
        assert_eq!(std::fs::read(staged.join("01_alpha.dll")).unwrap(), b"a");
        assert!(!staged.join("00_gone.dll").exists() && !staged.join("00_gone.toml").exists());
        assert!(staged.join("readme.txt").exists(), "only dll and toml files are ours");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
