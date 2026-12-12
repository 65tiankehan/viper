#!/usr/bin/env sh
# Rebuilds menu.swf from Menu.hx (needs Haxe 4). The result is committed, so building VIper itself
# doesn't need Haxe. Uncompressed (FWS), AS3, 1920x1080, fonts embedded (Tektur, see
# Tektur-OFL.txt), the banner as a JPEG with
# an alpha channel (banner.jpg + banner.alpha.z).
set -eu
cd "$(dirname "$0")"
# MenuBuild gives the root clip the two fields VIper calls (Haxe's root class is sealed otherwise).
haxe -cp . -main Menu -swf menu.swf -swf-version 10 -D swf-header=1920:1080:30:000000 -D no-swf-compress \
  -D swf-script-timeout=5 --macro 'addGlobalMetadata("flash.Boot", "@:build(MenuBuild.rootFields())", false)' "$@"
# Haxe embeds the banner as a plain JPEG: give it its alpha channel.
python3 -I jpeg_alpha.py menu.swf banner.alpha.z
# The game only loads real GFX files (see swf2gfx.py); menu.swf stays for previews in SWF players.
python3 -I swf2gfx.py menu.swf menu.gfx
printf 'menu.gfx: %s bytes, header %s\n' "$(wc -c < menu.gfx | tr -d ' ')" "$(head -c 3 menu.gfx)"
