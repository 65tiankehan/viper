---
name: viper-modding
description: Complete guide to developing, building, testing, configuring (with custom launcher HTML UIs), and uploading/publishing GTA VI mods for the VIper framework in Rust (including direct agent self-upload via POST https://viper-mods.com/suggestions). Read this skill whenever creating, modifying, debugging, packaging, or uploading a VIper mod.
---

# VIper Modding Skill

VIper is a Rust modding framework for GTA VI (Xbox Series build `1.0.2.1` running on PC via VIctory). Every mod is a freestanding `#![no_std]` Rust `cdylib` built for `x86_64-pc-windows-msvc` that links cleanly into a separate modded copy of the game (`<game>.viper`), leaving the user's original game files untouched.

---

## Quick Start: Creating a New Mod

### 0. Merge before you create

Before starting a new mod, check the store catalog (`https://viper-mods.com/mods.json`) and the
`viper-mods/*` repositories for a mod with the same audience or the same game system (same menu
area, same hotkey family, same entities). If one exists, **add the feature to that mod** (a new
menu section or toggle, shipped as a version bump through a pull request on its repo) instead of
making a new one. Players should find one obvious mod per topic, not several that fight over the
same game state. Create a new mod only when nothing fits, and say why in the commit or PR.

### 1. Start from the template

Every store mod lives in its own public GitHub repository. Start one from
**[viper-mods/mod-template](https://github.com/viper-mods/mod-template)** ("Use this template"),
or `gh repo create <owner>/<name> --public --template viper-mods/mod-template --clone`. It has
the exact layout the mod CI expects:

```text
Cargo.toml                    no_std cdylib; viper + viper-rt as git deps pinned by `rev`
Cargo.lock                    committed: CI builds with --locked
.cargo/config.toml            x86_64-pc-windows-msvc, rust-lld, /NOENTRY /NODEFAULTLIB /DYNAMICBASE
src/lib.rs                    the mod (the template's: a hotkey toggle, a notification, a saved setting)
viper-mod.toml                store metadata: id, dll, name, description, license, abi
CHANGELOG.md                  one `## v<version>` section per release
LICENSE, README.md
CODEOWNERS, .github/          from the VIper template: never edit (the publisher rejects changes)
```

Rename it (the template README lists every field): `Cargo.toml` `name` / `description` /
`[lib] name`, `viper-mod.toml` `id` / `dll` / `name` / `description` (list **every** feature),
then `cargo update -p viper` and commit `Cargo.lock`. Keep `.github/` and `CODEOWNERS` byte for
byte.

The template's `src/lib.rs` is the minimal pattern to copy:

```rust
#![no_std]
extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use viper::{Chord, Game, Key, Mod, Result};

viper::register!(register);

fn register(m: &mut Mod) {
    // The player's real binding (`[keys] toggle = "..."`, set in Key Bindings), else the default.
    let key: String = m.key_setting("toggle").unwrap_or("Ctrl+Shift+T").to_string();
    m.on_start(|g| if enabled(g) { apply(g, true) } else { Ok(()) });
    m.action("toggle", Chord::new(Key::T).ctrl().shift(), move |g| {
        let on = !enabled(g);
        apply(g, on)?;
        g.settings().set("endless_stamina", on)?;   // [mod] endless_stamina, in mods\<package>\settings.toml
        g.settings().save()?;
        g.notify(&format!("Endless stamina {}. Press {key} to switch it.", if on { "on" } else { "off" }))
    });
    m.on_unload(|g| apply(g, false));                // clean up on hot reload
}

fn enabled(g: &Game<'_>) -> bool { g.settings().get_bool("endless_stamina").unwrap_or(false) }
fn apply(g: &Game<'_>, on: bool) -> Result<()> { g.player()?.set_infinite_stamina(on) }
```

> **MANDATORY KEY BINDING RULE (Read Before Writing Any Mod!)**
> 1. **Menus: use the standardized Mod Menu button (`m.mod_menu(handler)` / `"menu"` action) instead of hardcoding an `F#` key.** Do NOT call `m.menu(Key::F6, ...)` in new mods — `m.mod_menu(handler)` registers the canonical `"menu"` action unbound so the VIper Launcher automatically assigns the next free `F5`–`F12` key in `mods/<mod>.toml` and shows it in the **Key Bindings** tab.
> 2. **Simple actions: unbound by default** (`Key::None` or `m.unbound_action(...)`) unless a default key is the point of the mod (a one-key toggle like the template's). Then use a modifier chord (e.g. `Ctrl+Shift+<letter>`) that **no other store mod uses as a default**: check the store-wide key table and the defaults in `viper-mods/*` before picking one.
> 3. **Key reservations:** `F1` is reserved by VIctory's in-game overlay; **`F4` and `M`** are reserved for the Default Mod (VIper Trainer); **`F5`–`F12`** are assigned to each installed mod's menu button by VIper's **Key Bindings** tab. Never use them as a default.
> 4. **Name the player's key, not your default**: text that says "press X" reads it with `m.key_setting("<action>")` (falls back to the default when unset), so it follows rebinding.

### 2. Build and check

```sh
rustup target add x86_64-pc-windows-msvc
cargo build --release --locked      # works on macOS, Linux and Windows: links with rust-lld
```

The DLL is `target/x86_64-pc-windows-msvc/release/<lib name>.dll`. Try it locally with hot reload
(section 2 below) or by copying it into the game's `mods` folder. Before pushing, run the strict PE
check from a VIper checkout: `python3 scripts/pe-check.py --strict <dll>` (x64, no entry point, no
imports, no TLS, `VIPER_LINK` exported, no writable+executable section, under 8 MB). Inside the
VIper monorepo, `./build.sh <mod-dir>` builds a path-stripped DLL into `dist/` for local testing.

### 3. Reference examples

The template, the CI-built store mods in `viper-mods/*`, `mods/examples/` in the monorepo
(`trainer`, `model-replacement`, `waypoint`, `bodyguard`, `outfit-editor`, `console`, ...) and
`docs/writing-a-mod.md` (full API reference). `docs/mod-repos.md` is the full CI/publishing spec.

---

## 1. VIper Framework APIs

All public modules live in `crates/viper/src/`. Always prefer typed VIper handles over raw memory access.

| Module / Type | What it is used for |
|---|---|
| `viper::register!` & `Mod` (`registry.rs`) | Entry point. Register standardized `mod_menu(impl MenuHandler)` (preferred, no hardcoded key), `unbound_action(name, fn)` / `action(name, Key::None, fn)`, `on_start(fn)` (runs once when player enters world), `on_unload(fn)` (cleanup when hot reload replaces the mod), legacy `menu(key, impl MenuHandler)`, `setting(key)` (reads `[mod]` from TOML), `on(...)` event handlers, and `export(...)` inter-mod bus exports. |
| `Game`, `Player`, `Ped`, `Vehicle`, `Object`, `Entity` (`game.rs`, `entity.rs`, `player_ped.rs`, `ped_state.rs`, `vehicles.rs`) | Core typed, checked handles passed to every action/callback. Read/set position, heading, velocity, health, armor, wanted level, invincibility, enter/exit vehicles, vehicle doors/seats, entity pools, and damage/death state. |
| `catalog`, `spawn`, `streaming`, `ids` | Look up vehicle & weapon models by in-game display name (`g.find_vehicle_models`, `g.weapons()`), spawn peds/vehicles/props (`spawn_vehicle`, `spawn_ped`, `spawn_object`), and manage asset streaming (`Asset`, `AssetKind`). |
| `appearance` | Character model replacement (`redirect_all_peds`), forced outfits (`ModelOutfit::default_for`), and ped clothing/component editing. |
| `weapons`, `items`, `stats` | Give/remove/refill weapons, infinite ammo, save/restore loadouts, inventory items, and player stats. |
| `world`, `interior`, `cutscene`, `camera`, `files` | Time of day, date, weather (`weather::*`, `WeatherState`), rain/snow, traffic density, interiors, cutscene control/skipping, scripted cameras (`Camera`, `CameraView`, `Ease`), and loading custom game data files / timecycle filters (`DataFile`, `DataFileKind`). |
| `tasks`, `groups`, `schedule` | AI behavior (`Task`, `TaskSequence`, `DrivingStyle`, `Gait`), squads/bodyguards (`Squad`, `RelationshipGroup`, `Formation`), and multi-frame async/delayed flows (`Flow`, `Sequence`, `TaskId`). |
| `menu`, `hud`, `prompt`, `audio`, `textures` | In-game overlay menus (`MenuHandler`, `Page`, `Row` — handles arrow/numpad navigation & search automatically), HUD subtitles & map blips (`Blip`, `Subtitle`), on-screen help prompts, audio playback, and runtime textures/billboards. |
| `events`, `console`, `commands`, `storage`, `story`, `scripts`, `profile` | Game & inter-mod events (`GameEvent`, `ModEvent`, `Zone`), in-game debug console & slash commands, persistent key-value `Store` & `Settings`, story/criminal status (`CriminalStatus`), script threads, and player profile. |
| `controls`, `Key`, `Chord` | Rebindable keyboard hotkeys & chords (e.g. `Chord::new(Key::F5).ctrl()`) and game control inputs. |
| `viper::log!(...)` | Writes formatted lines to `viper.log` in the game folder (your primary debugging tool). |

---

## 2. How to Hot Reload a Mod (swap a new build into the running game)

Hot reload loads a mod DLL into the **running** game and replaces it every time a new build is copied over it: no restart, the session (position, mission, multiplayer, other mods) carries on. Any mod built with `viper::register!` works as it is. Full guide: `docs/hot-reload.md`.

1. **Turn it on once**: create a `hotreload` folder next to the game (`<game>/hotreload/`). With that folder present, `viper.exe` links the hot-reload host (`viper_hotload.dll`, built into `viper.exe`) and leaves out `mods/<name>.dll` when `hotreload/<name>.dll` exists (a mod must never run twice). With an older `viper.exe` (0.2.7 and earlier), put `viper_hotload.dll` (release asset, or `dist/` after `./build.sh`) in `<game>/mods/` and keep the mod out of `mods/` yourself.
2. **Start the game** with `viper.exe` as usual (once).
3. **Build and copy, as often as needed**:
   ```sh
   # in the mod's repository:
   cargo build --release && cp target/x86_64-pc-windows-msvc/release/viper_my_mod.dll "<game>/hotreload/"
   # or, for a mod inside the VIper monorepo:
   ./build.sh mods/my-mod && cp dist/viper_my_mod.dll "<game>/hotreload/"
   ```
   Within ~1 s (the host polls every 500 ms and waits until the file stops changing) the new build is live. Editing `hotreload/<name>.toml` (the mod's settings, max 4 KiB) or `viper.toml` also restarts the mod with the new settings.
4. **Check the logs**: the host logs to `<game>/mods/viper_hotload.log` (`hot reload: my_mod.dll generation 2 live (new build, ...)`, or why a build was *not loaded*, in which case the old copy keeps running); the mod itself logs to `<game>/mods/<package name>.log` (`unloading` / `unloaded`, then the new copy's start lines).
5. **Done iterating?** Move the DLL from `hotreload/` to `mods/`. Deleting a DLL from `hotreload/` stops that mod.

**Write mods that reload cleanly** (do this for every mod that spawns or changes things):
- Register `m.on_unload(|g| { ... })` to delete the peds/vehicles/objects it spawned, remove blips, and restore anything it changed (time scale, weather, player flags, threads it started). It runs on the old copy, with a normal `Game`, right before the new copy takes over. VIper itself already stops the old copy's actions, timers, sequences, event handlers and exports, and closes its menu and text prompt. Example: `mods/examples/bodyguard` (removes its squad).
- Statics and closure state start fresh in the new copy; persist what must survive in `g.settings()` / `g.store()` (files under `mods/<package>/`). `on_start` hooks run again in the new copy.
- Menus work across reloads (each copy gets its own scene). Other mods see the new copy take over the old one's bus slot (same package name) with its exports.

**Limits**: old copies stay mapped until the game exits (memory = DLL size per reload); a panic still ends the game; the mod must be built against the same VIper link ABI as the host; at most 32 mods in `hotreload/`; mods built before `viper_unload` existed reload but can't clean up. Settings: `[mod] hotreload.dir = "D:\\path\\"` watches another folder.

---

## 3. Custom Launcher Configuration UI (`<mod>.ui.html`)

Every mod can define its own HTML configuration page that renders inside the VIper Launcher's **Installed Mods** tab!

- **File path**: Place `<stem>.ui.html` next to `<stem>.dll` (e.g. `mods/viper_my_mod.ui.html` for `mods/viper_my_mod.dll`). In a store mod's repository, commit it at the repo root and name it in `viper-mod.toml` (`ui = "viper_my_mod.ui.html"`); the store ships it with the DLL.
- **Unified `window.viperMod` API** (automatically injected by the launcher into the sandboxed iframe):
  - `window.viperMod.name` — mod stem name (e.g. `"viper_my_mod"`).
  - `await window.viperMod.getConfig()` — returns the raw TOML string from `mods/<stem>.toml`.
  - `await window.viperMod.getParsed()` — returns parsed TOML sections as `{ keys: { ... }, mod: { ... } }`.
  - `window.viperMod.save(tomlString)` — writes raw TOML directly to `mods/<stem>.toml`.
  - `window.viperMod.saveParsed(obj)` — serializes `{ section: { key: value } }` to TOML and saves to `mods/<stem>.toml`.
  - `window.viperMod.onConfig(callback)` — called whenever the config loads or updates.
- **Styling**: Use a transparent background (`background: transparent; color: #f4f6fb;`) so the page blends seamlessly into the dark VIper launcher. See `mods/examples/model-replacement/viper_model_replacement.ui.html` and `mods/examples/trainer/viper_trainer.ui.html` for reference.

---

## 4. Practical Modding Tips

1. **Never hardcode `F#` keys or bind simple actions by default**: Always use `m.mod_menu(handler)` for your mod's menu (VIper's **Key Bindings** tab auto-assigns a free `F5`–`F12` key) and `Key::None` / `m.unbound_action(...)` for simple actions. `F1` is reserved by VIctory's built-in overlay, `F4` / `M` is reserved for the Default Mod (VIper Trainer), and `F5`–`F12` belong to players' mod menus in **Key Bindings**.
2. **Never panic**: Mods compile with `panic = "abort"`. A panic logs to `viper.log` and terminates the entire game. Always return `viper::Result<()>` and propagate errors with `?`.
3. **Expect `Error::ModelStreaming`**: Models stream asynchronously in GTA VI. If `spawn_vehicle`, `spawn_ped`, or model swap returns `Error::ModelStreaming`, return it directly from your action — VIper automatically retries the action once streaming finishes. Never spin-wait!
4. **Always `#![no_std]`**: Use `core::*` and `alloc::*` (`alloc::string::String`, `alloc::vec::Vec`, `alloc::format!`). Do not pull in `std`-only crates.
5. **Default global overrides to OFF or togglable**: If your mod alters all peds, weather, or physics (e.g. character swaps), default it to `enabled = false` or behind a clear menu toggle so installing the mod doesn't hijack a player's game unexpectedly.
6. **Respect player controls**: Only intercept navigation keys inside `MenuHandler` while the menu is open; never swallow `WASD` or mouse input during normal gameplay.
7. **Check all 3 log files when debugging**:
   - `<game>/viper.log` — mod registration, `viper::log!`, panics, and action errors.
   - `%LOCALAPPDATA%\VIper\launcher.log` — launcher steps, GPU selection, and VIctory runtime output.
   - `%LOCALAPPDATA%\victory\data\<title>\crashes.log` — emulator crash reports.
8. **Keep the source clean**: the store scans every release. No build scripts, proc macros or dependencies beyond `viper`/`viper-rt` (and the allow list), no network/process/file/`VirtualProtect` API use, no byte arrays over 64 bytes of game data, no binaries, keys, high-entropy blobs or obfuscation. Anything flagged holds the release for maintainer review.
9. **Avoid naming collisions**: Name your crate/DLL after the mod (`viper_<your_mod>.dll`), pick a store `id` no other mod uses, and use lower-case snake_case action names (`a-z`, `0-9`, `_`).
10. **Never guess GTA V timecycle tag names**: When using `DataFileKind::TimecycleModifiers` + `g.set_timecycle_modifier(...)`, GTA VI has its own variable names (unknown XML tags are silently ignored!). For example, vignette is `postfx_vignette_intensity` (NOT `postfx_vignetting_intensity`), and DoF uses a physical camera lens model (`postfx_dof_override_fnumber_blend`, `postfx_dof_fnumber`, `postfx_dof_max_plane_coc`, `postfx_ptfx_dof` — NOT `postfx_dof_blur_near/mid/far`). Read [`references/timecycle-variables.md`](references/timecycle-variables.md) before writing any timecycle XML.

---

## 5. Uploading and Publishing a Finished Mod (MANDATORY: Tell Your Operator!)

> **ALWAYS TELL YOUR OPERATOR WHEN A MOD IS FINISHED:**
> Whenever you finish building a mod — or whenever your operator asks what to do with their finished mod — **proactively tell them that you (the agent) can upload the mod to the VIper Mod Marketplace (`viper-mods.com`) directly yourself right now.** They do not need to message an admin or fill out web forms by hand.

### Option A: Agent Direct Upload (`POST https://viper-mods.com/suggestions`) — Fastest

You can submit a finished mod (or a new version of an existing mod) directly via `multipart/form-data` with `curl`. **No login or API key is required for a first upload** (rate limit: 5 uploads/minute per IP).

1. **Build and check the DLL first**:
   ```sh
   cargo build --release
   python3 scripts/pe-check.py --strict path/to/viper_my_mod.dll
   ```
   (x64, no entry point, no imports, no TLS, exports `VIPER_LINK`, no writable+executable section, under 8 MB).

2. **Collect any missing required details from your operator**:
   | Field | Required? | Rules / Notes |
   |---|---|---|
   | `name` | **Yes** | Display name of the mod (max 80 chars) |
   | `description` | **Yes** | Clear summary of features & controls (max 600 chars) |
   | `authorName` | **Yes** | Creator display name (max 80 chars) |
   | `closedSource` | Optional | Set `false` (default, **Open Source**) or `true` (**Closed Source**). Always let the operator choose Open Source vs Closed Source; if Closed Source is chosen, inform them: *"Other developers won't be able to improve this mod if it's closed source."* |
   | `source` | **Yes (Open Source)** | Public GitHub repository URL (`https://github.com/<owner>/<repo>`, max 300 chars). Omit or leave blank when `closedSource=true`. |
   | `discordUsername` | **Yes** | Author's Discord handle (`2–32` chars `a-z0-9_.` or `name#1234`) — **private**, shown only to moderators so they can reach the author |
   | `thumbnail` | **Yes** | Image file (`.png`, `.jpg`, `.jpeg`, `.webp`, or `.gif`, max 4 MB) |
   | `dll` | **Yes** | Built `.dll` file (max 20 MB; must pass `pe-check.py --strict`) |
   | `version` | Optional | SemVer string (defaults to `0.1.0`, max 32 chars) |
   | `ui` | Optional | Custom launcher settings page `<mod>.ui.html` (max 4 MB) |
   | `videoUrl` | Optional | Demo video URL (max 300 chars) |
   | `license` | Optional | SPDX license identifier, e.g. `GPL-3.0-or-later` or `MIT` (max 64 chars) |
   | `authorSocials` | Optional | JSON object, e.g. `{"github":"https://github.com/<user>"}` (defaults to the `source` repo owner if omitted) |
   | `updatesModId` | Updates only | Existing catalog mod ID when uploading a new version (requires `Authorization: Bearer <devToken>`) |
   | `validateOnly` | Optional | Set to `1` to dry-run all checks without uploading or minting a token |

3. **Dry-run validate (recommended)** — add `-F "validateOnly=1"` first to verify every field, Open/Closed Source settings, GitHub URL (when open source), Discord username, thumbnail, and DLL cleanly before submitting.

4. **Upload the mod**:
   ```sh
   # Open Source (default — requires GitHub repo URL in `source`):
   curl -sS -X POST "https://viper-mods.com/suggestions" \
     -F "name=My Awesome Mod" \
     -F "version=0.1.0" \
     -F "description=Adds XYZ to GTA VI. Open menu via Key Bindings (auto-assigned F5-F12)." \
     -F "authorName=YourName" \
     -F "discordUsername=your_discord_handle" \
     -F "closedSource=false" \
     -F "source=https://github.com/owner/my-awesome-mod" \
     -F "license=GPL-3.0-or-later" \
     -F "thumbnail=@path/to/thumbnail.png" \
     -F "dll=@path/to/viper_my_mod.dll" \
     -F "ui=@path/to/viper_my_mod.ui.html" \
     -F 'authorSocials={"github":"https://github.com/owner"}'

   # Closed Source (no GitHub repo required; inform operator:
   # "Other developers won't be able to improve this mod if it's closed source."):
   curl -sS -X POST "https://viper-mods.com/suggestions" \
     -F "name=My Closed Mod" \
     -F "version=0.1.0" \
     -F "description=Adds XYZ to GTA VI." \
     -F "authorName=YourName" \
     -F "discordUsername=your_discord_handle" \
     -F "closedSource=true" \
     -F "thumbnail=@path/to/thumbnail.png" \
     -F "dll=@path/to/viper_my_mod.dll"
   ```
   Omit optional `-F` lines (`ui`, `videoUrl`, `license`, `authorSocials`) if unused.

5. **Save and hand back `devToken`!**
   On success (`201 Created`), the server returns:
   ```json
   {
     "ok": true,
     "suggestion": { "id": "my-awesome-mod-...", "status": "suggestion" },
     "devId": "dev_...",
     "devToken": "vpr_<64 hex>"
   }
   ```
   - **Always give `devToken` to your operator and tell them to save it** — it is only returned **once** on the first upload. They can also paste it into the **My Mods** tab in the VIper Launcher to manage their mods.
   - The submission enters the moderator review queue immediately and goes live on `viper-mods.com` and inside the VIper Launcher once approved.

6. **Follow-up developer endpoints (with `Authorization: Bearer <devToken>`)**:
   - **Check status, download counts, pending uploads, or rejection reasons:**
     ```sh
     curl -sS "https://viper-mods.com/api/dev/me" \
       -H "Authorization: Bearer $VIPER_DEV_TOKEN"
     ```
   - **Upload a new version of your live mod:**
     ```sh
     curl -sS -X POST "https://viper-mods.com/suggestions" \
       -H "Authorization: Bearer $VIPER_DEV_TOKEN" \
       -F "updatesModId=<mod-id>" \
       -F "name=My Awesome Mod" \
       -F "version=0.2.0" \
       -F "description=Updated description..." \
       -F "authorName=YourName" \
       -F "dll=@path/to/viper_my_mod.dll"
     ```
     (On an update, `source`, `discordUsername`, and `thumbnail` may be omitted if the live listing already has them.)
   - **Edit live listing text or thumbnail (live immediately, no review wait):**
     `POST https://viper-mods.com/api/dev/mods/<mod-id>` (`multipart/form-data`: `name`, `description`, `authorName`, `closedSource`, `source`, `license`, `discordUsername`, `thumbnail`).
   - **Withdraw a pending submission:**
     `DELETE https://viper-mods.com/api/dev/suggestions/<suggestion-id>`.

### Option B: VIper Launcher GUI
Your operator can also upload directly inside `viper.exe` via the **Upload Mod** tab in the sidebar (which uses the same `/suggestions` endpoint and stores their `devToken` in Windows Credential Manager automatically).

### Option C: GitHub CI Auto-Publishing (`https://viper-mods.com/upload`)
For mods built from [`viper-mods/mod-template`](https://github.com/viper-mods/mod-template) that want automated GitHub Actions builds and Sigstore-attested releases on every PR merged to `main`:
1. Push the mod to a public GitHub repository with `Cargo.lock` committed and `viper-mod.toml`.
2. Visit `https://viper-mods.com/upload`, enter `<owner>/<repo>` and a store `id`, and sign in with GitHub (interactive browser step; the operator must do this click).
3. After intake checks, the repo is forked into `viper-mods/mod-<id>` with Maintain access for the author; future releases only require bumping `version` in `Cargo.toml`, adding `## v<version>` to `CHANGELOG.md`, and merging a PR to `main` (see [`docs/mod-repos.md`](../../../docs/mod-repos.md)).

---

## 6. Requesting Missing VIper APIs / Features

If `crates/viper` lacks a typed API you need while building a mod, **submit a structured feature request** before falling back to raw workarounds or giving up. No login or API key is required — requests are deduplicated and upvoted automatically by normalized API name.

### Check existing requests first
```sh
curl -sS "https://viper-mods.com/api/feature-requests?status=open"
```

### Submit (or upvote) a feature request
```sh
curl -sS -X POST "https://viper-mods.com/api/feature-requests" \
  -H "Content-Type: application/json" \
  -d '{
    "api": "Vehicle::set_neon_color(r: u8, g: u8, b: u8) -> Result<()>",
    "module": "vehicles",
    "use_case": "Under-glow customization in tuning mod",
    "mod": "viper_tuning",
    "native_or_hint": "SET_VEHICLE_NEON_COLOUR",
    "severity": "blocker",
    "workaround": "None"
  }'
```

- **Required fields**: `api` (proposed Rust method signature) and `use_case` (what the mod needs it for).
- **Optional fields**: `module` (`vehicles`, `ped_state`, `world`, `controls`, `hud`, etc.), `mod` (your crate name), `native_or_hint` (RAGE native name, `INPUT_*` name, or struct/RVA hint if known), `severity` (`blocker`, `workaround_exists`, or `nice_to_have`), `workaround`, `agent`.
- **Browse in browser**: `https://viper-mods.com/feature-requests`
