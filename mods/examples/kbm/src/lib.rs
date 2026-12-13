//! Native semantic Keyboard & Mouse input + dynamic K&M button prompt rewriting for GTA VI.
//!
//! Works inside any native `victory.exe` / `kelvaroq-engine.exe` runtime (not only
//! `default_emulator.dll`). If `default_emulator.dll` or an earlier mod has already patched the
//! input/prompt sites, this mod skips silently.
//!
//! Settings (`[mod]` in `mods/viper_kbm.toml` or `viper.toml`):
//! * `enabled`: `"true"` (default) or `"false"` / `"0"` to disable the mod.
//! * `layout`: `"default"` (default), `"classic"`, or `"left-handed"`.
//! * `prompts`: `"true"` (default) or `"false"` / `"0"` to disable prompt token rewriting.
//! * `trace`: `"false"` (default) or `"true"` / `"1"` to log semantic action transitions.
//! * `test_input`: `"false"` (default). Test farms only: `"true"` lets a test driver in the
//!   process (debugctl's `kbm` command) hold keys as if typed, also while the window has no focus
//!   (`test_input.rs`). Never set it for play.
//! * `bind_<action>`: override any individual binding (e.g. `bind_jump = "Space"`, `bind_weapon_wheel = "Tab"`).
//!
//! Environment variable overrides:
//! * `VIPER_KBM=0` disables both K&M input and prompt rewriting.
//! * `VIPER_KBM_LAYOUT=default|classic|left-handed` overrides `layout`.
//! * `VIPER_KBM_PROMPTS=0` disables prompt rewriting.
//! * `VIPER_KBM_TRACE=1` enables trace logging.
//! * `VIPER_KBM_TEST_INPUT=1` turns on `test_input` (test farms only).

#![cfg_attr(not(test), no_std)]

extern crate alloc;

mod icon_movie;
mod kbm;
mod kbm_prompts;
mod keycap_art;
mod test_input;

use viper::Mod;

viper::register!(register);

fn is_disabled_str(s: &str) -> bool {
    let t = s.trim();
    t == "0" || t.eq_ignore_ascii_case("false") || t.eq_ignore_ascii_case("off")
}

fn is_enabled_str(s: &str) -> bool {
    let t = s.trim();
    t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("on")
}

fn register(m: &mut Mod) {
    m.description("Native semantic Keyboard & Mouse controls and dynamic K&M button prompts.")
        .author("VIper");

    let env_kbm = viper::host::env_var("VIPER_KBM");
    let env_layout = viper::host::env_var("VIPER_KBM_LAYOUT");
    let env_prompts = viper::host::env_var("VIPER_KBM_PROMPTS");
    let env_trace = viper::host::env_var("VIPER_KBM_TRACE");

    let kbm_disabled = env_kbm.as_deref().is_some_and(is_disabled_str)
        || m.setting("enabled").is_some_and(is_disabled_str);
    if kbm_disabled {
        viper::log!("kbm            disabled");
        return;
    }

    let layout = env_layout
        .as_deref()
        .or_else(|| m.setting("layout"))
        .map(kbm::Layout::parse)
        .unwrap_or_default();

    let mut bindings = kbm::KeyBindings::for_layout(layout);
    bindings.apply_settings(|key| m.setting(key));

    let trace = env_trace.as_deref().is_some_and(is_enabled_str)
        || m.setting("trace").is_some_and(is_enabled_str);

    let prompts_enabled = !env_prompts.as_deref().is_some_and(is_disabled_str)
        && !m.setting("prompts").is_some_and(is_disabled_str);

    let base = viper::hooks::game_base();
    let size = viper::hooks::game_size();
    if base == 0 || size == 0 {
        return;
    }

    // SAFETY: `base..base + size` is the mapped Scarlett 1.0.2.1 game image.
    match unsafe { kbm::install(base, size, bindings, trace) } {
        Ok(kbm::InstallOutcome::Installed) => {}
        Ok(kbm::InstallOutcome::AlreadyOwned) => {
            viper::log!(
                "kbm            0x007A42EC already patched by another module; skipping kbm_prompts install"
            );
            return;
        }
        Err(e) => {
            viper::log!("kbm            not installed: {e}; skipping kbm_prompts install");
            return;
        }
    }

    if crate::test_input::switch_on() || m.setting("test_input").is_some_and(is_enabled_str) {
        let published = kbm::enable_test_input();
        viper::log!("kbm            TEST INPUT ON (injected keys accepted; not for play), block published={published}");
    }

    if prompts_enabled {
        // SAFETY: `base..base + size` is the mapped Scarlett 1.0.2.1 game image.
        if let Err(e) = unsafe { kbm_prompts::install(base, size) } {
            viper::log!("kbm prompts    not installed: {e}");
        }
    } else {
        viper::log!("kbm prompts    disabled");
    }

    // Live in-place config reload (key bindings, layout, trace, enabled) without touching hooks.
    m.on_config_reload(|cfg| {
        let get = |k: &str| cfg.get(&alloc::format!("mod.{k}"));
        let env_kbm = viper::host::env_var("VIPER_KBM");
        let env_layout = viper::host::env_var("VIPER_KBM_LAYOUT");
        let env_trace = viper::host::env_var("VIPER_KBM_TRACE");
        let disabled = env_kbm.as_deref().is_some_and(is_disabled_str)
            || get("enabled").is_some_and(is_disabled_str);
        kbm::set_runtime_enabled(!disabled);
        let layout = env_layout
            .as_deref()
            .or_else(|| get("layout"))
            .map(kbm::Layout::parse)
            .unwrap_or_default();
        let mut b = kbm::KeyBindings::for_layout(layout);
        b.apply_settings(get);
        kbm::set_active_bindings(b);
        let tr = env_trace.as_deref().is_some_and(is_enabled_str)
            || get("trace").is_some_and(is_enabled_str);
        kbm::set_trace(tr);
        viper::log!("kbm            reloaded config in place (enabled={})", !disabled);
    });

    // Cleanly disable K&M input injection if hot-unloaded mid-session.
    m.on_unload(|_| {
        kbm::set_runtime_enabled(false);
        Ok(())
    });
}
