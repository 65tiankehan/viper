//! Tests on synthetic images, mirroring `viper-patch`'s patch tests: a fake mapped game described
//! by a fake [`Build`], checked, hooked through a code page, and the hook sites' new bytes decoded
//! again.

use super::*;
use viper_layout::{Hook, Site, VtableSlot};

const BASE: u64 = 0x7FF8_5161_0000;
const SIZE: u32 = 0x1_0000;
const TS: u32 = 0x1234_5678;

/// Mapped bytes, RVA = offset.
struct Mapped(Vec<u8>);
impl Image for Mapped {
    fn read(&self, rva: u32, len: usize) -> Option<&[u8]> {
        self.0.get(rva as usize..rva as usize + len)
    }
}

const PROLOGUE: [u8; 9] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x8B, 0x35];
const INPUT: Site = Site {
    name: "INPUT",
    rva: 0x1230,
    bytes: &PROLOGUE,
};
const EARLY_BYTES: [u8; 8] = [0xE8, 0x70, 0x01, 0x00, 0x00, 0x48, 0x89, 0xF1];
const EARLY: Site = Site {
    name: "EARLY",
    rva: 0x2009,
    bytes: &EARLY_BYTES,
};
/// A function that reads the TLS array: `push rsi; sub rsp, 0x20; mov rax, gs:[0x58]; mov rax, [rax]`.
const TLS_FN_BYTES: [u8; 15] = [
    0x56, 0x48, 0x83, 0xEC, 0x20, 0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00, 0x48,
];
const TLS_FN: Site = Site {
    name: "TLS_FN",
    rva: 0x3000,
    bytes: &TLS_FN_BYTES,
};
/// A signature that ends inside the TLS read (as READ_LOCK_LEAVE's does).
const TLS_CUT: Site = Site {
    name: "TLS_CUT",
    rva: 0x3000,
    bytes: &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00],
};
const PLAIN: Site = Site {
    name: "PLAIN",
    rva: 0x3100,
    bytes: &[0xC3, 0x90, 0x90],
};
const SLOTS: &[VtableSlot] = &[VtableSlot {
    name: "vt",
    vtable: 0x4000,
    slot: 0x8,
    target: 0x3100,
}];

fn build() -> Build {
    Build {
        name: "fake",
        timestamp: TS,
        size_of_image: SIZE,
        preferred_base: 0x1_4000_0000,
        input_dispatch: Hook {
            site: INPUT,
            kind: HookKind::Prologue { len: 7 },
        },
        early_dispatch: Hook {
            site: EARLY,
            kind: HookKind::Branch,
        },
        sites: &[TLS_FN, TLS_CUT, PLAIN],
        vtable_slots: SLOTS,
    }
}

fn mapped() -> Mapped {
    let mut b = vec![0u8; SIZE as usize];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    b[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    b[0x88..0x8C].copy_from_slice(&TS.to_le_bytes());
    b[0x98 + 56..0x98 + 60].copy_from_slice(&SIZE.to_le_bytes());
    for s in [INPUT, EARLY, TLS_FN, PLAIN] {
        b[s.rva as usize..s.rva as usize + s.bytes.len()].copy_from_slice(s.bytes);
    }
    b[0x4008..0x4010].copy_from_slice(&(BASE + 0x3100).to_le_bytes());
    Mapped(b)
}

/// What Darner leaves at a TLS read: `call <helper>; nop dword [rax+0]`.
fn rewrite_tls(m: &mut Mapped, at: usize) {
    m.0[at..at + 9].copy_from_slice(&[0xE8, 0xFB, 0xA5, 0xD2, 0xFF, 0x0F, 0x1F, 0x40, 0x00]);
}

#[test]
fn recognises_the_header() {
    let m = mapped();
    assert!(header_matches(&build(), &m.0[..0x400]));
    let mut other = mapped();
    other.0[0x88] ^= 1;
    assert!(!header_matches(&build(), &other.0[..0x400]), "another timestamp");
    let mut size = mapped();
    size.0[0x98 + 57] ^= 1;
    assert!(!header_matches(&build(), &size.0[..0x400]), "another size");
    assert!(!header_matches(&build(), b"MZ"), "too short");
}

#[test]
fn verifies_a_mapped_image_and_accepts_the_runtimes_tls_rewrite() {
    let b = build();
    assert_eq!(verify_mapped(&b, &mapped(), BASE), Ok(()));
    let mut m = mapped();
    rewrite_tls(&mut m, 0x3005);
    assert_eq!(verify_mapped(&b, &m, BASE), Ok(()), "TLS read rewritten into a call: the same code");
    // Any other change is not.
    let mut m2 = mapped();
    m2.0[0x3101] = 0xCC;
    assert_eq!(verify_mapped(&b, &m2, BASE), Err(Mismatch::Site(PLAIN)));
    let mut m3 = mapped();
    rewrite_tls(&mut m3, 0x3005);
    m3.0[0x300C] = 0x01; // inside the rewritten bytes, but not the runtime's nop
    assert!(verify_mapped(&b, &m3, BASE).is_err());
}

#[test]
fn hook_sites_must_be_exact() {
    let b = build();
    let mut m = mapped();
    m.0[0x1230] = 0xE9; // already hooked (by another copy, or a patched executable)
    assert_eq!(verify_mapped(&b, &m, BASE), Err(Mismatch::Site(INPUT)));
    let mut m = mapped();
    m.0[0x200A] ^= 0xFF;
    assert_eq!(verify_mapped(&b, &m, BASE), Err(Mismatch::Site(EARLY)));
}

#[test]
fn vtables_relocated_or_not_yet() {
    let b = build();
    let mut m = mapped();
    m.0[0x4008..0x4010].copy_from_slice(&(0x1_4000_0000u64 + 0x3100).to_le_bytes());
    assert_eq!(verify_mapped(&b, &m, BASE), Ok(()), "still at the preferred base");
    m.0[0x4008..0x4010].copy_from_slice(&(BASE + 0x3108).to_le_bytes());
    assert!(matches!(verify_mapped(&b, &m, BASE), Err(Mismatch::VtableSlot { .. })));
}

#[test]
fn wrong_build_is_named() {
    let mut m = mapped();
    m.0[0x88] ^= 1;
    assert_eq!(verify_mapped(&build(), &m, BASE), Err(Mismatch::Timestamp { found: TS ^ 1 }));
}

#[test]
fn same_code_cases() {
    let tls = [0x65, 0x4C, 0x8B, 0x0C, 0x25, 0x58, 0, 0, 0]; // mov r9, gs:[0x58]
    let call = [0xE8, 1, 2, 3, 4, 0x0F, 0x1F, 0x40, 0x00];
    assert!(same_code(&tls, &call));
    assert!(same_code(&tls[..6], &call[..6]), "cut short");
    assert!(
        !same_code(&[0x65, 0x48, 0x8B, 0x04, 0x25, 0x30, 0, 0, 0], &call),
        "another TLS offset"
    );
    assert!(!same_code(&tls, &[0xE9, 1, 2, 3, 4, 0x0F, 0x1F, 0x40, 0x00]), "a jmp, not a call");
    assert!(!same_code(&[1, 2], &[1]), "lengths differ");
    let mut two = [0u8; 20];
    two[..9].copy_from_slice(&tls);
    two[9] = 0x90;
    two[10..19].copy_from_slice(&tls);
    let mut got = two;
    got[..9].copy_from_slice(&call);
    got[10..19].copy_from_slice(&call);
    assert!(same_code(&two, &got), "two rewrites in one signature");
}

#[test]
fn bound_slots() {
    assert!(!slot_is_bound(0x0679_85F6, 0x0B06_D000), "the name's RVA, as in the file");
    assert!(!slot_is_bound(0, 0x0B06_D000));
    assert!(slot_is_bound(0x7FF9_09A9_ADA0, 0x0B06_D000));
}

fn page_input<'a>(early_calls: &'a [u64], unwind: Option<&'a [u8]>, page: u64) -> PageInput<'a> {
    PageInput {
        page,
        input_site: BASE + INPUT.rva as u64,
        input_bytes: &PROLOGUE[..7],
        first_entry: 0x7FF8_D2C0_1000,
        input_unwind: unwind,
        early_target: Some(BASE + EARLY.rva as u64 + 5 + 0x170),
        early_calls,
    }
}

/// UNWIND_INFO of the prologue: v1, prolog 7, 4 codes (`sub rsp,0x30` at 7, `push rbx` at 3,
/// `push rdi` at 2, `push rsi` at 1).
const FN_UNWIND: [u8; 12] = [0x01, 7, 4, 0, 7, 0x02 | (5 << 4), 3, 3 << 4, 2, 7 << 4, 1, 6 << 4];

fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

#[test]
fn lays_out_the_code_page() {
    let page = (BASE - 0x2_0000) & !0xFFFF;
    let calls = [0x7FF8_D2C0_2000, 0x7FF8_E000_3000];
    let mut out = vec![0u8; PAGE_SIZE];
    let p = build_page(&page_input(&calls, Some(&FN_UNWIND), page), &mut out).unwrap();

    // Trampoline: the 7 prologue bytes, then `jmp [rip]` back to site + 7.
    let t = (p.trampoline - page) as usize;
    assert_eq!(&out[t..t + 7], &PROLOGUE[..7]);
    assert_eq!(&out[t + 7..t + 13], &[0xFF, 0x25, 0, 0, 0, 0]);
    assert_eq!(u64_at(&out, t + 13), BASE + INPUT.rva as u64 + 7);
    // The thunk jumps to the first mod's hook entry.
    let th = (p.thunk - page) as usize;
    assert_eq!(&out[th..th + 6], &[0xFF, 0x25, 0, 0, 0, 0]);
    assert_eq!(u64_at(&out, th + 6), 0x7FF8_D2C0_1000);
    // The early stub: head, one `mov rax, imm64; call rax` per mod, tail, jump on.
    let e = (p.early_stub.unwrap() - page) as usize;
    assert_eq!(&out[e..e + STUB_HEAD.len()], &STUB_HEAD);
    let mut at = e + STUB_HEAD.len();
    for c in calls {
        assert_eq!(&out[at..at + 2], &[0x48, 0xB8]);
        assert_eq!(u64_at(&out, at + 2), c);
        assert_eq!(&out[at + 10..at + 12], &[0xFF, 0xD0]);
        at += 12;
    }
    assert_eq!(&out[at..at + STUB_TAIL.len()], &STUB_TAIL);
    at += STUB_TAIL.len();
    assert_eq!(&out[at..at + 6], &[0xFF, 0x25, 0, 0, 0, 0]);
    assert_eq!(
        u64_at(&out, at + 6),
        BASE + EARLY.rva as u64 + 5 + 0x170,
        "the call's original target"
    );

    // Two RUNTIME_FUNCTIONs, sorted, each inside the page with its unwind info there.
    assert!(p.trampoline_unwind);
    assert_eq!(p.table_entries, 2);
    let tab = (p.table - page) as usize;
    let mut last_end = 0;
    for k in 0..2 {
        let (b, en, u) = (
            u32_at(&out, tab + 12 * k),
            u32_at(&out, tab + 12 * k + 4),
            u32_at(&out, tab + 12 * k + 8),
        );
        assert!(b >= last_end && en > b && (u as usize) < PAGE_SIZE && u % 4 == 0, "entry {k}");
        last_end = en;
    }
    // The trampoline's entry: the function's codes, verbatim.
    let u = u32_at(&out, tab + 8) as usize;
    assert_eq!(&out[u..u + FN_UNWIND.len()], &FN_UNWIND);
    assert_eq!(u32_at(&out, tab + 4) as usize, t + 7 + 14);
    // The stub's entry: the stub's codes.
    let u = u32_at(&out, tab + 12 + 8) as usize;
    assert_eq!(&out[u..u + 16], &STUB_UNWIND);
}

#[test]
fn page_without_early_mods_or_unwind() {
    let page = BASE - 0x1_0000;
    let mut out = vec![0u8; PAGE_SIZE];
    let p = build_page(&page_input(&[], None, page), &mut out).unwrap();
    assert_eq!(p.early_stub, None, "no mod registers early: the early site stays as it is");
    assert_eq!(p.table_entries, 0);
    assert!(!p.trampoline_unwind);
    let mut chained = FN_UNWIND;
    chained[0] |= 0x4 << 3;
    assert!(
        trampoline_unwind(&chained, 7).is_none(),
        "a chained entry can't describe the trampoline"
    );
    assert!(
        trampoline_unwind(&FN_UNWIND, 6).is_none(),
        "the prologue is longer than the relocated bytes"
    );
    let mut handler = FN_UNWIND.to_vec();
    handler[0] |= 0x1 << 3;
    let (head, body) = trampoline_unwind(&handler, 7).unwrap();
    assert_eq!(head[0], 0x01, "the handler flag is dropped");
    assert_eq!(body, &FN_UNWIND[4..]);
    let too_many = [0u64; MAX_EARLY + 1];
    assert!(build_page(&page_input(&too_many, None, page), &mut out).is_err());
    assert!(build_page(&page_input(&[], None, page), &mut [0u8; 16]).is_err());
}

#[test]
fn hook_site_bytes_reach_the_page() {
    let page = BASE - 0x2_0000;
    let calls = [0x7FF8_D2C0_2000];
    let mut out = vec![0u8; PAGE_SIZE];
    let p = build_page(&page_input(&calls, Some(&FN_UNWIND), page), &mut out).unwrap();
    let m = mapped();
    let site = BASE + INPUT.rva as u64;
    let esite = BASE + EARLY.rva as u64;
    let q = |a: u64| u64_at(&m.0, ((a & !7) - BASE) as usize);
    let (inp, early) = site_patches(site, 7, q(site), &p, esite, q(esite)).unwrap();
    // Apply them to a copy of the image and decode the branches.
    let mut img = m.0.clone();
    for w in [inp, early.unwrap()] {
        let o = (w.at - BASE) as usize;
        assert_eq!(u64_at(&img, o), w.old);
        img[o..o + 8].copy_from_slice(&w.new.to_le_bytes());
    }
    let s = (site - BASE) as usize;
    assert_eq!(branch_target(site, &img[s..s + 5]), Some(p.thunk));
    assert_eq!(&img[s + 5..s + 7], &[0xCC, 0xCC]);
    assert_eq!(img[s + 7], PROLOGUE[7], "the byte after the relocated ones is untouched");
    let e = (esite - BASE) as usize;
    assert_eq!(img[e], 0xE8);
    assert_eq!(branch_target(esite, &img[e..e + 5]), p.early_stub);
    assert_eq!(
        &img[e + 5..e + 8],
        &EARLY_BYTES[5..8],
        "the instructions after the call are untouched"
    );
    assert_eq!(img[e - 1], m.0[e - 1], "and the byte before it");
    // Out of range: refused.
    let far = Page {
        thunk: site + (1 << 32),
        ..p
    };
    assert!(site_patches(site, 7, q(site), &far, esite, q(esite)).is_err());
    // A site that straddles two qwords can't be written atomically.
    assert!(QwordPatch::new(0x1006, 0, &[1, 2, 3]).is_none());
    assert_eq!(QwordPatch::new(0x1005, 0, &[1, 2, 3]).unwrap().new, 0x0302_0100_0000_0000);
}

#[test]
fn page_candidates_stay_in_reach() {
    let sites = [BASE + 0x01BA_E8B0, BASE + 0x0403_3C89];
    let first = page_candidate(BASE, 0x0B06_D000, &sites, 0).unwrap();
    assert_eq!(first, BASE - 0x1_0000, "right below the image first");
    let mut k = 0;
    let mut last_below = first;
    while let Some(a) = page_candidate(BASE, 0x0B06_D000, &sites, k) {
        for s in sites {
            assert!(branch(0xE9, s, a).is_some(), "candidate {k} at {a:#x} out of reach of {s:#x}");
        }
        assert_eq!(a % 0x1_0000, 0);
        if a < BASE {
            last_below = a;
        } else {
            assert!(a >= BASE + 0x0B06_D000, "never inside the image");
        }
        k += 1;
        if k > 70_000 {
            break;
        }
    }
    assert!(last_below < BASE - 0x7000_0000, "the whole range below is tried");
    assert!(k > 30_000, "and some above");
}

#[test]
fn links_like_the_patcher() {
    let slots = viper_layout::game::IMPORT_SLOTS;
    let imps = link_imports(BASE, &slots);
    assert_eq!(imps[0], BASE + 0x0679_48F0);
    let entries = [0x10, 0x20, 0x30];
    assert_eq!(hook_resume(&entries, 0, 0x99), 0x20);
    assert_eq!(hook_resume(&entries, 2, 0x99), 0x99, "the last mod continues into the game");
}

#[test]
fn mod_names() {
    assert!(is_mod_name("viper_trainer.dll"));
    assert!(is_mod_name("My Mod.DLL"));
    assert!(!is_mod_name("viper_trainer.toml"));
    assert!(!is_mod_name(".hidden.dll"));
    assert!(!is_mod_name(".dll"));
    assert!(!is_mod_name("é.dll\u{301}"));
}

/// A minimal DLL file header for [`check_mod_file`].
fn dll(entry: u32, dirs: &[(usize, u32)], characteristics: u16) -> Vec<u8> {
    let mut b = vec![0u8; 0x400];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    b[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    b[0x96..0x98].copy_from_slice(&characteristics.to_le_bytes());
    b[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
    b[0x98 + 16..0x98 + 20].copy_from_slice(&entry.to_le_bytes());
    b[0x98 + 108..0x98 + 112].copy_from_slice(&16u32.to_le_bytes());
    for &(i, size) in dirs {
        b[0x98 + 112 + 8 * i..0x98 + 116 + 8 * i].copy_from_slice(&0x2000u32.to_le_bytes());
        b[0x98 + 116 + 8 * i..0x98 + 120 + 8 * i].copy_from_slice(&size.to_le_bytes());
    }
    b
}

#[test]
fn mod_files() {
    assert_eq!(check_mod_file(&dll(0, &[(0, 0x80), (3, 0x30), (5, 0x10)], 0x2022)), Ok(()));
    assert!(check_mod_file(&dll(0x1000, &[], 0x2022)).unwrap_err().contains("entry point"));
    assert!(check_mod_file(&dll(0, &[(1, 0x28)], 0x2022)).unwrap_err().contains("imports"));
    assert!(
        check_mod_file(&dll(0, &[(13, 0x40)], 0x2022)).unwrap_err().contains("imports"),
        "delay-loaded too"
    );
    assert!(check_mod_file(&dll(0, &[(9, 0x28)], 0x2022)).unwrap_err().contains("thread-local"));
    assert!(check_mod_file(&dll(0, &[(14, 0x48)], 0x2022)).unwrap_err().contains(".NET"));
    assert!(check_mod_file(&dll(0, &[], 0x0022)).unwrap_err().contains("not a DLL"));
    assert!(check_mod_file(b"MZ").is_err());
    let mut x86 = dll(0, &[], 0x2022);
    x86[0x84] = 0x4C;
    x86[0x85] = 0x01;
    assert!(check_mod_file(&x86).is_err());
}

/// The example trainer, when `build.sh` has built it, is a mod file the loader accepts.
#[test]
fn accepts_the_built_example_mod() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../mods/examples/trainer/target/x86_64-pc-windows-msvc/release/viper_trainer.dll");
    let Ok(b) = std::fs::read(&p) else {
        eprintln!("note: the example mod is not built ({}); skipping", p.display());
        return;
    };
    assert_eq!(check_mod_file(&b), Ok(()));
}

/// The supported build's hook sites fit the atomic writes and the page layout.
#[test]
fn supported_build_fits() {
    let b = &viper_layout::game::SUPPORTED;
    let HookKind::Prologue { len } = b.input_dispatch.kind else {
        panic!("prologue hook")
    };
    let site = b.input_dispatch.site.rva as u64;
    let esite = b.early_dispatch.site.rva as u64;
    assert!((site & 7) + len as u64 <= 8, "the input site's relocated bytes sit in one qword");
    assert!((esite & 7) + 5 <= 8, "the early call sits in one qword");
    assert!(viper_layout::game::IMPORT_SLOTS.iter().all(|&s| s < b.size_of_image));
}

/// Maps an on-disk PE32+ image into its virtual layout (headers + sections at their RVAs).
fn map_pe_image(exe: &[u8]) -> Vec<u8> {
    let u16_at = |o: usize| u16::from_le_bytes(exe[o..o + 2].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(exe[o..o + 4].try_into().unwrap());
    assert_eq!(&exe[..2], b"MZ");
    let nt = u32_at(0x3C) as usize;
    assert_eq!(&exe[nt..nt + 4], b"PE\0\0");
    let nsec = u16_at(nt + 6) as usize;
    let opt_size = u16_at(nt + 20) as usize;
    let opt = nt + 24;
    let size_of_image = u32_at(opt + 56) as usize;
    let size_of_headers = u32_at(opt + 60) as usize;
    let mut img = vec![0u8; size_of_image];
    let hdr_len = size_of_headers.min(exe.len()).min(img.len());
    img[..hdr_len].copy_from_slice(&exe[..hdr_len]);
    let secs = opt + opt_size;
    for i in 0..nsec {
        let s = secs + i * 40;
        let va = u32_at(s + 12) as usize;
        let raw_size = u32_at(s + 16) as usize;
        let raw_ptr = u32_at(s + 20) as usize;
        let n = raw_size.min(exe.len().saturating_sub(raw_ptr)).min(img.len().saturating_sub(va));
        if n > 0 {
            img[va..va + n].copy_from_slice(&exe[raw_ptr..raw_ptr + n]);
        }
    }
    img
}

/// With `VIPER_GAME_EXE` set: the real game, mapped as a runtime maps it, with the rewrites Darner,
/// VIctory, LARP and FoxHound were seen to make (their TLS reads, 2026-12-12), checks out; and
/// the code page for it is built.
#[test]
fn real_game_as_the_runtimes_map_it() {
    let Ok(path) = std::env::var("VIPER_GAME_EXE") else {
        eprintln!("note: VIPER_GAME_EXE not set; skipping the check against your game executable");
        return;
    };
    use viper_layout::game;
    let exe = std::fs::read(&path).expect("VIPER_GAME_EXE readable");
    let mut img = Mapped(map_pe_image(&exe));
    let b = &game::SUPPORTED;
    let base = 0x7FF8_51DB_0000u64;
    // Relocate the vtables the way the runtime's mapping does.
    for v in b.vtable_slots {
        let o = (v.vtable + v.slot) as usize;
        let val = u64_at(&img.0, o) - b.preferred_base + base;
        img.0[o..o + 8].copy_from_slice(&val.to_le_bytes());
    }
    assert_eq!(verify_mapped(b, &img, base), Ok(()));
    // Observed: `mov r64, gs:[0x58]` -> `call <runtime>; nop dword [rax+0]`.
    let observed: [(&str, usize); 6] = [
        ("READ_LOCK_LEAVE", 16),
        ("LOCK_ENTER", 18),
        ("ASSET_MANAGER", 5),
        ("POP_SCRIPT_CONTEXT", 10),
        ("JOB_CHANNEL_LEAVE", 19),
        ("CURRENT_SCRIPT_READ", 0),
    ];
    for (name, at) in observed {
        let s = b.site(name).unwrap_or_else(|| panic!("{name} is a site"));
        let o = s.rva as usize + at;
        assert_eq!(img.0[o], 0x65, "{name}: a gs: read at +{at}");
        rewrite_tls(&mut img, o);
    }
    assert_eq!(verify_mapped(b, &img, base), Ok(()), "the runtimes' rewrites are accepted");
    let HookKind::Prologue { len } = b.input_dispatch.kind else {
        unreachable!()
    };
    let site = base + b.input_dispatch.site.rva as u64;
    let esite = base + b.early_dispatch.site.rva as u64;
    let page = page_candidate(base, b.size_of_image, &[site, esite], 0).unwrap();
    let r = b.input_dispatch.site.rva as usize;
    let mut out = vec![0u8; PAGE_SIZE];
    let p = build_page(
        &PageInput {
            page,
            input_site: site,
            input_bytes: &img.0[r..r + len as usize],
            first_entry: 0x7FF8_D2C0_1000,
            input_unwind: None,
            early_target: branch_target(esite, &img.0[b.early_dispatch.site.rva as usize..][..5]),
            early_calls: &[0x7FF8_D2C0_2000],
        },
        &mut out,
    )
    .unwrap();
    let q = |a: u64| u64_at(&img.0, ((a & !7) - base) as usize);
    let (i, e) = site_patches(site, len as usize, q(site), &p, esite, q(esite)).unwrap();
    assert!(e.is_some());
    assert_ne!(i.old, i.new);
}

/// Only code on the executable page: the function table and both unwind records sit on the data
/// page after it (made read-only), and the code page past the code is int3 filler. A runtime that
/// scans executable memory (VODKA at start-up) reads no data of ours as code.
#[test]
fn code_page_holds_only_code() {
    let page = (BASE - 0x2_0000) & !0xFFFF;
    let calls = [0x7FF8_D2C0_2000, 0x7FF8_E000_3000];
    let mut out = vec![0u8; PAGE_SIZE];
    let p = build_page(&page_input(&calls, Some(&FN_UNWIND), page), &mut out).unwrap();
    assert!(p.table >= page + CODE_SIZE as u64 && p.table_entries == 2);
    let t = (p.table - page) as usize;
    for k in 0..2 {
        let unwind = u32_at(&out, t + 12 * k + 8) as usize;
        let (begin, end) = (u32_at(&out, t + 12 * k) as usize, u32_at(&out, t + 12 * k + 4) as usize);
        assert!(unwind >= CODE_SIZE && unwind < PAGE_SIZE, "unwind record {k} on the data page");
        assert!(end <= CODE_SIZE && begin < end, "function {k} on the code page");
    }
    let code_end = (0..CODE_SIZE).rev().find(|&i| out[i] != 0xCC).unwrap() + 1;
    assert!(code_end < 0x400, "code only at the start: {code_end:#x}");
}

#[test]
fn root_key_detector_triggers_on_f10_ctrl_r_and_meta_r() {
    let mut d = RootKeyDetector::new();
    let down = |keys: &'static [u8]| move |vk: u8| keys.contains(&vk);

    // Nothing pressed.
    assert_eq!(d.poll(1000, down(&[])), None);
    // Plain R does not fire.
    assert_eq!(d.poll(1020, down(&[0x52])), None);
    // F10 fires on rising edge only.
    assert_eq!(d.poll(1100, down(&[0x79])), Some(RootKey::F10));
    assert_eq!(d.poll(1120, down(&[0x79])), None);
    // Shift+F10 does not fire.
    assert_eq!(d.poll(1500, down(&[0x10, 0x79])), None);
    // Release, then Ctrl+R fires after cooldown.
    assert_eq!(d.poll(1550, down(&[])), None);
    assert_eq!(d.poll(1600, down(&[0xA2, 0x52])), Some(RootKey::CtrlR));
    assert_eq!(d.poll(1620, down(&[0xA2, 0x52])), None);
    // Cooldown suppresses rapid re-trigger.
    assert_eq!(d.poll(1650, down(&[])), None);
    assert_eq!(d.poll(1700, down(&[0x79])), None);
    // After cooldown, Meta/Cmd+R fires.
    assert_eq!(d.poll(1900, down(&[])), None);
    assert_eq!(d.poll(2000, down(&[0x5B, 0x52])), Some(RootKey::MetaR));
}

#[test]
fn root_key_detector_supports_custom_chord_and_unbound_primary() {
    let mut d = RootKeyDetector::new();
    let down = |keys: &'static [u8]| move |vk: u8| keys.contains(&vk);

    // Rebind primary to Ctrl+Shift+O (`VK_O = 0x4F`).
    d.set_primary(Some(OverlayChord::new(0x4F, true, true, false)));
    // Holding the key just bound does NOT fire until released and pressed again.
    assert_eq!(d.poll(1000, down(&[0x11, 0x10, 0x4F])), None);
    assert_eq!(d.poll(1020, down(&[])), None);
    // Old default F10 no longer triggers.
    assert_eq!(d.poll(1100, down(&[0x79])), None);
    // Plain O or Ctrl+O does not trigger.
    assert_eq!(d.poll(1200, down(&[0x4F])), None);
    assert_eq!(d.poll(1300, down(&[0x11, 0x4F])), None);
    // Exact Ctrl+Shift+O fires RootKey::Custom.
    assert_eq!(d.poll(1400, down(&[0x11, 0x10, 0x4F])), Some(RootKey::Custom));
    assert_eq!(d.poll(1420, down(&[0x11, 0x10, 0x4F])), None);

    // Unbinding primary disables it while keeping Ctrl+R fallback active.
    d.set_primary(None);
    assert_eq!(d.poll(1700, down(&[])), None);
    assert_eq!(d.poll(1800, down(&[0x79])), None);
    assert_eq!(d.poll(1900, down(&[0x11, 0x10, 0x4F])), None);
    assert_eq!(d.poll(2000, down(&[0xA2, 0x52])), Some(RootKey::CtrlR));
}
