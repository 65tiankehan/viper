//! Moving mod files from the game folder (VIper 0.2) to the VIper folder (0.3).
//!
//! Since 0.3 the mods and everything they keep live in `%LOCALAPPDATA%\VIper` (one folder for
//! every runtime). What moves, at the same relative path:
//!
//! | In the game folder (0.2) | In the VIper folder (0.3) |
//! |---|---|
//! | `viper.toml` | `viper.toml` |
//! | `viper.log`, `viper-<name>.log` | same names |
//! | `mods\*.dll`, `mods\*.dll.disabled`, `mods\<name>.toml` (key bindings), `mods\<name>.ui.html`, `mods\<name>.log` | `mods\` |
//! | `mods\.store.toml`, `mods\.built-in*.sha256`, `mods\.viper-marketplace.json`, rollback backups and prefs | `mods\` |
//! | `mods\<package>\**` (each mod's `settings.toml` and storage), `mods\models\**` | `mods\` |
//! | `hotreload\*.dll`, `hotreload\<name>.toml` | `hotreload\` |
//!
//! [`run`] copies each file unless the VIper folder already has it with the same contents or a
//! newer copy, checks every copy (size and SHA-256), and only then records the move in
//! `migrated.toml`. The originals stay where they are (mods built before 0.3 still read them).
//! Running it again copies only what changed at the source since: it is safe to run at every start.

use std::path::{Path, PathBuf};

/// The record of moves, in the VIper folder.
pub const RECORD_FILE: &str = "migrated.toml";

/// What [`run`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Files copied now.
    pub copied: usize,
    /// Files already there (same contents, or newer in the VIper folder).
    pub kept: usize,
}

/// The files to move out of `game_dir`, as paths relative to it.
pub fn files_to_move(game_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(game_dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            let top = n == "viper.toml" || n == "viper.log" || (n.starts_with("viper-") && n.ends_with(".log"));
            if top && e.path().is_file() {
                out.push(PathBuf::from(e.file_name()));
            }
        }
    }
    for sub in [crate::mods::MODS_DIR, viper_layout::HOT_DIR] {
        walk(game_dir, Path::new(sub), &mut out);
    }
    out.sort();
    out
}

fn walk(root: &Path, rel: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root.join(rel)) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let n = name.to_string_lossy().to_ascii_lowercase();
        let r = rel.join(&name);
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(root, &r, out);
        } else if t.is_file() && !skipped(&n) {
            out.push(r);
        }
    }
}

/// Files never moved: unfinished downloads and temporary files, the hot-reload host's copies.
fn skipped(name: &str) -> bool {
    name.ends_with(".download") || name.ends_with(".tmp") || name.ends_with(".part") || name.starts_with(viper_rt::hot::COPY_PREFIX)
}

fn modified(p: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn sha(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| crate::signed::sha256_hex(&b))
}

/// Files copied once when a `game_dir` is first migrated from 0.2, never re-copied on later runs:
/// re-copying mod DLLs or store metadata on every start would resurrect mods the player deleted,
/// disabled, or updated in 0.3. Settings and logs written by pre-0.3 mods still sync if newer.
fn is_once_only_mod_file(rel: &Path) -> bool {
    let s = rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let Some(rest) = s.strip_prefix("mods/") else {
        return false;
    };
    if rest.contains('/') {
        return rest.starts_with(".rollback/") || rest.starts_with(".disabled/");
    }
    rest.ends_with(".dll")
        || rest.ends_with(".dll.disabled")
        || rest.ends_with(".ui.html")
        || rest == ".store.toml"
        || rest == ".viper-marketplace.json"
        || rest.starts_with(".built-in")
        || rest.starts_with(".rollback")
}

/// Whether `game_dir` is already listed in `home/migrated.toml`.
fn already_migrated(home: &Path, game_dir: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct Record {
        #[serde(default)]
        from: Vec<Entry>,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        #[serde(default)]
        game_dir: String,
    }
    let Ok(text) = std::fs::read_to_string(home.join(RECORD_FILE)) else {
        return false;
    };
    let Ok(rec) = toml::from_str::<Record>(&text) else {
        return false;
    };
    let needle = game_dir.display().to_string();
    let canon = std::fs::canonicalize(game_dir).ok();
    rec.from.iter().any(|e| {
        if e.game_dir == needle {
            return true;
        }
        if let (Some(c), Ok(rc)) = (canon.as_ref(), std::fs::canonicalize(&e.game_dir)) {
            if c == &rc {
                return true;
            }
        }
        false
    })
}

/// Whether a mod DLL `mods/x.dll` already exists in `home` under its toggled name
/// (`mods/x.dll.disabled`) or vice versa — never resurrect an enabled copy beside a disabled one.
fn has_toggled_sibling(home: &Path, rel: &Path) -> bool {
    let s = rel.to_string_lossy().replace('\\', "/");
    let lower = s.to_ascii_lowercase();
    let Some(rest) = s.strip_prefix("mods/") else {
        return false;
    };
    if rest.contains('/') {
        return false;
    }
    let mods_dir = home.join("mods");
    if lower.ends_with(".dll") {
        mods_dir.join(format!("{rest}.disabled")).is_file()
    } else if lower.ends_with(".dll.disabled") {
        let enabled = &rest[..rest.len() - ".disabled".len()];
        mods_dir.join(enabled).is_file()
    } else {
        false
    }
}

/// Copies the mod files of `game_dir` into `home` (see the module docs). Never deletes or changes
/// anything in `game_dir`; a game folder that is the VIper folder itself is left alone.
pub fn run(game_dir: &Path, home: &Path) -> Result<Report, String> {
    let mut r = Report::default();
    if !game_dir.is_dir() || same_dir(game_dir, home) {
        return Ok(r);
    }
    let migrated_before = already_migrated(home, game_dir);
    let files = files_to_move(game_dir);
    let mut copied = Vec::new();
    for rel in &files {
        let (src, dst) = (game_dir.join(rel), home.join(rel));
        if (migrated_before && is_once_only_mod_file(rel)) || has_toggled_sibling(home, rel) {
            r.kept += 1;
            continue;
        }
        if dst.is_file() {
            let newer_here = modified(&dst) >= modified(&src);
            if newer_here || sha(&dst) == sha(&src) {
                r.kept += 1;
                continue;
            }
        }
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p).map_err(|e| crate::fetch::format_io_error("cannot create", p, &e))?;
        }
        let tmp = dst.with_extension("migrate.tmp");
        std::fs::copy(&src, &tmp).map_err(|e| crate::fetch::format_io_error("cannot copy", &src, &e))?;
        if let Some(t) = modified(&src) {
            let _ = std::fs::File::options().write(true).open(&tmp).and_then(|f| f.set_modified(t));
        }
        let want = sha(&src);
        if want.is_none() || sha(&tmp) != want {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("the copy of {} does not match it", src.display()));
        }
        std::fs::rename(&tmp, &dst).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            crate::fetch::format_io_error("cannot write", &dst, &e)
        })?;
        copied.push(rel.clone());
    }
    // Every copy checked: record it (the originals stay).
    for rel in &copied {
        if sha(&game_dir.join(rel)) != sha(&home.join(rel)) {
            return Err(format!(
                "{} changed while it was copied; it will be copied at the next start",
                rel.display()
            ));
        }
    }
    r.copied = copied.len();
    if r.copied > 0 {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let line = format!(
            "[[from]]\ngame_dir = {:?}\nat = {at}\nfiles = {}\n\n",
            game_dir.display().to_string(),
            r.copied
        );
        let path = home.join(RECORD_FILE);
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text.push_str(&line);
        std::fs::write(&path, text).map_err(|e| crate::fetch::format_io_error("cannot write", &path, &e))?;
    }
    Ok(r)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("viper-migrate-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(root: &Path, rel: &str, data: &[u8]) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    /// A game folder as VIper 0.2.26 left it.
    fn old_layout(game: &Path) {
        write(game, "game_scarlett_master.exe", b"MZ the game");
        write(game, "game_scarlett_master.viper", b"MZ patched copy");
        write(game, "viper.toml", b"[viper]\nlanguage = \"de\"\n[mod]\nmultiplayer.name = \"x\"\n");
        write(game, "viper.log", b"log");
        write(game, "viper-trainer.log", b"old single-mod log");
        write(game, "mods/viper_trainer.dll", b"MZ trainer");
        write(game, "mods/viper_trainer.toml", b"[keys]\nmenu = \"F4\"\n");
        write(game, "mods/viper_trainer.ui.html", b"<html>");
        write(game, "mods/viper_kbm.dll.disabled", b"MZ kbm");
        write(game, "mods/viper-trainer.log", b"trainer log");
        write(game, "mods/.store.toml", b"serial = 3\n");
        write(game, "mods/.built-in.sha256", b"abc");
        write(game, "mods/viper-trainer/settings.toml", b"god = true\n");
        write(game, "mods/viper-teleports/saved/places.json", b"[1,2]");
        write(game, "mods/models/jason/body.glb", b"glTF");
        write(game, "mods/viper_coords.dll.download", b"half");
        write(game, "hotreload/my_mod.dll", b"MZ mine");
        write(game, "hotreload/my_mod.toml", b"x = 1\n");
        write(game, &format!("hotreload/{}my_mod_1_2.dll", viper_rt::hot::COPY_PREFIX), b"copy");
        write(game, "pack/data.rpf", b"game data");
        write(game, "Wichtig ä.txt", b"not ours");
    }

    #[test]
    fn lists_what_moves_and_nothing_else() {
        let g = tmp("list");
        old_layout(&g);
        let files: Vec<String> = files_to_move(&g).iter().map(|p| p.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(
            files,
            [
                "hotreload/my_mod.dll",
                "hotreload/my_mod.toml",
                "mods/.built-in.sha256",
                "mods/.store.toml",
                "mods/models/jason/body.glb",
                "mods/viper-teleports/saved/places.json",
                "mods/viper-trainer/settings.toml",
                "mods/viper-trainer.log",
                "mods/viper_kbm.dll.disabled",
                "mods/viper_trainer.dll",
                "mods/viper_trainer.toml",
                "mods/viper_trainer.ui.html",
                "viper-trainer.log",
                "viper.log",
                "viper.toml",
            ]
        );
        std::fs::remove_dir_all(&g).unwrap();
    }

    #[test]
    fn copies_keeps_originals_and_is_idempotent() {
        let d = tmp("run");
        let (g, h) = (d.join("game"), d.join("VIper"));
        old_layout(&g);
        // The VIper folder already has a newer key-binding file (set in the 0.3 launcher).
        write(&h, "mods/viper_trainer.toml", b"[keys]\nmenu = \"F7\"\n");
        let r = run(&g, &h).unwrap();
        assert_eq!(r, Report { copied: 14, kept: 1 });
        assert_eq!(
            std::fs::read(h.join("mods/viper_trainer.toml")).unwrap(),
            b"[keys]\nmenu = \"F7\"\n",
            "the newer one stays"
        );
        assert_eq!(std::fs::read(h.join("mods/viper-trainer/settings.toml")).unwrap(), b"god = true\n");
        assert_eq!(std::fs::read(h.join("mods/models/jason/body.glb")).unwrap(), b"glTF");
        assert_eq!(
            std::fs::read(h.join("viper.toml")).unwrap(),
            std::fs::read(g.join("viper.toml")).unwrap()
        );
        assert!(
            !h.join("mods/viper_coords.dll.download").exists() && !h.join("pack").exists() && !h.join("game_scarlett_master.exe").exists()
        );
        assert!(
            g.join("mods/viper_trainer.dll").is_file() && g.join("viper.toml").is_file(),
            "originals kept"
        );
        assert_eq!(
            modified(&h.join("mods/viper_trainer.dll")),
            modified(&g.join("mods/viper_trainer.dll")),
            "times kept"
        );
        let record = std::fs::read_to_string(h.join(RECORD_FILE)).unwrap();
        assert!(record.contains("files = 14"));
        // Again: nothing to do, nothing recorded.
        assert_eq!(run(&g, &h).unwrap(), Report { copied: 0, kept: 15 });
        assert_eq!(std::fs::read_to_string(h.join(RECORD_FILE)).unwrap(), record);
        // A mod built before 0.3 writes its settings in the game folder again: copied once more.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write(&g, "mods/viper-trainer/settings.toml", b"god = false\n");
        assert_eq!(run(&g, &h).unwrap().copied, 1);
        assert_eq!(std::fs::read(h.join("mods/viper-trainer/settings.toml")).unwrap(), b"god = false\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn same_folder_or_missing_folder_does_nothing() {
        let d = tmp("same");
        old_layout(&d);
        assert_eq!(run(&d, &d).unwrap(), Report::default());
        assert_eq!(run(&d.join("nope"), &d.join("h")).unwrap(), Report::default());
        assert!(!d.join("h").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn migrated_game_dir_never_resurrects_deleted_disabled_or_updated_mods() {
        let d = tmp("no-resurrect");
        let (g, h) = (d.join("game"), d.join("VIper"));
        write(&g, "mods/viper_dive_and_shoot.dll", b"MZ old 0.1.11");
        write(&g, "mods/.viper-marketplace.json", b"{\"installed\":{}}");
        write(&g, "mods/viper-dive-and-shoot/settings.toml", b"power = 1\n");

        // First migration copies everything.
        assert_eq!(run(&g, &h).unwrap().copied, 3);
        assert_eq!(std::fs::read(h.join("mods/viper_dive_and_shoot.dll")).unwrap(), b"MZ old 0.1.11");

        // Player removes the mod in 0.3 (e.g. to reinstall or uninstall): running migrate again must
        // NOT resurrect the old 0.1.11 DLL from the 0.2 game folder.
        std::fs::remove_file(h.join("mods/viper_dive_and_shoot.dll")).unwrap();
        assert_eq!(run(&g, &h).unwrap().copied, 0);
        assert!(!h.join("mods/viper_dive_and_shoot.dll").exists());

        // Player disables another mod in 0.3: must NOT resurrect an enabled copy beside `.disabled`.
        write(&g, "mods/viper_extra.dll", b"MZ old extra");
        write(&h, "mods/viper_extra.dll.disabled", b"MZ disabled extra");
        assert_eq!(run(&g, &h).unwrap().copied, 0);
        assert!(!h.join("mods/viper_extra.dll").exists());

        // Newer pre-0.3 mod settings still sync cleanly.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write(&g, "mods/viper-dive-and-shoot/settings.toml", b"power = 2\n");
        assert_eq!(run(&g, &h).unwrap().copied, 1);
        assert_eq!(std::fs::read(h.join("mods/viper-dive-and-shoot/settings.toml")).unwrap(), b"power = 2\n");

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_stops_without_recording() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("unreadable");
        let (g, h) = (d.join("game"), d.join("VIper"));
        write(&g, "mods/a.dll", b"MZ a");
        write(&g, "mods/b.dll", b"MZ b");
        std::fs::set_permissions(g.join("mods/b.dll"), std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(run(&g, &h).is_err());
        assert!(!h.join(RECORD_FILE).exists(), "nothing recorded until every copy checked");
        std::fs::set_permissions(g.join("mods/b.dll"), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(run(&g, &h).unwrap().copied, 1, "a.dll was copied already; b now");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
