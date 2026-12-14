# Writing a mod

A VIper mod is a small Rust crate. It registers **actions**, each a named closure with a default
hotkey; VIper runs an action when its hotkey is pressed, inside the game's cheat-input handler
(which VIper hooks to run trainer actions).

The quickest start is the template repository
**[viper-mods/mod-template](https://github.com/viper-mods/mod-template)**: click *Use this
template*, rename the crate as its README says, and replace `src/lib.rs`. It is a complete,
CI-ready store mod (a hotkey that toggles endless stamina, an in-game notification naming the
player's key, a saved setting) and already holds everything below. Before you start a new mod,
check the store for one that covers the same game system and extend that one instead
(see [Publishing in the mod store](#publishing-in-the-mod-store)).

## The crate

`Cargo.toml`:

```toml
[package]
name = "my-mod"
version = "0.1.0"
edition = "2021"

[workspace]            # a mod is its own workspace

[lib]
crate-type = ["cdylib"]

[dependencies]
# pinned by commit; change both revs and run `cargo update -p viper` to move to a newer VIper
viper = { git = "https://github.com/viper-community/viper", rev = "<commit>" }
viper-rt = { git = "https://github.com/viper-community/viper", rev = "<commit>" }

[profile.dev]
panic = "abort"

[profile.release]
panic = "abort"
opt-level = "s"
lto = true
codegen-units = 1
strip = true
```

`.cargo/config.toml` (copy it from the example; every mod needs exactly this):

```toml
[build]
target = "x86_64-pc-windows-msvc"

[target.x86_64-pc-windows-msvc]
linker = "rust-lld"
rustflags = ["-C", "link-arg=/NOENTRY", "-C", "link-arg=/NODEFAULTLIB", "-C", "link-arg=/DYNAMICBASE"]
```

`src/lib.rs`:

```rust
#![no_std]

use viper::{Key, Mod};

viper::register!(register);

fn register(m: &mut Mod) {
    // Use `m.mod_menu(MyMenu)` for a mod menu — do NOT hardcode an F# key!
    // Simple actions should be unbound by default (`Key::None` or `m.unbound_action`).
    m.action("where_am_i", Key::None, |g| {
        let me = g.player()?;
        let p = me.position()?;
        viper::log!("at ({:.1}, {:.1}, {:.1}), heading {:.2}", p.x, p.y, p.z, me.heading()?);
        Ok(())
    });
}
```

Build with `cargo build --release --locked` in the mod's folder (or `./build.sh path/to/my-mod`
from the VIper checkout), then **copy the DLL into the `mods` folder** in the game folder:

```
<game folder>/
  game_scarlett_master.exe
  mods/
    viper_trainer.dll
    my_mod.dll
    my_mod.toml          (optional: settings embedded with my_mod.dll)
```

The next time VIper starts the game it links every DLL in `mods` into the patched executable, in
file-name order, and chains them: each mod sees every hook call, one after another. Deleting a DLL
removes the mod. With no DLL in `mods`, the trainer built into VIper is linked instead. To link one
mod by hand:

```sh
dist/viper-patch game_scarlett_master.exe -o game_modded.exe --mod path/to/my_mod.dll
```

`viper mods` lists what is in the folder. Mods sharing a hotkey all run on it, so give yours
defaults that the mods you expect it next to don't use, and let players rebind them.

**While you work on a mod, use hot reload instead of restarting the game for every build:** make a
`hotreload` folder next to the game, start the game with `viper.exe`, and copy each new build of
your DLL into `hotreload`. VIper loads it into the running game within a second and replaces the
running copy (which can clean up after itself with `Mod::on_unload`). See
**[Hot reload](hot-reload.md)**.

`#![no_std]` is required: there is no Rust standard library inside the game. `alloc` works
(`extern crate alloc;` for `Vec`, `String`, `format!`), backed by the game's own heap.

## Registering menus & actions

> **IMPORTANT KEY BINDING RULE**
> * **Always use `m.mod_menu(handler)`** (the standardized `"menu"` action) instead of hardcoding an `F#` key for your mod's menu. When a player installs or enables your mod, the VIper Launcher automatically assigns the next free `F5`–`F12` key in `mods/<mod>.toml` and lets them view or rebind it in the **Key Bindings** tab.
> * **Do not bind simple actions to hotkeys by default.** Use `Key::None` (`m.action("name", Key::None, ...)`) or `m.unbound_action("name", ...)`. When a default key is the point of the mod (a one-key toggle), use a modifier chord such as `Ctrl+Shift+<letter>` that no other store mod uses as a default. **`F4` / `M`** is reserved for the Default Mod (VIper Trainer), **`F1`** is reserved by VIctory's in-game overlay, and **`F5`–`F12`** are assigned to each mod's menu button by the user in VIper's **Key Bindings** tab.
> * **Name the player's key, not your default.** `m.key_setting("toggle")` returns the `[keys]` binding the player chose (`None` when they kept the default), so messages like "press Ctrl+Shift+T" stay right after rebinding.

```rust
m.mod_menu(MyMenu::default());                                      // recommended: standardized "menu" button (auto-assigned F5–F12)
m.action("spawn_vehicle", Key::None, |g| { ... });                  // unbound by default; player binds in Key Bindings
m.unbound_action("rare_thing", |g| { ... });                        // equivalent to Key::None
// Legacy / explicit defaults (avoid hardcoding F# keys in published mods):
m.menu([Key::F4, Key::M], MyTrainer);                               // multiple keys (comma-separated in TOML: "F4, M")
m.action("panic_button", Chord::new(Key::K).ctrl().shift(), |g| { ... });
```

* Names are lower-case letters, digits and `_`. They identify the action in `viper.log`, in the
  config file, and in the launcher's **Key Bindings** tab.
* **Never bind actions to `Key::F1`**: VIctory reserves `F1` for its built-in in-game settings
  overlay and intercepts the keypress before the game or VIper receives it.
* A closure may capture and mutate its own state (`FnMut`); actions always run on one thread, inside the hook.
* An action returns `viper::Result<()>`. Errors are logged with the action's name.
* Actions must not panic: a panic is logged and ends the game process.
* **Chord keys are masked for input mods.** When a chord fires (`Ctrl+F9`), VIper marks its key
  and modifiers on the shared bus until each is released; `viper::input::chord_held(vk)` /
  `chord_held_mask()` read that, so an input mod such as Keyboard & Mouse skips them. The
  modifier's first press still reaches the game before the chord exists, so prefer plain keys
  that Keyboard & Mouse doesn't bind.
* **Every menu works with a controller, with no code in the mod.** Holding the menu chord for
  600 ms (`viper.pad_menu_hold_ms`) opens the menus. The chord is `viper.pad_menu_chord`: View +
  D-pad down by default (View is Back on older Xbox pads, Create / Share on a DualSense), or any two
  or more buttons such as `"L3+R3"` (the chord before this version), `"DPadDown+L3+R3"`,
  `"LB+RB+DPadUp"` or `"View+Menu"`. Once every chord button is down the game's controls are
  blocked until they are all let go, so the held buttons do nothing in the game (a held View doesn't
  open the map); press D-pad down first, since View alone switches the camera before the chord
  exists. L3 + R3 is the exception: a short L3 + R3 is the game's focus mode, so with that chord
  nothing is blocked until the hold completes. One mod menu opens at once;
  with several, a "VIper Mods" list shows them and the chosen mod opens its own. The same hold
  closes an open menu, and the game's controls stay blocked until every chord button is let go.
  Chord buttons held together never steer a menu (holding View + D-pad down to close one doesn't
  scroll it). One
  physical press is one menu input: menu presses take one pad source at a time, and the same input
  from the keyboard and the pad (a runtime turning keys into pad buttons, LARP's Enter / Backspace /
  arrows, or the other way round) within 120 ms counts once. In a menu the D-pad or
  left stick moves, A / Cross selects, B / Circle goes back (and closes on the first page), and
  LB / RB (L1 / R1) page. The pad is read below the game's controls (the game's own pad devices,
  GameInput, XInput and the bus), so it works with any runtime's pad, a native DualSense under LARP
  included, and every one of the game's control actions (about 700: the phone on D-pad up, melee on
  B / Circle, all of them, whatever drives them) stays disabled while the menu is open, through the
  game's own "disable all controls for a while" with a deadline it keeps between VIper's calls.
  Mods built on different VIper versions share the chord: the newest one hosts it and the picker
  (it lists its level on the bus and moves its menu ahead of older mods', where they look for the
  host), lists older mods' menus (mods from before controller menus aren't listed), relays the pad
  to the menus of mods too old to list a level (only while one runs: every newer mod reads the
  game's pad devices itself and ignores the relay, which would otherwise count a short press twice),
  and blocks the game's controls for them too. The host also lists its chord and
  hold on the bus, and every mod on this version or later uses the host's, so one `viper.toml`
  decides for all of them. Mods built before the chord could be set know only L3 + R3, and no
  setting changes them: alone (or hosting, when no newer mod has a menu) they still open on L3 + R3
  (older ones on a tap); with a newer mod hosting they leave the chord to it, but a menu of theirs
  opened from the picker closes with B / Circle or their own L3 + R3 hold, not the new chord. They
  need a rebuild on this version. Keys and buttons that
  worked the menu (arrows, Enter, Esc, Backspace, the menu's hotkey, D-pad, A, B, the chord) keep the game's
  controls blocked until they are let go, so backing out never reaches the game as a punch or the
  pause menu. Each menu open logs a `pad sources:` line (what each source reads) to the mod's log.
  Design menus for it: changing a value is selecting its row (cycle through
  values on Select, as left / right only reach pages the mod draws itself). The chord reaches
  mods built on this version or later; `viper.pad_menu = false` turns it off.
* **Menu text fits itself.** A page title (40 px bold) that doesn't fit shrinks to 28 px and a row
  label or right-side value (19 px) to 15 px; if it still doesn't fit it is cut with "…". A row
  label without right-side text uses the full row width. Short labels still read best.

There is deliberately no callback that runs continuously: everything a mod does starts from an
action, from a timer an action (or `Mod::on_start`) scheduled, or from `on_start` itself.

## The game API

`g: &Game` proves the code runs inside an action, in the hook. Everything else hangs off it:

| Call | Returns |
|---|---|
| `g.player()` | `Result<Player>`; `Error::NotInGame` during loading and menus |
| `g.spawn_vehicle(model, at, heading)` | `Result<Vehicle>`; a model not in memory is requested and the call returns `Error::ModelStreaming` until it is in |
| `g.spawn_ped(model, at, heading)` | `Result<Ped>`; models are requested like `spawn_vehicle`'s; `ped.delete()` removes it again |
| `g.spawn_object(model, at, heading)`, `g.spawn_object_on_ground(...)` | `Result<Object>`; a prop (any model that is neither a ped nor a vehicle), the second standing on the ground; `object.delete()` removes it. The model must be in memory (a prop of that model is in the world nearby), else `Error::ModelNotLoaded` |
| `g.peds_near(at, m)`, `g.objects_near(at, m)` | `Vec<Ped>` / `Vec<Object>`, nearest first (peds exclude the player) |
| `g.ped_models()`, `g.object_models()` | `Vec<Model>`: every ped / prop model the game defines, loaded or not (names unknown) |
| `g.request_asset(asset)`, `g.is_asset_loaded(asset)`, `g.release_asset(asset)`, `g.assets(kind)` | animation dictionaries, particle assets and texture dictionaries (`Asset::anim_dict("name")`, `Asset::particle_asset(..)`, by hash, `Asset::texture_dict_hash(u64)`): request, poll, release; list every one the game has |
| `g.set_streaming_focus(Some(at), ms)` / `(None, 0)`, `g.request_collision_at(at)` | experimental: stream the world around a point instead of the player for at most 5 s (VIper restores it; a focus far from the player may stall the game, which waits for the collision under the player); a one-shot collision request |
| `g.cutscene_active()`, `g.cutscenes()`, `g.skip_cutscene()` | `bool` / `Vec<Cutscene>` (name hash, time, length, skippable) / `Result<bool>`: skips the cutscene playing as holding the skip button does; `false` while the game doesn't allow it yet. See `mods/examples/cutscene-skip` |
| `g.request_model(model)`, `g.is_model_loaded(model)`, `g.release_model(model)` | `Result<bool>` (loaded yet?) / `Result<bool>` / `bool`; a request keeps the model in memory until released |
| `g.spawn_vehicle_cheat(model)` | `Result<()>`; the game's vehicle cheat: places the vehicle next to the player a moment later, no handle; **counts as a cheat used**. Prefer `g.spawn_vehicle`, which requests the model itself: in testing the game sometimes went down within half a minute of this call |
| `g.nearest_vehicle(max_m)` | `Result<Vehicle>`; `Error::NotFound` if none (excludes the player's own) |
| `g.max_wanted_level()`, `g.set_max_wanted_level(n)` | `u32` / `Result<()>`; 0..=6, 0 = nobody can become wanted |
| `ped.position()`, `ped.heading()`, `ped.ahead(m)` | `Result<Vec3>` / `Result<f32>` |
| `ped.teleport(to)`, `ped.set_heading(h)` | `Result<()>` |
| `ped.model()`, `ped.vehicle()`, `ped.is_alive()` | `Result<Model>`, `Result<Option<Vehicle>>`, `bool` |
| `player.give_weapon(weapon, ammo)` | `Result<()>`; adds the weapon with ammo and draws it shortly after |
| `player.enter(&vehicle)` | `Result<()>`; driver's seat, at once |
| `player.wanted_level()`, `set_wanted_level(n)`, `clear_wanted_level()` | `Result<u32>` / `Result<()>`; 0..=6, applied at once |
| `player.set_ignored_by_police(b)`, `ignored_by_police()` | `Result<()>` / `Result<bool>`; crimes add no wanted level |
| `player.never_wanted(on)` | `Result<()>`; clears the level, maximum 0, crimes ignored (off restores) |
| `vehicle.position()`, `heading()`, `model()`, `is_alive()` | as for peds |
| `ped.health()`, `max_health()`, `set_health(n)`, `set_max_health(n)` | `Result<i32>` / `Result<()>` / `Result<i32>` (the max it got: the player's is capped, 200 in a fresh game) |
| `ped.death_state()`, `damage(n)`, `kill()`, `resurrect()` | `Result<DeathState>` (alive, downed, dying, dead) / `Result<()>`; damage goes through the game's damage path, `resurrect` only on a dying or dead ped |
| `ped.set_proof(DamageType::FIRE, on)`, `is_proof(..)`, `set_damage_multiplier(..)` | `Result<()>` / `Result<bool>`; immune to one kind of damage (`BULLET`, `MELEE`, `EXPLOSION`, `FIRE`, `FALL`, `DROWNING`, `ELECTRIC`, `VEHICLE`, ...) |
| `ped.set_can_ragdoll(b)`, `can_ragdoll()` | `Result<()>` / `Result<bool>` |
| `ped.config_flag(n)`, `set_config_flag(n, b)`, `set_combat_attribute(n, b)`, `set_accuracy(pct)` | the game's per-ped switches (most unnamed in this build) |
| `g.set_player_model(model)`, `g.restore_player_model()`, `g.switch_player_to(&ped)` | `Result<()>`; play as a new ped of any ped model (the own ped is kept aside), back, or take over any ped |

`Player` dereferences to `Ped`, so every ped method works on the player.

### Entities

`Ped`, `Vehicle` and `Object` dereference to `Entity`, a handle to any entity (ped, vehicle,
object or building) with what they all have:

| Call | Returns |
|---|---|
| `e.kind()`, `e.is_alive()` | `EntityKind` (`Ped`, `Vehicle`, `Object`, `Building`), `bool` |
| `e.position()`, `e.heading()`, `e.rotation()`, `e.basis()` | `Result<Vec3>`, `Result<f32>`, `Result<Rotation>` (pitch, roll, yaw in radians), `Result<[Vec3; 3]>` (right, forward, up) |
| `e.set_position(to)`, `e.set_heading(h)` | moves / turns any ped, vehicle (with its occupants) or object at once |
| `e.velocity()`, `e.speed()`, `e.set_velocity(v)` | m/s, world axes; `Error::Refused` without physics (buildings) |
| `e.health()` | `Result<(f32, f32)>`: health and maximum, as the game's scripts read them |
| `e.is_ambient()` | `Result<bool>`: part of the world's traffic and pedestrians (not a mission's) |
| `e.delete()` | `Result<()>`; never the player; peds and objects this mod spawned, vehicles no mission owns, ambient people the game would remove itself; not other objects or buildings |
| `e.handle()`, `g.entity_from_handle(h)` | the game's own 16-byte handle (`ScriptHandle`) for its script commands, and back |
| `e.as_ped()`, `as_vehicle()`, `as_object()`, `object.is_pickup()` | `Option<...>`, `Result<bool>` |
| `e.address()` | the entity's address in game memory, for mods that read the game's structures |

World queries (closest first; the player-relative ones leave out the player and the vehicle they
are in):

| Call | Returns |
|---|---|
| `g.peds()`, `g.vehicles()`, `g.objects()`, `g.pickups()`, `g.entities(kind)` | every one in the world |
| `g.nearby_peds(r)`, `nearby_vehicles(r)`, `nearby_objects(r)` | `Result<Vec<...>>` within `r` m of the player |
| `g.closest_ped(r)`, `closest_vehicle(r)`, `closest_object(r)` | `Result<...>`; `Error::NotFound` if none |
| `g.entities_near(kind, center, r)` | `Result<Vec<Entity>>` around any point |
| `g.pool_stats()` | `Vec<PoolStats>`: live count and capacity of each entity pool |

Queries and physics (`viper::query`):

| Call | Returns |
|---|---|
| `g.raycast(from, to, Hits::EVERYTHING, Some(&me.entity()))` | `Result<Option<RayHit>>`: the first thing hit (position, normal, entity or `None` for the map); only loaded collision is found |
| `Hits::MAP`, `PEDS`, `OBJECTS`, `VEHICLES` (combine with `|`) | what a probe can hit |
| `g.water_height(at)` | `Result<Option<f32>>`: the water surface height there, `None` on land (loaded areas only) |
| `e.activate_physics()` | wakes a resting physics body (it then reacts to pushes and velocity) |
| `e.apply_force(Force::Impulse, force, offset, relative)` | pushes an entity with a physics body |
| `e.alpha()`, `e.set_alpha(a)`, `e.reset_alpha()` | see-through drawing: 255 opaque, 0 invisible (up to 96 entities at a time) |

Particle effects (`ParticleEffect`, `LoopedEffect`, `EffectOptions`):

| Call | What it does |
|---|---|
| `g.particle_effects()`, `g.is_particle_effect_loaded(e)` | every effect in the currently loaded particle lists (request more with `g.request_asset(Asset::particle_asset(..))`) |
| `g.play_particle_effect(e, at, opts)`, `g.play_particle_effect_on(e, &ent, offset, opts)` | plays an effect once at a point or attached to an entity (`EffectOptions` sets rotation in radians, scale up to 50, and optional RGBA tint) |
| `g.start_looped_effect(e, at, opts)`, `g.start_looped_effect_on(e, &ent, offset, opts)` | starts a looping effect and returns a `LoopedEffect` handle |
| `g.is_looped_effect_active(h)` | whether the looping effect is still running |
| `g.set_looped_effect_colour(h, r, g, b)`, `set_looped_effect_alpha(h, a)`, `set_looped_effect_scale(h, s)` | adjusts colour (0..1), alpha (0..1), and scale (0..50) while running |
| `g.set_looped_effect_offsets(h, offset, rot)`, `set_looped_effect_evolution(h, name, val)` | updates position/offset, rotation (radians), or a named evolution parameter |
| `g.stop_looped_effect(h)`, `g.remove_looped_effect(h)` | stops emitting (particles fade out) or removes immediately |

Handles borrow from `g` and can't outlive the action. Each method re-checks that the entity still
exists (`Error::EntityGone` otherwise), so a handle never touches freed memory.

Headings are radians, 0 = north, counter-clockwise; `Vec3` is x east, y north, z up, in metres.

### Talking to the player: text, subtitles, blips

Everything goes through the game's own UI, and each call is one-shot: the game keeps text up for
its duration and blips on the map until they are removed.

| Call | What it does |
|---|---|
| `g.notify(text)` | A short hint in the top-left box, up for a time that follows its length |
| `g.help_text(text, ms)`, `g.help_text_until_cleared(text)`, `g.clear_help_text()` | The same box, for a set time or until cleared |
| `g.subtitle(text, ms)`, `g.remove_subtitle(line)` | A subtitle line at the bottom of the screen |
| `g.big_message(title, subtitle, seconds)` | The game's banner across the top: large title, small label above |
| `g.add_blip(kind, at)`, `g.add_radius_blip(kind, at, radius_m)` | A blip on a point, or an area |
| `g.add_blip_on_vehicle(kind, &v)`, `g.add_blip_on_ped(kind, &p)` | A blip that follows the entity (VIper moves it on every hook call) |
| `g.set_blip_name(b, text)`, `g.set_blip_label(b, label)` | The name the map shows |
| `g.set_blip_style(b, style, on)`, `g.set_blip_type(b, kind)` | Colours, flashing and the like are styles layered over the type |
| `g.remove_blip(b)`, `g.blip_exists(b)`, `g.blip_info(b)` | |
| `g.set_waypoint(at)`, `g.clear_waypoint()` | The player's map waypoint; the game draws the route there |
| `g.text(label)`, `g.replace_text(label, text)` | A text-table label's text; replace it (not longer than the current text) |

Blip types and styles are entries of the game's blip table, named `BLIP_STYLE_...`:
`BlipType::named("BLIP_STYLE_STORE")`, or the constants on `BlipType` (`WAYPOINT`, `LOCATION`,
`OBJECTIVE`, `CAR`, `RADIUS`; styles `FRIENDLY`, `ENEMY`, `NEUTRAL`, `FLASH`, `RED`, `GREEN`, `BLUE`,
`YELLOW`, `PINK`). `g.blip_types()` lists every one the game has. See `mods/examples/marker`.

### NPC speech: bubbles and subtitles

`viper::speech` makes a ped say a line of text. VIper draws it, times it and takes it down: a bubble
over the ped's head that follows them while they are in sight, or a subtitle line with the
speaker's name at the bottom of the screen. Every mod's lines go over the bus to one mod (the one
built on the newest VIper; the first in load order on a tie), which queues them together and
draws them all, so two mods talking through the same ped take turns instead of drawing over each
other.

```rust
use viper::speech::{self, Priority, SayOpts, Style};

m.on_start(|g| {
    // How this mod's speakers look: name tag colour, size, icon (and a default name).
    speech::define_style(g, "crew", Style::new(0xE8A33D).icon('★'));
    Ok(())
});

m.action("talk", Key::F9, |g| {
    let ped = g.closest_ped(10.0)?;
    speech::say(g, &ped, "Keep your head down.", SayOpts::new().name("Marco").style("crew"))?;
    Ok(())
});
```

| Call | What it does |
|---|---|
| `speech::say(g, &ped, text, opts)` | The ped says `text` once its earlier lines are done |
| `speech::say_ambient(g, &ped, text)`, `say_ambient_styled(g, &ped, text, style)` | Chatter: only from a ped quiet for 25 s, never queued, never interrupts; players can turn it off |
| `speech::clear(g, &ped)` | Takes the ped's line down and drops its waiting ones (every mod's) |
| `speech::clear_mine(g)` | Takes down every line this mod said |
| `speech::define_style(g, key, Style::new(0xRRGGBB).name(..).size(..).icon(..))` | A look for a gang, faction or character, picked per line with `.style(key)` |
| `ped.head_position()` | Where the ped's head bone is (what bubbles hang from) |

`SayOpts::new()` builders: `.secs(4.0)` (default: from the text's length, 2 to 9 s), `.name("Marco")`,
`.color(0xFF8800)`, `.icon('★')` (one of `speech::ICONS`), `.style("crew")`, `.mode(Mode::Subtitle)`
or `Mode::Bubble` (followed when the player's mode is `auto`), `.priority(Priority::High)`.

How lines behave:

* **One at a time per ped.** The next line waits for the current one to end, plus a short gap. A
  line of higher priority (`Ambient` < `Low` < `Normal` < `High`) cuts the current one short. A ped
  keeps at most four lines waiting. The same text from the same ped within 6 s is dropped, so
  calling `say` every frame shows the line once.
* **Bubble or subtitle.** A bubble shows while the ped is on screen, within the player's distance
  and not behind a wall (the camera's line of sight is checked); it fades in and out, shrinks a
  little with distance, and fades away when the ped leaves the view. A line whose speaker is out of
  sight when it starts goes to the subtitle line instead (ambient lines are then not shown).
* **Hidden** during cutscenes, while a VIper menu or text prompt is up, and while the game is paused
  (pause menu, map, loading); lines keep their time meanwhile. The phone doesn't hide them yet.
* **Text**: Latin letters with accents, dashes, curly quotes, "…" and `speech::ICONS`; anything else
  shows as `?`. Bubbles wrap to four lines, subtitles to two, then end in "…".
* A mod may send 12 lines a second; more fail with `Error::Busy`.

Players set it up in `viper.toml`:

```toml
[speech]
enabled = true      # false: no speech text from any mod
mode = "auto"       # auto, bubble or subtitle
size = 1.0          # text size, 0.5 to 2
secs = 0            # 0: each line's own time; more: every line stays up at least this long
distance = 25       # metres: bubbles further away fade out
ambient = true      # false: no ambient chatter
```


### Scaleform movies

A mod can show its own Scaleform movie (an AS3 SWF/GFX it carries) through the game's UI, over the
HUD, and call into it. The game advances and draws the movie every frame by itself, so animations
live in the movie and the mod only calls it when something changes.

| Call | What it does |
|---|---|
| `g.load_movie(bytes)` | Loads a mod's own movie (`include_bytes!` of an uncompressed `GFX` or `FWS` file); hidden at first |
| `g.request_movie(name)`, `g.request_movie_hash(hash)` | One of the game's movies, by its name in the game's data |
| `movie.ready(g)`, `movie.show(g)`, `movie.hide(g)` | Ready once it has run its first frame (`Error::NotReady` before: try again on a later call) |
| `movie.call(g, "root.f", &[MovieArg::Int(3), ...])` | Calls an ActionScript function; returns its result as a `MovieValue` |
| `movie.get(g, "root.score")`, `movie.set(g, "root.alpha", MovieArg::Num(0.5))` | Variables |
| `movie.release(g)` | Takes it off the screen at once and unloads it over the next two seconds |
| `g.game_movies()`, `g.hide_game_movie(&m)`, `g.show_game_movie(&m)` | The game's own movies on screen (its HUD parts: `"hud"`, `"minimap"`, ...): hide one as the game does, or show it again |
| `g.game_movie_get(&m, path)`, `g.game_movie_set(&m, path, value)` | Reads or sets an ActionScript variable on one of the game's movies (`"root.visible"`, `"root.alpha"`) |

Arguments are `MovieArg::{Null, Bool, Int, UInt, Num, Str}`. `mods/examples/hud_widgets` builds its
movie from Haxe (`movie/build.sh`, like the trainer menu's `crates/viper/menu`) and shows
instructional buttons, a timer bar that counts itself down and a countdown.
### Peds and vehicles through the game's commands

These are backed by the game's own script commands (each verified for the supported build), so
the game applies its own rules.

| Call | Returns |
|---|---|
| `ped.health()`, `max_health()`, `set_health(n)`, `set_max_health(n)` | `Result<i32>` / `Result<()>`: health as the game's commands count it (`ped.entity().health()` gives the exact pair) |
| `ped.death_state()`, `damage(n)`, `kill()`, `resurrect()` | `DeathState` (alive, downed, dying, dead); damage goes through the game's full damage path |
| `ped.set_proof(kind, on)`, `is_proof(kind)`, `set_damage_multiplier(kind, x)`, `damage_multiplier(kind)` | per `DamageType` (bullet, fire, explosion, fall, ...) |
| `ped.config_flag(n)`, `set_config_flag(n, on)`, `set_combat_attribute(n, on)`, `combat_attribute(n)`, `set_accuracy(pct)` | the game's ped flags and combat settings, by number |
| `ped.set_can_ragdoll(b)`, `can_ragdoll()` | whether the ped falls over limp when hit |
| `g.set_player_model(model)`, `g.switch_player_to(&ped)`, `g.restore_player_model()`, `g.player_model_changed()` | play as another ped (a new one of `model`, or an existing one), and back |
| `vehicle.passenger_seats()`, `occupant(seat)`, `driver()`, `occupants()`, `is_seat_free(seat)`, `has_free_seat()` | seats are `Seat::Driver` / `Seat::Passenger(n)` |
| `ped.put_in_vehicle(&v, seat)` | `Result<()>`; any ped into any seat |
| `vehicle.set_power_percent(p)`, `power_percent()`, `set_dirt(d)`, `dirt()` | engine power change (top speed and pull) and how dirty it looks |
| `vehicle.door_count()`, `wheel_count()`, `door_open_ratio(door)` | doors (`Door::FrontLeft`, ...) and how far each is open (0 shut, 1 fully open) |
| `vehicle.set_engine_on(on, instantly, stay_off)`, `is_engine_on()` | a vehicle spawned in the same action reads as not set up yet: use it from a later action or a timer |
| `vehicle.set_tint(r, g, b)`, `tint()` | `Result<()>` / `Result<(u8, u8, u8)>`; a colour the game keeps in the vehicle's shader; which surface it colours is not confirmed yet |
| `vehicle.parts()`, `part_state(hash)` | `Result<Vec<VehiclePart>>` / `Result<bool>`; the vehicle's part state flags (hashes, names unknown; what they show is not confirmed yet; none on vehicles VIper spawned) |
| `vehicle.custom_items()`, `has_custom_item(hash)`, `add_custom_item(hash)`, `remove_custom_item(hash)` | `Result<Vec<VehicleCustomItem>>` / `Result<bool>` / `Result<()>`; allowed customisation items (hashes and slot ids) on the vehicle's appearance component |
| `vehicle.is_tyre_burst(w, on_rim)`, `burst_tyre(w, on_rim, damage)`, `fix_tyre(w)` | per `Wheel` (`FrontLeft`, `FrontRight`, `MidLeft`, `MidRight`, `RearLeft`, `RearRight`); burst and fix apply on the next game tick |
| `vehicle.tyres_can_burst()`, `set_tyres_can_burst(can_burst)` | `Result<bool>` / `Result<()>`; `false` enables bulletproof tyres (also `false` on vehicles without wheels) |

Weapons and the game's control actions have their own sections below.

### Tasks and AI

Peds do things through the game's own AI tasks, given the way the game's scripts give them. Each
call hands the ped one task (replacing its current scripted task) and returns a `Task`, a small
copyable handle whose `status(g)` is `Waiting` (not picked up yet), `Running`, `Paused` (the ped is
reacting to something urgent first) or `Done`. The game carries the task out by itself.

| Call | Does |
|---|---|
| `ped.go_to(at, Gait::Walk)`, `go_to_entity(&e, gait)` | walk / run / sprint there on the navigation mesh; the task holds the ped at the point (it stays `Running`), so check arrival by distance |
| `ped.follow(&e, offset, gait, None)` | keep at an offset from another entity (x right, y ahead of it) |
| `ped.wander()`, `stand_still(Some(ms))`, `turn_to(heading, timeout)`, `face(&e, duration)` | idle behaviours |
| `ped.flee_from(&e)`, `flee_from_point(p)` | run away and keep away |
| `ped.fight(&other)`, `fight_nearby(center, radius)` | the game's combat AI (cover, weapons, fists) |
| `ped.enter_vehicle(&v, Seat::Driver, gait, timeout)`, `leave_vehicle(&v)` | walk up and get in / open the door and climb out |
| `ped.leave_vehicle_warp(&v)`, `leave_any_vehicle(delay, warp)`, `leave_vehicle_with(&v, flags)` | out at once without the animation / out of whatever vehicle it is in / the game's exit flags |
| `ped.drive_to(&v, at, speed, DrivingStyle::NORMAL, stop_within)`, `cruise(&v, speed, style)` | drive (the ped must be the driver) |
| `task.cancel(g)`, `ped.clear_tasks()` | stop one task / everything at once |
| `ped.task_of(TaskKind::FIGHT)` | the status of a task of that kind, whoever gave it |
| `g.give_weapon(&ped, weapon, ammo)` | arm any ped (it draws the weapon) |

`g.task_sequence(&ped)?` runs tasks one after another: `.then(f)` (done when its task is),
`.then_until(f, cond)`, `.then_for(ms, f)`, `.repeat(true)`, `.step_timeout(ms)`, `.start()`.

Relationship groups are the game's own: `ped.set_relationship_group(RelationshipGroup::PLAYER)`
makes a ped a companion of the player; `g.set_relationship(a, b, Relationship::Hate)` (one
direction) and `set_relationship_both` change how groups treat each other; `g.relationship_groups()`
lists them. New groups can't be created from a mod (the game creates them only for a running
script). `g.squad(&leader)?.member(&p)?.formation(Formation::Wedge, 2.0).defend(40.0).start()`
keeps peds with a leader: in formation on foot, into and out of the leader's vehicle, fighting
back when the leader is hurt. `mods/examples/bodyguard` puts it together.

### Models and weapons

* `g.vehicle_models()` lists every vehicle the game has, with the name and make it shows (in the
  player's language); `g.find_vehicle_models("banshee")` searches them (`viper::catalog::search`).
  Each gives a `Model` to spawn.
* `g.weapons()` lists every weapon the game defines as an item, with its name and group;
  `player.can_take_weapon(w)` says whether the player can carry it now.
* Models are 64-bit hashes and weapons 32-bit hashes (`Model::from_hash`, `Weapon::from_hash`), so
  a config can also name them by hash. Weapon names from earlier games (such as `WEAPON_PISTOL`)
  don't exist in this one: look weapons up with `g.weapons()` instead of `weapon!`.

### Errors

`viper::Error` is a small enum: `NotInGame`, `EntityGone`, `UnknownModel`, `WrongModelKind`,
`ModelStreaming`, `ModelNotLoaded`, `UnknownWeapon`, `NoInventory`, `NotFound`,
`InvalidArgument(_)`, `Refused(_)`, `Unsupported(_)`.

`ModelStreaming` is special: returned from an action, it makes VIper run the action again on later
dispatches until the model is in or `viper.model_wait_ms` (default 5000) has passed, after which
the action fails with `ModelNotLoaded`. The action is never blocked while it waits. Models of
vehicles near the player are always loaded; `g.spawn_vehicle` requests any other model itself, so
returning its `ModelStreaming` from the action (or a timer step) is all a mod needs, as the example
trainer does.

`Unsupported` means a feature's game addresses aren't known for a build (none, in the supported
build).

### World

The clock, the weather and the look of the scene. Each is one call; the game keeps the state (a
held rain level stays until cleared, a blend runs to its end).

| Call | Returns |
|---|---|
| `g.clock()`, `g.clock_time()`, `g.set_clock(h, m)` | `(h, m)` / `(h, m, s)` / `Result<()>` |
| `g.date()`, `g.weekday()`, `g.set_date(Date { day, month, year })` | the game's date (month 1 to 12; weekday 0 = Sunday) |
| `g.advance_clock(h, m, s)` | `Result<()>`; moves the clock forward, rolling the date over |
| `g.set_minute_length(ms)`, `g.reset_minute_length()` | how many real ms a game minute lasts (default 5000) |
| `g.freeze_clock(b)`, `g.is_clock_frozen()` | stops the clock, held until switched off |
| `g.weather_types()` | `Vec<(u32, &str)>`: every weather type (hash, known name or "") |
| `g.set_weather(hash)`, `g.held_weather()`, `g.clear_weather()` | changes the weather at once and holds it / lets it cycle again |
| `g.blend_weather(hash, seconds)`, `g.set_weather_state(from, to, blend)`, `g.weather_state()` | blends and the blend now (`WeatherState`); names in `viper::weather` |
| `g.set_rain_level(Some(l))`, `g.set_snow_level(Some(l))` | holds rain or snow (0 to 1) whatever the weather; `None` lets the weather decide |
| `g.lightning_flash()` | the weather's lightning flashes once |
| `g.set_traffic_density(Some(d))`, `g.set_parked_vehicle_density(Some(d))` | fewer moving / parked vehicles (0 to 1), held until `None` |
| `g.set_slow_motion(Some(s))` | slows the game (0.05 to 1), held until `None` |
| `g.set_timecycle_modifier(name)` (or `_hash(h)`), `set_timecycle_modifier_strength(s)`, `timecycle_modifier_index()`, `clear_timecycle_modifier()` | a colour and lighting grade from the game's data over the scene (see Files and data files for loading your own) |
| `g.add_explosion(at, kind, damage, audible, invisible, shake)`, `g.explosion_near(kind, at, r)` | an explosion from the game's table / whether one is going off there |
| `g.interior_by_name(hash)` | `Option<Interior>`; `interior.location()` (position, name hash), `is_ready()` |
| `interior.set_entity_set(set, on)`, `is_entity_set_on(set)` | switch an interior's named prop groups, held by the game |
| `g.clear_area(r)` | `Result<(u32, u32)>`; removes ambient vehicles and people around the player |

The game maps several weather names to its own variants, so `weather_state()` can report another
type than the one set.

### Sounds, radio, clothes and stats

Names the game hashes (sounds, sound sets, radio stations, clothing items, stats) are taken as
text (hashed with `viper::hash::joaat`) or as the hash itself.

| Call | Returns |
|---|---|
| `audio::play_frontend(g, set, sound)`, `audio::sound_exists(g, set, sound)` | a sound of a sound set, played the way the game's menus and HUD play theirs (fire and forget); `Error::NotFound` if the game has no such sound |
| `audio::radio_stations(g)`, `audio::player_radio_station(g)`, `station.set_locked(g, b)` | the radio wheel's stations, the player's, hiding one from the wheel |
| `appearance::Outfit::of(g, &ped)`, `Outfit::new(g)`, `o.items(g)` | what a ped wears, as a list of `Item { hash, variant }` |
| `o.add(g, item)`, `o.remove(g, hash)`, `o.set_variant(g, item)`, `o.release(g)` | edit it |
| `o.apply(g, &ped, \|g, r\| ..)` | dresses the ped: the game streams the clothes in and changes the ped; the callback runs once it wears exactly the outfit |
| `ped.is_wearing(hash)`, `ped.take_off(hash)` | one item |
| `stats::Stat::new(base, item, scope)` / `Stat::named(..)`: `int(g)`, `float(g)`, `bool(g)`, `exists(g)` | reads the game's stats (`None` if it has no such stat); read-only |
| `stats::autosave(g)`, `stats::is_saving(g)` | an autosave, as at the game's checkpoints |
| `ped.config_flag(n)`, `ped.set_config_flag(n, b)` | the game's per-ped behaviour switches, 0 to 1115 (numbered, unnamed) |

Outfits come from a pool the whole game shares: release them once applied. Sounds in the world or
on an entity aren't supported yet (the game's script sound commands only play for a running
script). See `mods/examples/outfit-editor`.

### Cameras

`g.gameplay_camera()` and `g.rendered_camera()` give a `CameraView` (position, rotation in radians,
field of view in degrees) of the camera following the player and of the one the frame was drawn
from; `g.rendered_clip()` its clip distances, `g.is_aiming()` whether the player aims. A mod's own
cameras:

| Call | Returns |
|---|---|
| `g.create_camera(at, rotation, fov)` | `Result<Camera>`; not shown yet |
| `g.render_cameras(&cam, blend_ms)`, `g.stop_rendering_cameras(blend_ms)`, `g.cameras_rendering()` | hand the screen to the camera (blending in) and back |
| `cam.set_position(at)`, `set_rotation(r)`, `look_at(from, to)`, `set_fov(f)`, `set_clip(near, far)`, `far_clip()` | `Result<..>` |
| `g.move_camera(&cam, view, ms, ease)`, `cam.set_view(view)`, `cam.view()` | glides to a new view (`Ease::Linear`, `In`, `Out`, `InOut`) / jumps there / reads it |
| `g.blend_cameras(&from, &to, ms, ease)` | makes `to` active, blending from `from` |
| `cam.attach_to(&entity, offset)`, `cam.point_at(&entity, offset)`, `detach()`, `stop_pointing()` | ride on an entity, keep turned to one |
| `cam.shake(kind, amplitude)`, `stop_shaking()`, `g.shake_cameras(..)`, `g.shake_gameplay_camera(..)`, `g.stop_shaking_gameplay_camera()` | shakes from the game's data (`viper::camera::shake`) |
| `cam.exists()`, `is_rendering()`, `is_blending()`, `is_shaking()`, `cam.destroy()` | a `Camera` is a plain id; destroy it when done |

The world streams around the player: for a camera far away, `g.set_streaming_focus(Some(at), ms)` or
`g.focus_on(&entity)` moves the streaming there (`set_streaming_focus(None, 0)` brings it back;
`g.is_focus_overridden()`). See `mods/examples/photo-mode`.

## Timers and sequences

Mod code runs when the game calls its cheat-input handler, several times a second. Inside an
action (or a timer) you can schedule more work; it runs on a later call, on the same thread, with
its own `Game`:

```rust
let id = g.after(2000, |g| g.notify("two seconds later"));        // once
g.every(1000, |g| { viper::log!("tick"); Ok(viper::Flow::Continue) }); // until Flow::Stop
g.when(5000, |g| g.player().is_ok(), |g, ok| g.notify(if ok { "ready" } else { "gave up" }));
g.sequence("intro")
    .then(|g| g.notify("3")).wait(1000)
    .then(|g| g.notify("go"))
    .until(10_000, |g| g.player().map_or(false, |p| p.vehicle().ok().flatten().is_some()))
    .then(|g| g.notify("in a vehicle"))
    .start();
g.cancel(id);
```

A timer fires on the first call at or after its time, so it can be a few hundred milliseconds late,
never early. A step returning `Error::ModelStreaming` is run again on the next call. `Mod::on_start`
runs once when the player is first in the game; `Mod::author`, `description` and `url` describe the
mod in the log (and `Game::mod_info`). A mod linked into the game lives as long as the game
process. One loaded with [hot reload](hot-reload.md) is stopped when a new build replaces it:
`Mod::on_unload` hooks run then, to remove what it spawned and undo what it changed.

## Files and data files

A mod can have the game read its own files, through the game's own file devices and loaders
(`viper::files`):

```rust
use viper::DataFileKind;
static FILTERS: &[u8] = include_bytes!("filters.xml");

// Bytes the mod holds, as a game data file of a given kind.
let file = g.load_data_bytes(DataFileKind::TimecycleModifiers, "filters.xml", FILTERS)?;
g.set_timecycle_modifier("mymod_noir")?;
// ...
g.clear_timecycle_modifier();
g.unload_data_file(file);

// A folder as a game path: mymod:/x.xml reads <game folder>\mods\mymod\x.xml.
g.mount_game_folder("mymod:/", "mods\\mymod")?;
let f = g.load_data_file(DataFileKind::TimecycleModifiers, "mymod:/more_filters.xml")?;
let there = g.file_exists("mymod:/textures.xml");
g.unmount("mymod:/")?;
```

Files use the game's own formats. A load happens when it is called: data the game reads only while
it starts (most vehicle, weapon and ped tables) isn't re-read later, so `DataFileKind` lists only
the kinds whose loaders take a file at any time (timecycle modifiers for now). Unloading takes out
every definition the file names, so give yours names of your own. The game's own mount prefixes
(`common:/`, `platform:/`, ...) can't be unmounted. The example mod `mods/examples/filters` loads
screen filters this way.

### Timecycle modifier XML format and verified GTA VI tags

GTA VI uses `<timecycle_modifier_data version="1.000000">` with `<modifier>` blocks whose child
elements are `<variable_name>value 0.000000</variable_name>` (two floats: the target value and an
optional blend/range parameter, `0.000000` for standard overrides). Unknown tag names are silently
ignored — **do not guess GTA V tag names** (for example, `postfx_vignetting_intensity` and
`postfx_dof_blur_near/mid/far` do **not** exist in GTA VI).

Use `groupApplyTag="final"` (used by the game's own post-FX / calibration / cheat filters) or
`groupApplyTag="animpostfx"`, with `localApplyIndex="0"` and `userFlags="0"`.

Common verified GTA VI post-processing tags (from `common.rpf`):

| Category | Verified GTA VI tags | Notes / disable value |
|---|---|---|
| **Vignette** | `postfx_vignette_intensity`, `postfx_vignette_inner_radius`, `postfx_vignette_outer_radius`, `postfx_vignette_axis_scale_x`, `postfx_vignette_axis_scale_y`, `postfx_vignette_tint_r/g/b`, `postfx_vignette_bloom_intensity` | Set `postfx_vignette_intensity` to `0.000000 0.000000` to disable vignette. |
| **Depth of Field (DoF)** | `postfx_dof_fnumber`, `postfx_dof_focal_length`, `postfx_dof_focus_distance`, `postfx_dof_focus_distance_bias`, `postfx_dof_override_fnumber_blend`, `postfx_dof_override_focal_length_blend`, `postfx_dof_override_focus_distance_blend`, `postfx_dof_max_plane_coc`, `postfx_dof_max_plane_start_dist`, `postfx_dof_max_plane_end_dist`, `postfx_ptfx_dof` | GTA VI uses a physical camera lens model (there is no `postfx_dof_enable` boolean). To suppress DoF blur, set `postfx_dof_override_fnumber_blend` to `1.0` with a high `postfx_dof_fnumber` (e.g. `64.0`, default is `8.0`; lower = stronger bokeh), cap CoC with `postfx_dof_max_plane_coc` = `0.0` (`start_dist` `0.0`, `end_dist` `10000.0`), and set `postfx_ptfx_dof` = `0.0`. |
| **Exposure & contrast** | `postfx_exposure`, `postfx_exposure_tweak`, `postfx_exposure_min`, `postfx_exposure_max`, `postfx_contrast_amount`, `postfx_local_exposure_dt_contrast`, `postfx_local_exposure_enabled` | `postfx_exposure` shifts EV (e.g. `-0.75` darker, `+1.0` brighter). |
| **Color & saturation** | `postfx_desaturation`, `postfx_vibrancy_amount`, `postfx_color_grading_enabled`, `postfx_white_balance_dst_color_temp` | `postfx_desaturation`: `0.0` = full color, `1.0` = grayscale. |
| **Bloom & lens flares** | `postfx_intensity_bloom`, `postfx_lens_flares_intensity` | `0.0` disables bloom / lens flares. |
| **Film grain (noise)** | `postfx_noise`, `postfx_noise_size` | `postfx_noise` = `0.0` disables film grain. |
| **Chromatic aberration** | `chrom_aberration_coeff`, `chrom_aberration_coeff2` | `0.0` disables chromatic aberration. |
| **Lens distortion** | `lens_dist_coeff`, `lens_dist_cube_coeff` | `0.0` disables barrel/pincushion distortion. |
| **Motion blur** | `postfx_motionblurlength`, `postfx_motionblur_strength_scale` | `postfx_motionblurlength` = `0.0` disables timecycle motion blur. |

Example modifier disabling vignette, DoF, film grain, and chromatic aberration:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<timecycle_modifier_data version="1.000000">
  <modifier name="mymod_clean_view" description="" groupApplyTag="final" localApplyIndex="0" userFlags="0">
    <postfx_vignette_intensity>0.000000 0.000000</postfx_vignette_intensity>
    <postfx_dof_override_fnumber_blend>1.000000 0.000000</postfx_dof_override_fnumber_blend>
    <postfx_dof_fnumber>64.000000 0.000000</postfx_dof_fnumber>
    <postfx_dof_max_plane_coc>0.000000 0.000000</postfx_dof_max_plane_coc>
    <postfx_dof_max_plane_start_dist>0.000000 0.000000</postfx_dof_max_plane_start_dist>
    <postfx_dof_max_plane_end_dist>10000.000000 0.000000</postfx_dof_max_plane_end_dist>
    <postfx_ptfx_dof>0.000000 0.000000</postfx_ptfx_dof>
    <postfx_noise>0.000000 0.000000</postfx_noise>
    <chrom_aberration_coeff>0.000000 0.000000</chrom_aberration_coeff>
    <chrom_aberration_coeff2>0.000000 0.000000</chrom_aberration_coeff2>
  </modifier>
</timecycle_modifier_data>
```

## Textures

The game keeps textures in texture dictionaries, each filed under a name; a texture inside one is
found by the hash of its name (`viper::textures::hash`).

| Call | Returns |
|---|---|
| `g.texture_dict(name)` | `Option<TextureDict>`; `is_loaded(g)`, `textures(g)` (hash, width, height), `hold(g, b)` |
| `g.create_texture(name, width, height, &rgba)` | `Result<RuntimeTexture>`: a new dictionary `name` holding one texture also called `name`, from RGBA pixels (8 bits each, rows top to bottom). The game builds it in the background: `is_ready(g)`, `failed(g)`, `dict(g)`; `release(g)` frees it |
| `g.replace_texture(dict, name, with_dict, with_name)` | `Result<Replacement>`; `restore(g)`. Makes the texture point at another one; what looks it up by name afterwards (interface images, sprites) shows the new one, models loaded earlier keep theirs |
| `g.show_image(id, dict, texture_hash, ImageRect { x, y, width, height })`, `g.hide_image(id)` | a texture on screen through the game's UI, in UI pixels (1920 x 1080) |

See `mods/examples/billboard`.

## Game commands

`viper::commands` calls the game's own script commands directly: `commands::game_timer(g)`,
`commands::entity_coords(g, ped.handle()?)`, `commands::clock(g)`, `commands::set_clock(...)`,
model queries and more. Each wrapped command's handler is verified by the patcher for the
supported build. Entities are passed as 16-byte script handles (`ScriptHandle`): `e.handle()` on
any entity, ped or vehicle, and back with `g.entity_from_handle(h)`, `g.ped_from_handle(h)`,
`g.vehicle_from_handle(h)`.

For anything not wrapped yet, `unsafe { g.call(&COMMAND, &args, slots) }` calls a verified table
entry, and `unsafe { g.call_by_hash(hash, &args, slots) }` any handler the game has, found by
reading its code. Both are `unsafe` because nothing checks the arguments. Commands that act on
behalf of a script (creating script-owned resources or entities) need a running script: call them
inside `script.run_as(|| ...)`. See `mods/examples/stopwatch`.

`g.scripts()` lists the game's running scripts; `g.script(name_hash)` finds one. A `Script` reads
and writes its statics (`read_u32(offset)`, `write_f32(...)`; byte offsets, checked against the
block and re-checked against the script ending), and `script.run_as(|| ...)` runs a short closure
as that script (entering the script job channel, holding the script lock, and pushing the script's
VM context; `g.current_script_id()` returns its id while inside). Never wait or block inside
`run_as`.

### Fires

Fires live in a fixed 32-slot pool (`viper::fire`):

| Call | What it does |
|---|---|
| `g.start_fire(at)`, `ped.start_fire()` | Starts a world fire at `at` or a forced fire on `ped` (silently dropped if all 32 slots are full) |
| `g.fires()` | Active [`Fire`] snapshots (`position()`, `duration()`, `elapsed()`, `remaining()`, `is_attached()`) |
| `g.fire_count_in_range(center, r)`, `g.closest_fire(center, r)` | Counts active fires or finds the closest active fire within `r` m of `center` |
| `e.is_on_fire()`, `e.extinguish()` | Checks or extinguishes an active fire on a ped (available on `Entity`, `Ped`, `Player`) |
| `g.extinguish_fires_in_range(center, r)`, `g.extinguish_fire(fire)`, `g.extinguish_all_fires()` | Marks matching active fires expired so the game's next update clears them cleanly |

## Weapons

Methods on any `Ped` (so on the player too): `weapon_in_hand()`, `is_armed()`, `has_weapon(w)`,
`select_weapon(w)`, `holster_weapon()`, `drop_weapon()`, `remove_weapon(w)`,
`remove_all_weapons()`, `ammo(w)`, `max_ammo(w)`, `ammo_type(w)`, `set_ammo(w, n)`, `clip(w)`,
`clip_in_hand()`, `set_clip(w, n)`, `fill_clip(w)`. The player also has `give_weapon(w, ammo)`
and `set_weapon_slot_limit(enabled)`: the game lets the player carry only a few weapons of each
kind (two pistols, for example) and refuses more; `set_weapon_slot_limit(false)` lifts that until
it is set back to `true` (kept across deaths and character changes; `weapon_slot_limit()` reads
it; see `mods/examples/unlimited-carry`).
Inventory changes (removing, ammo) are requests the game applies a moment later. Clip counts
apply to the weapon in hand. See `mods/examples/loadouts`.

## Control actions

`viper::controls` reads the game's control actions, whatever the player's bindings or controller:
`pressed`, `released`, `just_pressed`, `just_released`, `value` (-1.0 to 1.0 for sticks),
`raw_value`. Name one with `control!("INPUT_JUMP")` or use the constants (`controls::AIM`, ...).
`controls::disable` blocks a control for the game's current input update only; the game clears it
at the next one, so it can't be held from a mod. `controls::disable_all_for(g, ms)` disables every
control action (pad, keyboard and mouse) and the game keeps them disabled for `ms`.
`controls::all(g)` lists every control action the game has, by name hash: with `pressed` it shows
what a button drives. Many GTA V names don't exist in this game (`INPUT_PHONE_UP`, every
`INPUT_CELLPHONE_*`, `INPUT_MELEE_ATTACK_ALTERNATE`, `INPUT_PAUSE_MENU`, ...); disabling an unknown
name does nothing, so check a name against `all` before relying on it.

## Settings

Players configure a mod in `mods/<name>.toml` next to its DLL (embedded with it when the game is
patched), or in `viper.toml` next to the game, which every mod reads and which overrides the
embedded settings. With a single mod, `viper-patch --config` / `--set` embed settings too.

```toml
[viper]
log_file = true          # viper.log next to the game
model_wait_ms = 5000
enabled = true           # false: run no actions
pad_menu = true          # false: no controller chord opens the mod menus
pad_menu_chord = "View+DPadDown"  # 2+ of A B X Y LB RB L3 R3 View Menu DPadUp/Down/Left/Right ("L3+R3": the old one)
pad_menu_hold_ms = 600   # how long the chord must be held (0: at once)

[speech]                 # NPC speech text from every mod (see "NPC speech" above)
mode = "auto"            # auto, bubble or subtitle; also enabled, size, secs, distance, ambient
game_language = "japanese"  # optional: the game's own language (text, subtitles, fonts); see below

[keys]                   # one line per action: a key, chord, comma-separated list ("F4, M"), or "none"
menu = "F4, M"
spawn_vehicle = "none"

[mod]                    # free-form, for the mod
vehicle = 0x0123456789ABCDEF
```

Read `[mod]` values while registering (they don't change while the game runs):

```rust
fn register(m: &mut Mod) {
    let ammo = m.setting_u64("ammo").unwrap_or(250) as u32;   // decimal or 0x hex
    let loud = m.setting_bool("loud").unwrap_or(false);
    let name = m.setting("greeting").unwrap_or("hello");      // raw text
    ...
}
```

### The game's language

The game carries 13 languages: English, French, German, Italian, Spanish, Mexican Spanish,
Brazilian Portuguese, Polish, Russian, Korean, Simplified Chinese, Traditional Chinese and
**Japanese**. Japanese text and its font library (Noto Sans JP) ship with the supported build, but
the game marks Japanese for another edition and never offers it. `game_language` under `[viper]`
switches the game to any of them, Japanese included: by name (`"japanese"`), English name
(`"Japanese"`), code (`"ja"`) or locale (`"ja-JP"`). VIper applies it once the player's own settings
are loaded (on the title screens, before the world), through the game's own settings manager, so the
game reloads its text and fonts itself. It is not saved in the game's settings: remove the line (or
set `"auto"`) to get the game's own choice back on the next start.

Mods can read the table and switch at run time with `viper::language` (`list`, `find`, `current`,
`request`).

The launcher's **Game language** picker writes `game_language` for the player (Off by default,
Auto, Match VIper language, or one of the 13). It is separate from VIper's own UI language below.

### Translations (VIper's UI language)

`language = "<code>"` under `[viper]` is the language of VIper's own text: the launcher, the
framework's menus, and every mod that ships translations. The launcher writes it (the language the
player picked in its settings, or with Auto the Windows display language), so every mod shows the
same one. `viper_rt::lang::LANGUAGES` lists the 29 languages; `viper::i18n::language()` is the one
to show, `viper::i18n::requested()` the one picked.

A mod ships one table per language, compiled in, and asks for text by key:

```rust
use viper::i18n::Strings;

static TR: Strings = Strings::new(&[
    ("en", include_str!("../i18n/en.toml")),   // English first: the source and the fallback
    ("de", include_str!("../i18n/de.toml")),
    ("ru", include_str!("../i18n/ru.toml")),
    // ...
]);

g.notify(&TR.t("vehicle.repaired"))?;                                 // "Vehicle repaired"
g.notify(&TR.f("vehicle.spawned", &[("name", &name)]))?;               // "Spawned {name}"
g.notify(&TR.n("peds.removed", count, &[]))?;                          // "{count} people removed"
Page::new(MAIN, TR.t("menu.title"), rows);
if let Err(e) = result { g.notify(&TR.f("spawn.failed", &[("why", &e.localized())]))?; }
```

`i18n/en.toml` is flat TOML, one `key = "value"` per line:

```toml
menu.title = "Spawn vehicle"
vehicle.repaired = "Vehicle repaired"
vehicle.spawned = "Spawned {name}"
peds.removed.one = "{count} person removed"
peds.removed.other = "{count} people removed"
```

- **Keys** stay the same in every language; `{placeholders}` too. Never build a sentence from
  translated pieces: one key with placeholders, so a translator can reorder.
- **Plurals:** `TR.n` picks `key.one`, `key.few`, `key.many`, `key.other`, ... by the language's
  CLDR rules (`viper_rt::lang::PluralRule::categories`: English needs `one` and `other`, Russian
  and Ukrainian `one`/`few`/`many`/`other`, Czech and Romanian `one`/`few`/`other`, Japanese-style
  languages only `other`), and fills `{count}`.
- **Fallback:** a key missing in a language shows the English text; a key missing in English shows
  the key.
- **Which languages:** the in-game menu font (DejaVu Sans, in the framework's menu movie) draws
  Latin (with Latin Extended-A and Vietnamese), Greek and Cyrillic (`viper_rt::lang::MENU_GLYPHS`;
  `menu::drawable` checks a string). Japanese, Korean, Chinese, Thai, Hindi, Arabic and Hebrew are
  shown in English in the game (the launcher says so in its picker), so ship tables for the 21
  languages the game can show: `en es pt-BR fr de it ru pl tr uk nl cs sv da nb fi ro hu el id vi`.
- **Errors:** `Error` prints English for logs; `e.localized()` gives the player's language.
- **Logs, setting keys and hotkey action ids stay English.** Names the game gives things (vehicles,
  weapons) come from the game in its own language.
- **Check:** `python3 scripts/check-i18n.py path/to/your-mod` (in the VIper repo) reports missing
  or extra keys, placeholder mismatches, missing plural forms, and characters the menu font can't
  draw.

Key names: `A`–`Z`, `0`–`9`, `Minus`, `Period`, `Comma`, `F1`–`F12`, `Numpad0`–`Numpad9`, `NumpadAdd`, `NumpadSubtract`,
`NumpadMultiply`, `NumpadDivide`, `NumpadDecimal`, `Space`, `Enter`, `Tab`, `Backspace`, `Escape`,
`Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Up`, `Down`, `Left`, `Right`, `Pause`,
`CapsLock`, and the modifiers `Ctrl`, `Shift`, `Alt`. A chord is modifiers plus one key, joined with
`+`. Modifiers must match exactly: `F5` does not fire while Ctrl is held.

Unknown settings, bad key names, bindings for actions that don't exist and two actions sharing a
hotkey are all reported in `viper.log` when the game starts.

`[mod]` may have sub-sections (`[mod.ui]`, keys `ui.color`). While the game runs, `g.settings()`
reads and **writes** them:

```rust
let s = g.settings();
let speed = s.get_f32("speed").unwrap_or(1.0);
s.set("ui.color", "red")?;           // seen at once
s.set_vec3("last.spot", here)?;      // "x,y,z"
s.keys("ui");                        // [("color", "red")]
s.sections();                        // ["ui", "last"]
s.save()?;                           // mods\<package>\settings.toml
```

`save` writes the values the mod set to `settings.toml` in the mod's folder, which is read on the
next start on top of the embedded settings and `viper.toml` (a player may edit it; only `[mod...]`
and `[keys]` are read there).

## Storage

Each mod has a folder next to the game, `mods\<package name>\` (created when something is first
written). `g.store()` is a key-value store kept there (`store.txt`), saved about a second after a
change:

```rust
let st = g.store();
let n = st.get_i64("runs").unwrap_or(0);
st.set("runs", n + 1)?;
st.set_vec3("spot.home", g.player()?.position()?)?;
for (name, value) in st.with_prefix("spot.") { /* ... */ }
st.remove("old");
st.save()?;                          // now, instead of a second later
```

The mod's own files: `g.read_mod_file("data/list.bin")`, `g.read_mod_text("spots.txt")`,
`g.write_mod_file("out.txt", bytes)` (written to a temporary file, then swapped in, so a reader
never sees half a file), `g.delete_mod_file(..)` and `g.mod_files("data")` (names, sizes, folders).
Paths are relative to the mod's folder; `..`, drives and absolute paths are refused. See
`mods/examples/teleports`.

## Events

VIper has no hook on the game's frame, so it finds changes itself: on its calls it compares what it
reads now with before and raises the difference, on the next call after the change.

```rust
m.on_game_event(|g, e| {
    match e {
        GameEvent::PlayerDied => g.notify("wasted"),
        GameEvent::EnteredVehicle { vehicle, seat } => { viper::log!("in {:?} as {seat:?}", vehicle.model()?); Ok(()) }
        GameEvent::ZoneEntered { zone } => g.notify(zone),
        _ => Ok(()),
    }
});
m.zone("beach", Zone::circle(-1200.0, -1500.0, 80.0));      // or g.set_zone(..) while running
m.on_entity_created(EntityKind::Vehicle, |g, v| { /* a vehicle appeared */ Ok(()) });
m.on_entity_removed(EntityKind::Ped, |g, gone| { /* gone.model, gone.slot */ Ok(()) });
```

Game events: the player spawned, died or changed model; entered, left or switched a vehicle seat;
changed weapon, wanted level or interior (`Entity::interior` reads one); set, cleared or reached a waypoint; entered or left a zone (sphere,
circle or box). The player is compared every 100 ms, the entity pools (only the kinds a mod asked
for) every 250 ms; what exists when the mod starts is the baseline. `g.watch_game_events(false)` /
`g.watch_entities(false)` turn the comparing off while a mod doesn't need it.

**Between mods.** Every mod in the game shares one bus:

```rust
// One mod:
m.on("race.finished", |g, e| g.notify(&format!("{} finished in {} s", e.args.str(0).unwrap_or("?"), e.args.float(1).unwrap_or(0.0))));
m.export("best", "-> best time in s", |g, _| Ok(Args::new().with(g.store().get_f64("best").unwrap_or(0.0))));
// Another:
g.emit("race.finished", Args::new().with("you").with(42.5))?;
let best = g.call_export("viper-race", "best", &Args::new())?.float(0);
```

An event goes to every mod's handlers for its name (`"*"` for all), the sender's too, on their next
call. `call_export` runs the other mod's export at once, inside this call, and returns what it
returned; the mod is named by its package name. Arguments are integers, numbers, booleans, text and
positions (`Args`; an event's must fit in 448 bytes). A call into a mod that is busy on another
thread at that moment, or back into an export that is running, returns `Error::Busy`.
`g.exports()` and `g.mods()` list what is on offer. See `mods/examples/deathcounter`.

## Inventory items

Any item the game defines (consumables such as coffee or body armour, ammo, collectables) by its
hash, on any ped with an inventory:

```rust
let me = g.player()?;
me.give_item(Item::BODY_ARMOR, 2)?;              // me.give_armour(2) is the same
let n = me.item_count(Item::BODY_ARMOR)?;
me.remove_item(Item::from_hash(0x1234_5678), 1)?;
me.set_item_count(Item::BODY_ARMOR, 0)?;
for (item, count) in me.items()? {
    viper::log!("{:?} x{count}", g.item_info(item).and_then(|i| i.name));
}
```

Giving and taking are inventory transactions that land a moment later, so read a count back from a
timer. Weapons are items too, but are given with `give_weapon` (which sets their ammo). The player
uses an item (eats, puts on armour) from the game's inventory; a mod can't use one for them yet.

## Asking for text

`g.ask_text(title, initial, |g, answer| ...)` shows a text field in the game's menu UI; the player
types (letters, digits, space, `-`, `.`, `,`), Enter accepts and Escape cancels, and the closure
gets `Some(text)` or `None` on a later call. Any mod can ask, menu or not; `g.cancel_text_prompt()`
closes it from code (e.g. after a timeout).

## Context button prompts

For "press a button to do this here" interactions ("(Square) Kidnap" while aiming at someone,
"(LB) Open Stash" next to a seat), register a prompt instead of an `Alt+key` hotkey:

```rust
use viper::button_prompt::{ButtonPrompt, PromptState};
use viper::{controls, Flow, Key, PadButton};

m.button_prompt(
    ButtonPrompt::new("kidnap", PadButton::X, Key::E).priority(60).blocks(controls::RELOAD),
    |g| kidnap(g),
);
m.on_start(|g| {
    g.every(250, |g| {
        if aiming_at_a_ped(g)? {
            if g.offer_prompt("kidnap", "Kidnap")? == PromptState::Taken {
                // another mod's prompt has the button right now
            }
        }
        Ok(Flow::Continue)
    });
    Ok(())
});
```

| Call | What it does |
|---|---|
| `m.button_prompt(ButtonPrompt::new(name, button, key), run)` | Registers the prompt's action: `run` runs when the controller `button` or the keyboard `key` is pressed **while the prompt is shown**, never otherwise. The key is rebindable like any action's (`[keys] kidnap = "F"`, or `"none"` for controller only) |
| `.priority(n)` | Who gets a button two mods want: higher wins, an equal priority leaves it with the prompt already up (default 50) |
| `.blocks(control)` | A game control kept disabled while the prompt is shown, so the game doesn't also act on the button |
| `g.offer_prompt(name, label)` | Shows the prompt for about a second (`PROMPT_TTL_MS`); offer it again while it applies and it goes away by itself when you stop. Returns `Shown`, `Taken` (another mod holds the button or key) or `Full` |
| `g.withdraw_prompt(name)` | Takes it down now |
| `g.input_device()` | `Keyboard` or `Controller`: the device the player used last |

How it behaves:

- Every running mod shares one claim table (on the mods' bus), so a button and a keyboard key are
  held by one prompt at a time, across mods. Within one mod, a newer prompt on the same button
  replaces the older one.
- All shown prompts, from every mod, appear together as one line in the game's hint box
  (`(Square) Kidnap   (LB) Open Stash`). The glyph follows the device the player used last: the
  key on keyboard and mouse (`[E] Kidnap`), the button's name on a controller, PlayStation names
  while `viper-ps-button-prompts` is running.
- No prompt runs while any mod's menu or a text prompt is open.
- Limits: the glyphs are names in brackets, not the game's own button icons (those are drawn by
  the game's interaction-prompt UI, which VIper can't add entries to yet). The hint box shows one
  text: the prompt line takes the place of a hint already up, and the game's own hints or
  `g.notify` replace it until the prompts change. Blocking is re-applied on every hook call, so a
  very short press can still reach the game. Triggers (L2/R2, LT/RT) can't be prompt buttons yet.

## Console and profiling

`m.console(Key::F2)` gives the mod an in-game console, drawn with the game's own menu UI. Every mod's
`m.command(name, usage, f)` shows in it; typing completes the command name, Enter runs it with the
words after the name as `Args` (numbers, `true`/`false`, words), and the result shows on screen.
Built in: `help`, `mods`, `exports`, `emit <event> args`, `call <mod> <export> args`, `profile`. A
command is also an export, so other mods can call it. See `mods/examples/console`.

```rust
m.command("heal", "full health", |g, _| { g.player()?.heal()?; Ok(Args::new().with("healed")) });
```

Timing: `let _t = g.profile("scan");` times until `_t` is dropped; `g.time("scan", || ...)` times a
closure. `g.log_profile()` writes each scope's count, total, mean, minimum and maximum to the log;
`viper.profile_ms = 10000` does it every ten seconds, and `viper.profile_actions = true` also times
every action, timer, event handler and command.

## Logging

`viper::log!("...", args)` writes a line to `viper.log` (and the debugger output). With more than
one mod linked, each mod logs to its own `mods/<package name>.log` instead. VIper itself logs
startup, every binding, every action failure, and what spawns and gives did.

## Publishing in the mod store

Players install store mods from the launcher (or `viper store install <id>`); VIper downloads the
DLL into `mods` and keeps it updated. The store index is signed, and lists every mod with its
download URL, size and SHA-256, so players only ever get the exact file that was listed.

* **Merge before you create.** If a store mod already covers the same game system (same menu
  area, hotkeys or entities), add your feature to it through a pull request on its repository
  instead of publishing a second mod.
* **Direct upload via API (coding agents & CLI) or VIper Launcher.**
  You — or your coding agent — can upload a finished mod directly to `POST https://viper-mods.com/suggestions`
  (`multipart/form-data`), or use the **Upload Mod** tab in the VIper Launcher. No prior account is
  needed: the first upload mints a developer token (`devToken`, returned once in JSON) for checking
  status (`GET /api/dev/me`), editing metadata (`POST /api/dev/mods/<id>`), or uploading updates
  (`POST /suggestions` with `updatesModId=<id>` and `Authorization: Bearer <devToken>`).
  Required fields: `name`, `description`, `authorName`, `source` (`https://github.com/<owner>/<repo>`,
  omit when `closedSource=true`), `discordUsername` (private to moderators), `thumbnail`
  (PNG/JPG/WebP/GIF < 4 MB), and `dll` (passing `python3 scripts/pe-check.py --strict <dll>`).
  Optional: `version`, `closedSource` (`false` default or `true`), `ui` (`.ui.html`), `videoUrl`,
  `license`, `authorSocials`, `validateOnly=1` (dry-run validation).
  ```sh
  curl -sS -X POST "https://viper-mods.com/suggestions" \
    -F "name=My Mod" \
    -F "version=0.1.0" \
    -F "description=What the mod does and its controls" \
    -F "authorName=YourName" \
    -F "discordUsername=your_discord_handle" \
    -F "source=https://github.com/owner/my-mod" \
    -F "thumbnail=@thumbnail.png" \
    -F "dll=@target/x86_64-pc-windows-msvc/release/viper_my_mod.dll"
  ```
* **GitHub CI auto-publishing (`https://viper-mods.com/upload`).**
  Alternatively, start from [viper-mods/mod-template](https://github.com/viper-mods/mod-template),
  push your mod to a public GitHub repository, then on `https://viper-mods.com/upload` give the
  repository and a store id and sign in with GitHub. After intake checks, the repo is forked into
  `viper-mods/mod-<id>` with Maintain access for you, and every PR merged to `main` with a bumped
  `version` in `Cargo.toml` and a `## v<version>` section in `CHANGELOG.md` is built and attested
  by GitHub Actions and published automatically (see **[Mod repositories](mod-repos.md)**).

## Status notes

* Tasks: `stand_still`'s status can stay `Running` after its time; in sequences use `then_for`.
  `follow` lasts up to a minute per call (squads give it again). Not yet confirmed in the game:
  `enter_vehicle` (refused at once in every test so far, which all ran during story missions),
  `drive_to`, `cruise`, and so a squad following its leader into a vehicle. `leave_vehicle` is
  confirmed for script peds (out in about 2 s, `leave_vehicle_warp` in under 0.5 s); an ambient
  ped's own AI may walk it back in afterwards.
  The game's own task sequences and ped groups need a running script and are not used: VIper's
  `TaskSequence` and `Squad` do the same from timers.
* Not yet confirmed in the game: `select_weapon` and `drop_weapon` on screen, `holster_weapon`.
* VIper hooks the game's cheat-input handler to run trainer actions. Which thread the game runs that
  handler on is still to be confirmed in the game; VIper runs actions only on the first thread it
  sees there and logs any other (see `docs/architecture.md`).
* Hotkeys come from the game's own keyboard table, which is only filled when the platform running
  the game delivers keyboard input to it.
* "Never wanted" lasts until a mission sets its own wanted level or maximum; bind it to a key and
  switch it on again afterwards. There is no continuously running callback to re-apply it.
