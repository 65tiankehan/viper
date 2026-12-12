//! Finds the user's copy of the game: by contents (the supported build's header timestamp, then the
//! full signature check), not by file name. Looks only in the local folder (next to `viper.exe` /
//! the current folder); if none matches, immediately asks the user to pick the `.exe`.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::check_game;
use viper_layout::game::SUPPORTED;

/// Local folder(s) to search (without duplicates): `viper.exe`'s own folder, and the current
/// working folder if different. Never walks parent folders or subfolders.
fn roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    for d in here.into_iter().chain(std::env::current_dir().ok()) {
        let d = plain(d.canonicalize().unwrap_or(d));
        let windows = std::env::var("SystemRoot").map(|w| w.to_lowercase());
        if windows.is_ok_and(|w| d.to_string_lossy().to_lowercase().starts_with(&w)) {
            continue;
        }
        if !roots.contains(&d) {
            roots.push(d);
        }
    }
    roots
}

/// Without Windows' `\\?\` prefix that `canonicalize` adds (`\\?\C:\Games` → `C:\Games`), so
/// paths read normally and match what the game reports for itself. UNC paths are left alone.
fn plain(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

fn is_exe(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

/// The PE header timestamp, from the first few KB only.
fn timestamp(p: &Path) -> Option<u32> {
    let mut head = [0u8; 4096];
    let n = File::open(p).and_then(|mut f| f.read(&mut head)).ok()?;
    let head = &head[..n];
    let lfanew = u32::from_le_bytes(head.get(0x3c..0x40)?.try_into().ok()?) as usize;
    if head.get(..2)? != b"MZ" || head.get(lfanew..lfanew + 4)? != b"PE\0\0" {
        return None;
    }
    Some(u32::from_le_bytes(head.get(lfanew + 8..lfanew + 12)?.try_into().ok()?))
}

/// The `.exe` files in `dir` and its direct subfolders whose header says they are the supported build.
fn candidates(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if depth > 0 {
                candidates(&p, depth - 1, out);
            }
        } else if is_exe(&p) && timestamp(&p) == Some(SUPPORTED.timestamp) && !out.contains(&p) {
            out.push(p);
        }
    }
}

/// Full check of one file; `Err` says why it is not usable.
fn check(p: &Path) -> Result<(), String> {
    let bytes = std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    check_game(&bytes, &SUPPORTED)
        .map(drop)
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// Checks only the local folder(s) (`depth = 0`) for the supported game executable, without
/// opening a file picker dialog.
pub fn find_local() -> Option<PathBuf> {
    let roots = roots();
    println!("looking for {} in:", SUPPORTED.name);
    for r in &roots {
        println!("  {}", r.display());
    }
    let mut found = Vec::new();
    for r in &roots {
        candidates(r, 0, &mut found);
    }
    for p in &found {
        match check(p) {
            Ok(()) => return Some(p.clone()),
            Err(e) => println!("  skipped {e}"),
        }
    }
    None
}

/// Validates a user-chosen file as the supported game executable.
pub fn validate_game(p: &Path) -> Result<(), String> {
    if !is_exe(p) {
        return Err(format!("{} is not an .exe file. Pick the game executable.", p.display()));
    }
    check(p).map_err(|e| format!("{e} — this patcher supports {} only.", SUPPORTED.name))
}

/// The game's own file name, tried first when a folder is searched.
pub const GAME_EXE_NAME: &str = "game_scarlett_master.exe";

/// How [`resolve_game`] got to the game executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    /// The path given was the game executable itself.
    Exe,
    /// The path was a folder, or another file: the game was found by searching around it.
    Folder,
}

/// How deep [`resolve_game`] looks below the folder it was given.
const RESOLVE_DEPTH: u32 = 3;
/// At most this many folder entries are looked at, so a drive root can't stall the launcher.
const RESOLVE_MAX_ENTRIES: usize = 20_000;
/// The game executable is over 100 MB; a renamed copy smaller than this is not looked into.
const MIN_GAME_BYTES: u64 = 64 << 20;
/// Folders never searched: VIper's own (mods, runtimes, caches) and system folders.
const RESOLVE_SKIP: &[&str] = &[
    "mods",
    "runtimes",
    "runtime",
    "shaders",
    "shadercache",
    "backups",
    "crashdumps",
    "node_modules",
    "$recycle.bin",
    "system volume information",
    "windows",
];

/// A path the player pasted or dropped, as a path: surrounding spaces and quotes removed
/// (Explorer's "Copy as path" adds quotes), `file:///` URLs turned into paths.
pub fn clean_input(text: &str) -> PathBuf {
    let t = text.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let t = t.strip_prefix("file:///").map(|r| r.replace("%20", " ")).unwrap_or_else(|| t.to_string());
    PathBuf::from(t)
}

/// Finds the supported game executable from what the player picked, pasted or dropped: the
/// `.exe` itself, the game's folder, or any file or folder inside it. A folder is searched, with
/// up to three levels of subfolders, then its parent folder (with one level of subfolders), skipping
/// VIper's own folders (`skip`, and folders named like `mods` or `runtimes`). `Err` says what was
/// wrong, in English (the launcher shows its own text for "not found").
pub fn resolve_game(input: &Path, skip: &[PathBuf]) -> Result<(PathBuf, Resolved), String> {
    // Another name: only a file the game's size is opened (opening every .exe can mean a virus
    // scan of each).
    let looks_like = |p: &Path| {
        std::fs::metadata(p).is_ok_and(|m| m.len() >= MIN_GAME_BYTES) && timestamp(p) == Some(SUPPORTED.timestamp)
    };
    resolve_with(input, skip, &looks_like, &check)
}

fn resolve_with(
    input: &Path,
    skip: &[PathBuf],
    looks_like: &dyn Fn(&Path) -> bool,
    is_game: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(PathBuf, Resolved), String> {
    if input.as_os_str().is_empty() {
        return Err("no path given".into());
    }
    let mut first_err = None;
    let dir = if input.is_file() {
        if is_exe(input) {
            match is_game(input) {
                Ok(()) => return Ok((input.to_path_buf(), Resolved::Exe)),
                Err(e) => first_err = Some(e),
            }
        }
        match input.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => return Err(first_err.unwrap_or_else(|| format!("{}: not found", input.display()))),
        }
    } else if input.is_dir() {
        input.to_path_buf()
    } else {
        return Err(format!("{}: no such file or folder", input.display()));
    };
    let skip: Vec<PathBuf> = skip.iter().map(|p| norm(p)).collect();
    let mut budget = RESOLVE_MAX_ENTRIES;
    let mut found = Vec::new();
    search(&dir, RESOLVE_DEPTH, &skip, &[], looks_like, &mut budget, &mut found);
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        let done = [norm(&dir)];
        search(parent, 1, &skip, &done, looks_like, &mut budget, &mut found);
    }
    // The game's own name first, then the rest in the order found (nearest first).
    found.sort_by_key(|p| !file_name_is(p, GAME_EXE_NAME));
    for p in &found {
        if norm(p) == norm(input) {
            continue; // checked above
        }
        match is_game(p) {
            Ok(()) => return Ok((p.clone(), Resolved::Folder)),
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    Err(first_err.unwrap_or_else(|| format!("no {GAME_EXE_NAME} in {}", dir.display())))
}

fn norm(p: &Path) -> PathBuf {
    let p = plain(p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
    PathBuf::from(p.to_string_lossy().to_lowercase())
}

fn file_name_is(p: &Path, name: &str) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
}

/// Breadth-first: the folder's own files before its subfolders', so the nearest copy wins.
fn search(
    dir: &Path,
    depth: u32,
    skip: &[PathBuf],
    done: &[PathBuf],
    looks_like: &dyn Fn(&Path) -> bool,
    budget: &mut usize,
    out: &mut Vec<PathBuf>,
) {
    let mut level = vec![dir.to_path_buf()];
    for d in 0..=depth {
        let mut next = Vec::new();
        for folder in level {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            entries.sort();
            for p in entries {
                if *budget == 0 {
                    return;
                }
                *budget -= 1;
                if p.is_dir() {
                    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if d < depth && !RESOLVE_SKIP.contains(&name.as_str()) {
                        let n = norm(&p);
                        if !skip.contains(&n) && !done.contains(&n) {
                            next.push(p);
                        }
                    }
                } else if is_exe(&p)
                    // VIper's patched copy (game_scarlett_master.viper.exe) is never the game.
                    && !p.to_string_lossy().to_lowercase().ends_with(".viper.exe")
                    && (file_name_is(&p, GAME_EXE_NAME) || looks_like(&p))
                    && !out.contains(&p)
                {
                    out.push(p);
                }
            }
        }
        level = next;
    }
}

/// Finds the game, or asks for it. `Err` when there is none and the user picked nothing usable.
pub fn game() -> Result<PathBuf, String> {
    if let Some(p) = find_local() {
        return Ok(p);
    }
    let roots = roots();
    println!("not found here; pick the game executable.");
    let mut start = roots.first().cloned();
    loop {
        let Some(p) = pick(start.as_deref()) else {
            return Err(format!("no game executable chosen (the patcher supports {} only)", SUPPORTED.name));
        };
        if !is_exe(&p) {
            alert(&format!("{} is not an .exe file. Pick the game executable.", p.display()));
        } else {
            match check(&p) {
                Ok(()) => return Ok(p),
                Err(e) => alert(&format!("{e}\n\nThis patcher supports {} only. Pick another file.", SUPPORTED.name)),
            }
        }
        start = p.parent().map(Path::to_path_buf);
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::{c_void, OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};

    #[repr(C)]
    struct OpenFileNameW {
        struct_size: u32,
        owner: *mut c_void,
        instance: *mut c_void,
        filter: *const u16,
        custom_filter: *mut u16,
        max_cust_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        def_ext: *const u16,
        cust_data: isize,
        hook: *const c_void,
        template_name: *const u16,
        reserved_ptr: *mut c_void,
        reserved: u32,
        flags_ex: u32,
    }

    const OFN_HIDEREADONLY: u32 = 0x4;
    const OFN_NOCHANGEDIR: u32 = 0x8;
    const OFN_PATHMUSTEXIST: u32 = 0x800;
    const OFN_FILEMUSTEXIST: u32 = 0x1000;
    const OFN_DONTADDTORECENT: u32 = 0x0200_0000;
    const OFN_EXPLORER: u32 = 0x8_0000;
    const MB_OK_ICONWARNING: u32 = 0x30;

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(owner: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
    }

    fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain([0]).collect()
    }

    pub fn pick(start: Option<&Path>) -> Option<PathBuf> {
        // Only .exe files are listed; the file name is checked again by the caller.
        let filter: Vec<u16> = "Game executable (*.exe)\0*.exe\0\0".encode_utf16().collect();
        let title = wide("VIper: pick the game executable");
        let dir = start.map(wide);
        let def_ext = wide("exe");
        let mut file = vec![0u16; 32 * 1024];
        let mut ofn = OpenFileNameW {
            struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            // Never pass a cross-thread owner HWND to GetOpenFileNameW (can deadlock modal message loops).
            owner: null_mut(),
            instance: null_mut(),
            filter: filter.as_ptr(),
            custom_filter: null_mut(),
            max_cust_filter: 0,
            filter_index: 1,
            file: file.as_mut_ptr(),
            max_file: file.len() as u32,
            file_title: null_mut(),
            max_file_title: 0,
            initial_dir: dir.as_ref().map_or(null(), |d| d.as_ptr()),
            title: title.as_ptr(),
            flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT,
            file_offset: 0,
            file_extension: 0,
            def_ext: def_ext.as_ptr(),
            cust_data: 0,
            hook: null(),
            template_name: null(),
            reserved_ptr: null_mut(),
            reserved: 0,
            flags_ex: 0,
        };
        unsafe {
            CoInitializeEx(null_mut(), 0x2); // apartment-threaded, as the dialog wants
            if GetOpenFileNameW(&mut ofn) == 0 {
                return None;
            }
        }
        let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
        Some(OsString::from_wide(&file[..len]).into())
    }

    pub fn alert(text: &str) {
        eprintln!("{text}");
        let (text, caption) = (wide(text), wide("VIper"));
        unsafe { MessageBoxW(crate::owner::hwnd(), text.as_ptr(), caption.as_ptr(), MB_OK_ICONWARNING) };
    }
}

#[cfg(windows)]
use win::{alert, pick};

/// Elsewhere: ask for the path on the console.
#[cfg(not(windows))]
fn pick(_start: Option<&Path>) -> Option<PathBuf> {
    eprint!("path to the game executable (empty to cancel): ");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok()?;
    let line = line.trim().trim_matches('"');
    (!line.is_empty()).then(|| PathBuf::from(line))
}

#[cfg(not(windows))]
fn alert(text: &str) {
    eprintln!("{text}");
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    /// `<temp>/viper-resolve-<tag>-<pid>/root`: the parent search only ever sees this test's files.
    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }
    fn tmp(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("viper-resolve-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let root = d.join("root");
        std::fs::create_dir_all(&root).unwrap();
        Tmp(root)
    }
    fn put(p: &Path, body: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    // A "game" is any .exe whose contents are GAME.
    fn looks(p: &Path) -> bool {
        std::fs::read(p).is_ok_and(|b| b.starts_with(b"GAME"))
    }
    fn game(p: &Path) -> Result<(), String> {
        if std::fs::read(p).is_ok_and(|b| b == b"GAME") {
            Ok(())
        } else {
            Err(format!("{}: not the supported build", p.display()))
        }
    }
    fn resolve(p: &Path, skip: &[PathBuf]) -> Result<(PathBuf, Resolved), String> {
        resolve_with(p, skip, &looks, &game)
    }

    #[test]
    fn the_exe_itself() {
        let t = tmp("exe");
        let exe = t.0.join("GTA6").join(GAME_EXE_NAME);
        put(&exe, "GAME");
        assert_eq!(resolve(&exe, &[]).unwrap(), (exe.clone(), Resolved::Exe));
    }

    #[test]
    fn a_folder_and_subfolders_up_to_three_levels() {
        let t = tmp("folder");
        let exe = t.0.join("Dump").join("a").join("b").join(GAME_EXE_NAME);
        put(&exe, "GAME");
        put(&t.0.join("Dump").join("readme.txt"), "x");
        assert_eq!(resolve(&t.0.join("Dump"), &[]).unwrap(), (exe.clone(), Resolved::Folder));
        // Any file inside the game folder works too.
        assert_eq!(resolve(&t.0.join("Dump").join("readme.txt"), &[]).unwrap().0, exe);
        // Four levels below is too deep.
        let deep = tmp("deep");
        put(&deep.0.join("a").join("b").join("c").join("d").join(GAME_EXE_NAME), "GAME");
        assert!(resolve(&deep.0, &[]).is_err());
    }

    #[test]
    fn the_parent_folder_and_renamed_copies() {
        let t = tmp("parent");
        let exe = t.0.join("GTA6").join("renamed.exe");
        put(&exe, "GAME");
        let inner = t.0.join("GTA6").join("Content");
        std::fs::create_dir_all(&inner).unwrap();
        assert_eq!(resolve(&inner, &[]).unwrap(), (exe, Resolved::Folder));
    }

    #[test]
    fn skips_vipers_folders_and_patched_copies() {
        let t = tmp("skip");
        put(&t.0.join("mods").join(GAME_EXE_NAME), "GAME");
        put(&t.0.join("runtimes").join("x").join(GAME_EXE_NAME), "GAME");
        put(&t.0.join("game_scarlett_master.viper.exe"), "GAME");
        put(&t.0.join("VIctory").join(GAME_EXE_NAME), "GAME");
        assert!(resolve(&t.0, &[t.0.join("VIctory")]).is_err());
        let real = t.0.join("Game").join(GAME_EXE_NAME);
        put(&real, "GAME");
        assert_eq!(resolve(&t.0, &[t.0.join("VIctory")]).unwrap().0, real);
    }

    #[test]
    fn says_why_when_nothing_fits() {
        let t = tmp("why");
        put(&t.0.join(GAME_EXE_NAME), "GAMEX"); // another build
        let e = resolve(&t.0, &[]).unwrap_err();
        assert!(e.contains("not the supported build"), "{e}");
        let empty = tmp("empty");
        assert!(resolve(&empty.0, &[]).unwrap_err().contains(GAME_EXE_NAME));
        assert!(resolve(&empty.0.join("missing"), &[]).unwrap_err().contains("no such"));
        assert!(resolve(Path::new(""), &[]).is_err());
    }

    #[test]
    fn cleans_pasted_paths() {
        assert_eq!(clean_input("  \"D:\\Games\\GTA6\\game_scarlett_master.exe\" \n"), PathBuf::from("D:\\Games\\GTA6\\game_scarlett_master.exe"));
        assert_eq!(clean_input("'/x/y'"), PathBuf::from("/x/y"));
        assert_eq!(clean_input("file:///D:/My%20Games"), PathBuf::from("D:/My Games"));
    }
}
