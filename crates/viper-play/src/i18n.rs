//! The launcher's language: the setting, Windows' display language, and the Rust side's own text
//! (status lines, toasts, dialogs, crash hints).
//!
//! Catalogs are `i18n/<code>/<namespace>.json` (see `ui/src/i18n.ts`); the Rust side reads the
//! `native` namespace, compiled in. The player's choice (`"auto"` or a code) is kept with the
//! launcher's other settings (`viper_patch::update::language`); the resolved code is written to
//! `[viper] language` in the VIper folder's `viper.toml` ([`write_game_language`]), which is what
//! every mod in the game reads (`viper_rt::lang`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{OnceLock, RwLock};

use viper_rt::lang::{self, Language};

/// `(code, native.json)` for every language.
macro_rules! natives {
    ($($code:literal),* $(,)?) => {
        &[$(($code, include_str!(concat!("../i18n/", $code, "/native.json")))),*]
    };
}

static NATIVE: &[(&str, &str)] = natives![
    "en", "es", "pt-BR", "fr", "de", "it", "ru", "pl", "tr", "uk", "nl", "cs", "sv", "da", "nb", "fi", "ro", "hu",
    "el", "id", "vi", "ja", "ko", "zh-CN", "zh-TW", "th", "hi", "ar", "he",
];

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(untagged)]
enum Msg {
    Text(String),
    Plural(HashMap<String, String>),
}

type Catalog = HashMap<String, Msg>;

fn catalogs() -> &'static HashMap<&'static str, Catalog> {
    static C: OnceLock<HashMap<&'static str, Catalog>> = OnceLock::new();
    C.get_or_init(|| {
        NATIVE
            .iter()
            .map(|(code, text)| (*code, serde_json::from_str::<Catalog>(text).unwrap_or_default()))
            .collect()
    })
}

static CURRENT: RwLock<&'static Language> = RwLock::new(&lang::LANGUAGES[0]);

/// The language the launcher shows.
pub fn current() -> &'static Language {
    *CURRENT.read().unwrap_or_else(|e| e.into_inner())
}

/// Switches the Rust side's language.
pub fn set_current(l: &'static Language) {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = l;
}

/// The language for the player's `choice` ("auto", empty or a code) on this PC.
pub fn resolve(choice: &str) -> &'static Language {
    let choice = choice.trim();
    if !choice.is_empty() && !choice.eq_ignore_ascii_case("auto") {
        if let Some(l) = lang::match_locale(choice) {
            return l;
        }
    }
    detected()
}

/// Windows' display language (the user's preferred UI languages, in order), as a supported
/// language; English when none is supported. `VIPER_LANGUAGE` overrides it (tests, support).
pub fn detected() -> &'static Language {
    static D: OnceLock<&'static Language> = OnceLock::new();
    D.get_or_init(|| {
        let mut prefs: Vec<String> = Vec::new();
        if let Ok(v) = std::env::var("VIPER_LANGUAGE") {
            prefs.push(v);
        }
        prefs.extend(windows_ui_languages());
        if prefs.is_empty() {
            // Not Windows (tests, the cross-check host): the usual POSIX variables.
            for k in ["LC_ALL", "LC_MESSAGES", "LANG"] {
                if let Ok(v) = std::env::var(k) {
                    prefs.push(v);
                }
            }
        }
        lang::negotiate(prefs.iter().map(String::as_str))
    })
}

#[cfg(windows)]
fn windows_ui_languages() -> Vec<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserPreferredUILanguages(flags: u32, num: *mut u32, buf: *mut u16, len: *mut u32) -> i32;
        fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
    }
    const MUI_LANGUAGE_NAME: u32 = 0x8;
    let mut out = Vec::new();
    // SAFETY: sizes are queried first; the buffer is as long as the call says.
    unsafe {
        let (mut num, mut len) = (0u32, 0u32);
        if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut num, std::ptr::null_mut(), &mut len) != 0 && len > 0 {
            let mut buf = vec![0u16; len as usize];
            if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut num, buf.as_mut_ptr(), &mut len) != 0 {
                out.extend(
                    buf.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy),
                );
            }
        }
        if out.is_empty() {
            let mut buf = [0u16; 85];
            let n = GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32);
            if n > 1 {
                out.push(String::from_utf16_lossy(&buf[..n as usize - 1]));
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn windows_ui_languages() -> Vec<String> {
    Vec::new()
}

fn lookup(code: &str, key: &str) -> Option<&'static Msg> {
    catalogs().get(code).and_then(|c| c.get(key))
}

fn fill(text: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if after[..close].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && close > 0 => {
                let name = &after[..close];
                match args.iter().find(|(k, _)| *k == name) {
                    Some((_, v)) => out.push_str(&v.to_string()),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn text_of(msg: &Msg, l: &Language, count: Option<u64>) -> String {
    match msg {
        Msg::Text(s) => s.clone(),
        Msg::Plural(forms) => {
            let cat = l.plural.category(count.unwrap_or(0)).name();
            forms.get(cat).or_else(|| forms.get("other")).cloned().unwrap_or_default()
        }
    }
}

/// The text for `key` in the current language (English, then the key itself, when missing),
/// placeholders filled from `args`.
pub fn tr(key: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let l = current();
    let (msg, l) = match lookup(l.code, key) {
        Some(m) => (m, l),
        None => match lookup("en", key) {
            Some(m) => (m, lang::english()),
            None => return key.to_string(),
        },
    };
    fill(&text_of(msg, l, None), args)
}

/// The plural text for `count`, with `{count}` and `args` filled in.
pub fn trn(key: &str, count: u64, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let l = current();
    let (msg, l) = match lookup(l.code, key) {
        Some(m) => (m, l),
        None => match lookup("en", key) {
            Some(m) => (m, lang::english()),
            None => return key.to_string(),
        },
    };
    let mut all: Vec<(&str, &dyn std::fmt::Display)> = vec![("count", &count)];
    all.extend_from_slice(args);
    fill(&text_of(msg, l, Some(count)), &all)
}

/// `tr!("native.key")`, `tr!("native.key", name = value, ...)`.
#[macro_export]
macro_rules! tr {
    ($key:expr) => { $crate::i18n::tr($key, &[]) };
    ($key:expr, $($name:ident = $val:expr),+ $(,)?) => {
        $crate::i18n::tr($key, &[$((stringify!($name), &$val as &dyn ::std::fmt::Display)),+])
    };
}

/// `trn!("native.key", count)`, `trn!("native.key", count, name = value, ...)`.
#[macro_export]
macro_rules! trn {
    ($key:expr, $n:expr) => { $crate::i18n::trn($key, ($n) as u64, &[]) };
    ($key:expr, $n:expr, $($name:ident = $val:expr),+ $(,)?) => {
        $crate::i18n::trn($key, ($n) as u64, &[$((stringify!($name), &$val as &dyn ::std::fmt::Display)),+])
    };
}

/// Sets `[viper] language = "<code>"` in `text` (a viper.toml); see [`set_viper_line`].
pub fn set_language_line(text: &str, code: &str) -> String {
    set_viper_line(text, "language", Some(code))
}

/// Sets `[viper] <key> = "<value>"` in `text` (a viper.toml), keeping everything else: replaces the
/// line if there is one (in `[viper]` or before any section), else adds it under `[viper]`, or at
/// the top when the file has no `[viper]` section. `None` removes the line.
pub fn set_viper_line(text: &str, key: &str, value: Option<&str>) -> String {
    let line = value.map(|v| format!("{key} = \"{v}\""));
    let dotted = format!("viper.{key}");
    let mut out: Vec<String> = Vec::new();
    let mut section = String::new();
    let mut done = false;
    let mut viper_header: Option<usize> = None;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            section = t.trim_start_matches('[').split(']').next().unwrap_or("").trim().to_ascii_lowercase();
            if section == "viper" && viper_header.is_none() {
                viper_header = Some(out.len());
            }
            out.push(l.to_string());
            continue;
        }
        let k = t.split('=').next().unwrap_or("").trim().to_ascii_lowercase();
        let hit = t.contains('=')
            && ((section.is_empty() && (k == key || k == dotted)) || (section == "viper" && k == key));
        if hit {
            if !done {
                if let Some(line) = &line {
                    out.push(line.clone());
                }
                done = true;
            }
            continue;
        }
        out.push(l.to_string());
    }
    if let (false, Some(line)) = (done, line) {
        match viper_header {
            Some(i) => out.insert(i + 1, line),
            None => out.insert(0, format!("viper.{line}")),
        }
    }
    if out.is_empty() {
        return String::new();
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// One of the game's own languages (`i18n/game_languages.json`, the game's 13).
#[derive(Clone, Debug, serde::Deserialize)]
pub struct GameLanguage {
    /// What `[viper] game_language` takes (`viper::language::find`).
    pub code: String,
    pub native: String,
    /// The VIper UI language it corresponds to, if any.
    pub viper: Option<String>,
}

pub fn game_languages() -> &'static [GameLanguage] {
    static G: OnceLock<Vec<GameLanguage>> = OnceLock::new();
    G.get_or_init(|| serde_json::from_str(include_str!("../i18n/game_languages.json")).unwrap_or_default())
}

/// The game language for VIper UI language `l`, if the game has one.
fn game_language_for(l: &Language) -> Option<&'static str> {
    game_languages().iter().find(|g| g.viper.as_deref() == Some(l.code)).map(|g| g.code.as_str())
}

/// What to write as `[viper] game_language` for the player's choice: `None` for Off, or when
/// "auto"/"match" names a language the game doesn't have.
pub fn resolve_game(choice: &str) -> Option<&'static str> {
    let c = choice.trim();
    if c.is_empty() || c.eq_ignore_ascii_case("off") {
        None
    } else if c.eq_ignore_ascii_case("auto") {
        game_language_for(detected())
    } else if c.eq_ignore_ascii_case("match") {
        game_language_for(current())
    } else {
        game_languages().iter().find(|g| g.code.eq_ignore_ascii_case(c)).map(|g| g.code.as_str())
    }
}

static CHOICE: RwLock<String> = RwLock::new(String::new());
static GAME_CHOICE: RwLock<String> = RwLock::new(String::new());

/// The player's game language choice (`"off"`, `"auto"`, `"match"` or a game code).
pub fn game_choice() -> String {
    let c = GAME_CHOICE.read().unwrap_or_else(|e| e.into_inner()).clone();
    if c.is_empty() { "off".into() } else { c }
}

/// The player picked a game language: saves it and updates the game's viper.toml.
pub fn choose_game(program_dir: Option<&Path>, choice: &str) -> Result<Option<&'static str>, String> {
    let c = choice.trim();
    let c = if c.eq_ignore_ascii_case("off") { "" } else { c };
    *GAME_CHOICE.write().unwrap_or_else(|e| e.into_inner()) = c.to_string();
    if let Some(dir) = program_dir {
        viper_patch::update::set_game_language(dir, c)?;
    }
    sync_game_dir().map_err(|e| format!("viper.toml: {e}"))?;
    Ok(resolve_game(c))
}

/// Writes the language to the `viper.toml` every mod reads: the VIper folder's (mods built on 0.3
/// and later keep `viper.toml` there) and the game folder's, when known (mods built before 0.3).
fn sync_game_dir() -> std::io::Result<()> {
    if let Some(home) = viper_patch::loader::home() {
        std::fs::create_dir_all(&home)?;
        write_game_language(&home, current())?;
    }
    let game = GAME_DIR.read().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(g) = game {
        write_game_language(&g, current())?;
    }
    Ok(())
}
static GAME_DIR: RwLock<Option<std::path::PathBuf>> = RwLock::new(None);

/// The player's choice: a code, or `"auto"`.
pub fn choice() -> String {
    let c = CHOICE.read().unwrap_or_else(|e| e.into_inner()).clone();
    if c.is_empty() { "auto".into() } else { c }
}

/// Reads the saved choice from the launcher's settings in `program_dir` and applies it.
pub fn init(program_dir: &Path) {
    let c = viper_patch::update::language(program_dir);
    set_current(resolve(&c));
    *CHOICE.write().unwrap_or_else(|e| e.into_inner()) = c;
    *GAME_CHOICE.write().unwrap_or_else(|e| e.into_inner()) = viper_patch::update::game_language(program_dir);
}

/// The player picked `code` (or `"auto"`): saves it, applies it, and updates the game's viper.toml.
pub fn choose(program_dir: Option<&Path>, code: &str) -> Result<&'static Language, String> {
    let code = code.trim();
    let auto = code.is_empty() || code.eq_ignore_ascii_case("auto");
    let l = if auto { detected() } else { lang::match_locale(code).ok_or_else(|| format!("unknown language {code}"))? };
    let saved = if auto { String::new() } else { l.code.to_string() };
    *CHOICE.write().unwrap_or_else(|e| e.into_inner()) = saved.clone();
    set_current(l);
    if let Some(dir) = program_dir {
        viper_patch::update::set_language(dir, &saved)?;
    }
    sync_game_dir().map_err(|e| format!("viper.toml: {e}"))?;
    Ok(l)
}

/// The game folder is known: writes the language to the mods' viper.toml (when it changed).
pub fn set_game_dir(dir: &Path) {
    *GAME_DIR.write().unwrap_or_else(|e| e.into_inner()) = Some(dir.to_path_buf());
    if let Err(e) = sync_game_dir() {
        eprintln!("VIper: could not write the language to viper.toml: {e}");
    }
}

/// Writes VIper's language `l` and the game language choice to `<game_dir>/viper.toml`
/// (`[viper] language`, `[viper] game_language`), when they differ from what is there. With the
/// game language Off, a `game_language` line is left alone unless the launcher wrote it.
pub fn write_game_language(game_dir: &Path, l: &Language) -> std::io::Result<bool> {
    let path = game_dir.join("viper.toml");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let (cfg, _) = viper_rt::config::Config::parse(&old);
    let mut text = old.clone();
    if cfg.get(lang::CONFIG_KEY) != Some(l.code) {
        text = set_language_line(&text, l.code);
    }
    let choice = game_choice();
    let want = resolve_game(&choice);
    let have = cfg.get("viper.game_language");
    // Off: remove only a line the launcher could have written (one of the game's codes), so a
    // hand-written value in another spelling survives.
    let launcher_wrote = have.is_some_and(|h| game_languages().iter().any(|g| g.code == h));
    if want != have && (want.is_some() || launcher_wrote) {
        text = set_viper_line(&text, "game_language", want);
    }
    if text == old {
        return Ok(false);
    }
    std::fs::write(&path, text)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn language_line() {
        assert_eq!(set_language_line("", "ja"), "viper.language = \"ja\"\n");
        assert_eq!(
            set_language_line("# hi\n[viper]\nlog_file = true\n[keys]\nx = F1\n", "de"),
            "# hi\n[viper]\nlanguage = \"de\"\nlog_file = true\n[keys]\nx = F1\n"
        );
        assert_eq!(
            set_language_line("[viper]\nlanguage = \"fr\"\n[mod]\nlanguage = \"keep\"\n", "ru"),
            "[viper]\nlanguage = \"ru\"\n[mod]\nlanguage = \"keep\"\n"
        );
        assert_eq!(set_language_line("viper.language = en\n[keys]\n", "ko"), "language = \"ko\"\n[keys]\n");
        for (text, code) in [("", "ja"), ("[viper]\nlog_file=1\n", "pt-BR"), ("[keys]\na = F1\n", "zh-TW")] {
            let (c, p) = viper_rt::config::Config::parse(&set_language_line(text, code));
            assert!(p.is_empty(), "{p:?}");
            assert_eq!(lang::from_config(&c).code, code);
        }
    }

    #[test]
    fn game_language_lines() {
        assert_eq!(set_viper_line("[viper]\ngame_language = \"ja\"\nx = 1\n", "game_language", None), "[viper]\nx = 1\n");
        assert_eq!(set_viper_line("[viper]\n", "game_language", Some("zh-Hant")), "[viper]\ngame_language = \"zh-Hant\"\n");
        assert_eq!(resolve_game("off"), None);
        assert_eq!(resolve_game("JA"), Some("ja"));
        assert_eq!(resolve_game("es-mx"), Some("es-MX"));
        assert_eq!(game_language_for(lang::by_code("zh-TW").unwrap()), Some("zh-Hant"));
        assert_eq!(game_language_for(lang::by_code("nl").unwrap()), None);
        assert_eq!(game_languages().len(), 13);
        for g in game_languages() {
            if let Some(v) = &g.viper {
                assert!(lang::by_code(v).is_some(), "{v}");
            }
        }
    }

    #[test]
    fn resolve_choice() {
        assert_eq!(resolve("ja").code, "ja");
        assert_eq!(resolve("pt-PT").code, "pt-BR");
        assert_eq!(resolve("auto").code, detected().code);
    }

    #[test]
    fn languages_json_matches_viper_rt() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct L {
            code: String,
            native: String,
            english: String,
            rtl: bool,
            in_game: bool,
        }
        let list: Vec<L> = serde_json::from_str(include_str!("../i18n/languages.json")).unwrap();
        assert_eq!(list.len(), lang::LANGUAGES.len());
        for (a, b) in list.iter().zip(lang::LANGUAGES) {
            assert_eq!((a.code.as_str(), a.native.as_str(), a.english.as_str()), (b.code, b.native, b.english));
            assert_eq!((a.rtl, a.in_game), (b.is_rtl(), b.in_game));
        }
        assert_eq!(NATIVE.len(), lang::LANGUAGES.len());
    }

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(o) = rest.find('{') {
            let after = &rest[o + 1..];
            match after.find('}') {
                Some(c) if c > 0 && after[..c].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => {
                    out.insert(after[..c].to_string());
                    rest = &after[c + 1..];
                }
                _ => rest = after,
            }
        }
        out
    }

    /// Every catalog (all namespaces, every language) has exactly English's keys, the same
    /// placeholders, and the plural forms its language needs.
    #[test]
    fn catalogs_complete() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("i18n");
        let read = |code: &str| -> HashMap<String, (String, Catalog)> {
            let mut all = HashMap::new();
            let dir = root.join(code);
            for e in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
                let p = e.unwrap().path();
                if p.extension().is_some_and(|x| x == "json") {
                    let ns = p.file_stem().unwrap().to_string_lossy().to_string();
                    let text = std::fs::read_to_string(&p).unwrap();
                    let cat: Catalog = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                    all.insert(ns.clone(), (ns, cat));
                }
            }
            all
        };
        let en = read("en");
        let mut problems = Vec::new();
        for (ns, (_, cat)) in &en {
            for k in cat.keys() {
                if !k.starts_with(&format!("{ns}.")) {
                    problems.push(format!("en/{ns}.json: key {k} doesn't start with `{ns}.`"));
                }
            }
        }
        for l in lang::LANGUAGES {
            let other = read(l.code);
            for (ns, (_, en_cat)) in &en {
                let Some((_, cat)) = other.get(ns) else {
                    problems.push(format!("{}: no {ns}.json", l.code));
                    continue;
                };
                for (k, em) in en_cat {
                    let Some(m) = cat.get(k) else {
                        problems.push(format!("{}/{ns}: missing {k}", l.code));
                        continue;
                    };
                    let want = match em {
                        Msg::Text(s) => placeholders(s),
                        Msg::Plural(f) => f.values().flat_map(|s| placeholders(s)).collect(),
                    };
                    match m {
                        Msg::Text(s) => {
                            if matches!(em, Msg::Plural(_)) {
                                problems.push(format!("{}/{ns}: {k} must be a plural object", l.code));
                            }
                            if placeholders(s) != want {
                                problems.push(format!("{}/{ns}: {k} placeholders {:?} != {:?}", l.code, placeholders(s), want));
                            }
                        }
                        Msg::Plural(f) => {
                            for cat in l.plural.categories() {
                                if !f.contains_key(cat.name()) {
                                    problems.push(format!("{}/{ns}: {k} lacks plural `{}`", l.code, cat.name()));
                                }
                            }
                            for (c, s) in f {
                                let mut p = placeholders(s);
                                // A form for exactly one may spell the number out.
                                if c != "other" {
                                    p.insert("count".into());
                                }
                                let mut w = want.clone();
                                w.insert("count".into());
                                if !p.is_subset(&w) || (c == "other" && placeholders(s) != want) {
                                    problems.push(format!("{}/{ns}: {k}.{c} placeholders {:?} != {:?}", l.code, placeholders(s), want));
                                }
                            }
                        }
                    }
                }
                for k in cat.keys() {
                    if !en_cat.contains_key(k) {
                        problems.push(format!("{}/{ns}: extra key {k}", l.code));
                    }
                }
            }
        }
        assert!(problems.is_empty(), "{} catalog problems:\n{}", problems.len(), problems.iter().take(80).cloned().collect::<Vec<_>>().join("\n"));
    }
}
