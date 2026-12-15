# Changelog

All notable changes to VIper are documented here.

Each release starts with a `> ` summary of at most 3 sentences: it is what the launcher's
update card shows (the publish script refuses a release without one). The bullets below
it are the full details, shown under "Full changelog".

## v0.3.12 - 2026-12-16
> VIper Framework and VIper Mod Manager are now separate repositories, adding a `version.dll` proxy fallback for `xinput1_4.dll` conflicts, portable framework discovery, and a standalone `viper-framework.zip` installer.

- **Repository split**: `viper-community/viper` is now the pure standalone VIper Framework, loader, and `#![no_std]` Rust SDK, while the desktop app, in-game overlay, and 60+ Mod Marketplace moved to `viper-community/viper-mod-manager` (`viper-mod-manager.zip`).
- **`version.dll` proxy fallback**: automatically falls back to `version.dll` when another tool (such as external VISE or x360ce) already owns `xinput1_4.dll`.
- **Portable standalone framework mode**: `viper_asi.dll`, `xinput1_4.dll`, and `version.dll` detect sibling `viper_core.dll` / `viper\core\viper_core.dll` before falling back to `%LOCALAPPDATA%\VIper`, and skip injecting into `viper-mod-manager.exe`.
- **Standalone `viper-framework.zip`**: AV-safe scripts-only installer (`install.bat` / `uninstall.bat`) with SHA-256 verification and `framework-manifest.json`.

## v0.3.11 - 2026-12-15
> VIper now lives inside the game: press `F10` (or your custom hotkey) in-game to open the full VIper overlay with live mod hot-reload, toggleable Reserved Keys, External Marketplace mods with runtime compatibility pills, and automatic attachment to any supported runtime.

- **In-game VIper overlay & live hot-reload**: press `F10` (configurable in Key Bindings) while playing to open the full VIper launcher UI directly over the game, browse/install/toggle mods, and apply changes live without restarting.
- **Direct-runtime attachment**: VIper automatically attaches to games started directly from Darner, VODKA, LARP, VIctory, ReVIctory, FoxHound, and Ocean Drive, and cleanly supervises single-instance 3D phone surfaces (`viper-cef-host.exe`).
- **Marketplace improvements**: added External (non-VIper) mods with runtime compatibility pills and direct developer links, plus **Coming in vX.Y.Z** gating for mods targeting upcoming VIper releases.
- **Toggleable Reserved Keys**: reserve any key or chord in Key Bindings (with `F1` toggleable) so auto-assign and key capture never conflict with external overlays or tools.
- **Launcher UI & crash-screen polish**: fixed Choose Runtime modal stacking behind the sidebar, kept the sidebar footer visible at 700px height, added a one-click **Play Again** button on crash screens, and improved Beta Tester diagnostic log uploads.

## v0.3.11-beta.13 - 2026-12-15
> Fixes Choose Runtime modal clipping behind the sidebar, keeps the Become Beta Tester button visible at 700px height, adds a Play Again button on the post-crash screen, and adds automatic UI layout, modal, and runtime-proxy diagnostics to Beta Tester logs.

- **Launcher UI layout & modal fixes**: raised modal backdrop z-index and `.main-column` stacking context so the Choose Runtime modal is never clipped behind the sidebar, tightened sidebar spacing and banner height so the Become Beta Tester toggle stays visible without scrolling, and aligned the "Your runtimes" rows and Find Folder button.
- **Post-crash Play Again flow**: preserves full 700px launcher height on the problem screen, adds a one-click **Play Again** button (`FailAction::PlayAgain`), and stops stale runtime watcher threads when a window closes.
- **Beta UI & runtime diagnostics**: logs deduplicated viewport/sidebar/modal-occlusion checks, JS errors, crash-screen actions, and discovered runtime routes / `other-xinput` proxy conflicts to `launcher.log`, automatically uploading beta logs when an anomaly or proxy conflict is detected.

## v0.3.11-beta.12 - 2026-12-15
> External Marketplace mods now display launcher/runtime compatibility pills (such as `LARP`, `VODKA`, `VIctory`, `Darner`, and `Clancy`) on cards, the detail modal, and the developer-install popup so you can see which launchers a mod supports before installing it.

- **Runtime compatibility pills for External mods**: forwards `runtimes` from `mods.json` (with fallback to known runtime tags), includes runtime names in Marketplace search, and renders clean compatibility pills on poster cards (up to 4 + overflow), the detail modal, and the external developer-install popup.

## v0.3.11-beta.11 - 2026-12-15
> Fixes an issue where multiple `viper-cef-host.exe` 3D phone processes could launch at once and fight over the same `phone_surface.shm`, leaving the in-game 3D phone UI unresponsive to D-Pad navigation.

- **Single-instance 3D phone surface supervision**: prevents `sync_live_surface` from spawning duplicate supervisors during `--overlay`, `Play`, and `--attach` sessions, guards each canonical `phone_surface.shm` path with a cross-process Windows named kernel mutex (`Local\VIperSurfaceHost_<hash>`), and checks `VSRF` `producer_state`/`producer_pid`/`producer_heartbeat_ms` before spawning so at most one live producer ever attaches to a phone surface.

## v0.3.11-beta.10 - 2026-12-15
> Marketplace mods requiring an unreleased future VIper version (such as upcoming `v0.4.0` VISE mods) now display a clear **Coming in v0.4.0** badge and disabled action button instead of prompting to download an unavailable update. Also includes full beta log uploads and Darner first-run proxy fixes.

- **Coming-soon gating for unreleased `minViperVersion` requirements**: detects when a mod's `minViperVersion` is newer than both the installed launcher and any published update, shows a **Coming in vX.Y.Z** pill on Marketplace cards and a disabled **Coming in VIper vX.Y.Z** button + banner in the detail modal, and sorts installable mods ahead of upcoming entries on the default Marketplace view (automatically switching back to "Update VIper" once that release ships).
- **Full beta log uploads & Darner first-run fix**: lifts beta log upload caps to 6–7 MB so full diagnostic logs are preserved, fixes first-run Darner proxy installation, and skips Darner preload worker processes.

## v0.3.11-beta.9 - 2026-12-15
> Adds Marketplace support for `External` (non-VIper) mods: they now display an **External** badge and filter chip, and clicking **Install** opens a clear popup linking directly to the developer's download page.

- **External mods in Marketplace**: supports `framework: "external"` catalog entries with an **External** badge and filter chip on store cards and the detail modal, plus a developer-install popup ("This mod doesn't support VIper yet. Install it directly from developer") that opens safe `https://`/`http://` developer links in your browser via `OpenUrl`.

## v0.3.11-beta.8 - 2026-12-15
> You can now mark any key or chord as **Reserved** in Key Bindings so auto-assign and manual key capture never land on keys used by external tools or other mods — and `F1` (reserved by default for VIctory's overlay) is now toggleable too.

- **Toggleable Reserved Keys in Key Bindings**: added a **Reserved keys** bar (`%LOCALAPPDATA%\VIper\reserved_keys.txt`, defaulting to `F1` for VIctory's overlay) with `+ Reserve key` capture, one-click `×` un-reserve chips, and a **Reset** button; clicking any free or reserved tile (or right-clicking any tile) in the visual Key Map also toggles Reserved directly.
- **Auto-assign & validation integration**: `collect_used_chords`, priority defaults, `Auto-assign`, mod button binding, key remap triggers, and the VIper overlay hotkey all respect the user's reserved key list (skipping any user-reserved keys and allowing `F1` to be bound when un-reserved).

## v0.3.11-beta.7 - 2026-12-15
> Fixes `@username` attribution on live 60-second in-game diagnostic log uploads so signed-in players' in-game snapshots attach to their account and coalesce cleanly with their final exit log.

- **`viper_core.dll` session token validation**: updated `viper_loader::is_valid_session_token` and `load_cred_token` (1024-byte cap, matching `account::is_token`) to accept base64-signed Better Auth bearer tokens (`+`, `/`, `=`), fixing anonymous live snapshots and duplicate exit entries for signed-in accounts.

## v0.3.11-beta.6 - 2026-12-15
> Fixes a 3D phone surface (`viper-cef-host.exe`) boot-loop during GTA VI startup when stale `active_phone.toml` and `phone_surface.shm` files remain on disk from a previous session.

- **Consumer-liveness gating in `SurfaceSupervisor`**: reads `VSRF` `consumer_heartbeat_ms` (offset `160`) from `phone_surface.shm` and waits until the current game session actually advances the heartbeat (or writes a fresh zero-heartbeat region) before spawning or respawning `viper-cef-host.exe`, eliminating boot-time CEF respawn loops, wasted CPU/RAM, and stale `hello` queue buildup while still supporting late attaches and hot reloads.

## v0.3.11-beta.5 - 2026-12-15
> Restores the in-game overlay launcher on the beta channel, installs the x64 VEH read guard on mod init/unload, and prioritizes `multiplayer.log` + `launcher.log` in beta log uploads.

- **In-game overlay launcher restored on beta**: built from the `in-game-launcher` branch with the isolated WebView2 overlay profile, rebindable `F10`/`Ctrl+R` overlay hotkey, and live hot-reload workflow.
- **x64 VEH read guard**: installs `sys::install_read_veh()` on mod init and removes it cleanly on unload to protect safe memory reads without dangling handlers.
- **Multiplayer & launcher beta log uploads**: prioritizes `multiplayer.log` and `mods/viper-multiplayer.log` at the top of beta log uploads and automatically uploads `launcher.log` on launcher startup, WebView2 fallback, and every 60 s while open.

## v0.3.11-beta.6 - 2026-12-15
> Fixes the in-game overlay not appearing or failing to take focus on multi-monitor setups with negative screen coordinates or mixed DPI scaling.

- **Multi-monitor & mixed-DPI overlay focus/bounds fix**: re-asserts `HWND_TOPMOST`, attaches thread input for reliable `SetForegroundWindow` from the background overlay host, and reapplies WebView2 bounds and focus after `ShowWindow(SW_SHOW)` when moving across monitors.

## v0.3.11-beta.3 - 2026-12-14
> Fixes WebView2 startup timeouts when opening the desktop VIper launcher alongside or right after the in-game overlay by giving the overlay its own isolated WebView2 profile. Also includes `logs/overlay.log` in beta session log uploads so in-game overlay opens and hot-reload results are captured automatically.

- **Isolated WebView2 profile for `--overlay`**: the in-game overlay now uses `%LOCALAPPDATA%\VIper\webview-overlay` instead of sharing the default `viper.exe.WebView2` user data folder with the desktop launcher, preventing profile lock contention and `launcher page did not render` timeouts.
- **In-game overlay diagnostics in beta logs**: both `viper_core.dll` live snapshots and `viper.exe` session uploads now include a capped tail of `logs/overlay.log` (including overlay WebView2 render timing, `F10`/`Ctrl+R` opens, and hot-reload summaries).

## v0.3.11-beta.2 - 2026-12-14
> The in-game VIper overlay hotkey (default `F10`) is now rebindable or unbindable directly from Key Bindings (with live updates in-game and `Ctrl+R` always kept as a fallback). Also brings back the interactive visual Key Map in Key Bindings as an optional toggle.

- **Rebindable VIper in-game overlay hotkey**: rebind the `F10` overlay toggle to any key/chord or unbind it (`none`) in the **VIper Overlay** card at the top of Key Bindings; persists to `%LOCALAPPDATA%\VIper\overlay_hotkey.txt`, participates in conflict detection and auto-assign reservation, suppresses overlay toggling during key capture, and updates both `viper.exe --overlay` and `viper_core.dll` live without restarting GTA VI (`Ctrl+R` / `Cmd+R` always stays available as a fallback).
- **Optional visual Key Map in Key Bindings**: added a **Key map** / **Hide key map** toggle button in the Key Bindings toolbar (persisted locally, off by default) showing an interactive layout of `F1`–`F12`, `M`, and all active bound chords with click-to-filter support.

## v0.3.11-beta.1 - 2026-12-14
> VIper now lives inside GTA VI as a translucent in-game overlay (F10 or Ctrl+R) with one-click hot reload for mods, settings, and key bindings. Includes a redesigned unified launcher UI, built-in VISE mod support, per-mod key remapping, and mod profiles.

- **In-game VIper overlay & hot-reload-first workflow**: press `F10` or `Ctrl+R` at any time in GTA VI (including loading screens) to open the translucent frosted VIper overlay without leaving the game, then click **Apply Changes** in the bottom bar to hot-load, reload, unload, or apply config changes live.
- **Unified launcher & overlay UI**: refreshed sidebar navigation with **What's new?** pill next to the version, **Select game exe** and runtime selector inside the Launcher tab, horizontal 2:1 mod cards, beta toggle switches, and a timed top-center toast notification with progress bar.
- **Built-in VISE mod support**: install, toggle, and hot-reload VISE `.asi`, `.luau`, and `.zip` mods directly alongside VIper mods with automatic runtime management and conflict detection.
- **Mod buttons, per-mod key remapping & profiles**: bind mod actions declared via `VIPER_BUTTONS`, create per-mod key-emulation remaps, and save/switch full mod + keybind profiles.

## v0.3.10 - 2026-12-14
> Cleaned up the VIper account sign-in dialog copy across all 29 languages and simplified the Marketplace header so the sign-in flow stays focused on your VIper account.

- **Cleaner account sign-in copy (all 29 languages)**: updated the sign-in and account-creation dialog subtitle to simply explain signing in with your `viper-mods.com` username and password (no email needed), and removed the redundant header action from the Marketplace toolbar.

## v0.3.9 - 2026-12-13
> Automatic crash report and session log uploads now have their own dedicated **Autosend Crash Reports & Logs** toggle right below **Become Beta Tester**, so anyone can opt in or out independently of the beta release channel. Also fixes multiplayer menu key remapping (`mp_menu` vs `menu`) and adds support for Slash/OEM keys.

- **Separate "Autosend Crash Reports & Logs" toggle**: decoupled automatic 60 s in-game and post-exit/crash log uploads (`upload_logs` in `.viper-update-state.toml`, respected by both `viper_core.dll` and `viper.exe`) from **Become Beta Tester**, placed directly beneath it in the launcher drawer across all 29 languages (existing Beta Testers keep log uploads enabled until toggled off).
- **Multiplayer key remapping & OEM keys**: fixed `mp_menu` vs `menu` keybind remapping and added support for Slash and OEM keys in the keybind editor and runtime.

## v0.3.8 - 2026-12-13
> Beta Tester session logs now upload automatically every 60 seconds directly from `viper_core.dll` while the game is running — working across every launch method (`viper.exe`, VODKA, Clancy, AmerLauncher, LARP, or even with the launcher closed). Legacy game-folder `viper.log` and `multiplayer.log` files are now included automatically too.

- **In-game 60 s beta log uploads inside `viper_core.dll`**: every 60 seconds while the game is running, `viper_core.dll` uploads deduplicated, redacted live log snapshots via WinHTTP (zero child processes or temp files, with verified session attribution via Windows Credential Manager) across both `viper.exe` and non-`viper.exe` launches, coalesced per `(clientId, sessionId)` on `viper-mods.com`.
- **Shared `session_id` + seamless launcher exit/close handoff**: `viper_core.dll` writes its `session_id` to `status/<pid>.json` so `viper.exe`'s final post-exit/crash upload (with real exit code and runtime `crashes.log`) updates the same server bundle in-place; closing an attached `viper.exe` window (`WM_CLOSE`) while a game is running now closes the window immediately while keeping phone surfaces, companion `mp-link`, and the final crash/exit log upload alive until the game closes.
- **Legacy game-folder mod log collection**: both `viper_core.dll` and `viper.exe` now also include redacted, size-capped tails of `<game_dir>\viper.log` and `<game_dir>\multiplayer.log` (for pre-`VIPER_HOME_DIR` mods such as `viper_multiplayer.dll`) whenever `game_dir` differs from `%LOCALAPPDATA%\VIper`.

## v0.3.7 - 2026-12-13
> Picking wrapper launchers like `AmerLauncher.exe` (or any `*Launcher*.exe` sitting next to a supported runtime) now automatically unwraps to the underlying `bin\larp.exe` / runtime so VIper loads cleanly instead of warning that it can't load into the launcher. Portable VODKA installs configured inside VODKA Launcher are also discovered automatically.

- **`AmerLauncher.exe` & generic launcher wrapper passthrough**: `runtime_beside_launcher` now unwraps `AmerLauncher.exe`, `AmericasLauncher.exe`, and any other `*launcher*.exe` wrapper sitting beside a classified runtime (`bin/larp.exe`, `larp.exe`, `bin/clancy.exe`, `vodka.exe`, `darner.exe`, `victory.exe`), fixing `NO ROUTE` / empty `viper.log` across the loader install pass, Play, Custom runtimes, and shader tools.
- **VODKA Launcher config auto-discovery**: the loader install pass now also reads `paths.larpExe` from `%APPDATA%\app.skuza.vodka\launcher-config.json` so portable or alternate VODKA folders configured in VODKA Launcher automatically receive `mods\viper_asi.dll`.

## v0.3.6 - 2026-12-13
> Fixed mod updates and reinstalls getting stuck on an older version or resurrecting old 0.2 mods from the game folder. Updating, reinstalling, or removing a mod in the Marketplace now always fetches the newest live release and keeps your installed version badges and files completely in sync.

- **Prevent 0.2 migration from resurrecting deleted/disabled/updated mods**: once a game folder has been migrated into `%LOCALAPPDATA%\VIper` (`migrated.toml`), subsequent starts only sync newer pre-0.3 mod settings/logs and never re-copy old `.dll`, `.dll.disabled`, `.ui.html`, `.store.toml`, or `.viper-marketplace.json` files back from the game folder.
- **Keep `.store.toml` and `.viper-marketplace.json` in sync**: installing, updating, upgrading all, or removing a mod now updates both state files together, and version detection always prefers verified on-disk SHA-256 matches over legacy hashless records.
- **Always fetch fresh store index & catalog**: `store_index_urls` now checks `viper-mods.com` first (with GitLab/GitHub/Codeberg mirrors as fallback), and clicking **Install**, **Update**, **Reinstall**, or **Update All** fetches the live catalog before installing and immediately recalculates installed versions on completion.

## v0.3.5 - 2026-12-13
> Private mod drops now support 1-click multi-file companion assets with SHA-256 verification and automatic companion runtime supervision across direct Play, VODKA, and Clancy sessions.

- **1-click companion assets on private Player Drops**: targeted private builds and pre-releases can now bundle companion files (e.g. `multiplayer/mp-link.exe`, `multiplayer/mp-server.exe`, `mp-ui/...`), validated for strict relative paths, SHA-256 verified, and atomically installed into `%LOCALAPPDATA%\VIper\mods` in a single click alongside automatic rollback backup and clean stale-asset removal.
- **Automatic companion runtime wiring & supervision**: automatically sets `MP_UI_EXE` when companion `mp-ui/mp-ui.exe` is installed under the VIper mods folder (unless overridden or present in the game folder) and supervises a companion `mp-link` forwarder (with UDP `127.0.0.1:7790` occupancy check) across direct Play, `--attach`, and open-GUI live VODKA/Clancy sessions.

## v0.3.4 - 2026-12-13
> Mods with interactive 3D in-hand web phone UIs (like Crime Syndicate v0.5.0) now work out of the box across every runtime. VIper automatically downloads the Chromium phone surface host once on first use and manages its lifecycle cleanly alongside your game.

- **3D Web Phone Surface Host (`surface_host`)**: supervises `active_phone.toml` + `phone_surface.shm` across all launch paths (Play, CLI, `--attach` from VODKA/Clancy/LARP launchers, and open launcher GUI), watching the runtime folder, game folder, `game/bin`, and live loader status folders, and cleanly terminating the full Chromium process tree on game or launcher exit.
- **Automatic one-time CEF host download**: when an active phone mod requests `cef` and `phone_surface.shm` is live, VIper automatically downloads and SHA-256-verifies `cef-host-v1.zip` (172 MB) once into `%LOCALAPPDATA%\VIper\surfaces\cef\` (players without phone mods never download it).
- **Custom producer & `surface.toml` fix**: forwards `--app-dir`, `--url`, and `--fps 30` even when a producer's `surface.toml` omits `{app_dir}`, `{url}`, or `--fps`, and checks `viper.phone_surface_producer` in both `%LOCALAPPDATA%\VIper\viper.toml` and `<game>\viper.toml`.

## v0.3.3 - 2026-12-13
> Developers and maintainers can now deliver private test/hotfix builds and unlisted pre-release mods exclusively to one or multiple signed-in VIper accounts (`@username`). Private builds and DLLs are strictly session-gated server-side with zero public catalog exposure, and install in one click with automatic rollback backup.

- **Targeted player drops & multi-user private pre-releases**: when signed in to your `viper-mods.com` account, private test builds or unlisted pre-release mods assigned to your `@username` appear automatically inside the launcher (top banner + **Private Pre-Release Access** cards in the Marketplace), complete with authenticated thumbnails, SHA-256 verification, 1-click install, and automatic backup of any previous version for instant rollback in **Installed Mods**.
- **Anti-bypass delivery & admin controls**: private pre-release mods never appear in `mods.json`, `store-v1.toml`, or public routes; DLLs, UIs, and thumbnails require a verified allowlisted session with `Cache-Control: private, no-store` headers and support live adding/removing testers or revoking access immediately.

## v0.3.2 - 2026-12-13
> VIper now loads automatically into Clancy (`clancy.exe` / `Clancy Launcher.exe`) via `%LOCALAPPDATA%\clancy\mods`, whether you start the game from Clancy Launcher or through VIper. Picking `Clancy Launcher.exe` now runs `bin\clancy.exe` with Clancy's own environment (including `CLANCY_SDL_PATH`, upscaler folders, and `CLANCY_DATA_DIR`).

- **Clancy (`clancy-larp`) loader support**: detects `clancy.exe` via its `clancy::mods` / `CLANCY_NO_MODS` loader markers, installs `viper_asi.dll` into `%LOCALAPPDATA%\clancy\mods`, and maps `Clancy Launcher.exe` to `bin\clancy.exe` (or a sibling `clancy.exe`).
- **Clancy launch environment & naming**: launches `clancy.exe` with `run "<game>" --execute` (plus `--console series-s` and `CLANCY_FRAME_RATE=30` in Performance Mode), sets `CLANCY_GAME_DIR`, `CLANCY_SDL_PATH`, `CLANCY_DLSS_PATH`, `CLANCY_FSR_PATH`, `CLANCY_XESS_PATH`, `CLANCY_STREAMLINE_DIR`, `CLANCY_CACHE_DIR`, and `CLANCY_DATA_DIR` while keeping Clancy's own data folder separate from VIper's shared `LARP_DATA_DIR`, displays "Clancy" ahead of "LARP" for paths like `Clancy-larp\bin\clancy.exe`, tracks `clancy.exe` restarts, and collects Clancy crash logs for beta testers.

## v0.3.1 - 2026-12-13
> Mod authors can now choose between Open Source and Closed Source when uploading or editing a mod in the launcher, with a clear notice when publishing closed-source mods. Security notices now appear only to the mod's author inside My Mods rather than publicly in the Marketplace.

- **Closed Source mod uploads & editing**: added an **Open Source / Closed Source** selector to both **Upload Mod** and **My Mods** edit modals. Closed-source mods no longer require a GitHub repository URL and show the notice *"Other developers won't be able to improve this mod if it's closed source."*
- **Private author security notices**: moderator security notices are now shown exclusively to the mod's author inside **My Mods** and never displayed publicly on Marketplace cards or details.
- **Updated VIper modding skill**: documented Open Source vs Closed Source options for `POST /suggestions`, `POST /api/dev/mods/<id>`, and `scripts/publish-mod.sh --closed-source`.

## v0.3.0 - 2026-12-13
> VIper now loads into the emulator or launcher you already use (VIctory, Darner, LARP, VODKA, ReVIctory, FoxHound and more) without ever modifying your game executable. Mods, settings, logs and shared saves live in one place (`%LOCALAPPDATA%\VIper`), the launcher opens automatically beside games you start yourself, and the in-game mod menu has a larger new look.

Everything from 0.3.0-beta.1 through beta.11 (full details under each beta below), in short:

- **No-patch runtime loader**: VIper installs its loader into your runtimes' mods folders (including VODKA's sibling `mods` folder) or as an `xinput1_4.dll` proxy beside runtimes without one, leaving `game_scarlett_master.exe` completely untouched. Start the game from your own emulator or launcher directly; VIper opens beside it with "Running from <runtime>", your mods, store and settings, and shows a short in-game loaded notice.
- **One folder for mods & shared saves (`%LOCALAPPDATA%\VIper`)**: mods, settings, logs, rollback and shared saves live together across every runtime, with automatic migration from 0.2 game folders (originals kept) and safe slot-by-slot save import that never overwrites a newer save or copies game data.
- **New in-game mod menu & built-in Default Mod (`0.3.0`)**: redesigned 1.5×-scaled Scaleform menu with viper-mods.com banner, Tektur font, gliding highlight, breadcrumbs, switches, larger fonts, and keyboard/controller key hints (View + D-pad down default controller chord, settable).
- **VODKA & custom runtime polish**: supports picking `vodka-launcher.exe`, CLI `--runtime <vodka.exe>`, VODKA's `prepare-shaders --pipelines` and cache clearing, automatic `run`/`play` subcommands for bare custom runtimes, and clean handling of LARP/VODKA window closes and `.cmd`/shell wrappers.
- **viper-mods.com accounts, paid mods & launcher UX**: sign in inside the launcher (session token stored in Windows Credential Manager) for paid store mods and optional username-linked beta logs; folder picker, pasted path and drag-and-drop game detection; download progress bars for large downloads; multi-author Marketplace credits and socials.

## v0.3.0-beta.11 - 2026-12-13
> The new in-game mod menu is now 1.5x larger with bigger, easier-to-read text across every title, row, description, and key hint. The built-in Default Mod and Keyboard & Mouse mod have been rebuilt with the larger menu.

- **Larger mod menu (1.5x scale & bigger fonts)**: scaled the in-game menu up from 0.62 to 0.93 (506 px → 759 px wide at 1080p) with tighter margins and row spacing so 10 rows, a 4-line description, and the 2-line footer still fit cleanly inside 1080p, and bumped font sizes across titles, counters, breadcrumbs/search, rows, details, descriptions, and footer hints.
- **Built-in Default Mod (`0.3.0-beta.11`) & K&M**: rebuilt with the updated menu movie so beta testers automatically receive the larger menu on next start.

## v0.3.0-beta.10 - 2026-12-13
> You can now sign in to (or create) your viper-mods.com account directly inside the 0.3 beta launcher, including support for paid store mods. When signed in as a Beta Tester, automatic session and crash logs are now linked to your verified `@username` so support can look up your logs immediately.

- **viper-mods.com player accounts & paid mods**: sign in or create an account from the sidebar drawer or Mod Store tab. Your session token is stored securely in Windows Credential Manager (`VIper/account-session`), sent to `viper-mods.com` only via `curl` stdin (never on the command line or to the UI), and unlocks paid store mod downloads and ownership sync.
- **Username-linked automatic beta logs**: when Beta Tester is enabled and you are signed in, automatic post-session and UI-failure beta-log uploads authenticate with your session token so the server records your verified `@username` alongside the anonymized client ID (never trusting unverified client-supplied usernames; signed-out uploads continue anonymously).
- **Improved beta log collection & redaction**: collects up to the 12 newest `mods/*.log` files alongside `viper-core.log`, runtime `crashes.log`, `viper.log`, and `launcher.log` within the 240 KB cap, and redacts Unix `/home/` and `/Users/` paths in addition to Windows user paths and developer tokens.

## v0.3.0-beta.9 - 2026-12-13
> The new mod menu now opens reliably in-game (fixing the invisible menu on F4 in the 0.3 Default Mod). VODKA's `--runtime` CLI launch and Bake/Clear Shaders buttons now work with VODKA's own commands and folders, and custom `.cmd`/shell wrapper scripts no longer trigger a false "can't load into cmd.exe" warning.

- **New mod menu & Default Mod (0.3.0-beta.9)**: replaced the menu banner's JPEG tag (which GTA VI's Scaleform does not decode) with lossless paletted RGBA (`DefineBitsLossless2`) and removed the `defaultTextFormat` read that could crash Scaleform, fixing `"the movie didn't take the update"` on F4. Rebuilt the bundled Default Mod so beta testers get the working menu on next start.
- **VODKA CLI `--runtime`**: `viper --runtime <vodka.exe>` now absolutizes relative paths (and resolves names on `PATH`) before changing into the game folder, and includes the `--runtime` executable in the loader pass so `<vodka_dir>\mods\viper_asi.dll` is installed even for one-off builds.
- **VODKA Bake & Clear Shaders**: **Bake Shaders** now runs `vodka.exe prepare-shaders "<game_dir>" --pipelines` with VODKA's `LARP_*` launcher environment (also unwrapping `vodka-launcher.exe`), and **Clear Shaders** uses VODKA's cache directory fallback instead of VIctory's.
- **Custom shell/script wrappers**: custom commands invoking `cmd.exe`, PowerShell, or `.cmd`/`.bat`/`.ps1` wrappers no longer show a false-positive `"VIper can't load into cmd.exe yet"` notice.

## v0.3.0-beta.8 - 2026-12-13
> VIper now gets into VODKA: it goes into VODKA's own mods folder, also when you picked VODKA's launcher. When VIper can't get into a runtime, the launcher says so instead of starting the game quietly without mods.

- **VODKA**: VIper puts its loader into the `mods` folder beside `vodka.exe`, VODKA's own mods folder. It finds VODKA from the runtime you picked (also `vodka-launcher.exe`), from a game VIper ran in, or from VODKA's installer. Before, nothing was placed for VODKA, so the game started without mods.
- **VODKA's launcher picked as the runtime**: VIper starts `vodka.exe` beside it with `run <game> --execute` and the launcher's settings. It used to run `vodka-launcher.exe play <game>`, which VODKA doesn't have.
- **No way in**: starting a runtime VIper can't load into shows "VIper can't load into <runtime> yet: the game starts without mods."

## v0.3.0-beta.7 - 2026-12-12
> A custom runtime added as just its program (VODKA, for one) starts again: VIper gives it the command its own launcher would. Closing the game's window under LARP or VODKA no longer counts as a crash.

- **Custom runtimes**: a custom runtime whose command is only the runtime's program now starts the way that runtime's own launcher starts it. VODKA gets `run <game> --execute` with its launcher's settings (it stopped with "unrecognized subcommand"), LARP and ReVIctory `run <game> --execute`, Leila, VIctory and Darner `play <game>`. A command with `{exe}`, or with arguments of its own, is used exactly as written, as before.
- **Closing the game**: LARP, LARP (AMD), VODKA and Leila end with exit code 1 when you close the game's window ("game window handle is no longer valid"). The launcher now treats that as the game being closed: no crash message and no crash report.

## v0.3.0-beta.6 - 2026-12-12
> Finding your game is easier: pick the game's folder instead of the .exe, paste its path, or drop the folder onto the launcher, and VIper finds game_scarlett_master.exe inside it. When the launcher can't find the game, it says where it looked.

- **Picking the game**: next to "Choose game exe file" there is "Select game folder" (you can paste a folder path into its Folder box) and a field "…or paste the game folder / .exe path". Any of them takes the .exe, the game's folder, or any file or folder inside it: VIper searches that folder and up to three levels below it, then the folder above it, and skips VIper's own mods and runtime folders. Dropping the folder or the .exe onto the launcher window works the same way while no game is set. If nothing usable is there, the launcher says so under the field. In all 29 languages.
- **Install statistics** (only for installs from the zip, as before): the launcher also reports how it found the game (by itself, the saved path, the picker, a folder, or the game already running) and, when it is closed before a game was started, the step it was on (for example waiting for the game .exe, or how many MB of a runtime download had arrived). No paths or names are sent.

## v0.3.0-beta.5 - 2026-12-12
> Beta testers keep the Default Mod built for 0.3: the launcher no longer swaps it for the store's older 0.2 build, so the new mod menu look and the 0.3 mod folder apply to the trainer too. Stable players keep the store's Default Mod as before.

- **Default Mod (built in, 0.3.0-beta.5)**: built on this version's SDK, with everything from the store's current Default Mod (21 languages, the cheats policy of a multiplayer host). Its version is above the store's 0.2 releases, so the launcher keeps it, and a store copy a beta.3 or beta.4 launcher put in the mods folder is replaced by it on the next start. It keeps its settings and log in `%LOCALAPPDATA%\VIper` and shows the new menu.

## v0.3.0-beta.4 - 2026-12-12
> Importing saves only ever copies real saves: beta.3 offered a runtime's game folder as a save folder and could copy the game's own data (tens of GB) into the VIper folder until the disk was full. Error messages are no longer hidden behind the side bar.

- **Saves**: a folder is offered for import only when it holds save slots (the runtimes' `<title>\saves` layout), and an import never copies a folder whole any more. Beta.3 listed the `data` folder beside each runtime it knew; for a runtime kept in the game folder (Darner beside `game_scarlett_master.exe`) that is the game's own data, 58 GB of map files, and "Import" filled the drive.
- **Messages**: the notice at the bottom of the window is drawn above the side bar, and a long message wraps instead of running under it.

## v0.3.0-beta.3 - 2026-12-12
> Your saves live in one VIper folder for every runtime, also when you start the game from your own launcher, and VIper brings in your saves from every runtime's folder (ReVIctory's too), never putting an older save over a newer one. When you start the game from your own emulator or launcher, the VIper launcher opens beside it with your mods, the store and settings, and a short notice in the game says VIper is loaded. The mod menu has a new look.

- **One save folder**: `%LOCALAPPDATA%\VIper\data` for every runtime. VIper sets `VICTORY_DATA_DIR`, `DARNER_DATA_DIR` and `LARP_DATA_DIR` for your Windows user, so a runtime you start yourself uses it too; one you set yourself is kept. With "Share saves" off, each runtime keeps its own folder again.
- **Your saves brought over**: at install and at every start, VIper copies the saves from each runtime's own folder (VIctory, ReVIctory's `revictory\data`, FoxHound, Darner, LARP, LARP packages, `runtimes\...\data` in the game folder, data folders beside runtimes you added) into VIper's folder, save slot by save slot, the later save winning, after backing up any save it replaces. When an older save has far more play behind it than the newer one (a new game's first autosave against a long save), the Saves section shows both with "Use that save", and your choice sticks.
- **ReVIctory's saves**: with "Share saves" off, ReVIctory used VIctory's folder, so its saves looked reset; it uses its own `revictory\data` now.
- **Your runtimes** shows where each runtime keeps its saves; the Saves section shows what was copied in from where.
- **The launcher beside a game you started yourself**: starting the game from your own emulator or launcher opens the VIper launcher next to it (or switches an open one to that game), with "Running from <runtime>", your mods, the store and the settings. It knows the game already: no game picker, no runtime selector. Play brings the game to the front.
- **In-game notice**: "VIper loaded · N mods · F4 for the menu" when you get into the game, in your language.
- New mod menu look: viper-mods.com banner, Tektur font, neon highlight that glides between rows, a HOME > PAGE path line, on/off switches, and key hints for keyboard or controller.
- The built-in Default Mod is built on this version (the new menu; its settings and log in the VIper folder).
- Wording: the launch step is "Checking the emulator", and "Putting VIper into your runtime and checking your mods".

## v0.3.0-beta.2 - 2026-12-12
> Big downloads, like a runtime the launcher fetches for you, now show a progress bar with how many MB arrived, instead of a status line that sits still for minutes. The notice at the top of the launcher now says what it means: you can start the game from any emulator or launcher directly, viper.exe isn't needed for that.

- **Download progress**: every download over 1 MB (a runtime such as ReVIctory, about 170 MB; a big mod) shows a bar under the status line in the Status card, with "received / total MB" and a percentage when the size is known (signed files), or a moving bar with the MB so far.
- **Notice**: when viper.exe started the game, the notice sits above the launcher card, across its width, and reads "You can launch the game using any emulator / launcher, directly, you don't have to run viper.exe", in all 29 languages.

## v0.3.0-beta.1 - 2026-12-12
> VIper now loads into the runtime you already use (VIctory, Darner, LARP, ReVIctory and more): start the game from your own launcher, and your game files are never changed. Your mods, their settings and logs move to %LOCALAPPDATA%\VIper, one place for every runtime; viper.exe shows which runtimes VIper is in and "Running from ..." while you play. The controller chord for mod menus is now View + D-pad down (settable).

- **VIper in your own runtime**: VIper no longer writes a patched copy of the game. A small loader goes where each runtime loads mods: `viper_asi.dll` in VIctory's, FoxHound's and Ocean Drive's `%LOCALAPPDATA%\victory\mods`, Darner's `darner\mods` and LARP's `%LOCALAPPDATA%\larp\mods`; for runtimes without a mods folder (ReVIctory, VIctory-xmem, VODKA) an `xinput1_4.dll` beside the runtime that forwards the controller to Windows' own (never put over somebody else's). In the game it loads every mod in `%LOCALAPPDATA%\VIper\mods`, checks the game build first and stays out of an unsupported one (the game then runs without mods, and the launcher says so).
- **Darner**: Darner loads its mods folder only with `DARNER_MODS=1`; VIper sets it for you. If Darner's log shows the mods stayed off anyway, VIper switches Darner to `xinput1_4.dll` by itself.
- **Your runtimes** (Settings): every runtime VIper found, how VIper gets into it, a switch to turn VIper off for one, the result of its last start, and "Find my folder" for one VIper didn't find. While a game runs, the launcher shows "Running from <runtime> · game build OK · mods loaded: N".
- **One mods folder for every runtime**: mods, their key bindings, settings, saved data, models, logs and `viper.toml` live in `%LOCALAPPDATA%\VIper`. On the first start VIper copies them over from your game folder (checked file by file; the originals stay). Mods built before this version keep using the game folder until they are rebuilt.
- **viper.exe is optional**: `install.bat`, `update.bat` and the launcher put the loader in place (also `viper.exe install`). Starting the game from viper.exe still works, through the same loader, but we recommend your own launcher.
- **Removed**: the patched `<game>.viper` copy, the `viper-patch` program and `viper patch`.
- **Controller menu chord**: `pad_menu_chord` under `[viper]` in `viper.toml` sets the buttons held to open and close the mod menus: two or more of A, B, X, Y, LB, RB, L3, R3, View, Menu and the D-pad (`"View+DPadDown"` by default, `"L3+R3"` for the old chord, `"LB+RB+DPadUp"`, `"View+Menu"`, ...; PlayStation names work too). Once all of them are down the game's controls are blocked until they are let go, so the held buttons do nothing in the game; with L3 + R3 a short press still reaches the game (focus mode). Held together, chord buttons never move the cursor in a menu.
- Every mod built on this version uses the chord of the mod hosting the menus, so one `viper.toml` decides for all of them. Mods built on older versions open only on L3 + R3 and need a rebuild to follow the setting.
- **No more double presses in mod menus**: with several mods, a short press of an arrow key, Enter, the D-pad or A / Cross could count twice (moving two rows, or selecting and then closing). The mod hosting the menus copied the controller onto the shared bus for older mods, and the open menu read that copy too, a moment after the real press had ended. The host now copies it only while a mod from before controller menus is running, and mods on this version ignore the copy when they read the controller themselves. One updated mod with a menu is enough to stop it for every menu.

## v0.2.27-beta.1 - 2026-12-12
> When the game doesn't show its window, the launcher now stays open and says so instead of closing after two minutes, and it keeps waiting when the game restarts itself. The two previous launcher logs are kept, so a failed start is never wiped by the next one.

- **No more vanishing launcher**: after Play the launcher closed itself as soon as the game's window came up, or after 120 s regardless. With a runtime that took longer or got stuck before its window (seen with LARP on an RTX 5090: "Launching", then the window closed, a process stayed and no game came), the player was left with nothing on screen and nothing in the log. The launcher now closes only once a game window shows, says "The game hasn't shown a window yet" after 120 s, and writes a line to launcher.log every 30 s naming the runtime's processes.
- **Games that restart themselves**: LARP and its forks end their process and start a new one when the game asks to restart (`XLaunchNewGame`). VIper took that for the end of the game; it now finds the new process, waits for it, and also looks for the game's window there.
- **Launcher logs are kept**: `launcher.log` starts afresh on every start, and the previous two runs are kept as `launcher.prev.log` and `launcher.prev2.log` (a runtime still running keeps writing into its run's file). The first line now gives the time, the process, the process that started it and the command line.

## v0.2.26 - 2026-12-12
> VIper runs with VODKA, mods included, and the launcher speaks 29 languages with a Game language picker for the game itself. Shared saves never put an older save over a newer one, the launcher falls back to mirrors when viper-mods.com is blocked, and you can roll a mod back or get its beta versions. A new zip install gets past browsers that hold back viper.exe, and a launcher whose page can't show says why and still offers updates.

Everything from 0.2.26-beta.1 to beta.9 (details under each beta below), in short:

- **VODKA with mods**: VODKA builds start the way their own launcher starts them, and modded launches no longer crash with "device removed": VIper writes the mods' code and data as separate sections (the game's header grows to make room, up to 39 mods), and patches all four pieces of VODKA's build check. Found and fixed by KucaMeow.
- **Leila runtime**: started the way its own launcher starts it.
- **Launcher in 29 languages** (Settings → Language), one language for VIper and translated mods, and a **Game language picker** that runs the game in any of its 13 languages, Japanese included.
- **Shared saves sync slot by slot**: an older save never replaces a newer one, and every replaced slot is backed up first.
- **Mirror fallback** when viper-mods.com is blocked, **mod rollback and pins**, **beta versions per mod**, a scrolling mod details window, status pills and search in Mod Settings, one row per store mod, and Update always ends on the catalog's version.
- **Frame-generation crashes say so** in the launcher.
- **Zip install**: `VIper-<version>-install.zip` (install.bat, update.bat, README.txt) downloads and checks the launcher, adds shortcuts and starts it.
- **The launcher page always shows or explains itself**: it loads through `viper://` (beta.3's blank window), a page that doesn't come up in 15 s switches to the plain window with an Update button, and WebView2 errors go to launcher.log.
- **Known-bad versions**: a signed list in the update document; a listed launcher (0.2.26-beta.3) moves itself to a newer good release at start.
- **Mod settings editor**: values with a trailing `# comment` are no longer re-quoted on every save, and files an older launcher mangled are read correctly again.
- Every release passes a Windows render and Defender check before it ships.

## v0.2.26-beta.9 - 2026-12-12
> Mod settings edited in the launcher no longer stop the game from starting: a value followed by a `# comment` was saved with an extra layer of quotes on every save, until the launcher refused the key ("unknown key name"). Files already broken that way are read correctly again, nothing to do.

- **Mod settings editor**: the launcher's editor read `menu = "F9"   # Open the menu` as the whole text after `=`, quotes and comment included, and wrote it back quoted, one more escaped layer per save (`"\"F9\"   # Open the menu"`). The launcher then refused to start the game with "unknown key name" (seen by players of the zip install, 2026-12-12). The editor and the mod pages' `viperMod` settings now read values the way VIper does (`"..."` with escapes, `'...'`, bare values, trailing `# comments`).
- **Broken files heal**: VIper's config reader unwraps a value the old editor quoted again, however many layers deep, so a `mods/*.toml` saved by an older launcher works without editing it.

## v0.2.26-beta.8 - 2026-12-12
> VIper can now be installed from a small zip: install.bat downloads the launcher, checks it, adds a VIper shortcut and starts it, so browsers no longer hold back a bare viper.exe. Launchers installed this way report how far the install got (launcher started, game started, a crash) without any personal data.

- **Zip install**: `VIper-<version>-install.zip` on the GitHub release holds only `install.bat`, `update.bat` and `README.txt` (no program inside). `install.bat` downloads `viper.exe` from the same release with Windows' own curl into `%LOCALAPPDATA%\VIper`, checks its SHA-256 against the hash baked in when the zip was made, adds "VIper" shortcuts to the Desktop and the Start menu, and starts it. No questions and no admin rights; a launcher already there is kept (it updates itself). If a step fails it names the step and links the direct download (viper-mods.com/download/exe). `update.bat` runs `viper.exe update`, or downloads the launcher again when it is missing.
- **Install funnel**: install.bat writes `%LOCALAPPDATA%\VIper\install.toml` with a random install id. The zip's scripts and a launcher that finds that file send a few stage events to viper-mods.com (`bat_open`, `bat_done`, `launcher_start`, `game_start`, `launcher_fatal`, `game_crash` with the exit code), each at most once per run, in the background with a 5 s limit, never holding up the window or the game. Nothing else is sent: no IP is stored, paths in a reason are stripped of user names, and a launcher without install.toml sends nothing.

## v0.2.26-beta.7 - 2026-12-12
> VODKA no longer crashes with mods, now also with several mods (and VIper always links at least two: your mod plus the built-in Keyboard & Mouse). Thanks again to KucaMeow, who found the cause.

- **The VODKA fix now applies with several mods**: beta.6 wrote the mods' code and data as separate `.viper` sections only while the game's header had room for them, which was only enough for one mod, so with the built-in Keyboard & Mouse it fell back to one executable section and VODKA still crashed. VIper now makes room by growing the game's header (the game's data moves up in the file, its addresses stay the same), so the mods' data is never marked executable, with up to 39 mods. Found and diagnosed by KucaMeow.

## v0.2.26-beta.6 - 2026-12-12
> VODKA no longer crashes with mods: VIper's code and data now sit in separate sections, so VODKA's start-up scan of the game's code doesn't misread mod data and finishes its setup (recording threads 8, DLSS frame generation works). Found and fixed by KucaMeow.

- **VODKA with mods** (found and fixed by KucaMeow): VODKA crashed with "device removed" (0x887A0001) 20-50 s into every modded launch. VIper wrote the mods, the trampoline and its tables into one section marked executable; at start-up VODKA scans every executable byte of the game to grow its recording-thread arrays (5 to 8), decoded mod data and VIper's tables as instructions, gave up on that setup ("the title's arrays not moved") and the GPU failed once DLSS started. VIper now writes `.viper` as consecutive sections: the mods' code and the trampoline are executable, the mods' data and VIper's tables are not, each on its own page. A game header without room for the extra section headers keeps the old single section.
- **VODKA's build check**: VODKA keeps the retail build hash as reversed halves, and VIper patched only its first 16 characters. All four 16-character pieces are now replaced, wherever and however they're stored; runtime copies patched by an older VIper are made again (`.viper-rt-…-p2`).

## v0.2.26-beta.5 - 2026-12-11
> A launcher whose page doesn't show now says why in launcher.log and switches to the plain window, which has an Update button. A version marked known-bad moves itself to a newer good one at start. Every release now passes a Windows render and Defender check before it ships.

- **No more silent blank windows**: when WebView2 can't start, launcher.log names the error and the WebView2 version. When the page doesn't report that it rendered within 15 seconds, the launcher logs why, sends the logs (Beta Testers), and switches to the plain window instead of staying blank.
- **The plain window can update itself**: it shows an "Update to vX" button whenever a newer launcher is offered.
- **Known-bad versions**: the signed update manifest can list broken launcher versions. A copy running one moves to the newest good release for its channel at start, before any window opens, and says so ("VIper updated from vX (a known-bad version) to vY"). If no fixed version exists yet, it warns instead. Never with a game running, never a downgrade; every other update stays click-to-apply.
- **Release gate**: every launcher is checked on a real Windows PC before upload: its page must render in WebView2 (`viper.exe --self-test-ui`), `--self-test` must pass, and Defender must find nothing.

## v0.2.26-beta.4 - 2026-12-11
> Fixes the blank launcher window in 0.2.26-beta.3: the translated launcher page was too big for the way VIper handed it to WebView2. Everything from beta.3 is kept: the launcher in 29 languages and the Game language picker.

- **No more blank window**: the launcher page (2.2 MB with its 29 languages) went to WebView2 as an inline page, which WebView2 refuses above 2 MB, so beta.3 showed an empty window. VIper now serves the page from its own `viper://` address, which has no size limit.

## v0.2.26-beta.3 - 2026-12-11
> The launcher speaks 29 languages: pick one in Settings (Auto follows Windows), and VIper's own in-game text and every translated mod's menus follow it. A Game language picker runs the game itself in any of its 13 languages, Japanese included.

- **Launcher in 29 languages**: Settings → Language (Auto uses the Windows display language). Every page, dialog, toast and the launcher's own messages are translated, with fonts for Japanese, Korean, Chinese, Thai, Hindi, Arabic and Hebrew.
- **One language for VIper and mods**: the choice is written to `language` under `[viper]`, so VIper's in-game text, the Default Mod, Waypoint and every mod that ships translations use it too.
- **Game language picker**: runs the game itself (text, subtitles, fonts) in any of its 13 languages, Japanese included (`game_language` under `[viper]`).

## v0.2.26-beta.2 - 2026-12-11
> Shared saves never put an older save over a newer one again. When viper-mods.com is blocked, the launcher uses its mirrors, Leila builds start like their own launcher starts them, and you can roll a mod back or get its beta versions. The mod details window scrolls, and mod tiles show clear status pills.

- **Shared saves sync slot by slot**: with Shared saves on, the launch-time sync compared folders by their newest file of any kind, so a launcher writing a settings file or a cache could make an older save replace a newer one. Saves are now compared one slot at a time by the save time in the slot itself; an older save never replaces a newer one, every replaced slot is backed up first, launcher data folders of other runtimes (Vodka, Leila) are skipped, and file times are kept.
- **Mirror fallback**: when the connection to viper-mods.com is blocked or reset (some internet providers break its TLS handshake), the store index, the Marketplace list and the launcher's own updates come from the GitLab, GitHub and Codeberg mirrors, each checked exactly like the primary. A failed download says which hosts it tried.
- **Leila runtime**: a Leila build is recognised and started the way its own launcher starts it (its unpacked engine, console, resolution, DLSS, frame generation and FPS from its settings), instead of as a 4K Series X with no upscaler.
- **Mod rollback and pins**: VIper keeps the last two builds of every mod it replaces; Roll back restores the previous one (checked against its recorded hash) and pins the mod, so it gets no update until you unpin it.
- **Beta versions per mod**: a mod's "Get beta versions" setting offers its test builds when the author publishes one; everyone else stays on the stable build.
- **Mod details scroll**: a long description no longer pushes Install / Update / Remove out of the window; the details scroll and the buttons stay in view.
- **Status pills and search**: mod tiles show Installed, Update, Disabled, Pinned, Beta, Replaced and Skipped as labelled pills, and Mod Settings gets a search box (name, file, author, tags and the old names of merged mods).

## v0.2.26-beta.1 - 2026-12-11
> VODKA builds start the way their own launcher starts them, so they no longer crash at launch through VIper. A store mod is never listed twice and Update always ends on the catalog's version, and a crash caused by frame generation now says so.

- **VODKA runtime**: a VODKA build (the LARP fork with `vodka-launcher.exe`) is recognised and started with its own launcher's settings from `launcher-config.json`: its data, cache and side folders, bindings, launch options, console (Series S), budgets and `-skipToIIS`. Its own data folder (saves and `settings.ini`) is kept, never swapped for VIper's shared one, and the patched copy VIper runs sees every file and folder beside the original runtime (streamline, `SDL3.dll`, `bindings.ini`).
- **One row per store mod**: a mod with both an enabled and a disabled copy in the mods folder is listed once (the copy you use); installs and updates replace that copy and remove the stale second one.
- **Update ends on the catalog version**: when the signed store index lags the catalog, Update and reinstall install the catalog's build, so the "update available" badge clears.
- **Frame-generation crashes say so**: when the game stops after a GPU failure (device removed) and frame generation was on (forced by an MFG Unlocker / RTXMFG, `*_MFG_UNLOCKER`, `DARNER_FSR_FRAMEGEN`, or `frame_generation` in a runtime's `settings.ini`), VIper tells you to turn frame generation off instead of the generic driver advice.

## v0.2.25 - 2026-12-10
> Mods merged into another mod are swapped for it automatically, keeping your settings and hotkeys, and VIper never offers an older version as an update. The Mod Marketplace gets filters, favorites, tags and source links, custom runtimes can be removed, LARP mods no longer stop the launch, and the full F4 Trainer 0.2.43 adds reliable vehicle seating and Characters & Warp.

Everything from the 0.2.25 betas below, as tested in beta.5:
- **Merged mods are swapped automatically**: a mod the store lists as replaced (Character Swap → Model Replacement, Call 911 → Leonida First Response, NPC Slot Unequip → Outfit Lock) is swapped for the mod that took it over, with its on/off state, settings and hotkeys. Installed replaced mods show a **Migrate** button, and **Update all** migrates them too.
- **No downgrade updates**: a mod is offered, and **Update all** applies, only a strictly newer store version, in Mod Settings and the Mod Marketplace alike. Store updates of the F4 Trainer stick, and newer ones are fetched on their own.
- **F4 Trainer 0.2.43** (Default Mod, bundled): spawned vehicles seat you once they have settled (spawning while driving places the new one 7 m ahead), names the menu font can't draw fall back to the model hash, and the Character page gains Warp to / Control Nearby Character.
- **Mod Marketplace**: filter by creator, status (Favorites, Installed, Updates Available, Not Installed) and tag; sort by Featured, Favorites first, Name or Installed first; star favorites (remembered across restarts); Official badges; Source & PRs links.
- **Custom runtimes can be removed** with the × next to them, and stay removed after a restart.
- **LARP**: LARP mods in the game's mods folder are left out with a note on where LARP looks for them instead of stopping the launch, and such DLLs get no hotkey or settings file. VIper reads LARP's `options.ini` and patches LARP's short build-hash tables.
- **The launcher keeps your setup after the game stops** with a problem (game folder, mods, key bindings), and that window has **Become Beta Tester** too.
- **Runtime names**: Auto and the sidebar footer show the runtime Play really starts (for example "Auto · ReVIctory (AMD)").
- **Performance Mode** judges the GPU with the most video memory.
- **Keyboard & Mouse**: shows its bundled version, ignores keys held for another mod's `Ctrl+`/`Alt+` hotkey, and its prompts follow your controller in menus.
- **Menu keys never clash**: past `F5`–`F12`, a newly enabled mod gets the next free modifier F-key; keys are handed out on Play too.
- **Upload form**: a GitHub source repo and a Discord username (seen only by moderators) are required.

## v0.2.25-beta.5 - 2026-12-10
> The full F4 Trainer (Default Mod 0.2.43) replaces the cut-down copy beta.3 installed, and the Mod Marketplace no longer offers an older version as an update. Favorites are remembered, the sidebar shows the runtime Play really starts, and the runtime picker is no longer covered by the sidebar.

- **Default Mod 0.2.43** is bundled (the same full trainer as the store's 0.2.42/0.2.43). The cut-down trainer beta.3 put in the mods folder is always replaced, whatever version its record claims, and VIper's own seeded copy is replaced when the bundled one has the same version but other bytes.
- **No downgrade offers in the Mod Marketplace**: its cards and the mod details window offered "Update" when the installed copy was newer than the store's (for example a bundled trainer ahead of the store); they now use the same strictly-newer check as Mod Settings and Update All. The `viper-patch store` listing does too.
- **Runtime in the sidebar**: the footer named "VIctory-NVIDIA / VIctory" whatever was selected; it now shows the runtime Play starts ("Auto · ReVIctory (AMD)", a pinned runtime or your custom one), in the main and problem windows.
- **Favorites are remembered**: the launcher's page can't use browser storage, so stars were lost on every start. They are now saved with the launcher's settings.
- **Default Mod version** reads the bundled version right after updating from 0.2.24 instead of "v0.0.0" (that copy is replaced on the next Play).
- "Keyboard & Mouse Settings" and other mod names read from a settings page show `&` instead of `&amp;`.
- A skipped DLL (not a VIper mod) no longer counts in the Mod Settings badge.
- The runtime picker and other dialogs are no longer covered by the sidebar at the default window size.

## v0.2.25-beta.4 - 2026-12-10
> The bundled F4 Trainer is the full Default Mod again (0.2.42) with the seating, font and Characters & Warp fixes, and VIper never offers an older store version as an update. Mods that aren't VIper mods are shown as skipped, custom runtimes can be removed, and the Mod Marketplace gets filters, favorites, tags and source links.

- **Default Mod 0.2.42 bundled**: beta.3 bundled an older, smaller trainer by mistake. 0.2.42 is the full Default Mod (everything 0.2.41 has) plus: spawning while driving places the vehicle 7 m ahead instead of refusing, seating waits until a spawned vehicle has settled and never retries a failed seat (#7), vehicle and weapon names the menu font can't draw show their hash (#6), and the Character page can warp to or take control of a nearby character (#8). Its source is now in the repository.
- **No downgrade "updates"**: a mod is offered (and Update all applies) only a strictly newer store version. beta.3 offered "Update to v0.2.41" for its bundled 0.2.42 and installed it. The store's Default Mod is fetched automatically only when it is newer than the copy built into this launcher, and Refresh or the problem window show the version actually installed.
- **Skipped DLLs aren't mods**: a DLL in the mods folder that isn't a VIper mod (a LARP mod, say) gets no hotkey or settings file, isn't counted among the linked mods or listed in Key Bindings, and shows as **Skipped** with where LARP mods go.
- **Remove a custom runtime**: the × next to a saved custom runtime removes it (Auto is selected again if it was the chosen one), and it stays removed after a restart.
- **Mod Marketplace**: filter by creator (Official VIper / Community), by status (Favorites, Installed, Updates Available, Not Installed) and by tag; sort by Featured, Favorites first, Name or Installed first; star mods as favorites; an Official badge; and a **Source & PRs on GitHub** button on every mod.
- **Changelog**: the update card's **Full changelog »** opens this tab at that version, and each release shows its short summary.
- **LARP**: VIper reads LARP's `options.ini` like LARP's own launcher (`stream_budget` → `--stream-budget`, `frame_rate`), enables DualSense triggers and automatic prompts unless you set them, and also patches LARP's short build-hash tables.
- **Performance Mode** judges the GPU with the most video memory (the discrete one on laptops), not the first one Windows lists.
- **Become Beta Tester** is in the window that opens after a problem too, and that window's footer names the runtime VIper starts.
- `launcher.log` starts with the VIper version, and a runtime the launcher starts can write into it.

## v0.2.25-beta.3 - 2026-12-10
> LARP mods in the game's mods folder no longer stop the launch: VIper leaves them out and tells you where LARP looks for them. After the game stops, the launcher keeps your game, mods and key bindings, and Auto shows the runtime it really starts. The F4 Trainer 0.2.42 seats you in a spawned vehicle reliably and shows vehicle names in any language.

- **LARP mods are left out, not a failed launch**: a LARP / LARPcity mod (a native DLL with an entry point and no `VIPER_LINK` export, or a 32-bit DLL) dropped into the game's `mods` folder used to stop the launch with "mod: has an entry point". VIper now skips such files, names them, and says where LARP looks for its mods; every installed managed LARP runtime gets a `Larp\mods` folder. `docs/larp-mods.md` explains how VIper and LARP mods run together.
- **The launcher remembers your setup after the game stops**: when the game stopped with a problem, the window that reports it started blank ("Select game exe", no mods, no key bindings, and Refresh didn't help). It now keeps the game folder, the installed mods, the store catalog, the runtimes and every setting.
- **Auto shows the runtime it starts**: on AMD graphics, "Auto" said Darner while it started ReVIctory (the launcher sent ReVIctory and FoxHound under different names than the page expected). The label now matches the runtime that launches.
- **Keyboard & Mouse version**: VIper's own K&M shows its bundled version (v0.1.0) from the start instead of v0.0.0, and is no longer listed as an older copy of the store's separate Keyboard and Mouse Settings fork ("v0.1.1 available").
- **K&M prompts follow your controller in menus**: pressing any controller button, the D-pad, a trigger or a stick in the pause menu or Photo Studio switches the prompts back to Xbox glyphs (Select, Back and Photo Studio kept the Enter, Backspace and R keycaps).
- **F4 Trainer 0.2.42** (bundled): a spawned vehicle seats you once it has settled and a failed seat is never retried, so you no longer end up unable to move (#7); vehicle names the menu font can't draw (Simplified Chinese and other non-Latin languages) fall back to the model name instead of boxes (#6).

## v0.2.25-beta.2 - 2026-12-10
> Mods that were merged into another mod are swapped for it automatically, keeping your settings, hotkeys and on/off state. Store updates of the F4 Trainer now stick and the launcher fetches newer ones on its own. Uploading a mod now asks for its GitHub source repo and a private Discord username.

- **Merged mods are swapped automatically**: when the signed store index lists a mod as replaced (`[[replaced]]`), the launcher installs the mod that took it over, carries over its on/off state, settings and hotkeys (renamed actions included), removes the old store copy and tells you once ("X is now part of Y"). A copy a launcher of 0.2.24 or older moved to `mods/.disabled/` is swapped too. Your own builds are never touched.
- **Migrate to the replacement**: an installed mod the catalog replaced shows "Replaced by ..." with a **Migrate** button, and **Update all** migrates it too. Replaced mods are no longer offered in the Mod Marketplace.
- **Upload form**: a GitHub source repo and a Discord username (seen only by moderators) are required, and a new mod needs a thumbnail. Author GitHub is filled in from the repo's owner; the Discord/X/website link fields are gone. My Mods asks for a GitHub source when you edit a mod that has none.
- **Store updates of built-in mods are kept**: 0.2.24 treated any `viper_trainer.dll` whose SHA-256 appeared in `mods/.viper-marketplace.json` as its own bundled copy and replaced it with the bundled Trainer 0.2.38 on every Play, so updating to the store's 0.2.40 never stuck ("v0.2.40-old (v0.2.40 available)"). A copy installed from the Marketplace or the signed store is now replaced only when the bundled version is strictly newer than the recorded one, and the built-in state file records the bundled version.
- **Automatic Trainer update**: when the Marketplace catalog loads, a store version of the F4 Trainer (Default Mod) that is strictly newer than VIper's own copy is downloaded and installed (once per version per session). A player's own build or a disabled copy is never touched, and the built-in Keyboard & Mouse mod is never replaced automatically.
- **Correct installed version**: the Mods tab shows the version of VIper's bundled built-in copy (for example `v0.2.38 (v0.2.40 available)`) instead of `v0.2.40-old`.
- **Menu keys never clash**: once `F5`–`F12` are all taken, a newly enabled mod gets the next free `Shift+`, `Ctrl+`, `Alt+` or `Ctrl+Shift+` F-key instead of falling back to its compiled default (several mods compile `F10`). Keys are now also handed out when you press Play, not only when the Mods tab loads, and the launcher skips keys our store mods bind by default for other actions. A key that is already set, by the launcher or by you, is never changed.
- Bundles the same Trainer 0.2.38 as 0.2.24. The built-in Keyboard & Mouse is rebuilt on this SDK: it ignores the keys of another mod's chord while they are held, so holding Ctrl for a `Ctrl+` hotkey no longer makes the player dive.
- **Mod menus**: the text fitting tried in 9d713180 is withdrawn; a player saw the game crash with a "device removed" error whenever a menu built on it opened, so menus are back to the 0.2.24 movie.
- **Hotkey chords are marked for input mods** (SDK): when a mod's chord fires (`Ctrl+F9`), its key and modifiers are marked on the mods' shared bus until each is released, so Keyboard & Mouse can ignore them meanwhile (`viper::input::chord_held`). The mark lives in the bus's spare room: mods on older SDKs share the same bus and simply never mark their chords.

## v0.2.24 - 2026-12-08
> Saves are now shared across VIctory, Darner and LARP, with a new Saves manager in Settings. You can set custom runtime flags and environment variables right from Settings. LARP gets Series S Performance Mode and a PlayStation touchpad fix, and the F4 Trainer adds Max All Stats and Infinite Focus.

- **Unified Saves Across All Runtimes & Saves Manager**: Added a **Saves** card in Settings with **Share Saves Across Runtimes** (enabled by default, unifying `VICTORY_DATA_DIR`, `DARNER_DATA_DIR`, and `LARP_DATA_DIR` at `%LOCALAPPDATA%\VIper\data` and automatically backing up & syncing any strictly newer save from VIctory/Darner/LARP/custom folders on launch), plus **Open Folder**, **Scan / Refresh**, and **Import from Folder…** (with automatic timestamped backups before importing).
- **Custom Runtime Settings (Extra CLI Flags & Env Vars)**: Added a **Custom Runtime Settings** card in Settings to configure custom `KEY=VALUE` environment variables (`VICTORY_*`, `DARNER_*`, `LARP_*`) and extra CLI arguments directly from the launcher GUI.
- **LARP Series S Performance Mode & External LARP Input Fix**: Performance Mode now passes `--console series-s` automatically for both managed and direct `larp.exe` launches, and external `larp.exe` runtimes no longer inherit VIctory-NVIDIA's `VICTORY_MOUSE_CAPTURE` / `VICTORY_MOUSE_WARP` / `VICTORY_DUALSENSE` variables (fixing PlayStation controller touchpad cursor glitches).
- **Custom Runtime Path Quoting Fix**: Fixed Windows `cmd /C` quote-stripping when a Custom Runtime command contains both a quoted path with spaces and a quoted game executable path.
- **Default Mod v0.2.38**: Updated the bundled F4 Trainer with **Player → Max All Stats** and **Player → Infinite Focus**.

## v0.2.23 - 2026-12-07
> LARP and LARP (AMD) join the Runtime Picker, and a new Key Bindings tab lets you rebind mod hotkeys. The launcher now starts instantly with background update checks and an Offline Mode. Darner shaders are kept across mod updates, and a new Changelog tab shows release history.

- **Managed LARP & LARP (AMD) Runtimes**: Added **LARP** (`larpcity/larp` v1.2.3) and **LARP (AMD)** (`iceboerg00/larp-amd` v2026.12.06-amd-4.5.1) directly to the launcher Runtime Picker (hosted on `viper-mods.com`), automatically wiring `LARP_CACHE_DIR`, `LARP_DATA_DIR`, `LARP_DLSS_PATH`, `LARP_FSR_PATH`, `LARP_SHADER_REPLACE`, and `LARP_SDL_PATH` (alongside `DLSS_PATH`, `DLSSG_PATH`, and `FSR_PATH`) for both managed and custom LARP runtimes.
- **Beta Diagnostic Log Auto-Upload**: Beta clients automatically upload redacted `launcher.log`, `viper.log`, and recent per-mod logs (24-hour retention, 256 KB cap) after game exit/crash to speed up debugging and mod testing.
- **Key Bindings Tab**: Added a dedicated **Key Bindings** tab to the launcher sidebar to view, rebind, reset, or auto-assign `F5`–`F12` menu and action hotkeys across all installed mods without hand-editing TOML files.
- **Keep Darner Shaders Across Mod Updates**: Skips creating per-mod-hash temporary runtime `.exe` copies on runtimes that natively honor `DARNER_ALLOW_MODDED=1` / `VICTORY_ALLOW_MODDED=1`, preventing Darner & GPU driver shader caches from rebuilding whenever a mod DLL changes.
- **Instant Startup & Offline Mode**: Loads your saved game `.exe` immediately on startup, runs update checks asynchronously in the background so **Play** is never blocked by `"Looking for a newer VIper..."`, and adds an **Offline Mode** toggle in Settings (and `--offline` CLI flag).
- **My Mods Rejected Notices & Security Banners**: Shows rejected submissions with moderator notes and a Dismiss button in **My Mods**, and displays non-blocking **Security Notice** banners on Marketplace mod pages when applicable.
- **Automatic Default Mod Self-Healing**: Automatically detects and repairs missing or corrupted built-in Default Mod files on launch so the Trainer, Keyboard & Mouse glyphs, and Hot Loader always stay healthy.
- **Darner Hot-Reload Fallback**: Added an automatic fallback when Darner hot-reload hits a busy handle or transient error, preventing launch stalls.
- **Program Files Error 5 Guidance & Stale-Cache Retry**: Surfaces clear remediation guidance when Windows blocks writes under `Program Files` (`Error 5: Access Denied`), and automatically retries stale cache responses during updates and mod installs.
- **Changelog Tab & Default Mod v0.2.32**: Added a live **Changelog** tab to the launcher (backed by `viper-mods.com/changelog.json` with an offline embedded fallback) and updated the bundled Default Mod to `v0.2.32` (engine-level Never Wanted runtime patch, native `SET_EVERYONE_IGNORE_PLAYER` perception/detection ignore flags, fixed weapon categories, and `F4` / `M` menu defaults).

## v0.2.22 - 2026-12-03
> A new card-based Runtime Picker auto-detects your GPU and picks the best runtime, with Darner as the NVIDIA default. FoxHound profiles adapt to VIper's patched game automatically. All runtimes and updates now download from viper-mods.com with checksum checks.

- **Visual Runtime Picker & Hardware Auto-Detection**: Replaced the runtime dropdown with a card-based Runtime Picker supporting **Darner** (supersedes VIctory-NVIDIA as the default NVIDIA runtime), **ReVIctory (AMD)**, **FoxHound**, **VIctory-xmem (Experimental)**, and **VIctory-NVIDIA (Legacy)**, plus custom local runtimes. Auto-detects your discrete GPU (NVIDIA vs AMD) and Wine/Proton to pick the best default automatically.
- **Automatic FoxHound `profile.toml` Adaptation**: Automatically generates a cached copy of the user's FoxHound `profile.toml` with `[image].blake3` updated to match VIper's patched game executable (linking sibling `.bin` tables via `VICTORY_TITLE_PROFILE_DIR`).
- **Unified `viper-mods.com` Binary Hosting**: All managed runtime executables and VIper updates are now fetched directly from `viper-mods.com` with SHA-256 verification.

## v0.2.21 - 2026-12-03
- **Stylized Keyboard & Mouse Keycap Glyphs**: Replaced Xbox controller button prompts across the game's UI (map, phone, weapon wheel, carry/pickup prompts, and HUD hints) with GTA VI-styled Keyboard & Mouse keycaps and mouse button icons that follow your active bindings and layout, automatically reverting to native Xbox icons whenever a physical controller is used.
- **Compact Wide-Key Spacing**: Tuned widths for wide keys (`ENTER`, `Backspace`, `SPACE`, `SHIFT`, `TAB`, `CTRL`, `ESC`) so prompts keep clean, even spacing beside right-hand and left-hand HUD labels.

## v0.2.20-beta.5 - 2026-12-03
- **Marketplace Download Counts & Sorting**: Mod thumbnails in the Marketplace now display download counts and are sorted by most downloaded first.
- **My Mods Tab (Creators)**: Developers can sign in with their developer token (saved in Windows Credential Manager), view their live mods and download counts, edit metadata and thumbnails live, upload new versions, and withdraw pending submissions.
- Includes all `0.2.20-beta.4` changes (Performance Mode card, Bake Shaders, Trainer upgrades, and Saved Vehicles).

## v0.2.17 - 2026-12-01
- **Custom Runtime Modded Compatibility**: Pass `VICTORY_ALLOW_MODDED=1` to Custom runtimes (such as Foxhound and other VIctory-based wrappers) so 1440p, DLSS, and Frame Generation work with VIper's modded game executable when supported by the runtime.
- **Several menus per mod**: `Mod::menu` can be called more than once (actions `menu`, `menu_2`, ...), and `Mod::named_menu` names a menu's action, so mods bundled into one image no longer drop each other's menus. One menu is open at a time.
- **Help text expires again**: `Game::help_text(text, ms)` handed the game milliseconds where it takes seconds, so a 4-second hint stayed up for over an hour and every later hint and message waited behind it.
- **Spawned peds are visible**: `Game::spawn_ped` made a ped from its model alone, with no outfit, so it had nothing to draw (the trainer's companion, bodyguards). It now puts the model's default outfit on as soon as that has streamed in.
- **Hot reload no longer runs the game out of movie slots**: the game keeps only a handful of movie-store slots free. A refused movie load kept its slot and a reloaded copy collided with its predecessor's scenes, so repeated hot reloads used the slots up and the next load stopped the game. Refused loads now give the slot back, a full store is refused instead of crashing, and a reloaded copy takes free scene ids.
- **Hot reload keeps its movies**: a mod's movies are no longer lost with every reload (two store slots each time, until overlays were refused after about five). The stopping copy parks its movies, and the new copy's `Game::load_movie` of the same bytes takes them over (`Movie::adopted`; `Game::movie_scene_count` for diagnostics). Seven reloads in a row now leave the count unchanged.
- **`Game::subtitle` lines are queued as speaker-less lines** (mode 1). The game draws mode 2 only for lines with live speaker entities. The game's own Subtitles option must also be on, or nothing is drawn.

## v0.2.16-beta.2 - 2026-11-30
- **Mods with assets**: Marketplace mods can now ship extra files (3D models, textures) next to their DLL. They are downloaded and SHA-256 checked into `mods/` on install, removed on uninstall, and a mod whose DLL was renamed between versions no longer leaves the old DLL behind.
- **Model Swapper** (replaces Character Swap): native in-game mesh replacement for soldiers, the player and the P-996 LAZER, with a one-click *Brainrot Army* preset (Ballerina Cappuccina, Tung Tung Sahur, Cappuccino Assassino, Bombardiro Crocodilo). Fixed crashes when entering a jet (a borrowed shader group was freed when the player's high-detail parts unloaded) and when many soldiers unloaded at once (unchecked read of a freed model). The settings page now keeps hand-edited settings when saving.
- **Debug mode**: one `debug = true` switch (Model Swapper settings page or `[mod]` in its toml) turns on verbose diagnostic logging, draw-hook counters and the debug tools; off by default, which also makes normal play cheaper.
- **Performance**: fewer memory checks per frame and per scan in the model swap code, and the texture hooks on the render thread only scan the entries in use.

## v0.2.15 - 2026-11-29
- **VIctory Version Picker**: Choose between `Latest (...)` or any previous upstream VIctory-NVIDIA release right in the launcher's VIctory Runtime selector (fetched in a single cached request and remembered across launches), making it easy to roll back if a new VIctory release has issues.
- **Release Tooling**: Added `./publish.sh` and `./publish-beta.sh` release scripts and enforced non-empty `CHANGELOG.md` entries in `viper-release`.

## v0.2.14 - 2026-11-29
- **Menu Arrow Key Deduplication**: Fixed double-stepping in in-game menus (F4 Trainer, pause menu, etc.) by reading `GetAsyncKeyState` as a single zero-lag keyboard source when focused instead of OR-merging with the game's delayed `KEYBOARD_STATE` buffer, and removing duplicate `Frontend*`/`GameMenu*` arrow injections in `viper_kbm`.

## v0.2.13 - 2026-11-29
- **Latest VIctory (`v2026.11.29.01`) Compatibility**: Fixed VIper keyboard hotkeys and mod menus (F4 Trainer, arrow keys, etc.) not responding in VIctory's default gamepad mode by merging focused Win32 key state (`GetAsyncKeyState`) alongside the game's keyboard buffer, and enabled `VICTORY_ALLOW_MODDED=1` when launching VIctory.
- **Native `victory play` Launch**: Default VIctory runtime now uses VIctory's `play` entry point so upstream tuned settings and F1 menu preferences apply cleanly.
- Includes `v0.2.13-beta.2` / `v0.2.13-beta.3`: Entity Inspector (60m sorted), Nearby Peds (60m), camera-centered What Am I Looking At, and mouse capture default.

## v0.2.13-beta.3 - 2026-11-29
- **Mouse Capture On By Default**: The game window now captures the mouse from launch, so mouse look and steering work without enabling it in the F1 menu (turning it off in F1 still sticks).

## v0.2.13-beta.2 - 2026-11-29
- **Entity Inspector**: Now logs all entities within 60m sorted by distance.
- **Nearby Peds (60m)**: Added a new trainer action to list nearby peds within 60m.
- **What Am I Looking At**: Now casts from the center of the gameplay camera while ignoring the player ped.

## v0.2.12 - 2026-11-29
- **Controller Mod Menu Toggle**: Now requires `RB + D-pad Down` so plain `D-pad Down` stays free for expanding the minimap / character wheel.
- **Trainer — Money**: Added a new *Player → Money* page to give $1,000, $5,000, or $10,000, or fill your wallet (up to the $20,000 wallet cap).

## v0.2.11 - 2026-11-29
- **VIctory Auto-Updater**: The built-in VIctory runtime now checks `trustno1-coder/VIctory-NVIDIA` on launch and automatically updates to the latest release (fixing low FPS from stale `victory.exe` builds).
- **Custom `victory.exe` Protection**: VIper's managed copy is now saved as `viper-victory.exe`, so custom `victory.exe` setups are never overwritten.
- **Clear Wanted**: Now also clears the red wanted / recognition / APB state (clothing & vehicle).

## v0.2.10-beta.1 - 2026-11-28
- Initial opt-in beta for the built-in VIctory auto-updater (`viper-victory.exe`) and Clear Wanted red wanted / recognition / APB state fix.

## v0.2.9 - 2026-11-28
- Moved VIper releases, auto-updates, downloads, and launcher links to GitLab.

## v0.2.8 - 2026-11-28
- Fixed spawned vehicles being invisible and the seating/player freeze.
- Statically linked `WebView2Loader` (fixes the `"WebView2Loader.dll not found"` update error).
- Fixed `viper_kbm` linkage.
- Loaded saved external VIctory settings.

## v0.2.5 - 2026-11-28
- Relicensed the entire repository to GNU GPL-3.0-or-later.

## v0.1.6 - 2026-11-26
- **SDK**: Added APIs for entities (pools, script handles, position, heading, rotation, velocity, health, alpha, forces, freeze, delete), peds (health, ragdoll, proofs, config flags, combat, tasks, sequences, relationship groups & squads), vehicles (seats, engine, doors, wheels, power, dirt, tint, customization items, tyres), and props.
- **Streaming & World**: Added model/animation/particle/texture streaming, clock, weather, timecycle modifiers, traffic density, explosions, fire, particles, interiors, water height, and line/capsule probes.
- **UI & Misc**: Added help text, subtitles, banners, blips, text labels, Scaleform movies, textures, cameras, cutscene detection/skip, audio, outfits, stats, inventory items, scripts, mod event bus, per-mod settings/storage, and an in-game console.
