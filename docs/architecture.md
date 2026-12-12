# Architecture

VIper turns a mod crate into code that runs inside the game process. The game executable is never
changed: the runtime the player already uses (VIctory, Darner, LARP, ReVIctory, ...) loads VIper's
loader, which loads the mods into the running game.

```
 your runtime ─► its mods folder: viper_asi.dll ─┐
              └► or beside it:   xinput1_4.dll ──┴─► %LOCALAPPDATA%\VIper\core\viper_core.dll
                                                      │ finds the game the runtime mapped, checks it,
                                                      │ loads %LOCALAPPDATA%\VIper\mods\*.dll,
                                                      └ links them and hooks the game in memory
```

Every DLL in `%LOCALAPPDATA%\VIper\mods` is loaded, in file-name order. Each mod is a complete image
with its own copy of the runtime, so mods don't share state, and the hook runs them one after
another (see *Several mods* below).

## The mod image

A mod is a `cdylib` built for `x86_64-pc-windows-msvc` with:

* `#![no_std]` and `panic = "abort"`;
* no entry point (`/NOENTRY`), no default libraries (`/NODEFAULTLIB`), relocations kept
  (`/DYNAMICBASE`);
* **no imports.** Every OS and CRT function the runtime uses (`malloc`, `memcpy`, `CreateFileW`,
  `QueryPerformanceCounter`, ...) is one the game already imports. The runtime calls it through the
  game's own import-address-table slot, whose address the loader writes into the mod's link block
  (`viper_layout::game::IMPORT_SLOTS`). Whatever loads the game fills those slots, so the mod needs
  nothing the game didn't.

`viper::register!` emits the parts every mod image needs: the exported **link block**
(`VIPER_LINK`), the exported **hook entry** (`viper_input_hook`), the global allocator (the game's
CRT heap), the panic handler (log, then abort), and the few C symbols a freestanding Windows image
must define (`memcpy` and friends forwarding to the game's, `__chkstk`, `_fltused`).

Every mod also exports `viper_queue_action(name, len) -> i32`, which runs one of its actions by
name as if its hotkey had been pressed (on the next hook call on the home thread). Tools that drive
a mod use it, such as a console or a test harness. It
returns 0 when queued, -1 for an unknown action, -2 when the mod isn't running, -3 before its first
hook call.

And `viper_unload() -> i32`, which stops the mod for good: it runs the mod's `on_unload` hooks,
closes its menu, hides its images, withdraws its exports, and every later hook call passes
straight through. The hot-reload host calls it before it replaces the mod (below).

## The link block

Defined in `viper-layout` (`Link`, magic `VIPRLNK1`, `ABI_VERSION`). The loader fills it before
the mod first runs (`viper_rt::hot::fill_link`):

| Field | Meaning |
|---|---|
| `game_base` | The game's base address (a relocated pointer, so correct under ASLR) |
| `hook_resume` | Where the hooked game code continues after the runtime (relocated) |
| `imports[i]` | Address of the game's IAT slot for `IMPORTS[i]` (relocated) |
| `payload_rva`, `payload_size` | 0 (they located a mod linked into a patched executable, before 0.3) |
| `game_timestamp` | The game executable's timestamp, for the log |
| `mods` | This mod's index (low 16 bits) and the number of mods linked (high 16) |
| `config` | The mod's `<name>.toml` from the mods folder (up to 4 KiB) |

`ABI_VERSION` 2 added `mods`; the loader refuses mods built for another ABI. Beside the block, a mod
built on VIper 0.3 or later exports `VIPER_HOME_DIR` (`[u16; 520]`), which the loader fills with
the VIper folder: `viper_rt::sys::viper_dir()` reads it, and the mod keeps `viper.toml`, its log,
its settings, storage and models there. A mod built before 0.3 has no such export and uses the game
folder (the status file lists it under `legacy_paths`).

## Several mods

The loader maps each mod with the system loader (which relocates it and registers its unwind data)
and fills its link block. The hook site jumps to the first mod's hook entry; each mod's
`hook_resume` is the **next** mod's hook entry, and the last one's is the game code (the
trampoline). Every hook entry restores the argument registers before it jumps on, so each mod and
finally the game see exactly the original call.

At run time a mod that is one of several logs to `mods/<package name>.log` instead of `viper.log`,
and doesn't complain about `[keys]` entries in `viper.toml` that belong to the other mods. Its own
settings come from `mods/<file name>.toml`, handed over by the loader, and from
`mods/<package name>/settings.toml`, which the mod itself may write (`Game::settings`).

### Hot reload

A mod can also be loaded while the game runs (`docs/hot-reload.md`). The **hot-reload host**
(`viper::hot`; `mods/hotload` builds it as `viper_hotload.dll`) is a mod like any other; the
launcher puts it into the mods folder when the VIper folder has a `hotreload` folder. On its hook calls it watches that folder; for a new
or changed DLL it

1. copies it to a fresh name (VIctory passes a DLL the title doesn't ship to the
   system loader only when its name is on an allow-list; `vcruntime140*` is) and loads the copy
   with the game's own `LoadLibraryExW` (an optional import, `viper_layout::game`). The mod has no
   imports and no entry point, so the loader only maps, relocates and registers its unwind data;
2. fills its link block from the host's own (`viper_rt::hot::fill_link`): game base, timestamp,
   import slots, its settings (`hotreload/<name>.toml`), the VIper folder (`VIPER_HOME_DIR`), a slot
   after the linked mods' (so it logs
   to `mods/<package name>.log` and its menu gets its own scene), and as `hook_resume` a host
   function that just returns;
3. calls the old copy's `viper_unload`, then the new copy's `viper_input_hook` on every one of the
   host's hook calls. The entry saves the registers, runs the mod's dispatcher and "continues" into
   the returning function, so the mod runs exactly as a linked one, and control comes back to the
   host.

A failed load changes nothing. Old copies stay mapped: the game may still hold pointers into them
(a menu movie's bytes). The loader leaves `mods/<name>.dll` out when `hotreload/<name>.dll`
exists, so a mod never runs twice.

### The bus between mods

Mods share no statics, so events and calls between them go through one block of memory every mod
finds on its own (`viper_rt::bus`): the first mod to start commits 256 KiB at a fixed address in
the middle of the user address space with the game's `VirtualAlloc` (the first of four candidate
addresses that is free) and writes a header (magic `VIPRBUS1`, layout version); later mods find it
there by the header (checked with `VirtualQueryEx` before it is read). No loader support and no
game memory is involved, and a mod loaded later by a tool finds the same block. Everything in it is
plain `#[repr(C)]` data under a slim reader/writer lock in the block:

* 64 mod slots: package name, version, generation (a new copy of a mod takes over its slot), a
  heartbeat refreshed on every hook call, and the mod's call entry (`bus::CallFn`);
* 512 export slots: owning mod, kind (export, console command, menu, controller-menu host,
  speech host), name, usage. The controller-menu host entries carry the level (`pad_host`) and,
  from level 3, the chord and hold the mod read from `[viper]` (`pad_chord`, e.g.
  `View + DPadDown;600`): the mods elect one host and all use its chord;
* a ring of 256 events: sequence number, sender, name, up to 448 bytes of arguments.

Arguments and results are `bus::Args` in a small tagged encoding (integers, numbers, booleans,
text, positions), so mods built by different compilers agree. A call goes straight to the other
mod's call entry, which takes that mod's dispatcher lock (refusing with "busy" if it is held),
runs the export with that mod's own `Game`, and returns. A caller refuses a mod whose heartbeat is
over 5 s old or whose entry is no longer executable memory. Mods built on another layout version
don't share a bus with these; without a bus (no free address), events and exports work inside the
mod only.

### Optional imports

The runtime reaches a few more of the game's imports than the link block lists (folders, listing
and renaming files, `VirtualAlloc`/`VirtualQueryEx`): `viper_layout::game::OPTIONAL_IMPORTS` gives
their import-address-table slots in the supported build (checked against the executable in
`viper-patch`'s tests), and the runtime reads the function from the slot. (The import directory's name
tables are not intact in the running game, so looking them up by name at run time doesn't work.)
Adding one needs no new link ABI; a build without the slot has the feature report itself
unavailable.

## At run time

The hook entry is a short assembly stub. It saves the argument registers (`rcx`, `rdx`, `r8`, `r9`,
`xmm0`–`xmm3`), calls the dispatcher, restores them, and jumps to `hook_resume` (the trampoline), so
the dispatcher runs first and the cheat-input handler then runs exactly as it would have. It has
proper unwind data.

The dispatcher (`crates/viper/src/runtime.rs`):

* **First call:** records the link block, reads the settings the loader handed over and then
  `viper.toml` in the VIper folder, opens its log, calls the mod's registration function, applies hotkey overrides from
  `[keys]` and logs every binding and every config problem.
* **Every call:** copies the current half of the game's double-buffered keyboard table (256 bytes
  indexed by virtual-key code, `0x80` = down) and detects presses against VIper's own previous
  state, so a binding fires once per press however often the handler runs per keyboard update.
  Then, on the home thread (below), it advances pending work (cleanup of vehicle creation
  parameters the world still references, weapons waiting to appear in the inventory before they
  are drawn), re-runs actions waiting for a model, and runs the actions whose hotkeys were pressed.

**Threads.** The game runs the cheat-input handler as a job, and which thread runs it is not
confirmed. The dispatcher records the thread of its first call (the *home* thread) and calls into
the engine only there. A press seen on another thread is queued and runs on the next call from the
home thread (or is dropped after 2 s); each new thread id is logged once. Only one thread is inside
the dispatcher at a time, and it refuses re-entry.

## How VIper gets into the game

The runtimes load DLLs from a mods folder of their own, or import `xinput1_4.dll`, which Windows
looks for beside the runtime first. The game executable stays untouched, so a runtime that checks
its hash (VIctory's `RETAIL_BUILD`) runs it as it is.

| Runtime | Route (`viper_patch::loader`) | Notes |
|---|---|---|
| VIctory (test builds), FoxHound, Ocean Drive | `viper_asi.dll` in `%LOCALAPPDATA%\victory\mods` (`%VICTORY_HOME%\mods`) | FoxHound loads only `*.dll` |
| Darner | `viper_asi.dll` in `%LOCALAPPDATA%\darner\mods` (`%DARNER_HOME%\mods`) + `DARNER_MODS=1` in the user's environment | Darner 12.08+ loads its mods folder only with `DARNER_MODS=1`; when its play log says the mods were off, the launcher switches it to `xinput1_4.dll` beside `darner.exe` |
| LARP, LARP (AMD) | `viper_asi.dll` in `%LOCALAPPDATA%\larp\mods` | LARP also reads `<package>\mods` and `<package>\bin\mods` |
| ReVIctory 0.2.0, VIctory-xmem, VODKA | `xinput1_4.dll` (`loader/proxy`) beside the runtime | forwards XInput to the system DLL and starts the core as the stub does; never written over somebody else's `xinput1_4.dll` |

Measured on all of them (2026-12-12): the runtime loads its mods on its main thread 0.06-1.3 s
**before** it maps the game; it maps the game as an image mapping away from the preferred base,
not in the module list; its import slots hold the file's name RVAs until it binds them, 20-300 ms
later; the first streamed UI movie follows 2.8-18 s after the map.

* **`viper_asi.dll`** (`loader/asi`, 5 KB, kernel32 imports only): on process attach it copies
  `viper_core.dll` to `core\run\viper_core-<pid>.dll` (so the launcher can replace the original
  while a game runs), loads the copy, calls `viper_core_start` and returns. Failures go to
  `logs\viper-asi.log`; the stub never fails its own load.
* **`viper_core.dll`** (`loader/core`; the Windows-free part is `crates/viper-loader`, tested on
  the host) does everything on one thread of its own:
  1. loads every mod in the mods folder (`VIPER_MODS_DIR` overrides it) with the system loader,
     from copies named by their content in `core\mods-cache`, after checking each has no entry
     point, no imports and no TLS (`check_mod_file`), and reads each one's `<name>.toml`;
  2. waits for the game: every 2 ms it walks the address space for an allocation whose PE header
     has the supported build's timestamp and size (copied with `ReadProcessMemory`: the runtime
     may free a region between the query and the read), then for both hook sites to hold their
     bytes;
  3. checks the mapped image (`verify_mapped`): every signature and vtable slot, accepting the one
     change the runtimes make to the game's code, `mov r64, gs:[0x58]` rewritten to `call <the
     runtime's TLS emulation>; nop dword [rax]` (the same happens to a patched game);
  4. fills each link block (`viper_rt::hot::fill_link`): the game's base, its
     import slots (`game::IMPORT_SLOTS`, checked against the executable in `viper-patch`'s tests),
     the mod's slot, its settings, and as `hook_resume` the next mod's hook entry (the last one's
     the trampoline); `VIPER_GAME_TABLE` gets the core's `GameTable`;
  5. writes a code page within 2 GB of the game (the trampoline of the input hook with the handler's
     own unwind data, a jump to the first mod's hook entry, and the early stub calling every
     `viper_early_init` and then the original movie-create call; `RtlAddFunctionTable`), and
     points the two hook sites at it, each with one compare-and-swap of the aligned qword that
     holds it, so a thread running that code sees the old or the new instruction, never half;
  6. watches both sites for two minutes and writes them again if the runtime wrote over them.

  An access violation on the core's thread ends that thread (a vectored handler sends it to
  `ExitThread`), never the game. Log: `%LOCALAPPDATA%\VIper\logs\viper-core.log`.
* **The status file** (`<VIper folder>\status\<pid>.json`, one per game process, rewritten at each
  step and every 5 s while the game runs): runtime executable, route (the stub's or the proxy's
  path), state (`waiting`, `running`, `unsupported`, `no-mods`, `failed`, `child`), the build check,
  mods loaded and refused (with why), mods on the old paths, early registration. The launcher
  shows the live one as "Running from <runtime> · game build OK · N mods loaded" and each runtime's
  last one on "Your runtimes". Darner starts the game in a child of the process that loaded its
  mods; both load the core, and the outer one leaves (`child`) once the child's status file names
  it as parent. A game executable of another build is reported as `unsupported` and VIper stays out.
* **The install pass** (`viper_patch::loader::install_everything`; the launcher at every start,
  `viper.exe install`, the zip's `install.bat` and `update.bat`): the core into
  `%LOCALAPPDATA%\VIper\core`, the stub or proxy for each runtime found and switched on (removed
  for one switched off), `DARNER_MODS`, the built-in mods seeded into the mods folder, and the mod
  files of VIper 0.2 copied over from the game folder (`viper_patch::migrate`: copied and checked,
  originals kept, safe to run again). The player's choices live in
  `%LOCALAPPDATA%\VIper\runtimes.toml`; `VIPER_OFF=1` keeps the stub and proxy out of one start.
  The stub and the proxy never start the core inside `viper.exe` (which imports `xinput1_4.dll` too).

**A game started without viper.exe** (from the runtime's own exe or launcher). The core sees no
`VIPER_FROM_LAUNCHER` in the game's environment (`viper.exe` sets it on the games it starts) and,
once the hooks are in:

* starts the launcher beside the game: `viper.exe --attach <game pid>`, the `viper.exe` whose path the
  install pass wrote into `<VIper folder>\launcher.txt`. A launcher already open takes the game over
  instead (`WM_COPYDATA` "attach:<pid>"). The launcher shows that game: "Running from <runtime>",
  the mods, the store and the settings; no runtime selector, no game picker (the core puts the game's
  executable into the status file, `game_exe`: the runtime's command-line argument naming it, or the
  file behind the game's image mapping), no launch steps. Play brings the game to the front and
  closes the launcher.
* can hold the title before its first instruction until Play: the entry point (MSVC's
  `sub rsp,28h; call; add rsp,28h; jmp`) jumps through a stub that waits on `Local\VIperPlay-<pid>`.
  It never waits for nothing: the launcher rewrites `<VIper folder>\status\<pid>.launcher` every
  2 s, and the title goes on when that file does not appear within 10 s, goes stale for 10 s, or is
  removed (the launcher closed). The hold is on only for runtimes where a held title was tested and
  came through (`attach::hold_proven`); `VIPER_HOLD=1`/`0` forces it for a test.
* gives the built-in host mod (`viper_hotload.dll`, in every mods folder) the startup notice for
  its `VIPER_NOTICE` export: "VIper loaded · N mods · F4 for the menu" in the player's language
  (`<VIper folder>\notice.txt`, written by the launcher), shown once the player is in the game.
  This happens for every game, `viper.exe`'s too.

**Saves.** Every runtime keeps the game's saves in `<VIper folder>\data`, however the game is
started: the install pass puts that folder into `VICTORY_DATA_DIR` (VIctory, ReVIctory, FoxHound,
VIctory-xmem, VIctory-NVIDIA), `DARNER_DATA_DIR` (Darner) and `LARP_DATA_DIR` (LARP, LARP (AMD)) in
the user's environment (`HKCU\Environment`, announced with `WM_SETTINGCHANGE`), unless the player
set one to a folder of their own (that folder is used and shown) or switched "Share saves" off
(VIper takes out what it set). Runtimes whose own launcher sets the folder keep their own: LARP
started through its package's `launch.ps1` (`<package>\data`), VODKA, Leila. Each runtime's own
default (checked with its `config` command): VIctory `%LOCALAPPDATA%\victory\data` (or
`%VICTORY_HOME%\data`), ReVIctory `%LOCALAPPDATA%\revictory\data` (it ignores `VICTORY_HOME`),
Darner `%DARNER_HOME%\data`, LARP `%LOCALAPPDATA%\larp\data`. At install, at every launcher start
and before `viper.exe` starts a game, `saves::import_all` brings the saves from every other place
(`viper_patch::loader::save_sources`: those defaults, a player's own variable, `data` and `state`
beside every runtime VIper knows of, LARP packages, the game and program folders'
`runtimes\...\data`) into VIper's folder slot by slot: a slot it lacks is added, a slot is replaced
only by a later save (the save's own time), replaced slots are backed up first, and nothing but
saves (and the game's `storage` into an empty folder) is copied. An older save with many more
versions than the one kept is reported as a conflict (a new game's first autosave is later than a
long-played save): the Saves section names both, with "Use that save". `saves-import.json` holds
what came from where; "Your runtimes" shows where each runtime's saves are.

**Where mods keep their files.** Everything lives in the VIper folder, the same for every runtime:
`viper.toml`, `mods\*.dll` and `mods\<name>.toml` (key bindings), `mods\<package>.log`,
`mods\<package>\settings.toml` and storage, `mods\models\`, `hotreload\`, `logs\viper-core.log`.

## Safety model

* `Game` can only be created by the dispatcher, is neither `Send` nor `Sync`, and is lent to an
  action for the duration of one call. Handles (`Player`, `Ped`, `Vehicle`) borrow from it, so they
  can't be kept between actions.
* A handle stores the entity's pool slot and generation; every method re-checks it and returns
  `Error::EntityGone` if the entity was destroyed.
* The raw engine calls (`viper_rt::engine`) only call addresses whose bytes the loader verified.
  A feature whose address is a placeholder in a build reports `Error::Unsupported` instead of
  guessing (none are, in the supported build).

## Crates

| Crate | `no_std` | Host-tested |
|---|---|---|
| `viper-layout`: build description, link ABI, `Build::verify` | yes | verification against fake images, ABI layout, table consistency |
| `viper-rt`: sys, log, config, keys, hash, math, bus, hot, engine | yes (+ `alloc`) | config parsing and write-back, key names and chords, the keyboard table, press detection, name hashing, math, the bus layout and argument encoding, hot-reload linking (exports, link block, change watcher) |
| `viper`: the SDK and dispatcher | yes (+ `alloc`) | registration, hotkey overrides and conflicts, mod settings, ids, thread gating, store format and mod-folder paths, game-event comparison (player state, pool diffs, zones), console completion, profiler |
| `viper-loader`: the mapped game recognised and checked, the hook code page, the site writes, mod file checks (for `viper_core.dll`) | yes | synthetic mapped images (TLS rewrites, hook sites, vtables relocated or not, unwind data, qword writes, reach), the real executable as the runtimes map it when `VIPER_GAME_EXE` is set |
| `viper-patch`: the launcher's library: the game check, the loader install pass and status files, the mods folder and the move from the game folder, signed updates, the store, CLI | no | install pass on a fake PC, status files, Darner's log verdict, proxy never over somebody else's, the migration on a real-looking 0.2 layout (twice), store, signature, version, index-serial and path checks; the supported build and `IMPORT_SLOTS` when `VIPER_GAME_EXE` is set |
| `viper-release`: key generation, update manifest, store index, signing | no | (maintainer tool; its output is checked by `viper-patch`'s parsers when signing) |

## Updates and the mod store

Both run in the launcher before the game starts, never inside the game. Both rely on one Ed25519
key: the public half is `keys/update.pub`, built into `viper-patch`; the private half never enters
the repository (`docs/releasing.md`).

* **Updates** (`viper_patch::update`). Each release publishes, next to the zip players download,
  `update-v1.toml` (every file of the release with its size and SHA-256, and the zip it comes out
  of with the zip's) and its signature `update-v1.toml.sig`. The launcher checks
  the signature and that the version is newer than its own, downloads the zip when a file in it
  differs from what is installed, checks the zip and each file against the manifest, self-tests the
  new program, and only then puts them in place (the running program is moved aside to
  `viper.previous.exe` and restarted). The player's `viper.toml` is never
  replaced, and a bundled mod the player deleted is not brought back. `[viper] update = false`
  turns it off.
  A manifest can also list test releases for ranges of **A/B test groups** (`ab_group`, in
  `viper_patch::ab`): each copy's automatic `ab_group` is four hex digits (`0000` to `fffe`),
  never sent anywhere, while `ffff` (`beta`) is reserved for players who enable the launcher's
  "Become Beta Tester" toggle and is never assigned automatically. Each copy takes the newest
  release its `ab_group` may have (`docs/releasing.md`).
* **The store** (`viper_patch::store`). `store-v1.toml` + `store-v1.toml.sig` list mods with their URL,
  size, SHA-256 and link ABI, under a `serial` that only grows (an older index than one already
  seen is refused). `store install` downloads a mod into `mods`, after checking it against the
  index; `mods/.store.toml` records what the store installed, so only those files are ever
  updated or removed by it and a player's own DLL of the same name is never overwritten.

Downloads go through the system's `curl`. VIper's own addresses are https, but nothing is trusted
for how it arrived, only for matching the signed documents, so plain http works too (a mirror, a
test server): an attacker in the middle can withhold documents, which expiry bounds, but never get
anything installed.

Opening `viper.exe` asks before installing a release (a task dialog: *Update VIper*, *Skip*, and
*Don't ask me again for 7 days*, which skips the check for a week). How the updater holds up
against the usual failures of update systems:

| Failure | What VIper does |
|---|---|
| Forged, changed or substituted documents | Ed25519 over the exact bytes, checked before parsing; `kind` and `format` checked; no fallback; the transport (http or https) is not trusted |
| Rollback to an old release or index | Only newer versions install; the store `serial` never goes down |
| Freeze (an old, validly signed document served forever) | Every document `expires`; renewed and re-signed by the maintainer |
| Endless or stalled downloads | Size cap enforced while streaming; transfers under 1 KiB/s for 30 s are dropped |
| A source that is down or hostile (GitHub, or the Cloudflare mirror of the manifest) | Both are asked at once, each on its own thread; the newest copy that passes every check is used, and a failing source only loses its own copy |
| Mix-and-match, tampered files | Every file pinned by size and SHA-256 in the one signed manifest |
| Paths outside the install, device names | Refused when the manifest is parsed, and again for the journal |
| Check-then-write races | Each file is verified in memory and written from those same bytes |
| Half-installed updates (crash, power cut, full disk) | Everything is downloaded and staged first; swaps follow a journal that the next start completes |
| A new updater that can't start | It must pass `--self-test` with the expected version before it is installed; the old program is kept as `viper.previous.exe` |
| A new version that misbehaves in the game | The launcher offers going back to `viper.previous.exe` (and forward again); the version left isn't offered again, a newer one is |
| Locked files (virus scanners), two copies updating | Renames are retried; an update lock |
| A future manifest format | The format is in the file name (`update-v1.toml`); old updaters are bridged through a release that reads the new one |
| Key rotation or exposure | Several trusted keys; `.sig` files hold one signature per key |
| A malicious mod in the store | Revoked by hash in the signed index; every copy disables it |


## To confirm in the game

Everything below is checked against the executable's bytes, not yet observed in the game:

* **The handler's thread.** `viper.log` names the home thread and any other thread the handler ran
  on. If it always runs on one thread, confirm that thread is the game's main thread (for example
  by breaking in the hook and comparing with the thread that runs the game's update). If it moves
  between threads, or isn't the main thread, actions should be handed to the main thread instead
  (the handler's own effects go through the game's deferred queue, which is the natural route).
* **Keyboard input.** The table is filled from GameInput keyboard readings; if the platform running
  the game provides none, it stays zero and no hotkey fires. Left/right modifier codes are read
  alongside the generic ones; with NumLock off the game maps the navigation keys to numpad codes.
* **Wanted level.** Raising the level does nothing while crimes are ignored, and is gated by a
  check on the ped that is believed to be "is a player". Whether police already on the scene react
  to a player with "never wanted" on has not been seen.
* **The vehicle cheat.** It creates the vehicle asynchronously and needs 5 free vehicle-pool slots.
