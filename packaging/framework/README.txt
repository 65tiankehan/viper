VIper Framework @VERSION@ - Standalone GTA VI Mod Loader & Rust SDK
https://github.com/viper-community/viper

INSTALL (Windows 10 1803+ / Windows 11, no admin rights needed):
1. Double-click install.bat.
   It downloads and SHA-256 verifies viper_core.dll, viper_asi.dll, xinput1_4.dll,
   viper_hotload.dll and viper_trainer.dll into %LOCALAPPDATA%\VIper and drops
   viper_asi.dll into every detected runtime mods folder.
2. Launch GTA VI normally through your emulator. Press F4 in-game for the Trainer.
3. Add mods by dropping VIper .dll files into %LOCALAPPDATA%\VIper\mods\.

PORTABLE / LINUX (Wine/Proton) INSTALL:
- Put xinput1_4.dll (or viper_asi.dll), viper_core.dll, and a mods\ folder next to your
  runtime executable (or inside a viper\ subfolder next to the DLL).
- On Linux/SteamOS: WINEDLLOVERRIDES="xinput1_4=n,b" <runner>

UNINSTALL:
- Double-click uninstall.bat (keeps your mods folder untouched).

WANT THE GUI MOD MANAGER, MARKETPLACE & IN-GAME OVERLAY?
  https://github.com/viper-community/viper-mod-manager
