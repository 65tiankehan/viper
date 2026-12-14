//! Real-Windows failure-mode integration tests for `viper_patch::vise`.
//! Run natively on a Windows test machine (e.g. Ohad) with `VISE_REAL_BUNDLE=E:\vise-test\downloads\VISE-0.5.0.zip`.

use std::io::{Cursor, Write};
use std::path::PathBuf;
use viper_patch::signed::sha256_hex;
use viper_patch::vise::{
    self, detect_external_vise, install_bundle_bytes, install_store_mod, is_vise_proxy,
    remove_mod, root_dir, set_bundled_plugin_enabled, set_mod_enabled, should_boot_builtin,
    sync_external, InstallMode, BOOT_MARKER_FILE, PROXY_DLL, PROXY_OFF,
};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("viper-vise-fm-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn real_bundle_bytes() -> Option<Vec<u8>> {
    let p = std::env::var("VISE_REAL_BUNDLE").ok()?;
    Some(std::fs::read(p).expect("failed to read VISE_REAL_BUNDLE"))
}

fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cur = Cursor::new(Vec::new());
    {
        let mut z = ZipWriter::new(&mut cur);
        let opts = SimpleFileOptions::default();
        for (name, data) in entries {
            z.start_file(*name, opts).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }
    cur.into_inner()
}

#[test]
fn fm_1_live_github_release_discovery() {
    let rel = vise::fetch_latest_release().expect("live GitHub VISE release fetch failed");
    assert!(!rel.version.is_empty(), "empty version");
    assert!(rel.zip_url.starts_with("https://"), "bad url: {}", rel.zip_url);
    eprintln!("LIVE RELEASE OK: v{} ({})", rel.version, rel.zip_name);
}

#[test]
fn fm_2_real_vise_050_bundle_install_and_tamper_rejection() {
    let Some(bundle) = real_bundle_bytes() else {
        eprintln!("SKIPPED (set VISE_REAL_BUNDLE)");
        return;
    };
    let root = tmp_dir("real050");
    let home = root.join("viper_home");
    let vr = root_dir(&home);

    // 1. Clean fresh install from real VISE v0.5.0 ZIP.
    let m = install_bundle_bytes(&vr, &bundle, InstallMode::BuiltIn)
        .expect("real VISE 0.5.0 BuiltIn install failed");
    assert_eq!(m.schema, "vise.bundle_manifest.v1");
    assert!(vr.join("vise_core.dll").is_file());
    assert!(vr.join("profiles/1.0.2.1.json").is_file());
    assert!(vr.join("profiles/natives.1.0.2.1.json").is_file());
    assert!(vr.join("plugins/vise-luau.asi").is_file());
    assert!(vr.join("plugins/vise-vfs.asi").is_file());
    assert!(vr.join("plugins/.disabled/vise-menu.asi").is_file());
    assert!(vr.join("plugins/.disabled/vise-mnk.asi").is_file());
    assert!(vr.join("plugins/.disabled/hello.asi").is_file());
    assert!(vr.join("plugins/.disabled/vise-console.asi").is_file());
    assert!(vr.join("ViceHook.dll").is_file());
    assert!(vr.join("scripts/lib/ui_kit.luau").is_file());
    assert!(!vr.join("xinput1_4.dll").exists(), "BuiltIn must never drop xinput1_4.dll");
    assert!(!should_boot_builtin(&home), "Standby when zero user mods");

    // 2. Failure mode: tampered file inside real bundle ZIP (flip 1 byte of vise_core.dll).
    let mut tampered = Cursor::new(Vec::new());
    {
        let mut src = zip::ZipArchive::new(Cursor::new(&bundle)).unwrap();
        let mut dst = ZipWriter::new(&mut tampered);
        let opts = SimpleFileOptions::default();
        for i in 0..src.len() {
            let mut e = src.by_index(i).unwrap();
            if e.is_dir() {
                continue;
            }
            let mut data = Vec::new();
            std::io::Read::read_to_end(&mut e, &mut data).unwrap();
            if e.name().ends_with("vise_core.dll") {
                data[0] ^= 0xFF;
            }
            dst.start_file(e.name(), opts).unwrap();
            dst.write_all(&data).unwrap();
        }
        dst.finish().unwrap();
    }
    let err = install_bundle_bytes(&vr, &tampered.into_inner(), InstallMode::BuiltIn)
        .expect_err("tampered bundle MUST fail SHA-256 verification");
    assert!(err.contains("integrity failure"), "unexpected error: {err}");
    // Existing vise_core.dll must remain untouched (still valid MZ).
    assert!(std::fs::read(vr.join("vise_core.dll")).unwrap().starts_with(b"MZ"));

    // 3. Failure mode: user edits vise.ini + enables vise-menu.asi + drops custom mod -> upgrade preserves all.
    let custom_ini = "[vise]\nenable_overlay = false\ntick_hz = 120\n";
    std::fs::write(vr.join("vise.ini"), custom_ini).unwrap();
    set_bundled_plugin_enabled(&home, "vise-menu.asi", true).unwrap();
    std::fs::write(vr.join("scripts/my_custom.luau"), b"print('keep me')\n").unwrap();
    install_bundle_bytes(&vr, &bundle, InstallMode::BuiltIn).unwrap();
    assert_eq!(std::fs::read_to_string(vr.join("vise.ini")).unwrap(), custom_ini);
    assert!(vr.join("plugins/vise-menu.asi").is_file());
    assert!(vr.join("scripts/my_custom.luau").is_file());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fm_3_malicious_and_corrupt_vise_mods_rejected() {
    let root = tmp_dir("malicious");
    let home = root.join("viper_home");

    // 1. Path traversal in ZIP
    let traversal = make_zip(&[("../escaped.dll", b"MZevil")]);
    let e = install_store_mod(&home, "bad-trav", "1.0.0", "bad.zip", &traversal, &[])
        .expect_err("path traversal ZIP must be rejected");
    assert!(e.contains("unsafe"), "unexpected error: {e}");
    assert!(!root_dir(&home).join("escaped.dll").exists());

    // 2. Attempt to overwrite VISE core/proxy/ini inside mod ZIP
    for forbidden in ["vise_core.dll", "xinput1_4.dll", "vise.ini", "profiles/1.0.2.1.json"] {
        let z = make_zip(&[(forbidden, b"evil"), ("scripts/a.luau", b"print(1)\n")]);
        let e = install_store_mod(&home, "bad-core", "1.0.0", "bad.zip", &z, &[])
            .expect_err(&format!("overwrite of {forbidden} must be rejected"));
        assert!(e.contains("cannot overwrite VISE runtime file"), "unexpected: {e}");
    }

    // 3. Invalid .asi (non-PE / x86-32 PE), NUL byte in .luau, invalid UTF-8 in .luau, empty file
    assert!(install_store_mod(&home, "bad-asi", "1.0.0", "bad.asi", b"not a pe", &[]).is_err());
    assert!(install_store_mod(&home, "bad-luau-nul", "1.0.0", "bad.luau", b"abc\0def", &[]).is_err());
    assert!(install_store_mod(&home, "bad-luau-utf8", "1.0.0", "bad.luau", &[0xFF, 0xFE], &[]).is_err());
    assert!(install_store_mod(&home, "bad-empty", "1.0.0", "bad.luau", b"", &[]).is_err());

    // 4. Two different store mods claiming the same file -> second refused, first intact!
    install_store_mod(&home, "mod-a", "1.0.0", "shared.luau", b"print('A')\n", &[]).unwrap();
    let clash = install_store_mod(&home, "mod-b", "1.0.0", "shared.luau", b"print('B')\n", &[])
        .expect_err("file ownership clash must be rejected");
    assert!(clash.contains("already installed by VISE mod"), "unexpected: {clash}");
    assert_eq!(
        std::fs::read_to_string(root_dir(&home).join("scripts/shared.luau")).unwrap(),
        "print('A')\n"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fm_4_vodka_hybrid_coexistence_manifest_toggles_and_foreign_proxy() {
    let Some(bundle) = real_bundle_bytes() else {
        eprintln!("SKIPPED (set VISE_REAL_BUNDLE)");
        return;
    };
    let root = tmp_dir("vodka_fm");
    let home = root.join("viper_home");
    let vodka = root.join("vodka");
    let foreign = root.join("foreign_rt");
    std::fs::create_dir_all(&vodka).unwrap();
    std::fs::create_dir_all(&foreign).unwrap();

    // Extract real xinput1_4.dll and vise_core.dll from bundle to simulate a real VODKA VISE install.
    let mut real_proxy = Vec::new();
    let mut real_core = Vec::new();
    {
        let mut z = zip::ZipArchive::new(Cursor::new(&bundle)).unwrap();
        for i in 0..z.len() {
            let mut e = z.by_index(i).unwrap();
            if e.name().ends_with("/xinput1_4.dll") {
                std::io::Read::read_to_end(&mut e, &mut real_proxy).unwrap();
            } else if e.name().ends_with("/vise_core.dll") {
                std::io::Read::read_to_end(&mut e, &mut real_core).unwrap();
            }
        }
    }
    assert!(is_vise_proxy(&real_proxy), "real VISE 0.5.0 xinput1_4.dll MUST pass is_vise_proxy!");

    // Case A: Foreign non-VISE xinput1_4.dll beside a runtime MUST NOT be misidentified or overwritten.
    let foreign_bytes = b"MZ foreign controller fix DLL (not VISE)";
    std::fs::write(foreign.join(PROXY_DLL), foreign_bytes).unwrap();
    std::fs::write(foreign.join("vise_core.dll"), &real_core).unwrap();
    let exts_foreign = detect_external_vise(&home, &[("Foreign".into(), foreign.clone())]);
    assert!(exts_foreign.is_empty(), "foreign xinput1_4.dll must NOT be detected as VISE!");
    install_bundle_bytes(&foreign, &bundle, InstallMode::External).unwrap();
    assert_eq!(
        std::fs::read(foreign.join(PROXY_DLL)).unwrap(),
        foreign_bytes,
        "foreign xinput1_4.dll must NEVER be overwritten!"
    );

    // Case B: Active VODKA VISE with custom vise.ini subdirs + manage-manifest + user's own script.
    std::fs::write(vodka.join(PROXY_DLL), &real_proxy).unwrap();
    std::fs::write(vodka.join("vise_core.dll"), &real_core).unwrap();
    std::fs::write(vodka.join("vise.ini"), "[vise]\nplugins_dir = custom_plugins\nscripts_dir = custom_scripts\n").unwrap();
    std::fs::write(
        vodka.join(".vise-manage-manifest.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema": "vise.manage-manifest.v1",
            "files": [{"path": "xinput1_4.dll", "sha256": "0".repeat(64)}]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::create_dir_all(vodka.join("custom_scripts")).unwrap();
    std::fs::write(vodka.join("custom_scripts/vodka_user.luau"), b"print('user')\n").unwrap();

    let exts = detect_external_vise(&home, &[("VODKA".into(), vodka.clone())]);
    assert_eq!(exts.len(), 1);
    assert!(exts[0].active);
    assert_eq!(exts[0].scripts_dir, vodka.join("custom_scripts"));

    // Upgrade external VODKA VISE -> updates .vise-manage-manifest.json hash to match real proxy!
    install_bundle_bytes(&vodka, &bundle, InstallMode::External).unwrap();
    let mdoc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(vodka.join(".vise-manage-manifest.json")).unwrap()).unwrap();
    assert_eq!(
        mdoc["files"][0]["sha256"].as_str(),
        Some(sha256_hex(&real_proxy).as_str()),
        "VODKA manage-manifest SHA-256 must stay in sync after upgrade"
    );

    // Install built-in VISE + a VISE mod via VIper -> mirrors into VODKA's custom_scripts!
    install_bundle_bytes(&root_dir(&home), &bundle, InstallMode::BuiltIn).unwrap();
    install_store_mod(&home, "viper-luau", "1.0.0", "viper_test.luau", b"print('from viper')\n", &exts).unwrap();
    assert!(vodka.join("custom_scripts/viper_test.luau").is_file());
    assert!(vodka.join("custom_scripts/vodka_user.luau").is_file());

    // Case C: User disables viper_test.luau inside VODKA's UI (moves to custom_scripts/.disabled/).
    // Subsequent VIper sync must RESPECT that VODKA toggle instead of copying it back active!
    std::fs::create_dir_all(vodka.join("custom_scripts/.disabled")).unwrap();
    std::fs::rename(
        vodka.join("custom_scripts/viper_test.luau"),
        vodka.join("custom_scripts/.disabled/viper_test.luau"),
    )
    .unwrap();
    sync_external(&home, &exts[0]).unwrap();
    assert!(!vodka.join("custom_scripts/viper_test.luau").exists(), "must respect VODKA .disabled toggle");
    assert!(vodka.join("custom_scripts/.disabled/viper_test.luau").is_file());

    // Uninstalling from VIper removes even the VODKA-disabled synced copy, never touching vodka_user.luau.
    remove_mod(&home, "viper-luau", &exts).unwrap();
    assert!(!vodka.join("custom_scripts/.disabled/viper_test.luau").exists());
    assert!(vodka.join("custom_scripts/vodka_user.luau").is_file());

    // Case D: User disables VISE in VODKA (`xinput1_4.dll` -> `xinput1_4.dll.off`).
    // externalDetected becomes false, AND upgrading VODKA updates `xinput1_4.dll.off` in-place without re-enabling!
    std::fs::rename(vodka.join(PROXY_DLL), vodka.join(PROXY_OFF)).unwrap();
    let exts_off = detect_external_vise(&home, &[("VODKA".into(), vodka.clone())]);
    assert_eq!(exts_off.len(), 1);
    assert!(!exts_off[0].active, "xinput1_4.dll.off must not report active");
    let st = vise::status(&home, &exts_off, None, false);
    assert!(!st.external_detected);
    install_bundle_bytes(&vodka, &bundle, InstallMode::External).unwrap();
    assert!(!vodka.join(PROXY_DLL).exists(), "upgrade must NEVER re-enable xinput1_4.dll.off!");
    assert!(vodka.join(PROXY_OFF).is_file());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fm_5_boot_marker_lifecycle() {
    let root = tmp_dir("bootmarker");
    let home = root.join("viper_home");
    let vr = root_dir(&home);
    std::fs::create_dir_all(vr.join("plugins")).unwrap();
    std::fs::create_dir_all(vr.join("scripts")).unwrap();
    std::fs::write(vr.join("vise_core.dll"), b"MZ").unwrap();

    // No user mods -> no boot marker.
    assert!(!vise::refresh_boot_marker(&home));
    assert!(!vr.join(BOOT_MARKER_FILE).exists());

    // Enable always_load -> boot marker created.
    let mut s = vise::Settings::load(&home);
    s.always_load = true;
    s.save(&home).unwrap();
    assert!(vr.join(BOOT_MARKER_FILE).exists());

    // Disable always_load -> boot marker removed.
    s.always_load = false;
    s.save(&home).unwrap();
    assert!(!vr.join(BOOT_MARKER_FILE).exists());

    // Install + disable + re-enable mod -> boot marker follows!
    install_store_mod(&home, "m1", "1.0.0", "m1.luau", b"print(1)\n", &[]).unwrap();
    assert!(vr.join(BOOT_MARKER_FILE).exists());
    set_mod_enabled(&home, "m1", false, &[]).unwrap();
    assert!(!vr.join(BOOT_MARKER_FILE).exists());
    set_mod_enabled(&home, "m1", true, &[]).unwrap();
    assert!(vr.join(BOOT_MARKER_FILE).exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fm_6_locked_dll_upgrade_does_not_advance_version_or_corrupt() {
    let Some(bundle) = real_bundle_bytes() else {
        eprintln!("SKIPPED (set VISE_REAL_BUNDLE)");
        return;
    };
    let root = tmp_dir("locked_dll");
    let home = root.join("viper_home");
    let vr = root_dir(&home);
    let m0 = install_bundle_bytes(&vr, &bundle, InstallMode::BuiltIn).unwrap();
    let orig_ver = m0.version.clone();
    let orig_core = std::fs::read(vr.join("vise_core.dll")).unwrap();

    // Build a valid fake v9.9.9 bundle with updated vise_core.dll & vise-bundle.json.
    let new_core = b"MZfake_v999_core";
    let new_manifest = serde_json::json!({
        "schema": "vise.bundle_manifest.v1",
        "version": "9.9.9",
        "platform": "windows-x64",
        "target_build": "1.0.2.1",
        "abi": "1",
        "entry_proxy": "xinput1_4.dll",
        "core_library": "vise_core.dll",
        "compat_libraries": [],
        "bundled_plugins": [],
        "preserved_user_files": ["vise.ini"]
    })
    .to_string();
    let sums = format!(
        "{}  vise_core.dll\n{}  vise-bundle.json\n",
        sha256_hex(new_core),
        sha256_hex(new_manifest.as_bytes()),
    );
    let v999_zip = make_zip(&[
        ("VISE-Runner-Bundle-9.9.9-windows-x64/vise_core.dll", new_core),
        ("VISE-Runner-Bundle-9.9.9-windows-x64/vise-bundle.json", new_manifest.as_bytes()),
        ("VISE-Runner-Bundle-9.9.9-windows-x64/SHA256SUMS.txt", sums.as_bytes()),
    ]);

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Hold an exclusive handle (share_mode = 0) on vise_core.dll as Windows does when a DLL is mapped.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(vr.join("vise_core.dll"))
            .expect("open lock on vise_core.dll");

        let err = install_bundle_bytes(&vr, &v999_zip, InstallMode::BuiltIn)
            .expect_err("upgrade while vise_core.dll is locked MUST fail");
        eprintln!("LOCKED UPGRADE ERROR (expected): {err}");
        // CRITICAL: vise-bundle.json must NOT have advanced to 9.9.9!
        assert_eq!(
            vise::installed_version(&home).as_deref(),
            Some(orig_ver.as_str()),
            "failed locked upgrade must NOT advance installed_version"
        );
        drop(lock);
        assert_eq!(
            std::fs::read(vr.join("vise_core.dll")).unwrap(),
            orig_core,
            "original vise_core.dll must remain intact after failed locked upgrade"
        );

        // Also test toggling a locked bundled plugin (.asi) while the game holds it open.
        let plug_lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(vr.join("plugins/vise-luau.asi"))
            .expect("open lock on vise-luau.asi");
        let perr = set_bundled_plugin_enabled(&home, "vise-luau.asi", false)
            .expect_err("disabling a locked .asi MUST fail cleanly");
        assert!(
            perr.contains("close the game"),
            "expected friendly close-the-game message, got: {perr}"
        );
        drop(plug_lock);
        assert!(vr.join("plugins/vise-luau.asi").is_file());
    }
    #[cfg(not(windows))]
    {
        let _ = (&orig_ver, &orig_core, &v999_zip);
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fm_7_corrupt_state_and_malicious_ini_resilience() {
    let root = tmp_dir("corrupt_state");
    let home = root.join("viper_home");
    let vr = root_dir(&home);
    std::fs::create_dir_all(&vr).unwrap();

    // Corrupt all VIper VISE metadata files with garbage / truncated TOML / invalid UTF-8.
    std::fs::write(vr.join(vise::SETTINGS_FILE), b"\xFF\xFE[[[not toml").unwrap();
    std::fs::write(vr.join(vise::STORE_STATE_FILE), b"installed = 12345\n[broken").unwrap();
    std::fs::write(vr.join("vise-bundle.json"), b"{truncated json").unwrap();

    // Every read/status/scan helper must gracefully recover to defaults with zero panics.
    assert_eq!(vise::Settings::load(&home), vise::Settings::default());
    assert!(vise::StoreState::load(&home).installed.is_empty());
    assert_eq!(vise::installed_version(&home), None);
    assert!(vise::scan_mods(&home).is_empty());

    // Malicious external vise.ini with path traversal + corrupt .viper-synced-vise.toml.
    let ext_dir = root.join("ext_vodka");
    std::fs::create_dir_all(&ext_dir).unwrap();
    let mut fake_proxy = b"MZ\0\0vise_core_bootstrap\0".to_vec();
    for u in "VISE_XINPUT_NO_BOOTSTRAP\0".encode_utf16() {
        fake_proxy.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(ext_dir.join(PROXY_DLL), &fake_proxy).unwrap();
    std::fs::write(ext_dir.join("vise_core.dll"), b"MZ").unwrap();
    std::fs::write(
        ext_dir.join("vise.ini"),
        "[vise]\nplugins_dir = ../../Windows/System32\nscripts_dir = C:\\Evil\\Path\n",
    )
    .unwrap();
    std::fs::write(ext_dir.join(vise::SYNC_MANIFEST_FILE), b"not valid toml {{{{").unwrap();

    let exts = detect_external_vise(&home, &[("EvilIni".into(), ext_dir.clone())]);
    assert_eq!(exts.len(), 1);
    assert_eq!(exts[0].plugins_dir, ext_dir.join("plugins"), "traversal plugins_dir must fall back");
    assert_eq!(exts[0].scripts_dir, ext_dir.join("scripts"), "absolute scripts_dir must fall back");
    sync_external(&home, &exts[0]).expect("sync_external must recover from corrupt sync manifest");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fm_8_mod_zip_cannot_overwrite_bundled_or_compat_files() {
    let root = tmp_dir("reserved_zip");
    let home = root.join("viper_home");

    for forbidden in [
        "ViceHook.dll",
        "plugins/vise-luau.asi",
        "plugins/vise-vfs.asi",
        "plugins/vise-menu.asi",
        "plugins/.disabled/vise-menu.asi",
        "scripts/.disabled/sneaky.luau",
        ".viper-boot",
        "vise-settings.toml",
        ".viper-vise-store.toml",
        ".viper-synced-vise.toml",
    ] {
        let z = make_zip(&[(forbidden, b"MZevil"), ("scripts/legit.luau", b"print(1)\n")]);
        let err = install_store_mod(&home, "bad-reserved", "1.0.0", "bad.zip", &z, &[])
            .expect_err(&format!("ZIP overwriting {forbidden} must be rejected"));
        assert!(err.contains("cannot overwrite VISE runtime file"), "for {forbidden}: {err}");
    }

    let _ = std::fs::remove_dir_all(&root);
}
