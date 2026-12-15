# Is This The Project You Are Looking For?

| Who you are | Where to go |
|---|---|
| **I am a player who wants to install VIper mods** | Visit the **[VIper Mod Manager repo](https://github.com/viper-community/viper-mod-manager)** (or download `viper-mod-manager.zip` directly from **[viper-mods.com/download](https://viper-mods.com/download)**) |
| **I am a developer who wants to make VIper mods** | **This is the repo for you!** |

---

# VIper Framework

**The open-source GTA VI mod loader, in-memory runtime & `#![no_std]` Rust SDK** for Xbox Series build **1.0.2.1** running on PC across Darner, LARP, Clancy, ReVIctory, FoxHound, VIctory, VODKA, Ocean Drive, and Linux/SteamOS (Wine/Proton).

- **Zero desktop app / zero WebView2 / zero telemetry:** pure in-memory loader (`viper_asi.dll`, `xinput1_4.dll`, `version.dll`, `viper_core.dll`) + `#![no_std]` Rust SDK.
- **Want the GUI Mod Manager, 60+ Mod Marketplace, In-Game Overlay (`F10`/`Ctrl+R`), Unified Saves, or Profiles?** Visit **[`viper-community/viper-mod-manager`](https://github.com/viper-community/viper-mod-manager)**.

**[Releases (`viper-framework.zip`)](https://github.com/viper-community/viper/releases)** · **[VIper Mod Manager](https://github.com/viper-community/viper-mod-manager)** · **[AI Agent Skill](.agents/skills/viper-modding/SKILL.md)** · **[Write a Mod](docs/writing-a-mod.md)** · **[Architecture](docs/architecture.md)** · **[Discord](https://discord.gg/4hbkVNgXy)**

---

## Standalone Framework Installation (No Mod Manager Required)

### Option 1: 1-Click Installer (`viper-framework.zip`)
1. Download **`viper-framework.zip`** from the [Releases](https://github.com/viper-community/viper/releases) page and extract it *(scripts only — zero `.exe` or `.dll` inside the zip)*.
2. Double-click **`install.bat`** *(no admin rights needed)*.
   - Downloads and SHA-256 verifies `viper_core.dll`, `viper_asi.dll`, `xinput1_4.dll`, `version.dll`, `viper_hotload.dll`, and `viper_trainer.dll` into `%LOCALAPPDATA%\VIper\`.
   - Drops `viper_asi.dll` into every detected runtime's `mods\` folder without touching your game `.exe`.
3. Launch GTA VI normally through your emulator and press **`F4`** or **`M`** (controller: **`View + D-pad down`**) for the Trainer.
4. Add any VIper mod by dropping its `.dll` into `%LOCALAPPDATA%\VIper\mods\`.

### Option 2: Portable / Manual Drag-and-Drop (Power Users & Linux/Proton)
`viper_asi.dll`, `xinput1_4.dll`, and `version.dll` check for a portable install right next to themselves before falling back to `%LOCALAPPDATA%\VIper`:

1. Place `viper_asi.dll` in your runtime's `mods\` folder — OR place `xinput1_4.dll` (or `version.dll` if another tool already owns `xinput1_4.dll`) beside the runtime executable.
2. Place `viper_core.dll` next to it (or inside `viper\core\viper_core.dll` next to it) and drop mod DLLs into `mods\` (or `viper\mods\`).
3. **Linux / SteamOS (Wine/Proton):**
   ```sh
   WINEDLLOVERRIDES="xinput1_4=n,b" ./run.sh
   ```

---

## Creating a Mod (`#![no_std]` Rust)

Mods cross-compile on Windows, macOS, and Linux with `rust-lld` — **no MSVC or Windows SDK required**.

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

Full guides: **[Writing a Mod](docs/writing-a-mod.md)** · **[Hot Reload](docs/hot-reload.md)** · **[Architecture](docs/architecture.md)** · **[Interfaces](docs/interfaces.md)** · **[LARP Coexistence](docs/larp-mods.md)** · **[Mod Repos](docs/mod-repos.md)**

---

## Repository Layout

| Path | Description |
|---|---|
| `crates/viper` | `#![no_std]` Rust Mod SDK (`register!`, `Mod`, `Game`, `Player`, `Vehicle`, `Weapon`, Scaleform menus, audio, textures, native meshes) |
| `crates/viper-rt` | `#![no_std]` in-game runtime (IAT OS layer, logging, TOML config, hotkeys, engine calls, `VIPRBUS1` inter-mod bus) |
| `crates/viper-layout` | Build `1.0.2.1` addresses, byte signatures, struct offsets, and `VIPRLNK1` link-block ABI |
| `crates/viper-loader` | Pure host-tested mapped-game verifier, hook codegen, and link-block builder |
| `crates/viper-npc-index` | Shared NPC clothing index for outfit mods |
| `loader/asi` | `viper_asi.dll` — minimal runtime `mods\` stub with portable + `%LOCALAPPDATA%\VIper` discovery |
| `loader/proxy` | `xinput1_4.dll` — transparent XInput proxy for runtimes without a `mods\` folder |
| `loader/version` | `version.dll` — fallback proxy when `xinput1_4.dll` is already owned by another tool (e.g. external VISE) |
| `loader/core` | `viper_core.dll` — in-memory game finder, dynamic mod host, hot-reload, VISE coexistence, and optional `\\.\pipe\VIperCore-<pid>` IPC |
| `mods/hotload` | Live hot-reload host (`viper_hotload.dll`) |
| `mods/examples/` | Default `viper_trainer`, `viper_kbm`, and 20+ reference SDK mods |
| `packaging/framework/` | Standalone AV-safe `install.bat` / `uninstall.bat` installer templates |

## Building from Source

```sh
cargo test --workspace   # runs layout, loader, runtime, and SDK tests
./build.sh               # cross-builds loader DLLs and example mods into dist/
```
