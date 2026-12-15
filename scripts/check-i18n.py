#!/usr/bin/env python3
"""Checks VIper translation tables.

Usage: check-i18n.py [DIR ...]

DIR is a mod folder with an `i18n/` folder of flat TOML tables (`en.toml`, `de.toml`, ...), the
framework's `crates/viper`, or the launcher's `crates/viper-play` (JSON catalogs in
`i18n/<code>/<namespace>.json`). With no DIR: the framework, the launcher and every mod under
mods/ that has an i18n folder.

Checks, against English: every key present (and no extra keys), the same {placeholders}, the plural
forms each language needs (CLDR categories, as in crates/viper-rt/src/lang.rs), and for in-game
tables that every character is one the menu font draws (MENU_GLYPHS in lang.rs). For a mod, also
that every key the Rust source asks for (TR.t/f/n("...")) exists in English. Exit 1 on problems.
"""
import json
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LANG_RS_CANDIDATES = [
    os.path.join(ROOT, "crates", "viper-rt", "src", "lang.rs"),
    os.path.join(os.path.dirname(ROOT), "viper-framework", "crates", "viper-rt", "src", "lang.rs"),
    os.path.join(os.path.dirname(ROOT), "viper", "crates", "viper-rt", "src", "lang.rs"),
]
LANG_RS = next((p for p in LANG_RS_CANDIDATES if os.path.isfile(p)), "")
LANGUAGES_JSON = os.path.join(ROOT, "crates", "viper-play", "i18n", "languages.json")

CATS = {
    "None": ["other"],
    "English": ["one", "other"],
    "French": ["one", "other"],
    "Russian": ["one", "few", "many", "other"],
    "Polish": ["one", "few", "many", "other"],
    "Czech": ["one", "few", "other"],
    "Romanian": ["one", "few", "other"],
    "Arabic": ["zero", "one", "two", "few", "many", "other"],
    "Hebrew": ["one", "two", "other"],
}
PLURAL_SUFFIXES = {"zero", "one", "two", "few", "many", "other"}


def load_languages():
    if LANG_RS and os.path.isfile(LANG_RS):
        src = open(LANG_RS, encoding="utf-8").read()
        langs = {}
        for m in re.finditer(r'(lang|rtl)\("([^"]+)", "[^"]+", "[^"]+", PluralRule::(\w+)(?:, (true|false))?\)', src):
            kind, code, rule, in_game = m.groups()
            langs[code] = {"plural": CATS[rule], "in_game": in_game == "true"}
        glyphs = []
        block = src[src.index("pub const MENU_GLYPHS"):]
        block = block[: block.index("];")]
        for a, b in re.findall(r"\('\\u\{([0-9a-fA-F]+)\}', '\\u\{([0-9a-fA-F]+)\}'\)", block):
            glyphs.append((int(a, 16), int(b, 16)))
        return langs, glyphs
    data = json.load(open(LANGUAGES_JSON, encoding="utf-8"))
    langs = {e["code"]: {"plural": CATS.get(e.get("plural", "English"), ["one", "other"]), "in_game": False} for e in data}
    return langs, []


LANGS, GLYPHS = load_languages()


def drawable(text):
    return all(c in "\n\t" or any(a <= ord(c) <= b for a, b in GLYPHS) for c in text)


def placeholders(s):
    return set(re.findall(r"\{([A-Za-z0-9_]+)\}", s))


def unescape(v):
    out, i = [], 0
    while i < len(v):
        c = v[i]
        if c == "\\" and i + 1 < len(v):
            n = v[i + 1]
            if n == "u":
                out.append(chr(int(v[i + 2:i + 6], 16)))
                i += 6
                continue
            if n == "U":
                out.append(chr(int(v[i + 2:i + 10], 16)))
                i += 10
                continue
            out.append({"n": "\n", "t": "\t", '"': '"', "\\": "\\"}.get(n, "\\" + n))
            i += 2
            continue
        out.append(c)
        i += 1
    return "".join(out)


def parse_toml(path, problems):
    table, section = {}, ""
    for n, line in enumerate(open(path, encoding="utf-8-sig"), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("["):
            section = line.strip("[]").strip()
            continue
        m = re.match(r'^([A-Za-z0-9_.\-"]+)\s*=\s*(".*"|\'.*\')\s*(#.*)?$', line)
        if not m:
            problems.append(f"{path}:{n}: not a `key = \"value\"` line")
            continue
        key = m.group(1).strip('"')
        raw = m.group(2)
        val = raw[1:-1] if raw.startswith("'") else unescape(raw[1:-1])
        full = f"{section}.{key}" if section else key
        if full in table:
            problems.append(f"{path}:{n}: duplicate key {full}")
        table[full] = val
    return table


def split_plurals(table):
    """{key: text} -> {base: {cat: text}} for keys ending in a plural category, plus singles."""
    plurals, singles = {}, {}
    for k, v in table.items():
        base, _, cat = k.rpartition(".")
        if base and cat in PLURAL_SUFFIXES:
            plurals.setdefault(base, {})[cat] = v
        else:
            singles[k] = v
    return singles, plurals


def check_tables(name, tables, in_game_only, problems):
    """tables: {code: {key: text or {cat: text}}} with plurals as dicts."""
    en = tables.get("en")
    if en is None:
        problems.append(f"{name}: no English table")
        return
    for code, t in tables.items():
        info = LANGS.get(code)
        if info is None:
            problems.append(f"{name}: {code}: not a supported language code")
            continue
        if in_game_only and not info["in_game"]:
            problems.append(f"{name}: {code}: the in-game font can't draw it; it falls back to English (drop the table)")
        for k, ev in en.items():
            if k not in t:
                problems.append(f"{name}: {code}: missing {k}")
                continue
            v = t[k]
            if isinstance(ev, dict):
                if not isinstance(v, dict):
                    problems.append(f"{name}: {code}: {k} must be a plural")
                    continue
                want = set().union(*(placeholders(x) for x in ev.values()))
                for cat in info["plural"]:
                    if cat not in v:
                        problems.append(f"{name}: {code}: {k} lacks plural form `{cat}`")
                for cat, text in v.items():
                    got = placeholders(text)
                    allowed = want | {"count"}
                    if not got <= allowed or (cat == "other" and got != want):
                        problems.append(f"{name}: {code}: {k}.{cat} placeholders {sorted(got)} != {sorted(want)}")
            else:
                if isinstance(v, dict):
                    problems.append(f"{name}: {code}: {k} must not be a plural")
                    continue
                if placeholders(v) != placeholders(ev):
                    problems.append(f"{name}: {code}: {k} placeholders {sorted(placeholders(v))} != {sorted(placeholders(ev))}")
        for k in t:
            if k not in en:
                problems.append(f"{name}: {code}: extra key {k}")
        if in_game_only and info["in_game"]:
            for k, v in t.items():
                for text in (v.values() if isinstance(v, dict) else [v]):
                    bad = sorted({c for c in text if not drawable(c)})
                    if bad:
                        problems.append(f"{name}: {code}: {k} has characters the menu font lacks: {''.join(bad)!r}")


def check_toml_dir(d, problems):
    i18n = os.path.join(d, "i18n")
    tables = {}
    for f in sorted(os.listdir(i18n)):
        if f.endswith(".toml"):
            singles, plurals = split_plurals(parse_toml(os.path.join(i18n, f), problems))
            singles.update(plurals)
            tables[f[:-5]] = singles
    check_tables(os.path.relpath(d, ROOT) if d.startswith(ROOT) else d, tables, True, problems)
    # Keys the source asks for.
    en = tables.get("en", {})
    src = os.path.join(d, "src")
    if os.path.isdir(src):
        for dirpath, _, files in os.walk(src):
            for f in files:
                if not f.endswith(".rs") or f == "i18n.rs":
                    continue
                text = open(os.path.join(dirpath, f), encoding="utf-8").read()
                # Host tests use tables of their own.
                text = text.split("#[cfg(test)]")[0]
                for m in re.finditer(r'\b(?:TR|T|FRAMEWORK|tr)\s*\.\s*([tfn])\(\s*"([A-Za-z0-9_.\-]+)"', text):
                    kind, key = m.groups()
                    ok = key in en and (isinstance(en[key], dict) if kind == "n" else not isinstance(en[key], dict))
                    if not ok:
                        problems.append(f"{os.path.join(dirpath, f)}: `{key}` ({kind}) is not in en.toml" + (" as a plural" if kind == "n" else ""))
    return len(tables)


def check_json_dir(d, problems):
    i18n = os.path.join(d, "i18n")
    tables = {}
    for code in sorted(os.listdir(i18n)):
        p = os.path.join(i18n, code)
        if not os.path.isdir(p):
            continue
        t = {}
        for f in sorted(os.listdir(p)):
            if f.endswith(".json"):
                try:
                    t.update(json.load(open(os.path.join(p, f), encoding="utf-8")))
                except ValueError as e:
                    problems.append(f"{p}/{f}: {e}")
        tables[code] = t
    for code in LANGS:
        if code not in tables:
            problems.append(f"{os.path.relpath(d, ROOT)}: no catalogs for {code}")
    check_tables(os.path.relpath(d, ROOT), tables, False, problems)
    return len(tables)


def main(argv):
    dirs = argv[1:]
    if not dirs:
        dirs = []
        for rel in (os.path.join("crates", "viper"), os.path.join("crates", "viper-play")):
            p = os.path.join(ROOT, rel)
            if os.path.isdir(os.path.join(p, "i18n")):
                dirs.append(p)
        for base in ("mods", os.path.join("mods", "examples")):
            b = os.path.join(ROOT, base)
            if os.path.isdir(b):
                for m in sorted(os.listdir(b)):
                    if os.path.isdir(os.path.join(b, m, "i18n")):
                        dirs.append(os.path.join(b, m))
    problems = []
    for d in dirs:
        d = os.path.abspath(d)
        i18n = os.path.join(d, "i18n")
        if not os.path.isdir(i18n):
            problems.append(f"{d}: no i18n folder")
            continue
        if any(f.endswith(".toml") for f in os.listdir(i18n)):
            n = check_toml_dir(d, problems)
        else:
            n = check_json_dir(d, problems)
        print(f"{os.path.relpath(d, ROOT) if d.startswith(ROOT) else d}: {n} languages")
    for p in problems[:400]:
        print(p)
    if len(problems) > 400:
        print(f"... and {len(problems) - 400} more")
    print(f"{len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
