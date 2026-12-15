@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem VIper Framework installer (no mod manager, no executable in zip).
rem Downloads and SHA-256 verifies viper_core.dll, viper_asi.dll, xinput1_4.dll, viper_hotload.dll
rem and viper_trainer.dll from the VIper GitHub release into %LOCALAPPDATA%\VIper, then installs
rem viper_asi.dll into every detected GTA VI runtime mods folder.
rem scripts/package-framework-zip.sh fills in @VERSION@, @TAG@, and the @SHA256_*@ placeholders.
set "VER=@VERSION@"
set "BASE_URL=https://github.com/viper-community/viper/releases/download/@TAG@"
set "MIRROR_URL=https://viper-mods.com/releases/framework/@TAG@"
set "SHA_CORE=@SHA256_CORE@"
set "SHA_ASI=@SHA256_ASI@"
set "SHA_PROXY=@SHA256_PROXY@"
set "SHA_VERSION=@SHA256_VERSION@"
set "SHA_HOTLOAD=@SHA256_HOTLOAD@"
set "SHA_TRAINER=@SHA256_TRAINER@"

if defined VIPER_HOME (set "VDIR=%VIPER_HOME%") else if defined LOCALAPPDATA (set "VDIR=%LOCALAPPDATA%\VIper") else set "VDIR=%USERPROFILE%\AppData\Local\VIper"
set "HERE=%~dp0"
set "STEP=prepare"
set "CODE=0"
title VIper Framework %VER% Installer
echo ============================================================
echo  VIper Framework %VER% (Standalone - No Mod Manager)
echo ============================================================
echo.

where curl.exe >nul 2>&1
if errorlevel 1 (set "STEP=curl" & set "CODE=9009" & goto fail)

if not exist "%VDIR%\core\" mkdir "%VDIR%\core" >nul 2>&1
if not exist "%VDIR%\mods\" mkdir "%VDIR%\mods" >nul 2>&1
if not exist "%VDIR%\logs\" mkdir "%VDIR%\logs" >nul 2>&1
if not exist "%VDIR%\core\" (set "STEP=folder" & set "CODE=1" & goto fail)

set "STEP=download_core"
call :get_file "viper_core.dll" "%VDIR%\core\viper_core.dll" "%SHA_CORE%"
if errorlevel 1 goto fail

set "STEP=download_asi"
call :get_file "viper_asi.dll" "%VDIR%\core\viper_asi.dll" "%SHA_ASI%"
if errorlevel 1 goto fail

set "STEP=download_proxy"
call :get_file "xinput1_4.dll" "%VDIR%\core\xinput1_4.dll" "%SHA_PROXY%"
if errorlevel 1 goto fail

set "STEP=download_version_proxy"
call :get_file "version.dll" "%VDIR%\core\version.dll" "%SHA_VERSION%"
if errorlevel 1 goto fail

set "STEP=download_hotload"
call :get_file "viper_hotload.dll" "%VDIR%\mods\viper_hotload.dll" "%SHA_HOTLOAD%"
if errorlevel 1 goto fail

rem Only install default trainer if no trainer is already present.
if not exist "%VDIR%\mods\viper_trainer.dll" (
  set "STEP=download_trainer"
  call :get_file "viper_trainer.dll" "%VDIR%\mods\viper_trainer.dll" "%SHA_TRAINER%"
  if errorlevel 1 goto fail
)

set "STEP=install_runtimes"
set /a "INSTALLED=0"
echo.
echo Detecting installed GTA VI runtimes...

rem VIctory / FoxHound / Ocean Drive (%VICTORY_HOME%\mods or %LOCALAPPDATA%\victory\mods)
set "VIC_HOME=%LOCALAPPDATA%\victory"
if defined VICTORY_HOME set "VIC_HOME=%VICTORY_HOME%"
if exist "%VIC_HOME%\" call :install_stub "%VIC_HOME%\mods" "VIctory / FoxHound / Ocean Drive"

rem Darner (%DARNER_HOME%\mods or %LOCALAPPDATA%\darner\mods)
set "DAR_HOME=%LOCALAPPDATA%\darner"
if defined DARNER_HOME set "DAR_HOME=%DARNER_HOME%"
if exist "%DAR_HOME%\" (
  call :install_stub "%DAR_HOME%\mods" "Darner"
  setx DARNER_MODS 1 >nul 2>&1
)

rem LARP / LARP (AMD) (%LOCALAPPDATA%\larp\mods)
if exist "%LOCALAPPDATA%\larp\" call :install_stub "%LOCALAPPDATA%\larp\mods" "LARP"

rem Clancy (%LOCALAPPDATA%\clancy\mods)
if exist "%LOCALAPPDATA%\clancy\" call :install_stub "%LOCALAPPDATA%\clancy\mods" "Clancy"

echo.
if %INSTALLED%==0 (
  echo No runtime data folders were auto-detected yet.
  echo Core files are installed in: %VDIR%\core\
  echo.
  echo Manual setup for any runtime:
  echo   - Runtime with a mods folder: copy "%VDIR%\core\viper_asi.dll" into its mods\ folder.
  echo   - Runtime without a mods folder (ReVIctory, VIctory-xmem, VODKA):
  echo     copy "%VDIR%\core\xinput1_4.dll" next to the runtime executable.
) else (
  echo Installed VIper stub into %INSTALLED% runtime location(s).
  echo Core files: %VDIR%\core\
  echo Drop VIper .dll mods into: %VDIR%\mods\
)
echo.
echo Launch GTA VI normally through your emulator and press F4 in-game for the Trainer.
echo Want the GUI Mod Manager, 60+ Mod Marketplace and In-Game Overlay?
echo   https://github.com/viper-community/viper-mod-manager
echo.
pause
endlocal
exit /b 0

:install_stub
set "TARGET_MODS=%~1"
set "RT_NAME=%~2"
if not exist "%TARGET_MODS%\" mkdir "%TARGET_MODS%" >nul 2>&1
copy /y "%VDIR%\core\viper_asi.dll" "%TARGET_MODS%\viper_asi.dll" >nul 2>&1
if errorlevel 1 (
  echo   [WARN] Could not copy viper_asi.dll to %TARGET_MODS% ^(%RT_NAME%^)
) else (
  echo   [OK]   %RT_NAME% -^> %TARGET_MODS%\viper_asi.dll
  set /a "INSTALLED+=1"
)
exit /b 0

:get_file
set "FNAME=%~1"
set "DEST=%~2"
set "WANT=%~3"
rem Offline/local override if the DLL sits next to install.bat.
if exist "%HERE%%FNAME%" (
  echo Using local %FNAME% ...
  copy /y "%HERE%%FNAME%" "%DEST%.part" >nul 2>&1
  if errorlevel 1 (set "CODE=copy" & exit /b 1)
  goto verify_file
)
echo Downloading %FNAME% ...
call :fetch "%BASE_URL%/%FNAME%" "%DEST%.part"
if not errorlevel 1 goto verify_file
echo   GitHub failed (%CODE%); trying mirror ...
call :fetch "%MIRROR_URL%/%FNAME%" "%DEST%.part"
if errorlevel 1 exit /b 1

:verify_file
set "GOT="
for /f "usebackq delims=" %%h in (`powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "(Get-FileHash -Algorithm SHA256 -LiteralPath '%DEST%.part').Hash.ToLower()" 2^>nul`) do set "GOT=%%h"
if not defined GOT for /f "skip=1 delims=" %%h in ('certutil -hashfile "%DEST%.part" SHA256 2^>nul') do if not defined GOT set "GOT=%%h"
if defined GOT set "GOT=%GOT: =%"
if /i not "%GOT%"=="%WANT%" (
  del /f /q "%DEST%.part" >nul 2>&1
  set "CODE=hash_%FNAME%"
  exit /b 1
)
move /y "%DEST%.part" "%DEST%" >nul 2>&1
if errorlevel 1 (set "CODE=move_%FNAME%" & exit /b 1)
exit /b 0

:fetch
if exist "%~2" del /f /q "%~2" >nul 2>&1
curl.exe -fL -# --retry 1 --retry-delay 2 --connect-timeout 15 --speed-limit 10000 --speed-time 30 --max-time 600 -o "%~2" "%~1"
if errorlevel 1 (set "CODE=%ERRORLEVEL%" & exit /b 1)
exit /b 0

:fail
echo.
echo VIper Framework installation failed (step %STEP%, code %CODE%).
echo Releases: https://github.com/viper-community/viper/releases
pause
endlocal
exit /b 1
