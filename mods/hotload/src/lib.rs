//! `viper_hotload.dll`, VIper's built-in host mod, in every mods folder:
//!
//! - once the player is in the game, it shows the startup notice ("VIper loaded · 3 mods · F4 for
//!   the menu", in the player's language), which `viper_core` writes into [`VIPER_NOTICE`];
//! - while the game runs, it loads every mod DLL in the `hotreload` folder and replaces a mod with
//!   its new build as soon as the DLL (or its settings) change. See `viper::hot` and
//!   `docs/hot-reload.md`.

#![no_std]

extern crate alloc;

/// The startup notice, NUL-terminated UTF-16, written by `viper_core` before this mod runs
/// (`viper_layout::NOTICE_EXPORT`, `NOTICE_LEN`). Empty: no notice (an older core).
#[no_mangle]
pub static mut VIPER_NOTICE: [u16; 256] = [0; 256];

fn notice() -> Option<alloc::string::String> {
    // SAFETY: written once by the core before the mod's first call, only read afterwards.
    let w = unsafe { &*core::ptr::addr_of!(VIPER_NOTICE) };
    let n = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    (n > 0).then(|| alloc::string::String::from_utf16_lossy(&w[..n]))
}

viper::register!(|m: &mut viper::Mod| {
    m.on_start(move |g| {
        if let Some(text) = notice() {
            let _ = g.notify(&text);
        }
        g.every(0, move |g| {
            // While any in-game VIper overlay is open, suppress game controls with a short
            // 150 ms deadline; never call `disable_all_for(0)` on close (it disables the
            // closing frame unconditionally) — simply letting the deadline expire unlocks input.
            if viper::host::any_overlay_open() {
                viper::controls::disable_all_for(g, 150);
            }
            Ok(viper::Flow::Continue)
        });
        Ok(())
    });
    viper::hot::host(m)
});
