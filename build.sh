#!/usr/bin/env sh
# Builds dist/:
#   viper_trainer.dll  the example mod, cross-built for x86_64-pc-windows-msvc
#   viper_waypoint.dll the example store mod
#   viper_stopwatch.dll, viper_marker.dll, viper_loadouts.dll  the timers, game UI and weapons examples
#   viper_unlimited_carry.dll  the weapon slot limit example
#   viper_console.dll, viper_teleports.dll, viper_deathcounter.dll  console, storage, events
#   viper_filters.dll  the data files example (screen filters loaded as game data)
#   viper_world_editor.dll  the world state example
#   viper_cutscene_skip.dll  the cutscene example
#   viper_bodyguard.dll  the tasks-and-AI example
#   viper_photo_mode.dll  the camera example
#   viper_outfit_editor.dll  the audio and outfits example
#   viper_billboard.dll  the runtime textures example
#   viper_hud_widgets.dll  the Scaleform movie example (instructional buttons, timer bar, countdown)
#   viper_hotload.dll  the hot-reload host (docs/hot-reload.md), also built into viper.exe
#   viper_asi.dll, viper_core.dll, xinput1_4.dll  the loader (docs/architecture.md, "How VIper gets
#                      into the game"), built into viper.exe; xinput1_4.dll is for runtimes with
#                      no mods folder
# (viper.exe, the player download, is built afterwards with these embedded: docs/releasing.md.)
#
# Usage: ./build.sh [mod-dir ...]   (extra mod crates to build into dist/ as well)
# Needs a Rust toolchain; the Windows target is added with rustup if missing. No Windows SDK or
# MSVC linker is needed: mods link with rust-lld and use no system libraries.
set -eu
cd "$(dirname "$0")"
rustup target add x86_64-pc-windows-msvc x86_64-pc-windows-gnu >/dev/null 2>&1 || true
root=$(pwd -P)  # resolved, as the compiler records it (/tmp is a symlink on macOS)

# Keep this machine's absolute paths (panic locations, debug info) out of the binaries: rewrite
# them to short relative prefixes. When several match, rustc applies the last one.
remap() {
  printf '"--remap-path-prefix=%s=%s", ' \
    "$HOME" "~" \
    "${CARGO_HOME:-$HOME/.cargo}" "cargo" \
    "$(rustc --print sysroot)" "rust" \
    "$root" "viper"
}
host=$(rustc -vV | sed -n 's/^host: //p')

# Fails if a built file still contains an absolute path from this machine (or any home directory).
check_paths() {
  if LC_ALL=C grep -a -l -e "$HOME" -e "$root" -e "$(id -un)" "$@" ||
     LC_ALL=C grep -a -l -E '/(Users|home)/[^/[:space:]]+/|[A-Za-z]:\\(Users|Documents and Settings)\\' "$@"; then
    echo "build.sh: the files above contain an absolute path; refusing to ship them" >&2
    exit 1
  fi
}

build_mod() {
  (cd "$1" && cargo build --release --config "target.x86_64-pc-windows-msvc.rustflags=[$(remap)]")
  for dll in "$1"/target/x86_64-pc-windows-msvc/release/*.dll; do
    check_paths "$dll"
    cp "$dll" dist/
  done
}

mkdir -p dist
build_mod mods/examples/trainer
# The hot-reload host, which the launcher puts into the mods folder when there is a `hotreload` folder.
build_mod mods/hotload
# The runtime loader: the stub a runtime loads from its mods folder, and the core it starts.
build_mod loader/asi
build_mod loader/core
build_mod loader/proxy
build_mod loader/version
# The example store mod (listed in store/mods.toml).
build_mod mods/examples/waypoint
# The timers-and-commands example.
build_mod mods/examples/stopwatch
# The game UI example (help text, subtitles, blips, the waypoint).
build_mod mods/examples/marker
# The weapons example (save, restore, refill and strip a loadout).
build_mod mods/examples/loadouts
# The weapon slot limit example.
build_mod mods/examples/unlimited-carry
# The console, storage and events examples.
build_mod mods/examples/console
build_mod mods/examples/teleports
build_mod mods/examples/deathcounter
# The data files example (timecycle modifiers loaded from the mod's own bytes or folder).
build_mod mods/examples/filters
# The world state example (clock, date, weather, rain and snow, traffic).
build_mod mods/examples/world-editor
# The cutscene example.
build_mod mods/examples/cutscene-skip
# The tasks-and-AI example (bodyguards).
build_mod mods/examples/bodyguard
# The camera example.
build_mod mods/examples/photo-mode
# The audio and outfits example.
build_mod mods/examples/outfit-editor
# The runtime textures example.
build_mod mods/examples/billboard
# Model replacement and character swaps (in-game model swaps, forced outfits, Appearance Menu
# presets, external .glb / .vrm meshes).
build_mod mods/examples/model-replacement
# The Spotify in-game radio mod.
build_mod mods/examples/spotify-radio
# First-person camera toggle, criminal profile selector, unlimited weapons, unlock map, native K&M.
build_mod mods/examples/first-person-toggle
build_mod mods/examples/criminal-profile-selector
build_mod mods/examples/unlimited-weapons
build_mod mods/examples/unlock-map
build_mod mods/examples/kbm
# The Scaleform movie example (instructional buttons, timer bar, countdown).
build_mod mods/examples/hud_widgets
for extra in "$@"; do
  build_mod "$extra"
done
echo "built: $(ls dist | tr '\n' ' ')"
