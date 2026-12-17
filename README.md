<div align="center">

<img src="media/portwatch/banner.jpg" alt="VIper Framework — Open-source GTA VI (GTA 6) PC mod loader, ASI runtime, F4 trainer and no_std Rust SDK" width="100%" />

# VIper Framework: GTA VI (GTA 6) Mod Loader, ASI Runtime & Rust SDK

[![Latest Release](https://img.shields.io/github/v/release/viper-community/viper?style=flat-square&label=Release&color=00a2ed)](https://github.com/viper-community/viper/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/viper-community/viper/total?style=flat-square&color=8a2be2)](https://github.com/viper-community/viper/releases)
[![Mod Marketplace](https://img.shields.io/badge/viper--mods.com-216%2B%20Verified%20Mods-ff3e8a?style=flat-square)](https://viper-mods.com/mods)
[![Mod Manager](https://img.shields.io/badge/GUI-VIper%20Mod%20Manager-22c55e?style=flat-square)](https://github.com/viper-community/viper-mod-manager)
[![Platforms](https://img.shields.io/badge/Windows%20%7C%20Linux-1.0.2.1%20PC%20Runtimes-6366f1?style=flat-square)](#supported-runtimes--runners)
[![License](https://img.shields.io/badge/License-GPL--3.0%2B-10b981?style=flat-square)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-Join-5865F2?style=flat-square&logo=discord&logoColor=white)](https://discord.gg/4hbkVNgXy)
[![Fluxer](https://img.shields.io/badge/Fluxer-Join-00c2a8?style=flat-square)](https://fluxer.gg/UBSYJ8Tg)

<br/>

**English** | [中文](README.zh-CN.md) | [Русский](README.ru.md) | [Español](README.es.md) | [Português](README.pt-BR.md) | [Türkçe](README.tr.md)

<br/>

**[Download (`viper-framework.zip`)](https://github.com/viper-community/viper/releases/latest)** &nbsp;&middot;&nbsp;
**[VIper Mod Manager (216+ Mods)](https://github.com/viper-community/viper-mod-manager)** &nbsp;&middot;&nbsp;
**[Supported Runtimes](#supported-runtimes--runners)** &nbsp;&middot;&nbsp;
**[Create a Mod](#creating-a-mod-no_std-rust)** &nbsp;&middot;&nbsp;
**[AI Agent Skill](.agents/skills/viper-modding/SKILL.md)** &nbsp;&middot;&nbsp;
**[FAQ & Safety](#faq--security)** &nbsp;&middot;&nbsp;
**[Guides](https://viper-mods.com/guides)**

</div>

---

**VIper Framework** is the open-source **GTA VI (GTA 6) mod loader, ASI / proxy runtime (`viper_asi.dll`, `xinput1_4.dll`, `version.dll`, `viper_core.dll`), bundled `F4` trainer, and `#![no_std]` Rust SDK** for offline Xbox Series build **1.0.2.1** (`game_scarlett_master.exe`) running on Windows PC and Linux/SteamOS (Wine/Proton). Your original game files remain **100% untouched**.

- **Zero desktop app / zero WebView2 / zero telemetry:** lightweight in-memory loader + hot-reload host + bundled `viper_trainer.dll` + typed Rust SDK.
- **Want the GUI Mod Manager, 216+ Verified Mod Marketplace, In-Game Overlay (`F10` / `Ctrl+R`), Unified Saves, or Profiles?** Visit **[`viper-community/viper-mod-manager`](https://github.com/viper-community/viper-mod-manager)** or **[viper-mods.com](https://viper-mods.com)**.

---

# Is This The Project You Are Looking For?

| Who you are | Where to go |
|---|---|
| **I am a player who wants to install GTA VI mods in 1 click** | Visit the **[VIper Mod Manager repo](https://github.com/viper-community/viper-mod-manager)** (or download `viper-mod-manager.zip` directly from **[viper-mods.com/download](https://viper-mods.com/download)**) |
| **I am a developer building GTA VI mods — or want a minimal CLI/headless loader** | **This is the repo for you!** |

---

## Standalone Framework Installation (No Mod Manager Required)

Only download official VIper releases from **[GitHub Releases](https://github.com/viper-community/viper/releases)** or **[viper-mods.com/download](https://viper-mods.com/download)**. Every binary downloaded by `install.bat` is verified by **SHA-256** and **Ed25519** signatures.

### Option 1: 1-Click Installer (`viper-framework.zip`)

1. Download **`viper-framework.zip`** from the **[Latest Release](https://github.com/viper-community/viper/releases/latest)** and extract it *(scripts only — zero `.exe` or `.dll` inside the zip)*.
2. Double-click **`install.bat`** *(no admin rights needed)*.
   - Downloads and SHA-256 verifies `viper_core.dll`, `viper_asi.dll`, `xinput1_4.dll`, `version.dll`, `viper_hotload.dll`, and `viper_trainer.dll` into `%LOCALAPPDATA%\VIper\`.
   - Drops `viper_asi.dll` into every detected runtime's `mods\` folder without touching your game `.exe`.
3. Launch GTA VI normally through your emulator and press **`F4`** or **`M`** (controller: **`View + D-pad down`**) for the bundled VIper Trainer.
4. Add any VIper mod by dropping its `.dll` into `%LOCALAPPDATA%\VIper\mods\`.

### Option 2: Portable / Manual Drag-and-Drop (Power Users & Linux/Proton)

`viper_asi.dll`, `xinput1_4.dll`, and `version.dll` check for a portable install right next to themselves before falling back to `%LOCALAPPDATA%\VIper`:

1. Place `viper_asi.dll` in your runtime's `mods\` folder — **OR** place `xinput1_4.dll` (or `version.dll` if another tool like VISE already owns `xinput1_4.dll`) beside the runtime executable.
2. Place `viper_core.dll` next to it (or inside `viper\core\viper_core.dll`) and drop mod DLLs into `mods\` (or `viper\mods\`).
3. **Linux / SteamOS (Wine / Proton):**
   ```sh
   WINEDLLOVERRIDES="xinput1_4=n,b" ./run.sh
   ```

---

## Supported Runtimes & Runners

VIper's in-memory loader works out of the box across every major GTA VI (GTA 6) PC compatibility runtime on build **1.0.2.1** — and automatically falls back to `version.dll` when another loader already occupies `xinput1_4.dll`:

| Runtime / Runner | Loader Method | Notes |
|---|---|---|
| **Darner** | `mods\viper_asi.dll` | Auto-detected by `install.bat` (NVIDIA) |
| **LARP / LARP-AMD / LarpCity** | `mods\viper_asi.dll` | Runs alongside native LARP mods ([LARP coexistence guide](docs/larp-mods.md)) |
| **Clancy** | `%LOCALAPPDATA%\clancy\mods\viper_asi.dll` | Auto-detected by `install.bat` |
| **ReVIctory / FoxHound** | `mods\viper_asi.dll` | Auto-detected by `install.bat` |
| **VIctory / VIctory-NVIDIA / VIctory-xmem** | `mods\viper_asi.dll` | Auto-detected by `install.bat` |
| **VODKA / VODKA Launcher / Ocean Drive** | `xinput1_4.dll` or `version.dll` | Transparent proxy; automatic `version.dll` fallback if VISE owns `xinput1_4.dll` |
| **Aura / Vesper / DILIH / Ignition / AmericasLauncher** | `xinput1_4.dll` or `version.dll` | Portable drag-and-drop next to the runner executable |
| **Linux / SteamOS (Wine / Proton / PengVIn / xmem)** | `WINEDLLOVERRIDES="xinput1_4=n,b"` | Portable layout with zero WebView2 dependency |

---

## Bundled VIper Trainer Controls

VIper Framework ships with the open-source **`viper_trainer.dll`** (`mods/examples/trainer`) — spawn all 327+ vehicles, weapons, companions & props, god mode, wanted level, cash/wallet, persistent 8-slot garage, teleports, time, weather, and bind **any menu row** to a keyboard or controller hotkey.

| Action | Keyboard | Controller (Xbox / PlayStation) |
|---|---|---|
| Open / close VIper Trainer | **`F4`** or **`M`** | **`View + D-pad down`** |
| Navigate / adjust values | **Arrow keys** or **Numpad `8` `2` `4` `6`** | **D-pad** |
| Select / Back | **`Enter`** (`Num 5`) / **`Backspace`** (`Num 0`) | **`A` / `B`** (`Cross` / `Circle`) |
| Bind highlighted row to a key | **`Insert`** | **Hold `Y`** (`Triangle`) |

---

## Creating a Mod (`#![no_std]` Rust)

> **Using a coding agent (Claude Code, Codex, Cursor, Antigravity, Copilot)?**
> Point it at **[`.agents/skills/viper-modding/SKILL.md`](.agents/skills/viper-modding/SKILL.md)** — it includes the complete typed SDK API, key-binding rules, live hot-reload workflow, custom `.ui.html` settings spec, PE verification checks, and direct marketplace upload instructions.

VIper mods are compact `#![no_std]` Rust `cdylib` DLLs linked with `rust-lld`. They cross-compile on **Windows, macOS, and Linux** — **no MSVC or Windows SDK required**.

Start from the official GitHub template **[`viper-mods/mod-template`](https://github.com/viper-mods/mod-template)** (*"Use this template"*), or add `viper` directly to `Cargo.toml`:

```toml
# Cargo.toml
[dependencies]
viper = { git = "https://github.com/viper-community/viper", tag = "v0.3.12" }
```

```rust
#![no_std]
use viper::{Error, Key, Mod};

viper::register!(|m: &mut Mod| {
    m.action("spawn_banshee", Key::None, |g| {
        let banshee = g.find_vehicle_models("Banshee").into_iter().next().ok_or(Error::NotFound)?;
        let me = g.player()?;
        let car = g.spawn_vehicle(banshee.model, me.ahead(5.0)?, me.heading()?)?;
        me.enter(&car)
    });
});
```

```sh
rustup target add x86_64-pc-windows-msvc
cargo build --release
python3 scripts/pe-check.py --strict target/x86_64-pc-windows-msvc/release/<your_mod>.dll
```

- **1-Second Live Hot Reload:** Drop rebuilt DLLs into `hotreload/` while GTA VI is running ([Hot Reload guide](docs/hot-reload.md)).
- **Publish to 216+ Mod Marketplace:** Upload via **[viper-mods.com/upload](https://viper-mods.com/upload)** (GitHub CI auto-publishing) or `POST https://viper-mods.com/suggestions`.
- **Get Discovered on GitHub:** Tag your mod repository with `viper-mods` so it appears on **[github.com/topics/viper-mods](https://github.com/topics/viper-mods)**.

Full developer guides: **[Writing a Mod](docs/writing-a-mod.md)** · **[Hot Reload](docs/hot-reload.md)** · **[Architecture](docs/architecture.md)** · **[Interfaces](docs/interfaces.md)** · **[LARP Coexistence](docs/larp-mods.md)** · **[Mod Repos](docs/mod-repos.md)** · **[Pitfalls](docs/pitfalls.md)**

---

## Repository Layout

| Path | Description |
|---|---|
| `crates/viper` | `#![no_std]` Rust Mod SDK (`register!`, `Mod`, `Game`, `Player`, `Vehicle`, `Weapon`, Scaleform menus, audio, textures, native meshes) |
| `crates/viper-rt` | `#![no_std]` in-game runtime (IAT OS layer, logging, TOML config, hotkeys, engine calls, `VIPRBUS1` inter-mod bus) |
| `crates/viper-layout` | Build `1.0.2.1` addresses, byte signatures, struct offsets, and `VIPRLNK1` link-block ABI |
| `crates/viper-loader` | Pure host-tested mapped-game verifier, hook codegen, and link-block builder |
| `crates/viper-npc-index` | Shared NPC clothing index for outfit & appearance mods |
| `loader/asi` | `viper_asi.dll` — minimal runtime `mods\` stub with portable + `%LOCALAPPDATA%\VIper` discovery |
| `loader/proxy` | `xinput1_4.dll` — transparent XInput proxy for runtimes without a `mods\` folder |
| `loader/version` | `version.dll` — fallback proxy when `xinput1_4.dll` is already owned by another tool (e.g. VISE) |
| `loader/core` | `viper_core.dll` — in-memory game finder, dynamic mod host, hot-reload, VISE coexistence, and optional `\\.\pipe\VIperCore-<pid>` IPC |
| `mods/hotload` | Live hot-reload host (`viper_hotload.dll`) |
| `mods/examples/` | Default `viper_trainer`, `viper_kbm`, and 20+ reference SDK mods |
| `packaging/framework/` | Standalone AV-safe `install.bat` / `uninstall.bat` installer templates |

---

## Building from Source

```sh
cargo test --workspace   # runs layout, loader, runtime, and SDK tests
./build.sh               # cross-builds loader DLLs and example mods into dist/
```

Every game address VIper uses is verified against the mapped executable by short byte signatures; a mismatch refuses to hook rather than guessing.

---

## FAQ & Security

- **Does VIper modify my GTA VI game files?** No. VIper loads in memory via `viper_asi.dll`, `xinput1_4.dll`, or `version.dll`, keeping original game files 100% untouched.
- **Why does Windows Defender or SmartScreen warn on a mod loader?** Unsigned DLL loaders hook game memory at runtime, which triggers heuristic flags. All official VIper releases are open source, reproducible, verified via SHA-256 / Ed25519, and every marketplace mod is checked against strict x64 PE invariants (`ep=0`, `imports=0` by default, `tls=False`). Read the **[GTA 6 Modding Safety Guide](https://viper-mods.com/gta-6-modding-safety)**.
- **Can VIper run alongside VISE or LARP mods?** Yes. `viper_core.dll` includes built-in VISE coexistence and automatically falls back to `version.dll` when `xinput1_4.dll` is already owned by another loader.
- **Does VIper work on PS5 or Xbox Series consoles?** No — GTA VI mods and trainers work only on PC builds in offline story mode.

---

## VIper Ecosystem & GTA VI Modding Guides

- **[VIper Mod Manager](https://github.com/viper-community/viper-mod-manager)** — Desktop mod manager, `F10` / `Ctrl+R` in-game overlay, 216+ Mod Marketplace & unified saves
- **[VIper Mod Marketplace (216+ Free GTA 6 PC Mods)](https://viper-mods.com/mods)** — Browse trainers, mod menus, VR, co-op, model replacement, vehicles & police roleplay
- **[VIper Mod Template](https://github.com/viper-mods/mod-template)** & **[`github.com/viper-mods`](https://github.com/viper-mods)** — Official starter template and 55+ open-source mod repos
- **Guides:** [Install Guide](https://viper-mods.com/gta-6-mods-install-guide) · [GTA 6 Trainer](https://viper-mods.com/gta-6-trainer) · [GTA 6 Mod Menu](https://viper-mods.com/gta-6-mod-menu) · [GTA 6 VR Mod](https://viper-mods.com/gta-6-vr-mod) · [GTA 6 Co-op & Multiplayer](https://viper-mods.com/gta-6-coop-multiplayer) · [Modding Tools](https://viper-mods.com/gta-6-modding-tools) · [PC Modding Status](https://viper-mods.com/gta-6-pc-modding-status)
- **Community:** [GitHub Discussions](https://github.com/viper-community/viper/discussions) · [Discord](https://discord.gg/4hbkVNgXy) · [Fluxer](https://fluxer.gg/UBSYJ8Tg)

---

**Legal Notice:** VIper is built strictly for offline, single-player use and contains no game code, data, executables, or keys. Use only game files you legally own and dumped yourself. Not affiliated with Rockstar Games or Take-Two Interactive. Licensed under **[GPL-3.0-or-later](LICENSE)**.
