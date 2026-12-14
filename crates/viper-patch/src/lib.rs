//! `viper-patch`: the launcher's library. VIper never writes the game executable: the runtime
//! loads it from the player's runtime (`loader`: the stub in a runtime's mods folder or the
//! `xinput1_4.dll` proxy, which start `viper_core.dll`; `docs/architecture.md`). This crate holds
//! what the launcher does around that: finding and checking the player's game ([`check_game`],
//! [`find`]), installing the loader into runtimes ([`loader`]), the shared mods folder
//! (`%LOCALAPPDATA%\VIper\mods`, [`mods`]) and the move of mod files there ([`migrate`]), the
//! store, signed updates, rollback and A/B groups.

pub mod ab;
pub mod cli;
pub mod easy;
pub mod fetch;
pub mod find;
pub mod loader;
pub mod migrate;
pub mod mirror;
pub mod mods;
pub mod owner;
pub mod pe;
pub mod prompt;
pub mod rollback;
pub mod signed;
pub mod store;
pub mod update;
pub mod vise;

use pe::{dir, fail, hex, Error, Pe, Result};
use viper_layout::{Build, Image, Mismatch, IMPORTS, SECTION_NAME};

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
        return fail("this executable was patched by an older VIper (it has a .viper section); use your original copy");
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
            Some((d, n, _)) => {
                return fail(format!(
                    "import slot {:#x} is {d}!{n}, not {}!{} as VIper expects",
                    s.rva, s.dll, s.name
                ))
            }
            None => {
                return fail(format!(
                    "import slot {:#x} ({}!{}) is not in the game's import table",
                    s.rva, s.dll, s.name
                ))
            }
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
