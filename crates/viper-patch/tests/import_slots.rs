//! A check against your own copy of the game, run when `VIPER_GAME_EXE` points at it (it is never
//! part of the repository): it is the supported build, and the import slots the loader hands every
//! mod (`viper_layout::game::IMPORT_SLOTS`) are the game's.

use viper_patch::check_game;

#[test]
fn supported_build_and_import_slots_match_your_game() {
    let Ok(p) = std::env::var("VIPER_GAME_EXE") else {
        eprintln!("note: VIPER_GAME_EXE not set; skipping the check against your game executable");
        return;
    };
    let exe = std::fs::read(&p).expect("VIPER_GAME_EXE is readable");
    let pe = check_game(&exe, &viper_layout::game::SUPPORTED).expect("the supported build's signatures match");
    let slots = viper_patch::resolve_imports(&pe, &exe).expect("every borrowed import is there");
    let rvas: Vec<u32> = slots.iter().map(|(_, _, rva)| *rva).collect();
    assert_eq!(rvas, viper_layout::game::IMPORT_SLOTS, "the loader links mods with these slots");
    // The entry point the core holds the title at, with the start it expects there.
    let nt = u32::from_le_bytes(exe[0x3C..0x40].try_into().unwrap()) as usize;
    assert_eq!(u32::from_le_bytes(exe[nt + 0x28..nt + 0x2C].try_into().unwrap()), viper_layout::game::ENTRY_RVA);
    let wrong = viper_layout::ImportSlot {
        dll: "api-ms-win-core-file-l1-1-0.dll",
        name: "DeleteFileW",
        rva: viper_layout::game::OPTIONAL_IMPORTS[0].rva,
    };
    assert!(
        viper_patch::check_optional_imports(&pe, &exe, &[wrong]).is_err(),
        "a slot naming another import is refused"
    );
}
