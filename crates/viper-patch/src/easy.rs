//! What this launcher carries built in: the trainer and the K&M mod (seeded into the mods folder),
//! the hot-reload host, their settings and settings pages.

use viper_rt::config::Config;

/// The mod built into this launcher (the example trainer, when it was built first).
#[cfg(viper_default_mod)]
pub fn default_mod() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_DEFAULT_MOD_PATH")))
}
#[cfg(not(viper_default_mod))]
pub fn default_mod() -> Option<&'static [u8]> {
    None
}

/// Version of the built-in trainer mod (`viper_trainer.dll`), when built first.
#[cfg(viper_default_mod)]
pub fn default_mod_version() -> Option<&'static str> {
    Some(env!("VIPER_DEFAULT_MOD_VERSION"))
}
#[cfg(not(viper_default_mod))]
pub fn default_mod_version() -> Option<&'static str> {
    None
}

/// The hot-reload host built into this launcher (`mods/hotload`, when it was built first): put
/// into the mods folder when the VIper folder has a `hotreload` folder.
#[cfg(viper_hot_loader)]
pub fn hot_loader() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_HOT_LOADER_PATH")))
}
#[cfg(not(viper_hot_loader))]
pub fn hot_loader() -> Option<&'static [u8]> {
    None
}

#[cfg(viper_default_config)]
const DEFAULT_CONFIG: Option<&str> = Some(include_str!(env!("VIPER_DEFAULT_CONFIG_PATH")));
#[cfg(not(viper_default_config))]
const DEFAULT_CONFIG: Option<&str> = None;

/// Custom launcher settings UI for the built-in trainer mod.
#[cfg(viper_default_trainer_ui)]
pub fn default_trainer_ui() -> Option<&'static str> {
    Some(include_str!(env!("VIPER_DEFAULT_TRAINER_UI_PATH")))
}
#[cfg(not(viper_default_trainer_ui))]
pub fn default_trainer_ui() -> Option<&'static str> {
    None
}

/// The built-in semantic Keyboard & Mouse mod (`viper_kbm.dll`), when built first.
#[cfg(viper_default_kbm)]
pub fn default_kbm_mod() -> Option<&'static [u8]> {
    Some(include_bytes!(env!("VIPER_DEFAULT_KBM_PATH")))
}
#[cfg(not(viper_default_kbm))]
pub fn default_kbm_mod() -> Option<&'static [u8]> {
    None
}

/// Version of the built-in K&M mod (`viper_kbm.dll`), when built first.
#[cfg(viper_default_kbm)]
pub fn default_kbm_version() -> Option<&'static str> {
    Some(env!("VIPER_DEFAULT_KBM_VERSION"))
}
#[cfg(not(viper_default_kbm))]
pub fn default_kbm_version() -> Option<&'static str> {
    None
}

/// Custom launcher settings UI for the built-in K&M mod (`viper_kbm.ui.html`).
#[cfg(viper_default_kbm_ui)]
pub fn default_kbm_ui() -> Option<&'static str> {
    Some(include_str!(env!("VIPER_DEFAULT_KBM_UI_PATH")))
}
#[cfg(not(viper_default_kbm_ui))]
pub fn default_kbm_ui() -> Option<&'static str> {
    None
}

/// Parses `text` (from `from`, for messages) into `cfg`.
pub fn merge_config(cfg: &mut Config, text: &str, from: &str) -> Result<(), String> {
    let (c, problems) = Config::parse(text);
    if let Some(p0) = problems.first() {
        return Err(format!("{from}: {p0}"));
    }
    cfg.merge(c);
    Ok(())
}

/// The settings that go with the built-in mod (its hotkeys and so on).
pub fn default_config() -> Result<Config, String> {
    let mut c = Config::default();
    if let Some(text) = DEFAULT_CONFIG {
        merge_config(&mut c, text, "built-in settings")?;
    }
    Ok(c)
}
