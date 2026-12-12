//! `viper-patch`: links a VIper mod into the user's own copy of the game executable.
//!
//! [`patch`] does, in order:
//! 1. Checks the executable is the supported build: headers, the signature bytes at every game
//!    address the runtime uses, and the vtable slots it calls through ([`viper_layout::Build`]).
//!    Any mismatch is a refusal, never a guess.
//! 2. Finds the game's own import slot for every OS/CRT function the runtime borrows.
//! 3. Maps the mod DLL (no imports, no TLS, no entry point) into new `.viper` sections after the
//!    image and applies its relocations for the game's preferred base. `.viper` is several
//!    consecutive sections of that name: the mods' executable sections and the trampoline / early
//!    stub are code (RWX), everything else is data (RW), so tools that scan the image's executable
//!    bytes never read the tables as code. When the header has no room for that many section
//!    headers, or a mod's sections aren't page-aligned, it stays one RWX section.
//! 4. Fills the mod's link block: game base, where the hooked code continues, import slots, config.
//! 5. Rebuilds the base relocation table (the game's, the mod's and the link block's pointers) and
//!    the exception table (the game's plus the mod's, rebased) inside `.viper`, so ASLR and stack
//!    unwinding keep working.
//! 6. Hooks the build's input dispatch site (the game's cheat-input handler) with the mod's hook
//!    entry: either by retargeting a `call`/`jmp rel32`, or by moving the function's first
//!    instructions into a trampoline and writing a `jmp` to the hook entry in their place. Either
//!    way the hook entry runs first and the game code runs unchanged after it.
//! 7. Recomputes the PE checksum and re-reads its own output to check it.
//!
//! The input is never modified; the result is a new file.

pub mod ab;
pub mod asi;
pub mod cli;
pub mod easy;
pub mod fetch;
pub mod find;
pub mod mirror;
pub mod mods;
pub mod native;
pub mod owner;
pub mod pe;
pub mod prompt;
pub mod resolve;
pub mod rollback;
pub mod signed;
pub mod store;
pub mod update;

use std::collections::BTreeSet;

use pe::{align_up, dir, fail, hex, put_u16, put_u32, put_u64, u32_at, u64_at, Error, Pe, Result};
use viper_layout::{
    link_offsets as lo, Build, GameTable, HookKind, Image, Mismatch, ABI_VERSION, CONFIG_SIZE, EARLY_EXPORT, GAME_TABLE_EXPORT, HOOK_EXPORT,
    IMPORTS, LINK_EXPORT, LINK_MAGIC, SECTION_NAME,
};
use viper_rt::config::{Config, Settings, SECTION_KEYS};
use viper_rt::keys::parse_bindings;

/// Read, write, execute; initialized data; code: the `.viper` parts that hold code (the mods'
/// executable sections, the trampoline and the early stub), or the whole `.viper` section when it
/// can't be split.
const SECTION_FLAGS: u32 = 0xE000_0060;
/// Read, write; initialized data: the `.viper` parts that hold data (mod headers, the mods'
/// non-executable sections, the game table, the exception and relocation tables). Kept out of the
/// executable range so tools that scan every executable byte of the image (VODKA grows its
/// recording-thread arrays that way) don't decode tables as instructions.
const DATA_FLAGS: u32 = 0xC000_0040;
/// IMAGE_SCN_MEM_EXECUTE.
const SCN_EXECUTE: u32 = 0x2000_0000;

/// One part of the `.viper` range: consecutive sections, all named `.viper`, together hold what the
/// patcher adds. Code parts are executable, data parts are not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionPart {
    pub rva: u32,
    pub size: u32,
    pub executable: bool,
}

/// One mod to link: its DLL, a name for messages, and the settings to embed for it.
#[derive(Debug, Clone)]
pub struct ModInput<'a> {
    pub name: String,
    pub dll: &'a [u8],
    pub config: String,
}

/// Where [`patch_mods`] put one mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedMod {
    pub name: String,
    pub rva: u32,
    pub size: u32,
    pub hook_entry: u32,
}

/// What [`patch`] did.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Where the `.viper` range starts, and its total size (all parts).
    pub section_rva: u32,
    pub section_size: u32,
    /// The `.viper` parts, in order. One part (code, the whole range) when the range could not be
    /// split: no header room for more section headers, or a mod whose sections aren't page-aligned.
    pub sections: Vec<SectionPart>,
    /// Size of the first mod's image.
    pub mod_size: u32,
    /// Every mod, in chain order: the hook reaches the first, each continues into the next, the
    /// last continues into the game.
    pub mods: Vec<LinkedMod>,
    pub hook_site: u32,
    pub hook_entry: u32,
    pub hook_resume: u32,
    /// For a prologue hook: the trampoline.
    pub trampoline: Option<Trampoline>,
    /// The early registration stub, when the build has an early site and a mod exports
    /// `viper_early_init`.
    pub early: Option<Early>,
    /// RVA of the shared build-resolved [`GameTable`] placed in `.viper`.
    pub game_table_rva: u32,
    pub relocs_added: usize,
    pub unwind_entries_added: usize,
    pub handlers_stripped: usize,
    /// `(dll, function, IAT slot RVA)` for each borrowed import.
    pub imports: Vec<(String, String, u32)>,
}

/// The stub at [`Build::early_dispatch`]: it calls each mod's `viper_early_init` (the register-only
/// entry), then the branch's original target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Early {
    pub site: u32,
    pub stub: u32,
    /// The branch's original target, where the stub continues.
    pub resume: u32,
    /// How many mods it registers.
    pub mods: usize,
}

/// The relocated instructions of a prologue hook, followed by a `jmp rel32` back into the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trampoline {
    pub rva: u32,
    /// How many bytes were relocated.
    pub relocated: u8,
    /// Whether the hooked function's unwind data was registered for the trampoline.
    pub unwind: bool,
}

/// The mapped file, as [`viper_layout::Image`] for signature checks.
struct FileImage<'a> {
    pe: &'a Pe,
    bytes: &'a [u8],
}

impl Image for FileImage<'_> {
    fn read(&self, rva: u32, len: usize) -> Option<&[u8]> {
        self.pe.bytes(self.bytes, rva, len).ok()
    }
}

fn describe(m: Mismatch, build: &Build, img: &FileImage<'_>) -> String {
    match m {
        Mismatch::Timestamp { found } => format!(
            "unsupported game build: timestamp {found:#010x} (supported: {}, timestamp {:#010x})",
            build.name, build.timestamp
        ),
        Mismatch::SizeOfImage { found } => format!(
            "unsupported game build: image size {found:#x} (supported: {}, image size {:#x})",
            build.name, build.size_of_image
        ),
        Mismatch::ImageBase { found } => format!("unexpected image base {found:#x} (expected {:#x})", build.preferred_base),
        Mismatch::Site(s) => {
            let found = img
                .read(s.rva, s.bytes.len())
                .map(hex)
                .unwrap_or_else(|| "nothing (not in the file)".into());
            format!(
                "{} at RVA {:#x}: expected {}, found {found} (a different or modified game build?)",
                s.name,
                s.rva,
                hex(s.bytes)
            )
        }
        Mismatch::VtableSlot { slot, found } => format!(
            "vtable {:#x} +{:#x} ({}) holds {found:#x}, expected {:#x}",
            slot.vtable,
            slot.slot,
            slot.name,
            build.preferred_base + slot.target as u64
        ),
        Mismatch::HookShape(s) => format!("{} at RVA {:#x} is not a `call`/`jmp rel32`", s.name, s.rva),
    }
}

/// Checks that `exe` is `build` and that every known site matches. Returns the parsed headers.
pub fn check_game(exe: &[u8], build: &Build) -> Result<Pe> {
    let pe = Pe::parse(exe)?;
    if pe.machine != pe::MACHINE_AMD64 {
        return fail("not an x86-64 executable");
    }
    if pe.sections.iter().any(|s| s.name == SECTION_NAME) {
        return fail("this executable is already patched (it has a .viper section); patch your original copy instead");
    }
    let img = FileImage { pe: &pe, bytes: exe };
    build
        .check_headers(pe.timestamp, pe.size_of_image, pe.image_base)
        .map_err(|m| Error(describe(m, build, &img)))?;
    if pe.dir(exe, dir::SECURITY)?.0 != 0 {
        return fail("the executable carries a signature block; this build is expected without one");
    }
    build.verify(&img).map_err(|m| Error(describe(m, build, &img)))?;
    check_optional_imports(&pe, exe, viper_layout::game::optional_imports(build.timestamp))?;
    Ok(pe)
}

/// Checks that each optional import slot the runtime reads is the import it names.
pub fn check_optional_imports(pe: &Pe, exe: &[u8], slots: &[viper_layout::ImportSlot]) -> Result<()> {
    if slots.is_empty() {
        return Ok(());
    }
    let all = pe.imports(exe)?;
    for s in slots {
        let found = all.iter().find(|(_, _, rva)| *rva == s.rva);
        match found {
            Some((d, n, _)) if d.eq_ignore_ascii_case(s.dll) && n == s.name => {}
            Some((d, n, _)) => return fail(format!("import slot {:#x} is {d}!{n}, not {}!{} as VIper expects", s.rva, s.dll, s.name)),
            None => return fail(format!("import slot {:#x} ({}!{}) is not in the game's import table", s.rva, s.dll, s.name)),
        }
    }
    Ok(())
}

/// The game's IAT slot RVA for each of [`IMPORTS`], in order.
pub fn resolve_imports(pe: &Pe, exe: &[u8]) -> Result<Vec<(String, String, u32)>> {
    let all = pe.imports(exe)?;
    IMPORTS
        .iter()
        .map(|(dll, f)| {
            let hits: Vec<_> = all.iter().filter(|(d, n, _)| d.eq_ignore_ascii_case(dll) && n == f).collect();
            match hits.as_slice() {
                [one] => Ok((*one).clone()),
                [] => fail(format!("the game does not import {dll}!{f}, which the runtime needs")),
                _ => fail(format!("the game imports {dll}!{f} more than once")),
            }
        })
        .collect()
}

/// A mod DLL, mapped.
struct ModImage {
    pe: Pe,
    image: Vec<u8>,
    relocs: Vec<(u32, u16)>,
    link_rva: u32,
    hook_rva: u32,
    /// `viper_early_init`, when the mod has it (mods built before it existed don't).
    early_rva: Option<u32>,
    /// `VIPER_GAME_TABLE`, when the mod has it (mods built before it existed don't).
    game_table_rva: Option<u32>,
    pdata: (u32, u32),
}

fn load_mod(dll: &[u8]) -> Result<ModImage> {
    let pe = Pe::parse(dll).map_err(|e| Error(format!("mod: {e}")))?;
    if pe.machine != pe::MACHINE_AMD64 {
        return fail("mod: not an x86-64 DLL (build it for x86_64-pc-windows-msvc)");
    }
    if pe.entry != 0 {
        return fail("mod: has an entry point (link it with /NOENTRY; see the example mod's .cargo/config.toml)");
    }
    if !pe.imports(dll)?.is_empty() {
        return fail("mod: imports functions from other DLLs; a VIper mod reaches the OS only through the runtime");
    }
    if pe.dir(dll, dir::TLS)?.0 != 0 {
        return fail("mod: uses thread-local storage, which a section of another image can't have");
    }
    let exports = pe.exports(dll)?;
    let export = |n: &str| {
        exports
            .iter()
            .find(|(e, _)| e == n)
            .map(|(_, r)| *r)
            .ok_or_else(|| Error(format!("mod: no `{n}` export (is `viper::register!` used?)")))
    };
    let link_rva = export(LINK_EXPORT)?;
    let hook_rva = export(HOOK_EXPORT)?;
    let early_rva = export(EARLY_EXPORT).ok();
    let game_table_rva = export(GAME_TABLE_EXPORT).ok();
    let image = pe.map(dll)?;
    if u64_at(&image, link_rva as usize + lo::MAGIC)? != LINK_MAGIC {
        return fail("mod: its link block has the wrong magic");
    }
    if u32_at(&image, link_rva as usize + lo::ABI)? != ABI_VERSION {
        return fail("mod: built against a different VIper version than this patcher (link ABI differs)");
    }
    if link_rva as usize + lo::SIZE > image.len() {
        return fail("mod: link block runs past the image");
    }
    let relocs = pe.relocs(dll)?;
    let pdata = pe.dir(dll, dir::EXCEPTION)?;
    Ok(ModImage {
        pe,
        image,
        relocs,
        link_rva,
        hook_rva,
        early_rva,
        game_table_rva,
        pdata,
    })
}

/// Rebases the unwind info at `u` (mod RVA) in place: strips language handlers (mods are
/// `panic = "abort"`, so there is nothing to run while unwinding through them) and rebases chained
/// entries.
fn fix_unwind(img: &mut [u8], u: u32, delta: u32, seen: &mut BTreeSet<u32>, stripped: &mut usize) -> Result<()> {
    if !seen.insert(u) {
        return Ok(());
    }
    let o = u as usize;
    let head = *img.get(o).ok_or_else(|| Error(format!("mod: unwind info {u:#x} out of range")))?;
    let (version, flags) = (head & 7, head >> 3);
    if !(1..=2).contains(&version) {
        return fail(format!("mod: unwind info {u:#x} has version {version}"));
    }
    let codes = *img.get(o + 2).ok_or_else(|| Error("mod: truncated unwind info".into()))? as usize;
    if flags & 0x3 != 0 {
        img[o] = head & !(0x3 << 3);
        *stripped += 1;
    }
    if flags & 0x4 != 0 {
        let c = o + 4 + 2 * (codes + (codes & 1));
        let chained = u32_at(img, c + 8)?;
        for k in 0..3 {
            let v = u32_at(img, c + 4 * k)?;
            put_u32(img, c + 4 * k, v + delta);
        }
        fix_unwind(img, chained, delta, seen, stripped)?;
    }
    Ok(())
}

/// The unwind info RVA of the game function starting at `begin`, from its exception table.
fn function_unwind(pe: &Pe, exe: &[u8], rva: u32, size: u32, begin: u32) -> Result<Option<u32>> {
    if size == 0 {
        return Ok(None);
    }
    let t = pe.bytes(exe, rva, size as usize)?;
    // The table is sorted by begin address.
    let (mut lo_i, mut hi_i) = (0usize, size as usize / 12);
    while lo_i < hi_i {
        let mid = (lo_i + hi_i) / 2;
        let b = u32_at(t, 12 * mid)?;
        if b == begin {
            return Ok(Some(u32_at(t, 12 * mid + 8)?));
        }
        if b < begin {
            lo_i = mid + 1;
        } else {
            hi_i = mid;
        }
    }
    Ok(None)
}

/// Produces the patched executable: `exe` with `mod_dll` linked in and `config` (viper.toml text)
/// embedded.
pub fn patch(exe: &[u8], mod_dll: &[u8], config: &str, build: &Build) -> Result<(Vec<u8>, Report)> {
    patch_mods(
        exe,
        &[ModInput {
            name: "mod".into(),
            dll: mod_dll,
            config: config.into(),
        }],
        build,
    )
}

/// Most mods one executable can carry.
pub const MAX_MODS: usize = 64;

/// Produces the patched executable with every mod in `mods` linked in, in that order. The hook
/// runs the first mod's hook entry; each mod continues into the next one's, and the last into the
/// game code, so every mod sees every call.
pub fn patch_mods(exe: &[u8], mods: &[ModInput<'_>], build: &Build) -> Result<(Vec<u8>, Report)> {
    let pe = check_game(exe, build)?;
    if !build.input_dispatch.is_known() {
        return fail(format!(
            "the input dispatch site for {} is not identified yet ({} in viper-layout), so nothing would run the mod; patching stays disabled until it is",
            build.name, build.input_dispatch.site.name
        ));
    }
    let mut table = if build.timestamp == viper_layout::game::TIMESTAMP && build.size_of_image == viper_layout::game::SIZE_OF_IMAGE {
        GameTable::for_supported()
    } else {
        let mut t = GameTable::empty();
        t.timestamp = pe.timestamp;
        t.size_of_image = pe.size_of_image;
        if let Ok((cs, ce)) = resolve::code_bounds(&pe) {
            t.code_start = cs;
            t.code_end = ce;
        }
        if let Ok((pr, pn)) = resolve::pdata_bounds(&pe, exe) {
            t.pdata_rva = pr;
            t.pdata_entries = pn;
        }
        t.capabilities = viper_layout::subsystem::CORE;
        t
    };
    if let Ok(opt) = resolve::resolve_optional_imports(&pe, exe) {
        for (dst, src) in table.optional_imports.iter_mut().zip(opt) {
            if *dst == 0 {
                *dst = src;
            }
        }
    }
    let input_dispatch = resolve::ResolvedHook {
        rva: build.input_dispatch.site.rva,
        kind: build.input_dispatch.kind,
    };
    let early_dispatch = build.early_dispatch.is_known().then_some(resolve::ResolvedHook {
        rva: build.early_dispatch.site.rva,
        kind: build.early_dispatch.kind,
    });
    patch_mods_resolved(exe, &pe, mods, input_dispatch, early_dispatch, &table)
}

/// Build-generic patcher entry point: resolves `exe` via known-build fast path, optional external
/// [`resolve::BuildProfile`], or dynamic pattern/PE inference, embeds the resolved [`GameTable`],
/// and links `mods`.
pub fn patch_mods_generic(
    exe: &[u8],
    mods: &[ModInput<'_>],
    known_build: Option<&Build>,
    profile: Option<&resolve::BuildProfile>,
) -> Result<(Vec<u8>, Report, resolve::ResolvedBuild)> {
    let (pe, resolved) = resolve::resolve_build(exe, known_build, profile)?;
    if pe.dir(exe, dir::SECURITY)?.0 != 0 {
        return fail("the executable carries a signature block; this build is expected without one");
    }
    let Some(input_dispatch) = resolved.input_dispatch else {
        return fail("could not infer the input dispatch hook for this game build");
    };
    let (out, report) = patch_mods_resolved(exe, &pe, mods, input_dispatch, resolved.early_dispatch, &resolved.table)?;
    Ok((out, report, resolved))
}

fn patch_mods_resolved(
    exe: &[u8],
    pe: &Pe,
    mods: &[ModInput<'_>],
    input_dispatch: resolve::ResolvedHook,
    early_dispatch: Option<resolve::ResolvedHook>,
    table: &GameTable,
) -> Result<(Vec<u8>, Report)> {
    if mods.is_empty() {
        return fail("no mod to link");
    }
    if mods.len() > MAX_MODS {
        return fail(format!("{} mods; at most {MAX_MODS} can be linked", mods.len()));
    }
    let imports = resolve_imports(pe, exe)?;
    let mut loaded = Vec::with_capacity(mods.len());
    for input in mods {
        let named = |e: Error| {
            if mods.len() > 1 {
                Error(format!("{}: {}", input.name, e.0))
            } else {
                e
            }
        };
        let m = load_mod(input.dll).map_err(named)?;
        if input.config.len() >= CONFIG_SIZE {
            return Err(named(Error(format!(
                "the config is {} bytes; at most {} fit",
                input.config.len(),
                CONFIG_SIZE - 1
            ))));
        }
        if input.config.as_bytes().contains(&0) {
            return Err(named(Error("the config contains a NUL byte".into())));
        }
        loaded.push(m);
    }

    // Where the new section goes: right after the image.
    let last_end = pe
        .sections
        .iter()
        .map(|s| s.virtual_address + align_up(s.virtual_size.max(s.raw_size), pe.section_alignment))
        .max()
        .unwrap_or(0);
    let s_rva = align_up(pe.size_of_image.max(last_end), pe.section_alignment);
    let base = pe.image_base;
    let mut new_relocs: Vec<u32> = Vec::new();

    // Each mod at its own page-aligned offset in the section, in order.
    let mut offsets = Vec::with_capacity(loaded.len());
    let mut end = 0usize;
    for m in &loaded {
        let off = end.next_multiple_of(pe.section_alignment as usize);
        offsets.push(off);
        end = off + m.image.len();
    }
    let entries: Vec<u32> = loaded.iter().zip(&offsets).map(|(m, &o)| s_rva + o as u32 + m.hook_rva).collect();

    // `.viper` is written as consecutive parts: code (RWX) and data (RW). That needs every part
    // boundary on a page: the mods' own sections (each mod sits at a page boundary already), the
    // trampoline and the tables. A mod whose sections are aligned finer than the game's pages
    // can't be split, and neither can a game whose pages aren't a multiple of its file alignment;
    // then everything stays in one RWX section, as before.
    let page = pe.section_alignment as usize;
    let can_split = page != 0
        && pe.file_alignment != 0
        && pe.section_alignment % pe.file_alignment == 0
        && loaded.iter().all(|m| m.pe.section_alignment != 0 && m.pe.section_alignment as usize % page == 0);
    let part_align = if can_split { page } else { 16 };

    // The hook. A branch: its original target becomes the resume address. A prologue: the
    // relocated instructions go into a trampoline right after the mod images, which becomes the
    // resume address.
    let site = input_dispatch.rva;
    let site_off = pe.offset(site)?;
    let entry = entries[0];
    let tramp_off = end.next_multiple_of(part_align);
    let (resume, trampoline) = match input_dispatch.kind {
        HookKind::Branch => {
            let rel = i32::from_le_bytes(exe[site_off + 1..site_off + 5].try_into().unwrap());
            ((site as i64 + 5 + rel as i64) as u32, None)
        }
        HookKind::Prologue { len } => {
            let len = len as usize;
            let tramp_rva = s_rva + tramp_off as u32;
            let t = resolve::build_trampoline(&exe[site_off..], site, len, tramp_rva)?;
            (tramp_rva, Some(t))
        }
    };

    // The early stub, after the trampoline: saves the argument registers, calls each mod's
    // register-only entry, restores them and jumps to the branch's original target.
    let early_mods: Vec<u32> = loaded
        .iter()
        .zip(&offsets)
        .filter_map(|(m, &o)| m.early_rva.map(|r| s_rva + o as u32 + r))
        .collect();
    let tramp_end = tramp_off + trampoline.as_ref().map_or(0, |t| t.len());
    let early = if let Some(ed) = early_dispatch.filter(|_| !early_mods.is_empty()) {
        let e_site = ed.rva;
        let e_off = pe.offset(e_site)?;
        let rel = i32::from_le_bytes(exe[e_off + 1..e_off + 5].try_into().unwrap());
        let e_resume = (e_site as i64 + 5 + rel as i64) as u32;
        let stub_off = tramp_end.next_multiple_of(16);
        let stub_rva = s_rva + stub_off as u32;
        let code = early_stub(stub_rva, &early_mods, e_resume)?;
        let unwind_off = (stub_off + code.len()).next_multiple_of(4);
        Some((
            Early {
                site: e_site,
                stub: stub_rva,
                resume: e_resume,
                mods: early_mods.len(),
            },
            stub_off,
            code,
            unwind_off,
        ))
    } else {
        None
    };

    // Shared GameTable right after the early stub (or trampoline), on its own page when split.
    let after_early = match &early {
        Some((_, _, _, unwind_off)) => unwind_off + EARLY_STUB_UNWIND.len(),
        None => tramp_end,
    };
    let game_table_off = after_early.next_multiple_of(if can_split { page } else { 8 });
    let game_table_rva = s_rva + game_table_off as u32;
    let game_table_bytes = resolve::game_table_to_bytes(table);

    let (g_pdata_rva, g_pdata_size) = pe.dir(exe, dir::EXCEPTION)?;
    let mut pdata = if g_pdata_size > 0 {
        pe.bytes(exe, g_pdata_rva, g_pdata_size as usize)?.to_vec()
    } else {
        Vec::new()
    };
    let (mut unwind_added, mut stripped) = (0usize, 0usize);
    let count = loaded.len() as u32;
    for (k, m) in loaded.iter_mut().enumerate() {
        let m_rva = s_rva + offsets[k] as u32;
        // Relocate the mod for its new home.
        let delta = (base + m_rva as u64).wrapping_sub(m.pe.image_base);
        for &(r, ty) in &m.relocs {
            match ty {
                pe::REL_ABSOLUTE => {}
                pe::REL_DIR64 => {
                    let v = u64_at(&m.image, r as usize)?;
                    put_u64(&mut m.image, r as usize, v.wrapping_add(delta));
                    new_relocs.push(m_rva + r);
                }
                t => return fail(format!("{}: unsupported relocation type {t} at {r:#x}", mods[k].name)),
            }
        }

        // Fill the link block. Each mod continues into the next; the last into the game.
        let next = entries.get(k + 1).copied().unwrap_or(resume);
        let l = m.link_rva as usize;
        put_u32(&mut m.image, l + lo::LINKED, 1);
        for (field, value) in [(lo::GAME_BASE, base), (lo::HOOK_RESUME, base + next as u64)] {
            put_u64(&mut m.image, l + field, value);
            new_relocs.push(m_rva + (l + field) as u32);
        }
        put_u32(&mut m.image, l + lo::PAYLOAD_RVA, m_rva);
        put_u32(&mut m.image, l + lo::PAYLOAD_SIZE, m.pe.size_of_image);
        put_u32(&mut m.image, l + lo::GAME_TIMESTAMP, pe.timestamp);
        put_u32(&mut m.image, l + lo::MODS, k as u32 | (count << 16));
        for (i, (_, _, slot)) in imports.iter().enumerate() {
            let at = l + lo::IMPORTS + 8 * i;
            put_u64(&mut m.image, at, base + *slot as u64);
            new_relocs.push(m_rva + at as u32);
        }
        let config = &mods[k].config;
        let cfg = &mut m.image[l + lo::CONFIG..l + lo::CONFIG + CONFIG_SIZE];
        cfg.fill(0);
        cfg[..config.len()].copy_from_slice(config.as_bytes());

        // Populate optional `VIPER_GAME_TABLE` pointer slot if exported by this mod.
        if let Some(gt_slot) = m.game_table_rva {
            put_u64(&mut m.image, gt_slot as usize, base + game_table_rva as u64);
            new_relocs.push(m_rva + gt_slot);
        }

        // Exception table: the game's entries, then each mod's (all at higher RVAs, and the mods
        // in ascending order, so still sorted).
        let mut functions = Vec::new();
        for i in 0..(m.pdata.1 / 12) as usize {
            let e = m.pdata.0 as usize + 12 * i;
            let f = (u32_at(&m.image, e)?, u32_at(&m.image, e + 4)?, u32_at(&m.image, e + 8)?);
            if f.0 != 0 || f.1 != 0 {
                functions.push(f);
            }
        }
        functions.sort_unstable();
        let mut seen = BTreeSet::new();
        for &(begin, end, unwind) in &functions {
            fix_unwind(&mut m.image, unwind, m_rva, &mut seen, &mut stripped)?;
            for v in [begin, end, unwind] {
                pdata.extend_from_slice(&(v + m_rva).to_le_bytes());
            }
        }
        unwind_added += functions.len();
    }
    // The trampoline runs the hooked function's own prologue at the same offsets, so the function's
    // unwind data describes it exactly (when its prologue fits in the relocated bytes). It sits after
    // the mod images, so its entry keeps the table sorted.
    let mut tramp_unwind = false;
    if let Some(t) = &trampoline {
        if let Some(u) = function_unwind(pe, exe, g_pdata_rva, g_pdata_size, site)? {
            let prolog = pe.bytes(exe, u + 1, 1)?[0] as usize;
            if prolog <= t.len() - 5 {
                for v in [resume, resume + t.len() as u32, u] {
                    pdata.extend_from_slice(&v.to_le_bytes());
                }
                tramp_unwind = true;
            }
        }
    }
    if let Some((e, _, code, unwind_off)) = &early {
        for v in [e.stub, e.stub + code.len() as u32, s_rva + *unwind_off as u32] {
            pdata.extend_from_slice(&v.to_le_bytes());
        }
    }

    // Section contents: mod image | trampoline | early stub | game table | exception table | relocation table.
    let mut sec = Vec::with_capacity(game_table_off + game_table_bytes.len() + 0x1000);
    for (m, &o) in loaded.iter().zip(&offsets) {
        sec.resize(o, 0);
        sec.extend_from_slice(&m.image);
    }
    sec.resize(tramp_off, 0);
    if let Some(t) = &trampoline {
        sec.extend_from_slice(t);
    }
    if let Some((_, stub_off, code, unwind_off)) = &early {
        sec.resize(*stub_off, 0);
        sec.extend_from_slice(code);
        sec.resize(*unwind_off, 0);
        sec.extend_from_slice(&EARLY_STUB_UNWIND);
    }
    sec.resize(game_table_off, 0);
    sec.extend_from_slice(&game_table_bytes);
    sec.resize(sec.len().next_multiple_of(16), 0);
    let pdata_off = sec.len() as u32;
    sec.extend_from_slice(&pdata);
    sec.resize(sec.len().next_multiple_of(4), 0);
    let reloc_off = sec.len() as u32;
    let (g_reloc_rva, g_reloc_size) = pe.dir(exe, dir::BASERELOC)?;
    if g_reloc_size > 0 {
        sec.extend_from_slice(pe.bytes(exe, g_reloc_rva, g_reloc_size as usize)?);
    }
    let ours = pe::encode_relocs(new_relocs.clone());
    sec.extend_from_slice(&ours);
    let reloc_size = g_reloc_size + ours.len() as u32;

    // The parts: executable where a mod's own section is executable, and the trampoline + early
    // stub; data everywhere else (mod headers, non-executable mod sections, padding, the tables).
    let mut code_ranges: Vec<(usize, usize)> = Vec::new();
    if can_split {
        for (m, &o) in loaded.iter().zip(&offsets) {
            let align = m.pe.section_alignment;
            for s in m.pe.sections.iter().filter(|s| s.characteristics & SCN_EXECUTE != 0) {
                let start = o + s.virtual_address as usize;
                let len = align_up(s.virtual_size.max(s.raw_size), align) as usize;
                code_ranges.push((start, (start + len).min(o + m.image.len())));
            }
        }
        if trampoline.is_some() || early.is_some() {
            code_ranges.push((tramp_off, after_early.next_multiple_of(page)));
        }
    }
    let mut parts = if can_split { split_parts(&code_ranges, sec.len()) } else { vec![(0, sec.len(), true)] };
    if !parts.iter().any(|&(_, _, exec)| exec) {
        parts = vec![(0, sec.len(), true)];
    }
    let n = pe.sections.len();
    let hdr = pe.section_table + 40 * n;
    let room = |img: &[u8], p: &Pe, count: usize| {
        let first_raw = p.sections.iter().map(|s| s.raw_offset).filter(|&r| r != 0).min().unwrap_or(p.size_of_headers);
        hdr + 40 * count <= p.size_of_headers.min(first_raw) as usize && img[hdr..hdr + 40 * count].iter().all(|&b| b == 0)
    };
    // Every boundary must sit on a page, or the split isn't a valid image: then one part.
    let aligned = parts.iter().all(|&(start, _, _)| start % page.max(1) == 0);
    if parts.len() > 1 && (!can_split || !aligned) {
        parts = vec![(0, sec.len(), true)];
    }
    // N mods need 2N+3 parts (mod headers+data, mod code, ..., the trampoline, the tables), more
    // than the game's spare header room from two mods on: grow the headers (the game's file data
    // moves up, its RVAs stay). One RWX part only when even that can't fit.
    let mut grown: Option<(Vec<u8>, Pe)> = None;
    if parts.len() > 1 && !room(exe, pe, parts.len()) {
        let extra_ok = exe.get(hdr..pe.size_of_headers as usize).is_some_and(|b| b.iter().all(|&c| c == 0));
        match extra_ok.then(|| grow_headers(exe, pe, hdr + 40 * parts.len())).transpose()?.flatten() {
            Some(g) => {
                let gpe = Pe::parse(&g)?;
                if room(&g, &gpe, parts.len()) {
                    grown = Some((g, gpe));
                } else {
                    parts = vec![(0, sec.len(), true)];
                }
            }
            None => parts = vec![(0, sec.len(), true)],
        }
    }
    let (exe, pe): (&[u8], &Pe) = match &grown {
        Some((g, gpe)) => (g.as_slice(), gpe),
        None => (exe, pe),
    };
    // The section headers must fit in the header space, which must be unused there.
    if !room(exe, pe, parts.len()) {
        return fail("no room for another section header");
    }
    // File offsets of the hook sites in the image written out (they move when the headers grew).
    let site_off = pe.offset(site)?;

    let raw_ptr = align_up(exe.len() as u32, pe.file_alignment);
    let raw_size = align_up(sec.len() as u32, pe.file_alignment);
    let mut out = exe.to_vec();
    out.resize(raw_ptr as usize, 0);
    out.extend_from_slice(&sec);
    out.resize((raw_ptr + raw_size) as usize, 0);

    let mut code_raw = 0u32;
    let mut sections = Vec::with_capacity(parts.len());
    for (k, &(start, part_end, exec)) in parts.iter().enumerate() {
        let size = (part_end - start) as u32;
        // Raw data runs on continuously: only the last part is padded to the file alignment.
        let part_raw = if k + 1 == parts.len() { raw_size - start as u32 } else { size };
        let h = &mut out[hdr + 40 * k..hdr + 40 * (k + 1)];
        h[..8].copy_from_slice(&SECTION_NAME);
        put_u32(h, 8, size);
        put_u32(h, 12, s_rva + start as u32);
        put_u32(h, 16, part_raw);
        put_u32(h, 20, raw_ptr + start as u32);
        put_u32(h, 36, if exec { SECTION_FLAGS } else { DATA_FLAGS });
        if exec {
            code_raw += part_raw;
        }
        sections.push(SectionPart {
            rva: s_rva + start as u32,
            size,
            executable: exec,
        });
    }
    put_u16(&mut out, pe.nt + 6, (n + parts.len()) as u16);
    put_u32(&mut out, pe.opt + 56, s_rva + align_up(sec.len() as u32, pe.section_alignment));
    // SizeOfCode, SizeOfInitializedData
    for (field, add) in [(4, code_raw), (8, raw_size)] {
        let v = u32_at(&out, pe.opt + field)?;
        put_u32(&mut out, pe.opt + field, v.wrapping_add(add));
    }
    let d = pe.dir_entry(dir::EXCEPTION);
    put_u32(&mut out, d, s_rva + pdata_off);
    put_u32(&mut out, d + 4, pdata.len() as u32);
    let d = pe.dir_entry(dir::BASERELOC);
    put_u32(&mut out, d, s_rva + reloc_off);
    put_u32(&mut out, d + 4, reloc_size);

    // Point the site at the hook entry: a branch keeps its opcode and gets a new rel32; a prologue
    // becomes `jmp rel32` with the rest of the relocated bytes filled with `int3` (never reached:
    // the trampoline jumps back past them).
    let rel = i32::try_from(entry as i64 - (site as i64 + 5)).map_err(|_| Error("the hook entry is out of rel32 range".into()))?;
    if let HookKind::Prologue { len } = input_dispatch.kind {
        out[site_off] = 0xE9;
        out[site_off + 5..site_off + len as usize].fill(0xCC);
    }
    out[site_off + 1..site_off + 5].copy_from_slice(&rel.to_le_bytes());
    if let Some((e, ..)) = &early {
        let at = pe.offset(e.site)?;
        let rel = i32::try_from(e.stub as i64 - (e.site as i64 + 5)).map_err(|_| Error("the early stub is out of rel32 range".into()))?;
        out[at + 1..at + 5].copy_from_slice(&rel.to_le_bytes());
    }

    let ck = pe.opt + 64;
    let sum = pe::checksum(&out, ck);
    put_u32(&mut out, ck, sum);

    let report = Report {
        section_rva: s_rva,
        section_size: sec.len() as u32,
        sections,
        mod_size: loaded[0].pe.size_of_image,
        mods: loaded
            .iter()
            .zip(&offsets)
            .zip(mods)
            .zip(&entries)
            .map(|(((m, &o), input), &e)| LinkedMod {
                name: input.name.clone(),
                rva: s_rva + o as u32,
                size: m.pe.size_of_image,
                hook_entry: e,
            })
            .collect(),
        hook_site: site,
        hook_entry: entry,
        hook_resume: resume,
        trampoline: trampoline.map(|t| Trampoline {
            rva: resume,
            relocated: (t.len() - 5) as u8,
            unwind: tramp_unwind,
        }),
        early: early.as_ref().map(|(e, ..)| *e),
        game_table_rva,
        relocs_added: new_relocs.len(),
        unwind_entries_added: unwind_added + tramp_unwind as usize + early.is_some() as usize,
        handlers_stripped: stripped,
        imports,
    };
    verify(&out, &report)?;
    Ok((out, report))
}

/// Splits `[0, total)` into consecutive `(start, end, executable)` parts: the merged `code` ranges
/// are executable, the gaps between them are not. Adjacent parts always differ.
fn split_parts(code: &[(usize, usize)], total: usize) -> Vec<(usize, usize, bool)> {
    let mut code: Vec<(usize, usize)> = code.iter().map(|&(s, e)| (s.min(total), e.min(total))).filter(|(s, e)| s < e).collect();
    code.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (s, e) in code {
        match merged.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    let mut parts = Vec::new();
    let mut at = 0;
    for (s, e) in merged {
        if s > at {
            parts.push((at, s, false));
        }
        parts.push((s, e, true));
        at = e;
    }
    if at < total {
        parts.push((at, total, false));
    }
    if parts.is_empty() {
        parts.push((0, total, true));
    }
    parts
}

/// Grows the header area so it ends at or after file offset `need_end` (room for more section
/// headers). The game's sections keep their RVAs; their file data moves up by the added bytes,
/// and every header field that holds a file offset at or past the old header end moves with it:
/// each section's raw data, relocation and line-number pointers, the COFF symbol table, the
/// security directory and each debug directory entry's raw data. In memory the headers may grow
/// up to the first section's RVA. `None` when they can't grow that far, or the image has data
/// before its first section that this doesn't move.
fn grow_headers(exe: &[u8], pe: &Pe, need_end: usize) -> Result<Option<Vec<u8>>> {
    let old = pe.size_of_headers as usize;
    if need_end <= old {
        return Ok(Some(exe.to_vec()));
    }
    let fa = pe.file_alignment.max(1) as usize;
    let first_raw = pe.sections.iter().map(|s| s.raw_offset as usize).filter(|&r| r != 0).min().unwrap_or(old);
    let first_va = pe.sections.iter().map(|s| s.virtual_address as usize).filter(|&v| v != 0).min().unwrap_or(0);
    if first_raw != old || old > exe.len() {
        return Ok(None);
    }
    let delta = (need_end - old).next_multiple_of(fa);
    let new_soh = old + delta;
    if first_va == 0 || new_soh > first_va {
        return Ok(None);
    }
    // Debug directory entries hold file offsets; find them before the data moves.
    let (dbg_rva, dbg_size) = pe.dir(exe, 6)?;
    let dbg_off = if dbg_rva != 0 && dbg_size >= 28 { Some(pe.offset(dbg_rva)?) } else { None };

    let mut out = Vec::with_capacity(exe.len() + delta);
    out.extend_from_slice(&exe[..old]);
    out.resize(new_soh, 0);
    out.extend_from_slice(&exe[old..]);
    let moved = |v: u32| if v as usize >= old { v + delta as u32 } else { v };

    put_u32(&mut out, pe.opt + 60, new_soh as u32);
    for i in 0..pe.sections.len() {
        let h = pe.section_table + 40 * i;
        for field in [20usize, 24, 28] {
            let v = u32_at(&out, h + field)?;
            if v != 0 {
                put_u32(&mut out, h + field, moved(v));
            }
        }
    }
    let symtab = u32_at(&out, pe.nt + 12)?;
    if symtab != 0 {
        put_u32(&mut out, pe.nt + 12, moved(symtab));
    }
    if (dir::SECURITY as u32) < pe.dir_count {
        let e = pe.dir_entry(dir::SECURITY);
        let v = u32_at(&out, e)?;
        if v != 0 {
            put_u32(&mut out, e, moved(v));
        }
    }
    if let Some(off) = dbg_off {
        let off = moved(off as u32) as usize;
        for k in 0..dbg_size as usize / 28 {
            let p = off + 28 * k + 24;
            let v = u32_at(&out, p)?;
            if v != 0 {
                put_u32(&mut out, p, moved(v));
            }
        }
    }
    Ok(Some(out))
}

/// The `.viper` parts of a parsed image, in address order (one or more sections named `.viper`).
fn viper_parts(pe: &Pe) -> Vec<&pe::Section> {
    let mut parts: Vec<&pe::Section> = pe.sections.iter().filter(|s| s.name == SECTION_NAME).collect();
    parts.sort_by_key(|s| s.virtual_address);
    parts
}

/// The early stub's code around its calls: `push rcx; push rdx; push r8; push r9; sub rsp, 0x68`,
/// xmm0-3 saved at `[rsp+0x20..0x60]` (the shadow space stays free for the callees, and rsp is
/// 16-aligned at each call), then after the calls the same in reverse and `jmp rel32`.
const EARLY_STUB_HEAD: [u8; 34] = [
    0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x48, 0x83, 0xEC, 0x68, //
    0xF3, 0x0F, 0x7F, 0x44, 0x24, 0x20, 0xF3, 0x0F, 0x7F, 0x4C, 0x24, 0x30, //
    0xF3, 0x0F, 0x7F, 0x54, 0x24, 0x40, 0xF3, 0x0F, 0x7F, 0x5C, 0x24, 0x50,
];
const EARLY_STUB_TAIL: [u8; 34] = [
    0xF3, 0x0F, 0x6F, 0x44, 0x24, 0x20, 0xF3, 0x0F, 0x6F, 0x4C, 0x24, 0x30, //
    0xF3, 0x0F, 0x6F, 0x54, 0x24, 0x40, 0xF3, 0x0F, 0x6F, 0x5C, 0x24, 0x50, //
    0x48, 0x83, 0xC4, 0x68, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59,
];
/// Bytes of the stub besides its `call rel32`s (the final `jmp rel32` included).
const EARLY_STUB_FIXED: usize = EARLY_STUB_HEAD.len() + EARLY_STUB_TAIL.len() + 5;
/// UNWIND_INFO for the stub: version 1, a 10-byte prologue, codes (latest first) for
/// `sub rsp, 0x68` at 10, `push r9` at 6, `push r8` at 4, `push rdx` at 2, `push rcx` at 1, and a
/// padding slot.
const EARLY_STUB_UNWIND: [u8; 16] = [
    0x01, 10, 5, 0, //
    10, 0x02 | (12 << 4), 6, 9 << 4, 4, 8 << 4, 2, 2 << 4, 1, 1 << 4, 0, 0,
];

/// The early stub at `stub_rva`: calls each of `calls` (RVAs), then jumps to `resume`.
fn early_stub(stub_rva: u32, calls: &[u32], resume: u32) -> Result<Vec<u8>> {
    let rel = |from_end: u32, to: u32| {
        i32::try_from(to as i64 - from_end as i64)
            .map(i32::to_le_bytes)
            .map_err(|_| Error("the early stub is out of rel32 range".into()))
    };
    let mut c = EARLY_STUB_HEAD.to_vec();
    for &to in calls {
        let end = stub_rva + c.len() as u32 + 5;
        c.push(0xE8);
        c.extend_from_slice(&rel(end, to)?);
    }
    c.extend_from_slice(&EARLY_STUB_TAIL);
    let end = stub_rva + c.len() as u32 + 5;
    c.push(0xE9);
    c.extend_from_slice(&rel(end, resume)?);
    Ok(c)
}

/// Re-reads a patched image and checks what [`patch`] promised.
pub fn verify(out: &[u8], r: &Report) -> Result<()> {
    let pe = Pe::parse(out).map_err(|e| Error(format!("output does not parse: {e}")))?;
    let parts = viper_parts(&pe);
    let first = *parts.first().ok_or_else(|| Error("output has no .viper section".into()))?;
    let last = *parts.last().unwrap();
    if first.virtual_address != r.section_rva || pe.size_of_image < last.virtual_address + last.virtual_size {
        return fail("output: the .viper section is not where expected");
    }
    // The parts are consecutive, page-aligned, and the ones the report lists.
    for w in parts.windows(2) {
        if w[1].virtual_address != w[0].virtual_address + align_up(w[0].virtual_size, pe.section_alignment) {
            return fail("output: the .viper parts are not consecutive");
        }
    }
    let found: Vec<SectionPart> = parts
        .iter()
        .map(|s| SectionPart {
            rva: s.virtual_address,
            size: s.virtual_size,
            executable: s.characteristics & SCN_EXECUTE != 0,
        })
        .collect();
    if found != r.sections {
        return fail("output: the .viper parts are not the ones written");
    }
    let in_viper = |rva: u32| parts.iter().any(|s| s.contains(rva));
    let executable = |rva: u32| parts.iter().any(|s| s.contains(rva) && s.characteristics & SCN_EXECUTE != 0);
    // Everything that runs is in a code part; the shared tables are not code when split.
    let mut runs: Vec<u32> = r.mods.iter().map(|m| m.hook_entry).collect();
    runs.extend(r.trampoline.map(|t| t.rva));
    runs.extend(r.early.map(|e| e.stub));
    if let Some(&bad) = runs.iter().find(|&&rva| !executable(rva)) {
        return fail(format!("output: code at RVA {bad:#x} is not in an executable .viper part"));
    }
    if parts.len() > 1 && executable(r.game_table_rva) {
        return fail("output: the game table is in an executable .viper part");
    }
    let site = pe.bytes(out, r.hook_site, 5)?;
    let rel = i32::from_le_bytes(site[1..5].try_into().unwrap());
    if !matches!(site[0], 0xE8 | 0xE9) || (r.hook_site as i64 + 5 + rel as i64) as u32 != r.hook_entry {
        return fail("output: the dispatch site does not reach the hook entry");
    }
    if let Some(t) = r.trampoline {
        let j = pe.bytes(out, t.rva + t.relocated as u32, 5)?;
        let back = (t.rva as i64 + t.relocated as i64 + 5 + i32::from_le_bytes(j[1..5].try_into().unwrap()) as i64) as u32;
        if j[0] != 0xE9 || back != r.hook_site + t.relocated as u32 || r.hook_resume != t.rva {
            return fail("output: the trampoline does not lead back into the hooked function");
        }
    }
    if let Some(e) = r.early {
        let site = pe.bytes(out, e.site, 5)?;
        let rel = i32::from_le_bytes(site[1..5].try_into().unwrap());
        if !matches!(site[0], 0xE8 | 0xE9) || (e.site as i64 + 5 + rel as i64) as u32 != e.stub {
            return fail("output: the early site does not reach the early stub");
        }
        let code = pe.bytes(out, e.stub, EARLY_STUB_FIXED + 5 * e.mods)?;
        let at = EARLY_STUB_FIXED - 5 + 5 * e.mods;
        let back = (e.stub as i64 + at as i64 + 5 + i32::from_le_bytes(code[at + 1..at + 5].try_into().unwrap()) as i64) as u32;
        if code[at] != 0xE9 || back != e.resume {
            return fail("output: the early stub does not continue into the game");
        }
    }
    let relocs = pe.relocs(out)?;
    if relocs.iter().any(|&(_, t)| t != pe::REL_ABSOLUTE && t != pe::REL_DIR64) {
        return fail("output: unexpected relocation type");
    }
    let ours = relocs.iter().filter(|&&(rva, t)| t == pe::REL_DIR64 && in_viper(rva)).count();
    if ours != r.relocs_added {
        return fail(format!("output: {ours} relocations point into .viper, expected {}", r.relocs_added));
    }
    let (prva, psize) = pe.dir(out, dir::EXCEPTION)?;
    let pd = pe.bytes(out, prva, psize as usize)?;
    let mut last_end = 0u32;
    for k in 0..(psize / 12) as usize {
        let (b, e) = (u32_at(pd, 12 * k)?, u32_at(pd, 12 * k + 4)?);
        if b < last_end || e < b {
            return fail(format!("output: exception table out of order at entry {k}"));
        }
        last_end = e;
    }
    if pe::checksum(out, pe.opt + 64) != u32_at(out, pe.opt + 64)? {
        return fail("output: checksum mismatch");
    }
    let info = inspect(out)?;
    if info.imports.len() != IMPORTS.len() || info.hook_resume != r.hook_resume {
        return fail("output: the link block is incomplete");
    }
    if info.mods.len() != r.mods.len() {
        return fail(format!("output: {} link blocks, expected {}", info.mods.len(), r.mods.len()));
    }
    for (k, (got, want)) in info.mods.iter().zip(&r.mods).enumerate() {
        let next = r.mods.get(k + 1).map_or(r.hook_resume, |n| n.hook_entry);
        if got.rva != want.rva || got.hook_resume != next || got.slot != (k as u16, r.mods.len() as u16) {
            return fail(format!("output: mod {k} ({}) is not chained as expected", want.name));
        }
    }
    Ok(())
}

/// One linked mod in a patched executable.
#[derive(Debug, Clone)]
pub struct ModInfo {
    pub rva: u32,
    pub size: u32,
    /// Where it continues: the next mod's hook entry, or the game code.
    pub hook_resume: u32,
    /// `(index, count)`.
    pub slot: (u16, u16),
    pub config: String,
}

/// What a patched executable carries.
#[derive(Debug, Clone)]
pub struct Info {
    pub section_rva: u32,
    /// The `.viper` parts (code and data), in address order.
    pub sections: Vec<SectionPart>,
    /// The first mod.
    pub mod_rva: u32,
    pub mod_size: u32,
    pub game_timestamp: u32,
    /// Where the last mod continues into the game.
    pub hook_resume: u32,
    /// The first mod's embedded config.
    pub config: String,
    /// Every linked mod, in chain order.
    pub mods: Vec<ModInfo>,
    /// `(dll!function, IAT slot RVA)`.
    pub imports: Vec<(String, u32)>,
}

/// Reads the link block back out of a patched executable.
pub fn inspect(exe: &[u8]) -> Result<Info> {
    let pe = Pe::parse(exe)?;
    let parts = viper_parts(&pe);
    let s = *parts.first().ok_or_else(|| Error("not patched (no .viper section)".into()))?;
    // The parts as one range, laid out by RVA (a link block may sit in any part).
    let last = *parts.last().unwrap();
    let span = (last.virtual_address - s.virtual_address) as usize + last.raw_size.max(last.virtual_size) as usize;
    let mut range = vec![0u8; span];
    for p in &parts {
        let raw = exe
            .get(p.raw_offset as usize..(p.raw_offset + p.raw_size) as usize)
            .ok_or_else(|| Error(".viper runs past the end of the file".into()))?;
        let at = (p.virtual_address - s.virtual_address) as usize;
        let n = raw.len().min(span - at);
        range[at..at + n].copy_from_slice(&raw[..n]);
    }
    let data = &range[..];
    let magic = LINK_MAGIC.to_le_bytes();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i + lo::SIZE <= data.len() {
        if data[i..i + 8] == magic && u32_at(data, i + lo::LINKED)? == 1 {
            blocks.push(i);
            i += lo::SIZE;
        } else {
            i += 8;
        }
    }
    let first = *blocks.first().ok_or_else(|| Error("no filled link block in .viper".into()))?;
    let game_base = u64_at(data, first + lo::GAME_BASE)?;
    let mut imports = Vec::new();
    for (k, (dll, f)) in IMPORTS.iter().enumerate() {
        let va = u64_at(data, first + lo::IMPORTS + 8 * k)?;
        if va == 0 {
            break;
        }
        imports.push((format!("{dll}!{f}"), va.wrapping_sub(game_base) as u32));
    }
    let mods = blocks
        .iter()
        .map(|&l| {
            let cfg = &data[l + lo::CONFIG..l + lo::CONFIG + CONFIG_SIZE];
            let n = cfg.iter().position(|&b| b == 0).unwrap_or(CONFIG_SIZE);
            Ok(ModInfo {
                rva: u32_at(data, l + lo::PAYLOAD_RVA)?,
                size: u32_at(data, l + lo::PAYLOAD_SIZE)?,
                hook_resume: u64_at(data, l + lo::HOOK_RESUME)?.wrapping_sub(game_base) as u32,
                slot: viper_layout::Link::slot(u32_at(data, l + lo::MODS)?),
                config: String::from_utf8_lossy(&cfg[..n]).into_owned(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Info {
        section_rva: s.virtual_address,
        sections: parts
            .iter()
            .map(|p| SectionPart {
                rva: p.virtual_address,
                size: p.virtual_size,
                executable: p.characteristics & SCN_EXECUTE != 0,
            })
            .collect(),
        mod_rva: mods[0].rva,
        mod_size: mods[0].size,
        game_timestamp: u32_at(data, first + lo::GAME_TIMESTAMP)?,
        hook_resume: mods.last().unwrap().hook_resume,
        config: mods[0].config.clone(),
        mods,
        imports,
    })
}

/// Checks config text the way the runtime will read it, and returns it normalized for embedding.
/// Mod-specific checks (which actions exist) happen in the game, where they are logged.
pub fn config_text(cfg: &Config) -> Result<String> {
    let (_, bad) = Settings::from_config(cfg);
    let mut problems = bad;
    for (k, v) in cfg.section(SECTION_KEYS) {
        if let Err(e) = parse_bindings(v) {
            problems.push(format!("`keys.{k}` = {v}: {e}"));
        }
    }
    if !problems.is_empty() {
        return fail(format!("config: {}", problems.join("; ")));
    }
    let text = cfg.to_text();
    if text.len() >= CONFIG_SIZE {
        return fail(format!(
            "config: {} bytes; at most {} fit (put the rest in viper.toml next to the game)",
            text.len(),
            CONFIG_SIZE - 1
        ));
    }
    Ok(text)
}
