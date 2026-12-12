//! Patcher tests on synthetic images: a small fake "game" executable described by a fake
//! [`Build`], and a small fake mod DLL. A test against your own game executable runs too when
//! `VIPER_GAME_EXE` points at it (it is never part of the repository).

use viper_layout::{link_offsets as lo, Build, Hook, HookKind, Link, Site, IMPORTS, IMPORT_COUNT, LINK_MAGIC, SECTION_NAME};
use viper_patch::pe::{self, dir, u32_at, u64_at, Pe};
use viper_patch::{check_game, config_text, inspect, patch};
use viper_rt::config::Config;

const GAME_BASE: u64 = 0x1_4000_0000;
const MOD_BASE: u64 = 0x1_8000_0000;
const TIMESTAMP: u32 = 0x1234_5678;

// --- A minimal PE writer ---------------------------------------------------------------------------

struct Sec {
    name: &'static str,
    rva: u32,
    data: Vec<u8>,
    flags: u32,
}

const CODE: u32 = 0x6000_0020;
const DATA: u32 = 0xC000_0040;
const RDATA: u32 = 0x4000_0040;

/// Lays out headers (0x400 bytes) and sections (file alignment 0x200, section alignment 0x1000).
fn build_pe(base: u64, dll: bool, entry: u32, size_of_image: u32, secs: &[Sec], dirs: &[(usize, u32, u32)]) -> Vec<u8> {
    let mut b = vec![0u8; 0x400];
    b[0..2].copy_from_slice(b"MZ");
    pe::put_u32(&mut b, 0x3C, 0x80);
    let nt = 0x80;
    b[nt..nt + 4].copy_from_slice(b"PE\0\0");
    pe::put_u16(&mut b, nt + 4, pe::MACHINE_AMD64);
    pe::put_u16(&mut b, nt + 6, secs.len() as u16);
    pe::put_u32(&mut b, nt + 8, TIMESTAMP);
    pe::put_u16(&mut b, nt + 20, 240);
    pe::put_u16(&mut b, nt + 22, if dll { 0x2022 } else { 0x0022 });
    let opt = nt + 24;
    pe::put_u16(&mut b, opt, 0x20B);
    pe::put_u32(&mut b, opt + 16, entry);
    pe::put_u64(&mut b, opt + 24, base);
    pe::put_u32(&mut b, opt + 32, 0x1000);
    pe::put_u32(&mut b, opt + 36, 0x200);
    pe::put_u32(&mut b, opt + 56, size_of_image);
    pe::put_u32(&mut b, opt + 60, 0x400);
    pe::put_u16(&mut b, opt + 68, 3);
    pe::put_u16(&mut b, opt + 70, 0x0160);
    pe::put_u32(&mut b, opt + 108, 16);
    for &(i, rva, size) in dirs {
        pe::put_u32(&mut b, opt + 112 + 8 * i, rva);
        pe::put_u32(&mut b, opt + 112 + 8 * i + 4, size);
    }
    let table = opt + 240;
    for (i, s) in secs.iter().enumerate() {
        let raw = b.len() as u32;
        let raw_size = pe::align_up(s.data.len() as u32, 0x200);
        let h = table + 40 * i;
        b[h..h + s.name.len()].copy_from_slice(s.name.as_bytes());
        pe::put_u32(&mut b, h + 8, s.data.len() as u32);
        pe::put_u32(&mut b, h + 12, s.rva);
        pe::put_u32(&mut b, h + 16, raw_size);
        pe::put_u32(&mut b, h + 20, raw);
        pe::put_u32(&mut b, h + 36, s.flags);
        b.extend_from_slice(&s.data);
        b.resize((raw + raw_size) as usize, 0);
    }
    let sum = pe::checksum(&b, opt + 64);
    pe::put_u32(&mut b, opt + 64, sum);
    b
}

/// An import directory at `rva` for `IMPORTS` (grouped by DLL). Returns the blob and its size.
fn import_blob(rva: u32) -> (Vec<u8>, u32) {
    let mut dlls: Vec<(&str, Vec<&str>)> = Vec::new();
    for (d, f) in IMPORTS {
        match dlls.iter_mut().find(|(n, _)| n == d) {
            Some((_, fs)) => fs.push(f),
            None => dlls.push((d, vec![f])),
        }
    }
    // Layout: descriptors | per DLL: lookup table, address table | names.
    let desc_size = 20 * (dlls.len() + 1);
    let mut tables = Vec::new(); // (lookup offset, iat offset) per dll
    let mut off = desc_size;
    for (_, fs) in &dlls {
        let n = 8 * (fs.len() + 1);
        tables.push((off, off + n));
        off += 2 * n;
    }
    let mut b = vec![0u8; off];
    for (i, (dll, fs)) in dlls.iter().enumerate() {
        let (ilt, iat) = tables[i];
        for (k, f) in fs.iter().enumerate() {
            let hint_name = rva + b.len() as u32;
            b.extend_from_slice(&[0, 0]);
            b.extend_from_slice(f.as_bytes());
            b.push(0);
            if b.len() % 2 == 1 {
                b.push(0);
            }
            pe::put_u64(&mut b, ilt + 8 * k, hint_name as u64);
            pe::put_u64(&mut b, iat + 8 * k, hint_name as u64);
        }
        let name = rva + b.len() as u32;
        b.extend_from_slice(dll.as_bytes());
        b.push(0);
        let d = 20 * i;
        pe::put_u32(&mut b, d, rva + ilt as u32);
        pe::put_u32(&mut b, d + 12, name);
        pe::put_u32(&mut b, d + 16, rva + iat as u32);
    }
    (b, desc_size as u32)
}

/// The IAT slot RVA the fake game has for `IMPORTS[i]`.
fn game_slot(exe: &[u8], i: usize) -> u32 {
    let pe = Pe::parse(exe).unwrap();
    let (d, f) = IMPORTS[i];
    pe.imports(exe)
        .unwrap()
        .into_iter()
        .find(|(dd, ff, _)| dd == d && ff == f)
        .unwrap()
        .2
}

// The fake game: .text at 0x1000 with a function at 0x1000, the dispatch site (a `jmp rel32` thunk
// at 0x1100 to 0x1200) and a signature site at 0x1300; .rdata at 0x2000 with imports, an exception
// table and unwind info; .reloc at 0x3000.
const SITE_BYTES: &[u8] = &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28];
const HOOK_BYTES: &[u8] = &[0xE9, 0xFB, 0x00, 0x00, 0x00];

const FAKE_SITES: &[Site] = &[
    Site {
        name: "FAKE_FUNCTION",
        rva: 0x1300,
        bytes: SITE_BYTES,
    },
    Site::placeholder("FAKE_LATER"),
];

fn fake_build(hook: Hook) -> Build {
    Build {
        name: "fake game",
        timestamp: TIMESTAMP,
        size_of_image: 0x4000,
        preferred_base: GAME_BASE,
        input_dispatch: hook,
        early_dispatch: Hook::placeholder("FAKE_EARLY"),
        sites: FAKE_SITES,
        vtable_slots: &[],
    }
}

/// The `jmp rel32` thunk at 0x1100, retargeted.
fn hook_site() -> Hook {
    Hook {
        site: Site {
            name: "FAKE_DISPATCH",
            rva: 0x1100,
            bytes: HOOK_BYTES,
        },
        kind: HookKind::Branch,
    }
}

/// The function at 0x1300, detoured at its 6-byte prologue (`push rsi; push rdi; sub rsp, 0x28`).
fn prologue_hook() -> Hook {
    Hook {
        site: Site {
            name: "FAKE_HANDLER",
            rva: 0x1300,
            bytes: SITE_BYTES,
        },
        kind: HookKind::Prologue { len: 6 },
    }
}

fn fake_game() -> Vec<u8> {
    let mut text = vec![0xCCu8; 0x400];
    text[0..1].copy_from_slice(&[0xC3]);
    text[0x100..0x105].copy_from_slice(HOOK_BYTES);
    text[0x200] = 0xC3;
    text[0x300..0x306].copy_from_slice(SITE_BYTES);
    text[0x380..0x385].copy_from_slice(EARLY_BYTES);
    let (mut rdata, idir_size) = import_blob(0x2000);
    rdata.resize(rdata.len().next_multiple_of(4), 0);
    let unwind = 0x2000 + rdata.len() as u32;
    rdata.extend_from_slice(&[1, 0, 0, 0]);
    // The function at 0x1300: prologue of 6 bytes, codes for `sub rsp, 0x28`, `push rdi`, `push rsi`.
    let unwind2 = 0x2000 + rdata.len() as u32;
    rdata.extend_from_slice(&[1, 6, 3, 0, 6, 0x42, 2, 0x70, 1, 0x60, 0, 0]);
    let pdata = 0x2000 + rdata.len() as u32;
    for v in [0x1000u32, 0x1001, unwind, 0x1200, 0x1201, unwind, 0x1300, 0x1310, unwind2] {
        rdata.extend_from_slice(&v.to_le_bytes());
    }
    // A pointer in .rdata the loader rebases, and its relocation.
    let ptr_at = 0x2000 + rdata.len() as u32;
    rdata.extend_from_slice(&(GAME_BASE + 0x1000).to_le_bytes());
    let reloc = pe::encode_relocs(vec![ptr_at]);
    let rsize = reloc.len() as u32;
    build_pe(
        GAME_BASE,
        false,
        0x1000,
        0x4000,
        &[
            Sec {
                name: ".text",
                rva: 0x1000,
                data: text,
                flags: CODE,
            },
            Sec {
                name: ".rdata",
                rva: 0x2000,
                data: rdata,
                flags: RDATA,
            },
            Sec {
                name: ".reloc",
                rva: 0x3000,
                data: reloc,
                flags: RDATA,
            },
        ],
        &[
            (dir::IMPORT, 0x2000, idir_size),
            (dir::EXCEPTION, pdata, 36),
            (dir::BASERELOC, 0x3000, rsize),
        ],
    )
}

// The fake mod: .text at 0x1000 (the hook entry at 0x1010), .data at 0x2000 (the link block, then
// a pointer to the hook entry), .rdata at 0x4000 (exports, unwind info with a handler flag, exception
// table), .reloc at 0x5000.
const MOD_HOOK: u32 = 0x1010;
const MOD_LINK: u32 = 0x2000;
const MOD_EARLY: u32 = 0x1020;
/// `call 0x1200` at 0x1380 in the fake game: the early site.
const EARLY_BYTES: &[u8] = &[0xE8, 0x7B, 0xFE, 0xFF, 0xFF];

fn early_site() -> Hook {
    Hook {
        site: Site {
            name: "FAKE_EARLY",
            rva: 0x1380,
            bytes: EARLY_BYTES,
        },
        kind: HookKind::Branch,
    }
}
const MOD_PTR: u32 = 0x2000 + lo::SIZE as u32;

fn link_bytes() -> Vec<u8> {
    let l = Link::unlinked();
    let mut b = vec![0u8; lo::SIZE];
    pe::put_u64(&mut b, lo::MAGIC, l.magic);
    pe::put_u32(&mut b, lo::ABI, l.abi);
    b
}

fn fake_mod(with_entry: bool) -> Vec<u8> {
    fake_mod_with(with_entry, false)
}

/// `early`: also export `viper_early_init` (at 0x1020).
fn fake_mod_with(with_entry: bool, early: bool) -> Vec<u8> {
    let mut text = vec![0xCCu8; 0x40];
    text[0x10] = 0xC3;
    text[0x20] = 0xC3;
    let mut data = link_bytes();
    data.extend_from_slice(&(MOD_BASE + MOD_HOOK as u64).to_le_bytes());

    let mut rdata = Vec::new();
    let mut names = vec![("VIPER_LINK", MOD_LINK), ("viper_input_hook", MOD_HOOK)];
    if early {
        names.push(("viper_early_init", MOD_EARLY));
    }
    let names = names;
    let edir = 0x4000u32;
    rdata.resize(40, 0);
    let funcs = edir + rdata.len() as u32;
    for &(_, r) in &names {
        rdata.extend_from_slice(&r.to_le_bytes());
    }
    let name_ptrs = edir + rdata.len() as u32;
    rdata.resize(rdata.len() + 4 * names.len(), 0);
    let ords = edir + rdata.len() as u32;
    for i in 0..names.len() as u16 {
        rdata.extend_from_slice(&i.to_le_bytes());
    }
    for (i, (n, _)) in names.iter().enumerate() {
        let at = edir + rdata.len() as u32;
        rdata.extend_from_slice(n.as_bytes());
        rdata.push(0);
        pe::put_u32(&mut rdata, (name_ptrs - edir) as usize + 4 * i, at);
    }
    let esize = rdata.len() as u32;
    pe::put_u32(&mut rdata, 20, names.len() as u32);
    pe::put_u32(&mut rdata, 24, names.len() as u32);
    pe::put_u32(&mut rdata, 28, funcs);
    pe::put_u32(&mut rdata, 32, name_ptrs);
    pe::put_u32(&mut rdata, 36, ords);
    rdata.resize(rdata.len().next_multiple_of(4), 0);
    let unwind = edir + rdata.len() as u32;
    rdata.extend_from_slice(&[1 | (1 << 3), 0, 0, 0, 0, 0, 0, 0]); // version 1, exception handler flag
    let pdata = edir + rdata.len() as u32;
    for v in [MOD_HOOK, MOD_HOOK + 1, unwind] {
        rdata.extend_from_slice(&v.to_le_bytes());
    }
    let reloc = pe::encode_relocs(vec![MOD_PTR]);
    let rsize = reloc.len() as u32;
    build_pe(
        MOD_BASE,
        true,
        if with_entry { MOD_HOOK } else { 0 },
        0x6000,
        &[
            Sec {
                name: ".text",
                rva: 0x1000,
                data: text,
                flags: CODE,
            },
            Sec {
                name: ".data",
                rva: 0x2000,
                data,
                flags: DATA,
            },
            Sec {
                name: ".rdata",
                rva: 0x4000,
                data: rdata,
                flags: RDATA,
            },
            Sec {
                name: ".reloc",
                rva: 0x5000,
                data: reloc,
                flags: RDATA,
            },
        ],
        &[
            (dir::EXPORT, edir, esize),
            (dir::EXCEPTION, pdata, 12),
            (dir::BASERELOC, 0x5000, rsize),
        ],
    )
}

// --- Tests -----------------------------------------------------------------------------------------

#[test]
fn relocation_blocks_are_well_formed() {
    let b = pe::encode_relocs(vec![0x1008, 0x1000, 0x2ff8, 0x1000, 0x1010]);
    // Page 0x1000: 3 entries + 1 pad = 8 + 8 bytes; page 0x2000: 1 entry + pad = 8 + 4.
    assert_eq!(b.len(), 16 + 12);
    assert_eq!(u32_at(&b, 0).unwrap(), 0x1000);
    assert_eq!(u32_at(&b, 4).unwrap(), 16);
    assert_eq!(pe::u16_at(&b, 8).unwrap(), 0xA000);
    assert_eq!(pe::u16_at(&b, 14).unwrap(), 0, "padding entry");
    assert_eq!(u32_at(&b, 16).unwrap(), 0x2000);
    assert_eq!(pe::u16_at(&b, 24).unwrap(), 0xAFF8);
}

#[test]
fn fake_images_parse() {
    let exe = fake_game();
    let pe = Pe::parse(&exe).unwrap();
    assert_eq!(pe.timestamp, TIMESTAMP);
    assert_eq!(pe.imports(&exe).unwrap().len(), IMPORT_COUNT);
    assert_eq!(pe::checksum(&exe, pe.opt + 64), u32_at(&exe, pe.opt + 64).unwrap());
    let dll = fake_mod(false);
    let m = Pe::parse(&dll).unwrap();
    assert_eq!(
        m.exports(&dll).unwrap(),
        vec![("VIPER_LINK".to_string(), MOD_LINK), ("viper_input_hook".to_string(), MOD_HOOK)]
    );
}

#[test]
fn patches_the_fake_game() {
    let exe = fake_game();
    let original = exe.clone();
    let build = fake_build(hook_site());
    let config = "keys.spawn_vehicle = \"F5\"\n";
    let (out, r) = patch(&exe, &fake_mod(false), config, &build).unwrap();
    assert_eq!(exe, original, "the input is not modified");

    let pe = Pe::parse(&out).unwrap();
    let s = pe.sections.iter().find(|s| s.name == SECTION_NAME).unwrap();
    assert_eq!(s.virtual_address, 0x4000);
    assert_eq!(r.section_rva, 0x4000);
    // The image ends with the last .viper part.
    assert_eq!(pe.size_of_image, 0x4000 + pe::align_up(r.section_size, 0x1000));

    // The dispatch site now jumps to the hook entry; the old target is the resume address.
    assert_eq!(r.hook_resume, 0x1200);
    assert_eq!(r.hook_entry, 0x4000 + MOD_HOOK);
    let site = pe.bytes(&out, 0x1100, 5).unwrap();
    assert_eq!(site[0], 0xE9);
    assert_eq!(
        0x1105 + i32::from_le_bytes(site[1..5].try_into().unwrap()) as i64,
        (0x4000 + MOD_HOOK) as i64
    );

    // The link block.
    let l = 0x4000 + MOD_LINK;
    let rd64 = |rva: u32| u64_at(pe.bytes(&out, rva, 8).unwrap(), 0).unwrap();
    assert_eq!(rd64(l + lo::MAGIC as u32), LINK_MAGIC);
    assert_eq!(u32_at(pe.bytes(&out, l + lo::LINKED as u32, 4).unwrap(), 0).unwrap(), 1);
    assert_eq!(rd64(l + lo::GAME_BASE as u32), GAME_BASE);
    assert_eq!(rd64(l + lo::HOOK_RESUME as u32), GAME_BASE + 0x1200);
    for (i, imp) in IMPORTS.iter().enumerate() {
        assert_eq!(
            rd64(l + (lo::IMPORTS + 8 * i) as u32),
            GAME_BASE + game_slot(&exe, i) as u64,
            "{imp:?}"
        );
    }
    // The mod's own pointer was rebased to its new home.
    assert_eq!(rd64(0x4000 + MOD_PTR), GAME_BASE + 0x4000 + MOD_HOOK as u64);

    // Relocations: the game's entry, the mod's, and the link block's pointers.
    let relocs: Vec<u32> = pe
        .relocs(&out)
        .unwrap()
        .into_iter()
        .filter(|r| r.1 == pe::REL_DIR64)
        .map(|r| r.0)
        .collect();
    assert!(relocs.iter().any(|&r| r < 0x4000), "the game's relocation is kept");
    for want in [
        0x4000 + MOD_PTR,
        l + lo::GAME_BASE as u32,
        l + lo::HOOK_RESUME as u32,
        l + lo::IMPORTS as u32,
    ] {
        assert!(relocs.contains(&want), "{want:#x}");
    }
    assert_eq!(r.relocs_added, 3 + IMPORT_COUNT);

    // Exception table: the game's three entries, then the mod's, rebased, handler flag stripped.
    let (prva, psize) = pe.dir(&out, dir::EXCEPTION).unwrap();
    assert_eq!(psize, 48);
    let pd = pe.bytes(&out, prva, 48).unwrap();
    assert_eq!(u32_at(pd, 36).unwrap(), 0x4000 + MOD_HOOK);
    let unwind = u32_at(pd, 44).unwrap();
    assert_eq!(pe.bytes(&out, unwind, 1).unwrap()[0], 1, "handler flags stripped");
    assert_eq!(r.handlers_stripped, 1);

    // What --info reads back.
    let info = inspect(&out).unwrap();
    assert_eq!(info.config, config);
    assert_eq!(info.game_timestamp, TIMESTAMP);
    assert_eq!(info.hook_resume, 0x1200);
    assert_eq!(info.imports.len(), IMPORT_COUNT);

    // A patched executable is not patched again.
    assert!(patch(&out, &fake_mod(false), "", &build).unwrap_err().0.contains("already patched"));
}

#[test]
fn detours_a_function_prologue_through_a_trampoline() {
    let exe = fake_game();
    let (out, r) = patch(&exe, &fake_mod(false), "", &fake_build(prologue_hook())).unwrap();
    let pe = Pe::parse(&out).unwrap();
    let t = r.trampoline.expect("a trampoline");
    assert_eq!(t.relocated, 6);
    assert_eq!(r.hook_resume, t.rva);
    assert!(t.rva >= 0x4000 && t.rva % 16 == 0, "in .viper, after the mod image");

    // The function now starts with a jmp to the hook entry; the leftover byte is int3.
    let site = pe.bytes(&out, 0x1300, 6).unwrap();
    assert_eq!(site[0], 0xE9);
    assert_eq!(
        0x1305 + i32::from_le_bytes(site[1..5].try_into().unwrap()) as i64,
        r.hook_entry as i64
    );
    assert_eq!(site[5], 0xCC);
    assert_eq!(
        pe.bytes(&out, 0x1306, 4).unwrap(),
        pe.bytes(&exe, 0x1306, 4).unwrap(),
        "the rest is untouched"
    );

    // The trampoline: the original prologue, then a jmp back to the instruction after it.
    let tr = pe.bytes(&out, t.rva, 11).unwrap();
    assert_eq!(&tr[..6], SITE_BYTES);
    assert_eq!(tr[6], 0xE9);
    assert_eq!(t.rva as i64 + 11 + i32::from_le_bytes(tr[7..11].try_into().unwrap()) as i64, 0x1306);

    // The link block resumes at the trampoline, and the loader rebases that pointer.
    let l = 0x4000 + MOD_LINK + lo::HOOK_RESUME as u32;
    assert_eq!(u64_at(pe.bytes(&out, l, 8).unwrap(), 0).unwrap(), GAME_BASE + t.rva as u64);
    assert!(pe.relocs(&out).unwrap().contains(&(l, pe::REL_DIR64)));
    assert_eq!(inspect(&out).unwrap().hook_resume, t.rva);

    // The trampoline is covered by the function's own unwind data (same prologue, same offsets),
    // as the last, still sorted, exception-table entry.
    assert!(t.unwind);
    let (prva, psize) = pe.dir(&out, dir::EXCEPTION).unwrap();
    let pd = pe.bytes(&out, prva, psize as usize).unwrap();
    let last = psize as usize - 12;
    assert_eq!(u32_at(pd, last).unwrap(), t.rva);
    assert_eq!(u32_at(pd, last + 4).unwrap(), t.rva + 11);
    assert_eq!(
        u32_at(pd, last + 8).unwrap(),
        u32_at(pd, 2 * 12 + 8).unwrap(),
        "the 0x1300 function's unwind info"
    );
    assert_eq!(r.unwind_entries_added, 2);
}

#[test]
fn refuses_other_builds() {
    let build = fake_build(hook_site());
    let mut exe = fake_game();
    let pe = Pe::parse(&exe).unwrap();
    // A changed signature byte names the site.
    let o = pe.offset(0x1302).unwrap();
    exe[o] = 0x90;
    let e = check_game(&exe, &build).unwrap_err().0;
    assert!(e.contains("FAKE_FUNCTION") && e.contains("0x1300"), "{e}");
    // Another timestamp.
    let mut exe = fake_game();
    pe::put_u32(&mut exe, pe.nt + 8, 1);
    assert!(check_game(&exe, &build).unwrap_err().0.contains("unsupported game build"));
    // The real build's description refuses the fake game.
    assert!(check_game(&fake_game(), &viper_layout::game::SUPPORTED).is_err());
}

#[test]
fn refuses_to_patch_without_a_dispatch_site() {
    let build = fake_build(Hook::placeholder("FAKE_DISPATCH"));
    check_game(&fake_game(), &build).expect("the rest of the build still verifies");
    let e = patch(&fake_game(), &fake_mod(false), "", &build).unwrap_err().0;
    assert!(e.contains("not identified yet") && e.contains("FAKE_DISPATCH"), "{e}");
}

#[test]
fn refuses_bad_mods() {
    let build = fake_build(hook_site());
    let e = patch(&fake_game(), &fake_mod(true), "", &build).unwrap_err().0;
    assert!(e.contains("entry point"), "{e}");
    let e = patch(&fake_game(), &fake_game(), "", &build).unwrap_err().0;
    assert!(e.starts_with("mod:"), "{e}");
    let big = "x".repeat(viper_layout::CONFIG_SIZE);
    assert!(patch(&fake_game(), &fake_mod(false), &big, &build)
        .unwrap_err()
        .0
        .contains("config"));
}

#[test]
fn config_is_checked_before_embedding() {
    let (c, _) = Config::parse("[keys]\nspawn_vehicle = \"Ctrl+F5\"\n[mod]\nvehicle = 0x10\n");
    let text = config_text(&c).unwrap();
    assert_eq!(Config::parse(&text).0, c);
    let (c, _) = Config::parse("[keys]\nspawn_vehicle = F55\n");
    assert!(config_text(&c).unwrap_err().0.contains("keys.spawn_vehicle"));
    let (c, _) = Config::parse("[viper]\nlog_fiel = true\n");
    assert!(config_text(&c).unwrap_err().0.contains("viper.log_fiel"));
}

/// Checks the supported build against your own copy of the game, if `VIPER_GAME_EXE` is set.
#[test]
fn supported_build_matches_your_game() {
    let Ok(p) = std::env::var("VIPER_GAME_EXE") else {
        eprintln!("note: VIPER_GAME_EXE not set; skipping the check against your game executable");
        return;
    };
    let exe = std::fs::read(&p).expect("VIPER_GAME_EXE is readable");
    let build = &viper_layout::game::SUPPORTED;
    let pe = check_game(&exe, build).expect("the supported build's signatures match");
    let slots = viper_patch::resolve_imports(&pe, &exe).expect("every borrowed import is there");
    let rvas: Vec<u32> = slots.iter().map(|(_, _, rva)| *rva).collect();
    assert_eq!(rvas, viper_layout::game::IMPORT_SLOTS, "viper-loader links mods with these slots");
    let wrong = viper_layout::ImportSlot { dll: "api-ms-win-core-file-l1-1-0.dll", name: "DeleteFileW", rva: viper_layout::game::OPTIONAL_IMPORTS[0].rva };
    assert!(viper_patch::check_optional_imports(&pe, &exe, &[wrong]).is_err(), "a slot naming another import is refused");
    assert_eq!(pe::checksum(&exe, pe.opt + 64), u32_at(&exe, pe.opt + 64).unwrap());
    let (out, r) = patch(&exe, &fake_mod(false), "", build).expect("patches");
    let t = r.trampoline.expect("the cheat-input handler is detoured through a trampoline");
    assert!(t.unwind, "with the handler's own unwind data");
    assert_eq!(inspect(&out).unwrap().hook_resume, t.rva);
}

/// Links the example trainer (when `build.sh` has built it) into the fake game.
#[test]
fn links_the_built_example_mod() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../mods/examples/trainer/target/x86_64-pc-windows-msvc/release/viper_trainer.dll");
    let Ok(dll) = std::fs::read(&p) else {
        eprintln!("note: the example mod is not built ({}); skipping", p.display());
        return;
    };
    let (out, r) = patch(&fake_game(), &dll, "", &fake_build(hook_site())).expect("the example mod links");
    assert!(r.unwind_entries_added > 10, "the mod's unwind data is merged");
    let pe = Pe::parse(&out).unwrap();
    // The hook entry's final `jmp [rip + X]` reads the link block's resume pointer.
    let entry = pe.bytes(&out, r.hook_entry, 0x60).unwrap();
    let at = entry
        .windows(2)
        .position(|w| w == [0xFF, 0x25])
        .expect("the hook ends in an indirect jmp");
    let disp = i32::from_le_bytes(entry[at + 2..at + 6].try_into().unwrap());
    let slot = (r.hook_entry as i64 + at as i64 + 6 + disp as i64) as u32;
    assert_eq!(u64_at(pe.bytes(&out, slot, 8).unwrap(), 0).unwrap(), GAME_BASE + 0x1200);
    let relocs = pe.relocs(&out).unwrap();
    assert!(
        relocs.iter().any(|&(rva, t)| rva == slot && t == pe::REL_DIR64),
        "and the loader rebases it"
    );
}

#[test]
fn chains_several_mods() {
    use viper_patch::{patch_mods, ModInput};
    let exe = fake_game();
    let (a, b, c) = (fake_mod(false), fake_mod(false), fake_mod(false));
    let inputs = [
        ModInput { name: "a".into(), dll: &a, config: "[mod]\nwho = \"a\"\n".into() },
        ModInput { name: "b".into(), dll: &b, config: "[mod]\nwho = \"b\"\n".into() },
        ModInput { name: "c".into(), dll: &c, config: String::new() },
    ];
    let (out, r) = patch_mods(&exe, &inputs, &fake_build(prologue_hook())).unwrap();
    let pe = Pe::parse(&out).unwrap();
    assert_eq!(r.mods.len(), 3);
    // Page-aligned, in order, the trampoline after the last.
    for w in r.mods.windows(2) {
        assert!(w[1].rva >= w[0].rva + w[0].size && w[1].rva % 0x1000 == 0);
    }
    let t = r.trampoline.unwrap();
    assert!(t.rva >= r.mods[2].rva + r.mods[2].size);

    // The site reaches the first mod; each continues into the next; the last into the game.
    let site = pe.bytes(&out, 0x1300, 5).unwrap();
    assert_eq!(0x1305 + i32::from_le_bytes(site[1..5].try_into().unwrap()) as i64, r.mods[0].hook_entry as i64);
    let relocs = pe.relocs(&out).unwrap();
    for (k, m) in r.mods.iter().enumerate() {
        let next = r.mods.get(k + 1).map_or(t.rva, |n| n.hook_entry);
        let l = m.rva + MOD_LINK + lo::HOOK_RESUME as u32;
        assert_eq!(u64_at(pe.bytes(&out, l, 8).unwrap(), 0).unwrap(), GAME_BASE + next as u64, "mod {k}");
        assert!(relocs.contains(&(l, pe::REL_DIR64)));
        let slot = u32_at(pe.bytes(&out, m.rva + MOD_LINK + lo::MODS as u32, 4).unwrap(), 0).unwrap();
        assert_eq!(Link::slot(slot), (k as u16, 3));
    }

    let info = inspect(&out).unwrap();
    assert_eq!(info.mods.len(), 3);
    assert_eq!(info.hook_resume, t.rva);
    assert!(info.mods[1].config.contains("\"b\""));
    assert_eq!(info.mods[2].config, "");

    // Every mod's functions are in the exception table, still sorted.
    let (prva, psize) = pe.dir(&out, dir::EXCEPTION).unwrap();
    let pd = pe.bytes(&out, prva, psize as usize).unwrap();
    for m in &r.mods {
        assert!((0..psize as usize / 12).any(|k| {
            let b = u32_at(pd, 12 * k).unwrap();
            b >= m.rva && b < m.rva + m.size
        }));
    }
}

#[test]
fn registers_mods_early_through_a_stub() {
    use viper_patch::{patch_mods, ModInput};
    let exe = fake_game();
    let (a, b, c) = (fake_mod_with(false, true), fake_mod(false), fake_mod_with(false, true));
    let inputs = [
        ModInput { name: "a".into(), dll: &a, config: String::new() },
        ModInput { name: "b".into(), dll: &b, config: String::new() },
        ModInput { name: "c".into(), dll: &c, config: String::new() },
    ];
    let mut build = fake_build(prologue_hook());
    build.early_dispatch = early_site();
    let (out, r) = patch_mods(&exe, &inputs, &build).unwrap();
    let pe = Pe::parse(&out).unwrap();
    let e = r.early.expect("an early stub");
    assert_eq!((e.site, e.resume, e.mods), (0x1380, 0x1200, 2));
    assert!(e.stub > r.trampoline.unwrap().rva);

    // The site calls the stub; the stub calls a's and c's `viper_early_init` (b has none), in
    // order, then jumps to the original target.
    let site = pe.bytes(&out, 0x1380, 5).unwrap();
    assert_eq!(site[0], 0xE8);
    assert_eq!(0x1385 + i32::from_le_bytes(site[1..5].try_into().unwrap()) as i64, e.stub as i64);
    let code = pe.bytes(&out, e.stub, 34 + 2 * 5 + 34 + 5).unwrap();
    let target = |at: usize| (e.stub as i64 + at as i64 + 5 + i32::from_le_bytes(code[at + 1..at + 5].try_into().unwrap()) as i64) as u32;
    assert_eq!((code[34], target(34)), (0xE8, r.mods[0].rva + MOD_EARLY));
    assert_eq!((code[39], target(39)), (0xE8, r.mods[2].rva + MOD_EARLY));
    assert_eq!((code[78], target(78)), (0xE9, 0x1200));

    // It has unwind data, and the table stays sorted (`verify` checks the order).
    let (prva, psize) = pe.dir(&out, dir::EXCEPTION).unwrap();
    let pd = pe.bytes(&out, prva, psize as usize).unwrap();
    let k = (0..psize as usize / 12).find(|&k| u32_at(pd, 12 * k).unwrap() == e.stub).expect("stub in .pdata");
    assert_eq!(u32_at(pd, 12 * k + 4).unwrap(), e.stub + code.len() as u32);
    let u = pe.bytes(&out, u32_at(pd, 12 * k + 8).unwrap(), 4).unwrap();
    assert_eq!(u, &[1, 10, 5, 0]);

    // Without a mod that has the export, or without a site, nothing changes there.
    let (out, r) = patch_mods(&exe, &inputs[1..2], &build).unwrap();
    assert!(r.early.is_none());
    assert_eq!(Pe::parse(&out).unwrap().bytes(&out, 0x1380, 5).unwrap(), EARLY_BYTES);
    let (_, r) = patch_mods(&exe, &inputs, &fake_build(prologue_hook())).unwrap();
    assert!(r.early.is_none());
}

#[test]
fn one_bad_mod_names_itself() {
    use viper_patch::{patch_mods, ModInput};
    let exe = fake_game();
    let good = fake_mod(false);
    let bad = fake_mod(true);
    let inputs = [
        ModInput { name: "good".into(), dll: &good, config: String::new() },
        ModInput { name: "broken".into(), dll: &bad, config: String::new() },
    ];
    let e = patch_mods(&exe, &inputs, &fake_build(hook_site())).unwrap_err();
    assert!(e.0.starts_with("broken: "), "{}", e.0);
    assert!(patch_mods(&exe, &[], &fake_build(hook_site())).is_err());
}

#[test]
fn chains_the_built_example_mods() {
    use viper_patch::{patch_mods, ModInput};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods/examples");
    let read = |m: &str| std::fs::read(dir.join(format!("{m}/target/x86_64-pc-windows-msvc/release/viper_{m}.dll")));
    let (Ok(trainer), Ok(waypoint)) = (read("trainer"), read("waypoint")) else {
        eprintln!("note: the example mods are not both built; skipping");
        return;
    };
    let inputs = [
        ModInput { name: "viper_trainer".into(), dll: &trainer, config: String::new() },
        ModInput { name: "viper_waypoint".into(), dll: &waypoint, config: "[keys]\ngo_waypoint = \"Ctrl+F11\"\n".into() },
    ];
    let (out, r) = patch_mods(&fake_game(), &inputs, &fake_build(hook_site())).expect("both link");
    let pe = Pe::parse(&out).unwrap();
    // Each hook entry ends in `jmp [rip + X]` through its own link block: the first mod continues
    // into the second, the second into the game.
    for (k, m) in r.mods.iter().enumerate() {
        let entry = pe.bytes(&out, m.hook_entry, 0x60).unwrap();
        let at = entry.windows(2).position(|w| w == [0xFF, 0x25]).expect("an indirect jmp");
        let disp = i32::from_le_bytes(entry[at + 2..at + 6].try_into().unwrap());
        let slot = (m.hook_entry as i64 + at as i64 + 6 + disp as i64) as u32;
        let next = r.mods.get(k + 1).map_or(0x1200, |n| n.hook_entry);
        assert_eq!(u64_at(pe.bytes(&out, slot, 8).unwrap(), 0).unwrap(), GAME_BASE + next as u64, "mod {k}");
    }
    let info = inspect(&out).unwrap();
    assert_eq!(info.mods.iter().map(|m| m.slot).collect::<Vec<_>>(), [(0, 2), (1, 2)]);
    assert!(info.mods[1].config.contains("Ctrl+F11"));
}

/// Maps a PE file the way the system loader lays it out in memory (headers and sections at their
/// RVAs; relocations aren't needed for the reads below).
fn map_image(file: &[u8]) -> Vec<u8> {
    let pe = Pe::parse(file).unwrap();
    let size_of_image = u32_at(file, pe.opt + 56).unwrap() as usize;
    let headers = u32_at(file, pe.opt + 60).unwrap() as usize;
    let mut img = vec![0u8; size_of_image];
    img[..headers].copy_from_slice(&file[..headers]);
    let nt = u32_at(file, 0x3C).unwrap() as usize;
    let count = u16::from_le_bytes([file[nt + 6], file[nt + 7]]) as usize;
    let first = pe.opt + u16::from_le_bytes([file[nt + 20], file[nt + 21]]) as usize;
    for i in 0..count {
        let s = first + 40 * i;
        let (va, raw_size, raw) = (u32_at(file, s + 12).unwrap() as usize, u32_at(file, s + 16).unwrap() as usize, u32_at(file, s + 20).unwrap() as usize);
        let n = raw_size.min(size_of_image - va).min(file.len() - raw);
        img[va..va + n].copy_from_slice(&file[raw..raw + n]);
    }
    img
}

/// Links the built mods (when `build.sh` has built them) the way the hot-reload host does after
/// the system loader mapped them: finds their exports and fills their link block.
#[test]
fn hot_links_the_built_mods() {
    use viper_layout::{HOOK_EXPORT, LINK_EXPORT, UNLOAD_EXPORT};
    use viper_rt::hot::{find_export, fill_link, is_dll, LinkValues};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    let mut any = false;
    for rel in ["hotload/target/x86_64-pc-windows-msvc/release/viper_hotload.dll", "examples/trainer/target/x86_64-pc-windows-msvc/release/viper_trainer.dll"] {
        let Ok(dll) = std::fs::read(root.join(rel)) else {
            eprintln!("note: {rel} is not built; skipping it");
            continue;
        };
        any = true;
        assert!(is_dll(&dll), "{rel}");
        let mut img = map_image(&dll);
        let base = img.as_mut_ptr() as usize;
        let imports = [0x1_4679_3000u64; IMPORT_COUNT];
        let values = LinkValues { game_base: GAME_BASE, game_timestamp: 7, slot: (2, 3), imports, hook_resume: 0x1234, config: b"[keys]\nmenu = \"F3\"\n" };
        // SAFETY: a complete image in `img`.
        unsafe {
            let link = find_export(base, LINK_EXPORT).expect("VIPER_LINK");
            let entry = find_export(base, HOOK_EXPORT).expect("viper_input_hook");
            assert!(find_export(base, UNLOAD_EXPORT).is_some(), "{rel}: viper_unload");
            assert!(find_export(base, "viper_queue_action").is_some());
            assert!(entry > base && entry < base + img.len());
            fill_link(link as *mut u8, &values).expect("links");
            let l = std::ptr::read_unaligned(link as *const Link);
            assert_eq!((l.linked, l.game_base, l.hook_resume, Link::slot(l.mods)), (1, GAME_BASE, 0x1234, (2, 3)));
            assert_eq!(&l.config[..6], b"[keys]");
            assert!(fill_link(link as *mut u8, &values).is_err(), "once only");
            // The hook entry's final `jmp [rip + X]` reads the resume pointer just written.
            let code = std::slice::from_raw_parts(entry as *const u8, 0x60);
            let at = code.windows(2).position(|w| w == [0xFF, 0x25]).expect("an indirect jmp");
            let disp = i32::from_le_bytes(code[at + 2..at + 6].try_into().unwrap());
            let slot = (entry as i64 + at as i64 + 6 + disp as i64) as usize;
            assert_eq!(slot, link + lo::HOOK_RESUME, "{rel}");
        }
    }
    if !any {
        eprintln!("note: no built mods; skipping");
    }
}

/// IMAGE_SCN_MEM_EXECUTE.
const EXECUTE: u32 = 0x2000_0000;

/// The .viper sections of a patched image, in address order.
fn viper_sections(pe: &Pe) -> Vec<&pe::Section> {
    let mut v: Vec<_> = pe.sections.iter().filter(|s| s.name == SECTION_NAME).collect();
    v.sort_by_key(|s| s.virtual_address);
    v
}

#[test]
fn viper_is_split_into_code_and_data_parts() {
    use viper_patch::{patch_mods, ModInput};
    let exe = fake_game();
    let (a, b) = (fake_mod_with(false, true), fake_mod(false));
    let inputs = [
        ModInput { name: "a".into(), dll: &a, config: String::new() },
        ModInput { name: "b".into(), dll: &b, config: String::new() },
    ];
    let mut build = fake_build(prologue_hook());
    build.early_dispatch = early_site();
    let (out, r) = patch_mods(&exe, &inputs, &build).unwrap();
    let pe = Pe::parse(&out).unwrap();
    let parts = viper_sections(&pe);
    assert!(parts.len() > 2, "several .viper parts: {parts:?}");
    assert_eq!(parts.len(), r.sections.len());

    // Consecutive, page-aligned, with continuous raw data, and alternating code / data.
    for w in parts.windows(2) {
        assert_eq!(w[1].virtual_address, w[0].virtual_address + pe::align_up(w[0].virtual_size, 0x1000));
        assert_eq!(w[1].raw_offset, w[0].raw_offset + w[0].raw_size);
        assert_ne!(w[0].characteristics & EXECUTE, w[1].characteristics & EXECUTE);
    }
    for s in &parts {
        assert_eq!(s.virtual_address % 0x1000, 0);
        assert_eq!(s.raw_offset % 0x200, 0);
    }
    let exec = |rva: u32| parts.iter().any(|s| s.contains(rva) && s.characteristics & EXECUTE != 0);
    let data = |rva: u32| parts.iter().any(|s| s.contains(rva) && s.characteristics & EXECUTE == 0);

    // Each mod: its .text is code; its headers, .data (link block), .rdata and .reloc are data.
    for m in &r.mods {
        assert!(exec(m.hook_entry), "hook entry {:#x} is code", m.hook_entry);
        assert!(exec(m.rva + 0x1000), "the mod's .text is code");
        for off in [0u32, 0x2000, 0x4000, 0x5000] {
            assert!(data(m.rva + off), "mod +{off:#x} is data");
        }
    }
    // The trampoline and the early stub are code, on their own page; the tables are data.
    let t = r.trampoline.unwrap();
    assert!(exec(t.rva) && t.rva % 0x1000 == 0);
    assert!(exec(r.early.unwrap().stub));
    assert!(data(r.game_table_rva) && r.game_table_rva % 0x1000 == 0);
    let (pdata, _) = pe.dir(&out, dir::EXCEPTION).unwrap();
    let (reloc, _) = pe.dir(&out, dir::BASERELOC).unwrap();
    assert!(data(pdata) && data(reloc));
    // Only code parts count as code; the image still ends with the last part.
    let last = parts.last().unwrap();
    assert_eq!(pe.size_of_image, last.virtual_address + pe::align_up(last.virtual_size, 0x1000));

    // inspect() reads the parts as one range: both link blocks, chained.
    let info = inspect(&out).unwrap();
    assert_eq!(info.sections, r.sections);
    assert_eq!(info.section_rva, r.section_rva);
    assert_eq!(info.mods.len(), 2);
    assert_eq!(info.mods[0].hook_resume, r.mods[1].hook_entry);
    assert_eq!(info.mods[1].hook_resume, r.hook_resume);
    // An already patched copy is refused, whichever part the check meets first.
    assert!(check_game(&out, &build).is_err());
    // verify() checks the parts against the report.
    let mut wrong = r.clone();
    wrong.sections[0].executable = !wrong.sections[0].executable;
    assert!(viper_patch::verify(&out, &wrong).is_err());
}

#[test]
fn viper_splits_with_many_mods_by_growing_the_headers() {
    use viper_patch::{patch_mods, ModInput};
    // The launcher links several mods (the built-in K&M at least): N mods need 2N+3 parts, more
    // than the game's spare header room, so the headers grow and the game's file data moves up.
    let exe = fake_game();
    let src = Pe::parse(&exe).unwrap();
    for n in [1usize, 2, 4, 8, 16] {
        let dlls: Vec<Vec<u8>> = (0..n).map(|_| fake_mod(false)).collect();
        let inputs: Vec<ModInput> = dlls.iter().enumerate().map(|(i, d)| ModInput { name: format!("m{i}"), dll: d, config: String::new() }).collect();
        let build = fake_build(prologue_hook());
        let (out, r) = patch_mods(&exe, &inputs, &build).unwrap();
        let pe = Pe::parse(&out).unwrap();
        let parts = viper_sections(&pe);
        assert_eq!(parts.len(), 2 * n + 3, "{n} mods: parts {parts:?}");
        assert_eq!(parts.len(), r.sections.len());
        for w in parts.windows(2) {
            assert_ne!(w[0].characteristics & EXECUTE, w[1].characteristics & EXECUTE, "{n} mods: alternating");
            assert_eq!(w[1].raw_offset, w[0].raw_offset + w[0].raw_size);
        }
        let exec = |rva: u32| parts.iter().any(|s| s.contains(rva) && s.characteristics & EXECUTE != 0);
        for m in &r.mods {
            assert!(exec(m.rva + 0x1000), "{n} mods: a mod's .text is code");
            for off in [0u32, 0x2000, 0x4000, 0x5000] {
                assert!(!exec(m.rva + off), "{n} mods: mod +{off:#x} is data");
            }
        }
        assert!(!exec(r.game_table_rva));
        // The game's sections: same RVAs, same contents at their (possibly moved) file offsets,
        // apart from the hook site.
        for (a, b) in src.sections.iter().zip(&pe.sections) {
            assert_eq!((a.name, a.virtual_address, a.raw_size), (b.name, b.virtual_address, b.raw_size));
            let (x, y) = (&exe[a.raw_offset as usize..][..a.raw_size as usize], &out[b.raw_offset as usize..][..b.raw_size as usize]);
            let diff = x.iter().zip(y).filter(|(p, q)| p != q).count();
            assert!(diff <= 8, "{n} mods: {} differs in {diff} bytes", a.name());
        }
        if 40 * (pe.sections.len()) + pe.section_table > src.size_of_headers as usize {
            assert!(pe.size_of_headers > src.size_of_headers, "{n} mods: the headers grew");
            assert_eq!(pe.size_of_headers % pe.file_alignment, 0);
            assert!(pe.size_of_headers <= 0x1000, "headers stay below the first section");
        }
        assert_eq!(inspect(&out).unwrap().mods.len(), n);
        assert!(check_game(&out, &build).is_err(), "patched once only");
    }
}

#[test]
fn growing_the_headers_moves_the_debug_directory_data() {
    // A debug directory entry (in unused .text padding) whose raw data pointer is a file offset.
    let mut exe = fake_game();
    let pe = Pe::parse(&exe).unwrap();
    let entry_rva = 0x1220u32;
    let data_rva = 0x1260u32;
    let (entry_off, data_off) = (pe.offset(entry_rva).unwrap(), pe.offset(data_rva).unwrap());
    let mut e = [0u8; 28];
    e[12..16].copy_from_slice(&2u32.to_le_bytes()); // IMAGE_DEBUG_TYPE_CODEVIEW
    e[16..20].copy_from_slice(&16u32.to_le_bytes());
    e[20..24].copy_from_slice(&data_rva.to_le_bytes());
    e[24..28].copy_from_slice(&(data_off as u32).to_le_bytes());
    exe[entry_off..entry_off + 28].copy_from_slice(&e);
    exe[data_off..data_off + 16].copy_from_slice(b"RSDS-viper-test!");
    let d = pe.dir_entry(6);
    exe[d..d + 4].copy_from_slice(&entry_rva.to_le_bytes());
    exe[d + 4..d + 8].copy_from_slice(&28u32.to_le_bytes());

    use viper_patch::{patch_mods, ModInput};
    let dlls: Vec<Vec<u8>> = (0..6).map(|_| fake_mod(false)).collect();
    let inputs: Vec<ModInput> = dlls.iter().enumerate().map(|(i, d)| ModInput { name: format!("m{i}"), dll: d, config: String::new() }).collect();
    let (out, _) = patch_mods(&exe, &inputs, &fake_build(prologue_hook())).unwrap();
    let out_pe = Pe::parse(&out).unwrap();
    let delta = out_pe.size_of_headers - pe.size_of_headers;
    assert!(delta > 0, "the headers grew");
    let new_entry = out_pe.offset(entry_rva).unwrap();
    assert_eq!(new_entry, entry_off + delta as usize);
    let ptr = u32::from_le_bytes(out[new_entry + 24..new_entry + 28].try_into().unwrap()) as usize;
    assert_eq!(ptr, data_off + delta as usize, "PointerToRawData moved with the data");
    assert_eq!(&out[ptr..ptr + 16], b"RSDS-viper-test!");
}

#[test]
fn viper_stays_one_code_section_without_header_room() {
    let mut exe = fake_game();
    let pe = Pe::parse(&exe).unwrap();
    // Room for exactly one more section header: the slot after it is in use.
    let slot = pe.section_table + 40 * pe.sections.len();
    exe[slot + 40] = 0xAB;
    let (out, r) = patch(&exe, &fake_mod(false), "", &fake_build(prologue_hook())).unwrap();
    let pe = Pe::parse(&out).unwrap();
    let parts = viper_sections(&pe);
    assert_eq!(parts.len(), 1, "one .viper section");
    assert_eq!(r.sections.len(), 1);
    assert!(r.sections[0].executable);
    assert_eq!(parts[0].characteristics, 0xE000_0060);
    assert_eq!(r.sections[0].size, r.section_size);
    assert_eq!(inspect(&out).unwrap().mods.len(), 1);
}
