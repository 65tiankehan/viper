<div align="center">

<img src="media/portwatch/icon.png" alt="VIper logo" width="96" />

# VIper

### The open-source GTA VI mod loader, marketplace & Rust SDK

[![Website](https://img.shields.io/badge/viper--mods.com-download-ff3e8a?style=for-the-badge)](https://viper-mods.com/download)
[![Release](https://img.shields.io/gitlab/v/release/viper-mods-group%2Fviper?style=for-the-badge&color=8a2be2)](https://gitlab.com/viper-mods-group/viper/-/releases)
[![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-00a2ed?style=for-the-badge&logo=windows)](https://viper-mods.com/download)
[![Rust SDK](https://img.shields.io/badge/Rust-no__std%20SDK-dea584?style=for-the-badge&logo=rust)](docs/writing-a-mod.md)
[![License](https://img.shields.io/badge/license-GPL--3.0%2B-blue?style=for-the-badge)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-join-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://discord.gg/4hbkVNgXy)

<p>
  <img src="media/trainer-menu.jpg" alt="VIper Pro Trainer menu: Main Menu and Vehicles spawner running over GTA VI" width="100%" />
</p>

**[Download](https://viper-mods.com/download)** · **[Mod Marketplace (60+ Mods)](https://viper-mods.com/mods)** · **[AI Agent Skill](.agents/skills/viper-modding/SKILL.md)** · **[Write a Mod](docs/writing-a-mod.md)** · **[Upload a Mod](#how-to-upload-your-mod)** · **[Feature Requests](https://viper-mods.com/feature-requests)** · **[Discord](https://discord.gg/4hbkVNgXy)**

</div>

---

**VIper** is the open-source GTA VI mod loader, trainer, 60+ mod marketplace, and Rust SDK for Xbox Series build **1.0.2.1** running on Windows PC across Darner, LARP, Clancy, ReVIctory, FoxHound, VIctory, VODKA, and Ocean Drive. One double-click of `install.bat` installs VIper's lightweight ASI loader straight into the emulator you already use — leaving your game files untouched so you launch GTA VI normally and press `F4` / `M` in-game for the full trainer and your mods. It also makes creating and publishing native Rust mods effortless for both humans and coding agents, with live hot reload, custom launcher HTML settings pages, and direct marketplace upload.

---

## How To Install

1. **Download VIper** from **[viper-mods.com/download](https://viper-mods.com/download)** (or the [GitHub](https://github.com/viper-community/viper/releases) / [GitLab](https://gitlab.com/viper-mods-group/viper/-/releases) releases page) and extract the zip.
2. **Double-click `install.bat`** *(no admin rights needed)*. It automatically detects your installed emulator(s) and drops VIper's ASI loader right into your runtime's `mods` folder (or `xinput1_4.dll` beside it) — **your original game files are never modified**.
3. **Launch GTA VI normally** through your usual emulator — no separate launcher `.exe` required to play! Press **`F4`** or **`M`** (controller: **`View + D-pad down`**) in-game to open the VIper Trainer.

> **Installing more mods & updating:** Open the **"VIper"** Desktop / Start Menu shortcut anytime you want to one-click install from the **60+ Mod Marketplace**, tweak mod settings, or rebind keys — it updates itself with Ed25519-signed releases, or double-click **`update.bat`** to force an update. Store mods keep their last two builds in `mods/.backups/` for instant rollback.

### Supported Runtimes

VIper's ASI loader works automatically with every major GTA VI PC runtime:

| Runtime | Supported | Notes |
|---|---|---|
| **Darner** | Yes | Auto-detected by `install.bat` (NVIDIA) |
| **LARP / LARP (AMD)** | Yes | Installs into `mods\`; runs alongside native LARP mods ([LARP compatibility](docs/larp-mods.md)) |
| **Clancy** | Yes | Installs into `%LOCALAPPDATA%\clancy\mods\viper_asi.dll` |
| **ReVIctory** | Yes | Auto-detected by `install.bat` (AMD) |
| **FoxHound** | Yes | Auto-detected by `install.bat` |
| **VIctory / VIctory-NVIDIA / VIctory-xmem** | Yes | Auto-detected by `install.bat` |
| **VODKA / Ocean Drive / Custom** | Yes | Supported via `xinput1_4.dll` / runtime `mods\` folder |

---

## How To Create a Mod

> **Using a coding agent (Claude Code, Codex, Cursor, Antigravity, Copilot)?**
> Point it at this repository and **[`.agents/skills/viper-modding/SKILL.md`](.agents/skills/viper-modding/SKILL.md)** — it has the full typed API table, mandatory key-binding rules, hot-reload loop, custom `.ui.html` settings UI spec, PE verification checks, and **instructions for the agent to upload your finished mod to `viper-mods.com` directly**.

A VIper mod is a small `#![no_std]` Rust `cdylib` loaded directly into GTA VI by VIper's ASI loader, linked with `rust-lld` — **no MSVC or Windows SDK required** (builds on Windows, macOS, and Linux).

### 1. Start from the template (or an example in `mods/examples/`)

Start a standalone mod repository from **[`viper-mods/mod-template`](https://github.com/viper-mods/mod-template)** (*"Use this template"*), or copy any example from `mods/examples/`:

```rust
#![no_std]
use viper::{Error, Key, Mod};

viper::register!(|m: &mut Mod| {
    // Use `m.mod_menu(MyMenu)` for a mod menu (auto-assigned a free F5–F12 key in Key Bindings).
    // Leave simple actions unbound (`Key::None`) so players bind them without clashes.
    m.action("spawn_banshee", Key::None, |g| {
        let banshee = g.find_vehicle_models("Banshee").into_iter().next().ok_or(Error::NotFound)?;
        let me = g.player()?;
        let car = g.spawn_vehicle(banshee.model, me.ahead(5.0)?, me.heading()?)?;
        me.enter(&car)
    });
    m.action("give_rifle", Key::None, |g| {
        let rifle = g.weapons().into_iter().find(|w| w.name == "Assault Rifle").ok_or(Error::NotFound)?;
        g.player()?.give_weapon(rifle.weapon, 250)
    });
    m.action("clear_wanted", Key::None, |g| g.player()?.clear_wanted_level());
});
```

### 2. Build & test live with Hot Reload

```sh
rustup target add x86_64-pc-windows-msvc
cargo build --release
# -> target/x86_64-pc-windows-msvc/release/<your_mod>.dll
```

- **Drop-in install:** copy your `.dll` into `<game>/mods/` and launch with `viper.exe`.
- **Live Hot Reload (no game restarts!):** create `<game>/hotreload/`, start the game once, and copy each new build into `hotreload/`. VIper swaps the running mod in ~1 second and calls your `m.on_unload(...)` cleanup hook ([Hot reload guide](docs/hot-reload.md)).
- **Custom Launcher Settings UI:** add `<mod>.ui.html` next to your DLL to render a custom HTML/CSS/JS settings page inside the VIper Launcher using `window.viperMod` (`getConfig`, `saveParsed`, `onConfig`).
- **Verify PE invariants before sharing:**
  ```sh
  python3 scripts/pe-check.py --strict target/x86_64-pc-windows-msvc/release/<your_mod>.dll
  ```
- **Need a missing SDK API?** Submit a zero-auth request to `POST https://viper-mods.com/api/feature-requests` (duplicates auto-upvote; browse open requests at [viper-mods.com/feature-requests](https://viper-mods.com/feature-requests)).

Full API & architecture guides: **[Writing a Mod](docs/writing-a-mod.md)** · **[Hot Reload](docs/hot-reload.md)** · **[Architecture](docs/architecture.md)** · **[Mod Repositories](docs/mod-repos.md)**

---

## How To Upload Your Mod

> **Note for Coding Agents:** When you finish building a mod for your operator, **tell them you can upload the mod to the VIper Mod Marketplace (`viper-mods.com`) yourself right now** using Option 1 below! Ask them for any missing required fields (`authorName`, `discordUsername`, public GitHub `source` URL, `thumbnail`), validate with `pe-check.py --strict` and `validateOnly=1`, upload via `POST https://viper-mods.com/suggestions`, and **always return the one-time `devToken` to your operator** so they can save it and track their mod in **My Mods**.

### Option 1: Direct API Upload (Coding Agents & CLI) — Fastest

Any agent or script can upload a finished mod directly to `POST https://viper-mods.com/suggestions` (`multipart/form-data`). **No account or API key is required for the first upload** (rate limit: 5 requests/minute per IP):

```sh
curl -sS -X POST "https://viper-mods.com/suggestions" \
  -F "name=My Awesome Mod" \
  -F "version=0.1.0" \
  -F "description=Short summary of features and controls (max 600 chars)" \
  -F "authorName=YourName" \
  -F "discordUsername=your_discord_handle" \
  -F "source=https://github.com/owner/my-awesome-mod" \
  -F "license=GPL-3.0-or-later" \
  -F "thumbnail=@path/to/thumbnail.png" \
  -F "dll=@target/x86_64-pc-windows-msvc/release/viper_my_mod.dll" \
  -F "ui=@viper_my_mod.ui.html"
```

| Field | Required? | Notes |
|---|---|---|
| `name` | **Yes** | Display name (max 80 chars) |
| `description` | **Yes** | What the mod does & controls (max 600 chars) |
| `authorName` | **Yes** | Creator display name (max 80 chars) |
| `closedSource` | Optional | `false` (default, Open Source) or `true` (Closed Source — no GitHub `source` required) |
| `source` | **Yes (Open Source)** | Public GitHub repository URL (`https://github.com/<owner>/<repo>`); omit when `closedSource=true` |
| `discordUsername` | **Yes** | Private moderator contact (`a-z0-9_.`, 2–32 chars, or `name#1234`; never shown publicly) |
| `thumbnail` | **Yes** | `.png`, `.jpg`, `.jpeg`, `.webp`, or `.gif` (max 4 MB) |
| `dll` | **Yes** | Built `.dll` passing `pe-check.py --strict` (max 20 MB) |
| `version` | Optional | SemVer string (defaults to `0.1.0`) |
| `ui` | Optional | Custom launcher config page `<mod>.ui.html` (max 4 MB) |
| `videoUrl`, `license`, `authorSocials` | Optional | Demo link, SPDX license, JSON socials (`{"github":"https://github.com/<user>"}`) |
| `validateOnly` | Optional | Pass `validateOnly=1` to dry-run every check without uploading or minting a token |

**After uploading (`201 Created`):**
- The response returns a one-time **`devToken`** (`vpr_<64 hex>`). **Save it** (and paste it into the VIper Launcher's **My Mods** tab if you want GUI access).
- The submission enters the moderator review queue immediately and goes live on `viper-mods.com` and in the VIper Launcher once approved.
- **Manage your mod with `Authorization: Bearer <devToken>`:**
  - Check status, downloads & review feedback: `GET https://viper-mods.com/api/dev/me`
  - Upload a new version: `POST https://viper-mods.com/suggestions` with `-H "Authorization: Bearer $DEV_TOKEN"` and `-F "updatesModId=<mod-id>"`
  - Edit live description, title, or thumbnail immediately: `POST https://viper-mods.com/api/dev/mods/<mod-id>`
  - Withdraw a pending submission: `DELETE https://viper-mods.com/api/dev/suggestions/<suggestion-id>`

### Option 2: Upload from the VIper Launcher

Open `viper.exe` → **Upload Mod** in the sidebar, pick your `.dll`, thumbnail, optional `.ui.html`, and fill in your GitHub source URL & Discord username. The launcher stores your `devToken` in Windows Credential Manager automatically and tracks review status & downloads under **My Mods**.

### Option 3: GitHub CI Auto-Publishing (`viper-mods.com/upload`)

Want automated GitHub Actions builds and Sigstore-attested releases on every PR merged to `main`? Create your repo from [`viper-mods/mod-template`](https://github.com/viper-mods/mod-template), push to public GitHub, and link it at **[viper-mods.com/upload](https://viper-mods.com/upload)** (see [Mod repositories](docs/mod-repos.md)).

---

## Showcase

<table>
  <tr>
    <td width="50%"><img src="media/portwatch/launcher.jpg" alt="VIper Launcher" /><br /><sub><b>VIper Launcher</b> — managed runtimes, Performance Mode, unified saves</sub></td>
    <td width="50%"><img src="media/portwatch/marketplace.jpg" alt="VIper Mod Marketplace" /><br /><sub><b>Built-in Mod Marketplace</b> — 60+ signed mods, filters, 1-click installs</sub></td>
  </tr>
</table>

---

## Features

- **Bundled VIper Trainer (Default Mod)** — 7 pages (**Player, Vehicles, Weapons, Character, Teleport, World, Debug**) with **113+ verified rows** ([source](mods/examples/trainer/)):
  - **Player & Money:** Heal, Invincible, Never Wanted, Wanted Level 0–5, Bullet/Fire/Explosion-proof, No Fall Damage, Max All Stats, No Hunger, Relationship & Criminal Status locks, Pocket Cash Cap, Wallet editor & Auto-Fill.
  - **Vehicles:** Spawn all 327 vehicles by name or category, 8-slot persistent Garage, Repair & Wash, Auto-Repair, Invincible (follows you into any car), Boost, More Power, Traffic Ram, Vehicle Flight, Flip Upright.
  - **Weapons & Character:** Give any weapon by category, Refill / Infinite Ammo, Spawn Companions & Props, Warp to or Control any nearby NPC, Copy Nearest Ped.
  - **Teleport & World:** Waypoint, Preset Locations, 8 persistent Teleport Slots, Time of Day, Weather, Traffic & Ped density.
  - **Smart Menu UX:** Remembered settings across restarts, bind **any menu row** to any keyboard or controller combo (`Insert` / hold `Y`), Experimental (`EXP`) & Unavailable badges.
- **Built-in Mod Marketplace (60+ Verified Mods):** One-click install, updates, rollback, favorites, tags, and open **Source & PRs** links — including Appearance Menu, `.glb`/`.vrm` Model Replacement, Epoch Menu, VIper VR (OpenXR), Leonida First Response (police RP), Couch Co-op, Multiplayer, First Person View, Spotify Radio, Steering Wheel Support, Manual Transmission, and FPS Boosters.
- **Launcher & Safety:** Available in **29 languages**, Performance Mode preset (720p Series S + 30 FPS cap + shader preload control), **Key Bindings** tab with automatic non-clashing `F5`–`F12` assignment, Ed25519-signed store index & updates, SHA-256 verification, and strict PE validation.
- **Rich Modding SDK:** Typed `no_std` Rust handles, live Hot Reload, custom `<mod>.ui.html` settings pages, **3D In-Hand Phone Surfaces** (`viper::phone` & `viper::surface` with Chromium/Servo/custom producers), inter-mod bus, and an in-game debug console.

---

## Controls

| Action | Keyboard | Controller (Xbox / PlayStation) |
|---|---|---|
| Open / close VIper Trainer | **`F4`** or **`M`** | **`View + D-pad down`** (`pad_menu_chord` in `viper.toml`) |
| Open other installed mod menus | **`F5`–`F12`** *(auto-assigned in Key Bindings)* | Custom chord per mod |
| Navigate / adjust values | **Arrow keys** (or **Numpad `8` `2` `4` `6`**) | **D-pad** |
| Select / Back | **`Enter`** (**Num `5`**) / **`Backspace`** (**Num `0`**) | **`A` / `B`** (**Cross / Circle**) |
| Bind any highlighted row to a key | **`Insert`** | **Hold `Y`** (**Triangle**) |

> All keys and chords can be rebound in the launcher's **Key Bindings** tab or in `viper.toml` / `mods/<mod>.toml`. `F1` is reserved by the emulator overlay; `F4`/`M` are reserved for the VIper Trainer.

---

## Command Line & Settings

Settings live in `viper.toml` next to the game (example: [`mods/examples/trainer/viper.toml`](mods/examples/trainer/viper.toml)) and per-mod overrides in `mods\<name>.toml`.

| Command | What it does |
|---|---|
| `viper` | Find the game, link mods into `<game>.viper`, and launch |
| `viper <game.exe>` | Launch a specific game executable (or drag it onto `viper.exe`) |
| `viper --no-mods` | Start the game unmodified |
| `viper --runtime <exe>` | Launch with a specific runtime (Darner, LARP, VODKA, Ocean Drive, etc.) |
| `viper mods` | List installed mods in `mods\` |
| `viper store list` / `search <q>` / `info <id>` | Browse the VIper Mod Marketplace from the CLI |
| `viper store install <id>` / `remove <id>` / `upgrade` | Install, remove, or upgrade store mods |
| `viper patch` | Rebuild `<game>.viper` after changing `mods\` without launching |
| `viper update` / `viper rollback` | Update VIper or switch back to `viper.previous.exe` |

---

## Troubleshooting

| Problem | Fix |
|---|---|
| Windows says *"Windows protected your PC"* | `viper.exe` is unsigned: click **More info → Run anyway**. |
| *"unsupported game build"* | VIper supports `game_scarlett_master.exe` **1.0.2.1** only (checked by content signatures, not filename). |
| *"does not support AVX2"* | The game requires an AVX2-capable CPU. |
| Crash after a few seconds (*"device removed"*) | Update GPU drivers and VIper, or switch runtime in the launcher sidebar (e.g. **Darner**, **LARP**, **ReVIctory**). |
| Black world / GPU errors | Requires a D3D12 GPU with Shader Model 6.6 + mesh shaders (~10 GB VRAM, or enable **Performance Mode** in the launcher). |
| Wrong GPU selected on a laptop | Pick your discrete GPU for `viper.exe` in **Windows Settings → Display → Graphics**. |
| Missing `xg_xs.dll` / `chad.dll` / `d3d12_xs.dll` / `xmem.dll` | Always launch via `viper.exe`, never the game `.exe` or `.viper` file directly. |
| Error 1455 (out of memory) | The game needs ~33 GB RAM + page file: close heavy apps or enlarge your Windows paging file. |
| A mod misbehaves | Run `viper --no-mods` to confirm the base game works, then disable mods in **Mod Settings**. |
| Logs for bug reports | `%LOCALAPPDATA%\VIper\launcher.log` (launcher), `<game>\viper.log` & `mods\<mod>.log` (mods), `%LOCALAPPDATA%\victory\data\<title>\crashes.log` (runtime crashes). |

---

## Building from Source & Repository Layout

```sh
./build.sh       # builds example mods and viper-patch into dist/
cargo test       # runs layout, config, hotkey, hashing, patcher, and update tests
```

| Path | Description |
|---|---|
| `crates/viper` | The `no_std` mod SDK (`register!`, `Mod`, `Game`, `Player`, `Vehicle`, `Weapon`, menus, `phone`, `surface`) |
| `crates/viper-rt` | In-game `no_std` runtime (OS layer, logging, config, hotkeys, engine calls, inter-mod bus) |
| `crates/viper-layout` | Build `1.0.2.1` addresses, byte signatures, offsets, and link-block ABI |
| `crates/viper-patch` | Static PE patcher (library + CLI), mods manager, store client, and signed updater |
| `crates/viper-play` | `viper.exe` — desktop launcher UI (29 languages), runtime manager, and marketplace client |
| `crates/viper-release` | Release tooling: signed update manifests and store index signing |
| `mods/examples/` | Example mods including the bundled VIper Trainer (`trainer`), `model-replacement`, `spotify-radio`, `photo-mode`, `bodyguard`, `console`, and more |
| `mods/hotload/` | Live hot-reload host (`viper_hotload.dll`), built into `viper.exe` |
| `surface/` | Shared-memory 3D phone & freeform surface protocol (`viper-cef-host`, `viper-servo-host`, demos) |
| `.agents/skills/viper-modding/` | Coding agent modding & auto-upload skill |
| `docs/` | [Writing a Mod](docs/writing-a-mod.md), [Mod Repositories](docs/mod-repos.md), [Hot Reload](docs/hot-reload.md), [Architecture](docs/architecture.md), [LARP Mods](docs/larp-mods.md), [Releasing](docs/releasing.md) |

Every game address VIper uses is verified against the executable by short byte signatures; a mismatch is a refusal, never a guess. Pull requests should preserve that rule and include tests.

---

## Credits, Legal Notice & License

### Main Contributors

- **□ΞnCrypTΞD□** (`@.encryptedstudios`) — Encrypted GTA VI Trainer, Vehicle Tracker Remover, Max Fitness Stats, GTA VI native & mod research (VISE / VIduty / Hot Coffee)
- **Anna (𝕯𝖗𝖆𝖞𝖙𝖍𝖎)** (`@draythianna.com`, [GitHub](https://github.com/Draythianna)) — Model Replacement maintainer, Keyboard and Mouse Settings, Local Music Player (Auto-Bridge), Discord Rich Presence

### Community Mod Creators, Maintainers & Contributors

Full clickable Discord & GitHub profile links for every mod live on [viper-mods.com](https://viper-mods.com) and in each mod's repository under [github.com/viper-mods](https://github.com/viper-mods).

- **Kexscracker II** (`@kexscracker2`) — Remove Flight Ceiling / Aircraft Tools prototype
- **KucaMeow** (`@kucameow`, [GitHub](https://github.com/KucaMeow)) — Appearance Menu maintainer, custom-model research, VODKA `.viper` RWX/RW split & `RETAIL_BUILD` fix
- **DrTai** (`@dr.tai`, [GitHub](https://github.com/whovswho802-lang)) — Spotify Radio, Local Music Player
- **NoclipFPV (NoClip)** (`@noclip2993`) — First Person View, FPV Drone, Wheel Support
- **Squirtles** ([GitHub](https://github.com/Squirtles), [Discord](https://discord.gg/squirtles), [Website](https://squirtles.org)) — Viper FPS, Squirtles VIper Trainer
- **Kyoda** (`@whereskyoda`) — Kyoda's Better Bodyguard
- **Dmitry M.** ([GitHub](https://github.com/dmitrymx), [Telegram](https://t.me/dmitrymx)) — Noclip Menu
- **Epoch_FTP** — Epoch Menu · **robinioheimer** — FPS Balance & FPS Booster · **mony** — mony
- **GitHub Contributors**: [@divyeshganta](https://github.com/divyeshganta) (trainer vehicle spawning, character switch, slot-aware weapons, saved spots & WASD menu), [@KleiinMoretti](https://github.com/KleiinMoretti) (wallet/money & trainer improvements), [@notdeeney](https://github.com/notdeeney) (cash API), [@YashSwaraj](https://github.com/YashSwaraj), [@ramc1312](https://github.com/ramc1312)
- **Mod Ideas, Design & Playtesting**: **deidarazika** (`@davii02_`), **bobinson** (`@sirbobinson`), **jordan23** (`@jordan230747`), **Prince Sora** (`@princesora`), **ZeOliphant96** (`@zeoliphant21`), **Sore But Whole** (`@sore_but_whole`), **NymphOoManiac | Matthias** (`@nymphoomaniac`), **hwayneq** (`@hwayneq`), **Luna** (`@dumbkit`), **KingSupremeLIVE!** (`@djkingsupremelive`), **BillZer** (`@_billzer`), **HUC Tonton** (`@raemile`), **⛥C͛r͛A͛c͛K͛y͛⛥** (`@xdopeenderx`), **RodWarrior** (`@rodwarrior`), **AZHANHEHEH** (`@azhanheheh`), **Zain** (`@zain37`), **MadeByBenji** (`@requi8m`), **MJRDBAGJINX** (`@mjrdbagjinx`), **namssuh** (`@namssuh`), **88** (`@im_u88`), **Sinn** (`@sinn4793`), **goof** (`@1cardingfraud`), **maa** (`@mandreev`), **ISO** (`@rellikk777`), **nights** (`@flynights`), **moxxx** (`@moxxx28`), **cruzz** (`@cruxzzzz`)

### Runtimes & Fonts

- **Runtimes:** VIper works with and supports community Xbox Series PC runtimes including [**VIctory**](https://github.com/Marvisak/VIctory) (by Marvisak & contributors), [**VIctory-NVIDIA**](https://github.com/trustno1-coder/VIctory-NVIDIA), **Darner**, **LARP / LARP (AMD)**, **Clancy**, **ReVIctory**, **FoxHound**, **VODKA**, and **Ocean Drive**. `viper --license` lists exact upstream sources.
- **Fonts:** Tektur (SIL Open Font License) and DejaVu Sans (`crates/viper/menu/DejaVu-LICENSE`).

**Legal Notice:** VIper contains no game code, data, executables, or keys, and provides no instructions for obtaining them. You may use **only** game files that you legally own and dumped yourself, from your own console, on your own machine. Not affiliated with, endorsed by, or sponsored by Rockstar Games or Take-Two Interactive; Grand Theft Auto and GTA are their trademarks. Provided "as is", without warranty of any kind.

**License:** VIper is licensed under **[GPL-3.0-or-later](LICENSE)**; contributions are accepted under the same terms.
