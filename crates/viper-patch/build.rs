// Embeds the example trainer mod when it has been built (build.sh does that first), so
// `viper-patch <exe> -o <out>` works without `--mod`. Point VIPER_DEFAULT_MOD at another DLL to
// embed that instead, and VIPER_DEFAULT_CONFIG at the viper.toml to embed with it. Also embeds the
// hot-reload host (mods/hotload) when it has been built.
use std::path::PathBuf;

fn read_package_version(cargo_toml: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(cargo_toml).ok()?;
    let mut in_package = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if in_package {
            if let Some(rest) = trimmed.strip_prefix("version") {
                let rest = rest.trim_start();
                if let Some(rest) = rest.strip_prefix('=') {
                    let v = rest.trim().trim_matches('"').trim_matches('\'');
                    if !v.is_empty() {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    None
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let path = std::env::var("VIPER_DEFAULT_MOD")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/examples/trainer/target/x86_64-pc-windows-msvc/release/viper_trainer.dll"));
    let trainer_toml = manifest.join("../../mods/examples/trainer/Cargo.toml");
    println!("cargo::rerun-if-env-changed=VIPER_DEFAULT_MOD");
    println!("cargo::rerun-if-env-changed=VIPER_DEFAULT_MOD_VERSION");
    println!("cargo::rerun-if-changed={}", path.display());
    println!("cargo::rerun-if-changed={}", trainer_toml.display());
    println!("cargo::rustc-check-cfg=cfg(viper_default_mod)");
    if path.exists() {
        println!("cargo::rustc-cfg=viper_default_mod");
        println!("cargo::rustc-env=VIPER_DEFAULT_MOD_PATH={}", path.canonicalize().unwrap().display());
        let ver = std::env::var("VIPER_DEFAULT_MOD_VERSION")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| read_package_version(&trainer_toml))
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        println!("cargo::rustc-env=VIPER_DEFAULT_MOD_VERSION={ver}");
    }
    // The hot-reload host, linked when the game folder has a `hotreload` folder (build.sh builds it
    // first). VIPER_HOT_LOADER points at another build.
    let hot = std::env::var("VIPER_HOT_LOADER")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/hotload/target/x86_64-pc-windows-msvc/release/viper_hotload.dll"));
    println!("cargo::rerun-if-env-changed=VIPER_HOT_LOADER");
    println!("cargo::rerun-if-changed={}", hot.display());
    println!("cargo::rustc-check-cfg=cfg(viper_hot_loader)");
    if hot.exists() {
        println!("cargo::rustc-cfg=viper_hot_loader");
        println!("cargo::rustc-env=VIPER_HOT_LOADER_PATH={}", hot.canonicalize().unwrap().display());
    }
    // The runtime loader (loader/asi and loader/core, which build.sh builds first): a launcher in
    // loader mode "asi" installs them instead of patching the game. VIPER_ASI_STUB and
    // VIPER_ASI_CORE point at other builds.
    for (env, file, cfg) in [
        ("VIPER_ASI_STUB", "../../loader/asi/target/x86_64-pc-windows-msvc/release/viper_asi.dll", "viper_asi_stub"),
        ("VIPER_ASI_CORE", "../../loader/core/target/x86_64-pc-windows-msvc/release/viper_core.dll", "viper_asi_core"),
        ("VIPER_ASI_PROXY", "../../loader/proxy/target/x86_64-pc-windows-msvc/release/xinput1_4.dll", "viper_asi_proxy"),
        ("VIPER_ASI_VERSION_PROXY", "../../loader/version/target/x86_64-pc-windows-msvc/release/version.dll", "viper_asi_version_proxy"),
    ] {
        let p = std::env::var(env).map(PathBuf::from).unwrap_or_else(|_| manifest.join(file));
        println!("cargo::rerun-if-env-changed={env}");
        println!("cargo::rerun-if-changed={}", p.display());
        println!("cargo::rustc-check-cfg=cfg({cfg})");
        if p.exists() {
            println!("cargo::rustc-cfg={cfg}");
            println!("cargo::rustc-env={env}_PATH={}", p.canonicalize().unwrap().display());
        }
    }
    // The settings embedded with the default mod (its hotkeys etc.), so nobody has to set them up.
    let config = std::env::var("VIPER_DEFAULT_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/examples/trainer/viper.toml"));
    println!("cargo::rerun-if-env-changed=VIPER_DEFAULT_CONFIG");
    println!("cargo::rerun-if-changed={}", config.display());
    println!("cargo::rustc-check-cfg=cfg(viper_default_config)");
    if config.exists() {
        println!("cargo::rustc-cfg=viper_default_config");
        println!("cargo::rustc-env=VIPER_DEFAULT_CONFIG_PATH={}", config.canonicalize().unwrap().display());
    }
    // Optional custom settings UI for the default trainer mod.
    let trainer_ui = manifest.join("../../mods/examples/trainer/viper_trainer.ui.html");
    println!("cargo::rerun-if-changed={}", trainer_ui.display());
    println!("cargo::rustc-check-cfg=cfg(viper_default_trainer_ui)");
    if trainer_ui.exists() {
        println!("cargo::rustc-cfg=viper_default_trainer_ui");
        println!("cargo::rustc-env=VIPER_DEFAULT_TRAINER_UI_PATH={}", trainer_ui.canonicalize().unwrap().display());
    }
    // Built-in semantic K&M mod + settings UI (so native victory.exe gets K&M out of the box).
    let kbm = std::env::var("VIPER_KBM_MOD")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../mods/examples/kbm/target/x86_64-pc-windows-msvc/release/viper_kbm.dll"));
    let kbm_toml = manifest.join("../../mods/examples/kbm/Cargo.toml");
    println!("cargo::rerun-if-env-changed=VIPER_KBM_MOD");
    println!("cargo::rerun-if-env-changed=VIPER_DEFAULT_KBM_VERSION");
    println!("cargo::rerun-if-changed={}", kbm.display());
    println!("cargo::rerun-if-changed={}", kbm_toml.display());
    println!("cargo::rustc-check-cfg=cfg(viper_default_kbm)");
    if kbm.exists() {
        println!("cargo::rustc-cfg=viper_default_kbm");
        println!("cargo::rustc-env=VIPER_DEFAULT_KBM_PATH={}", kbm.canonicalize().unwrap().display());
        let ver = std::env::var("VIPER_DEFAULT_KBM_VERSION")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| read_package_version(&kbm_toml))
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        println!("cargo::rustc-env=VIPER_DEFAULT_KBM_VERSION={ver}");
    }
    let kbm_ui = manifest.join("../../mods/examples/kbm/viper_kbm.ui.html");
    println!("cargo::rerun-if-changed={}", kbm_ui.display());
    println!("cargo::rustc-check-cfg=cfg(viper_default_kbm_ui)");
    if kbm_ui.exists() {
        println!("cargo::rustc-cfg=viper_default_kbm_ui");
        println!("cargo::rustc-env=VIPER_DEFAULT_KBM_UI_PATH={}", kbm_ui.canonicalize().unwrap().display());
    }
}
