# Hot reload

A mod in the `mods` folder is loaded when the game starts, so a new build of it needs a restart
of the game. While you work on a mod, use **hot reload** instead: put the DLL in the `hotreload`
folder next to the game, and VIper loads it into the running game, and loads it again every time
you copy a new build over it. No restart, and the rest of the game (your position, the mission,
other mods, a multiplayer session) carries on.

Any mod built with `viper::register!` works as it is. A mod that spawns things or changes the
world should clean up when it is replaced (see [Cleaning up](#cleaning-up)).

## Using it

1. Make a folder named `hotreload` next to the game:

   ```
   <game folder>/
     game_scarlett_master.exe
     mods/
       viper_trainer.dll
     hotreload/
       my_mod.dll           your mod while you work on it
       my_mod.toml          (optional: its settings, like mods/my_mod.toml)
   ```

2. Start the game with `viper.exe` as usual. With the `hotreload` folder there, it also links the
   hot-reload host (`viper_hotload.dll`, built into `viper.exe`), and leaves out
   `mods/my_mod.dll` if `hotreload/my_mod.dll` exists too, so a mod never runs twice.

3. Build, then copy the DLL into the folder, as often as you like:

   ```sh
   cargo build --release && cp target/x86_64-pc-windows-msvc/release/my_mod.dll "<game folder>/hotreload/"
   ```

   Within a second the host loads the new build, stops the old one and hands the game to the new
   one. Copying over the DLL while the game runs is fine: the host loads a copy of it.

Deleting the DLL from `hotreload` stops the mod. Deleting the folder turns hot reload off on the
next start. When the mod is done, move it to `mods`.

**With a `viper.exe` that doesn't link the host itself** (0.2.7 and earlier), put
`viper_hotload.dll` (from a VIper release, or `./build.sh`, which writes it to `dist/`) in `mods`,
and keep your mod out of `mods` while it is in `hotreload`.

## What happens on a reload

The host looks at the folder every 500 ms (on the game's hook calls). When a DLL has a new size or
time, and the same over two looks (so a file still being copied is not picked up), the host:

1. reads it and checks it is a 64-bit DLL, then copies it to a new file in the folder
   (`vcruntime140_viper_hot_<name>_<n>_<time>.dll`; see below for the name);
2. loads the copy with the game's own `LoadLibraryExW`. A VIper mod has no imports and no entry
   point, so nothing of it runs yet;
3. fills its link block as the loader does for the mods folder: the game's base and import
   slots (from the host's own block), its settings, and a mod slot after the linked mods';
4. stops the running copy, if there is one: its `on_unload` hooks run and VIper closes its menu,
   hides its images and withdraws its exports;
5. calls the new copy on every hook call from then on. On its first call it reads `viper.toml`,
   opens its log and registers, exactly like a linked mod.

If anything fails before step 4 (not a DLL, built against another VIper link ABI, the settings file
over 4 KiB, the game's loader refusing the file), the host logs why and the running copy keeps
running. A build that is the same as the running one (the file was only touched) is not reloaded.

Changing the mod's settings reloads it too: `hotreload/<name>.toml`, and `viper.toml` (every hot
mod restarts with the new settings, such as rebound keys).

## Cleaning up

A replaced copy stops running, but what it did in the game stays: the peds and vehicles it spawned,
its blips, a changed time scale or weather, a ped it made invincible. Undo that in an unload hook:

```rust
use alloc::{rc::Rc, vec::Vec};
use core::cell::RefCell;

viper::register!(|m: &mut viper::Mod| {
    let guards: Rc<RefCell<Vec<viper::ScriptHandle>>> = Rc::default();
    let mine = guards.clone();
    m.action("call_bodyguard", viper::Key::PageDown, move |g| {
        let me = g.player()?;
        let guard = g.spawn_ped(me.model()?, me.ahead(2.5)?, me.heading()?)?;
        mine.borrow_mut().push(guard.handle()?);
        Ok(())
    });
    m.on_unload(move |g| {
        for h in guards.borrow_mut().drain(..) {
            if let Some(p) = g.ped_from_handle(h) {
                let _ = p.entity().delete();
            }
        }
        Ok(())
    });
});
```

(`mods/examples/bodyguard` does this for its squad.) Unload hooks run in
order on the hook thread, with a `Game` like an action's; an error is logged and the next hook runs.
VIper itself stops the mod's actions, timers, sequences, event handlers and exports, and closes its
menu and text prompt. A linked mod never unloads, so its unload hooks never run.

What a new copy starts with:

* **Statics and closures** start fresh: the new copy is a new image with its own memory. Nothing
  is handed over from the old copy.
* **Saved settings and the store** (`g.settings()`, `g.store()`) are files under `mods/<package
  name>/`, so they carry over. Save what should survive a reload there.
* **`on_start` hooks** run again, as soon as the player is in the game (which is right away).
* **The menu** gets a fresh scene: the old copy's scene stays, hidden.
* **Other mods** see the new copy take over the old one's place on the bus (same package name),
  with its exports.

## Logs

The host writes to its own log (`mods/viper_hotload.log`, or `viper.log` when it is the only mod
linked):

```
hot reload: watching <game folder>\hotreload\ every 500 ms for mod DLLs (and viper.toml); 2 old copies removed
hot reload: my_mod.dll generation 1 live (loaded, 214 KB, from <game folder>\hotreload\vcruntime140_viper_hot_my_mod_1_81234.dll)
hot reload: my_mod.dll generation 2 live (new build, 215 KB, from ...)
hot reload: my_mod.dll generation 3 not loaded: not a VIper mod (no VIPER_LINK and viper_input_hook exports) (the running copy stays)
hot reload: my_mod.dll was removed; stopping it
```

Each hot mod logs to `mods/<package name>.log`, as one of several mods; a reload writes
`unloading: ...` and `unloaded` there, then the new copy's start lines.

## Settings

In the host's settings (`mods/viper_hotload.toml`) or `viper.toml`, under `[mod]`:

```toml
[mod]
hotreload.dir = "D:\\work\\my-mod\\out\\"   # watch another folder than <game folder>\hotreload\
```

With another folder, `viper.exe` doesn't know which mods it holds: keep them out of `mods`
yourself. The `hotreload` folder must still exist for `viper.exe` to link the host (or put
`viper_hotload.dll` in `mods`).

## Limits

* **Old copies stay loaded.** The game may still hold pointers into them (a menu movie's bytes,
  for one), so the host never unloads a DLL; each reload costs the size of the DLL in memory, until
  the game exits. Old copies' files are deleted the next time the host starts.
* **A mod built before `viper_unload` existed** loads and reloads, but can't clean up: its old copy
  is just no longer called. The log says so.
* **A panic** in a hot-loaded mod still ends the game, as in any mod.
* **The link ABI** of the mod must be the host's (`viper_layout::ABI_VERSION`); rebuild against
  the same VIper.
* At most 32 mods in the folder.
* **The file name of the copy** has to start with `vcruntime140`: VIctory, which runs the game,
  hands a DLL the title doesn't ship to the system loader only when its name is on an allow-list,
  and that is one of its entries. The copy is never a real system DLL.

## How it is built

* `viper::hot` (`crates/viper/src/hot.rs`): the host. `viper_hotload.dll` (`mods/hotload`) is just
  `viper::register!(|m| viper::hot::host(m))`.
* `viper_rt::hot`: what the host does to a loaded image (exports, link block, the change watcher),
  unit-tested on fake images; `viper_rt::sys::load_library`.
* `viper::register!` emits `viper_unload` (`viper::__private::unload`), and `Mod::on_unload`
  registers the hooks it runs.
* `viper-patch`: `mods::seed_hot_loader` puts the host into the mods folder while a `hotreload`
  folder exists; the loader (`viper_core.dll`) leaves out the mods that are in `hotreload`.
* `viper_layout`: the `hotreload` folder name, the export names, and the `LoadLibraryExW` /
  `LoadLibraryExA` import slots, checked against the game in `viper-patch`'s tests.

The host calls a loaded mod's `viper_input_hook`, the same entry the loader points the game at,
with the mod's `hook_resume` set to a host function that returns: the mod's dispatcher runs exactly
as in a linked mod, on every hook call, and control comes back to the host.
