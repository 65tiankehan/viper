@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem VIper updater (zip-v1): runs `viper.exe update` for the launcher in %LOCALAPPDATA%\VIper, or
rem fetches the launcher again (same release and SHA-256 check as install.bat) when it is missing.
rem scripts/package-zip.sh fills in the version, tag and hash below.
set "ZIPVER=@VERSION@"
set "EXE_URL=https://github.com/viper-community/viper/releases/download/@TAG@/viper.exe"
set "MIRROR_URL=https://viper-mods.com/releases/@TAG@/viper.exe"
set "EXE_SHA256=@SHA256@"
set "EVENT_URL=https://viper-mods.com/api/install/event"
set "FALLBACK=https://viper-mods.com/download/exe"
if defined LOCALAPPDATA (set "VDIR=%LOCALAPPDATA%\VIper") else set "VDIR=%USERPROFILE%\AppData\Local\VIper"
set "IID="
set "STEP=prepare"
set "CODE=0"
title VIper updater
echo Updating VIper ...

rem The install_id install.bat wrote (no id: no events).
if exist "%VDIR%\install.toml" for /f "usebackq tokens=1,* delims== " %%a in ("%VDIR%\install.toml") do if /i "%%a"=="install_id" set "IID=%%~b"
call :event update_bat_open ""

if not exist "%VDIR%\viper.exe" goto refetch
set "STEP=update"
"%VDIR%\viper.exe" update
"%VDIR%\viper.exe" install --quiet
if errorlevel 1 (set "CODE=%ERRORLEVEL%" & goto fail)
call :event update_bat_done ""
echo VIper is up to date.
endlocal
exit /b 0

:refetch
set "STEP=download"
if not exist "%VDIR%\" mkdir "%VDIR%" >nul 2>&1
pushd "%VDIR%" || (set "CODE=folder" & goto fail)
if exist "viper.exe.part" del /f /q "viper.exe.part" >nul 2>&1
echo Downloading viper.exe ...
curl.exe -fL -# --retry 1 --retry-delay 2 --connect-timeout 15 --speed-limit 10000 --speed-time 30 --max-time 1200 -o "viper.exe.part" "%EXE_URL%"
if not errorlevel 1 goto verify
rem GitHub failed or stalled: the same file from viper-mods.com (checked against the same hash).
set "STEP=download_mirror"
if exist "viper.exe.part" del /f /q "viper.exe.part" >nul 2>&1
curl.exe -fL -# --retry 1 --retry-delay 2 --connect-timeout 15 --speed-limit 10000 --speed-time 30 --max-time 1200 -o "viper.exe.part" "%MIRROR_URL%"
if errorlevel 1 (set "CODE=%ERRORLEVEL%" & goto fail_pop)
:verify
set "STEP=verify"
set "GOT="
for /f "usebackq delims=" %%h in (`powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "(Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $env:VDIR 'viper.exe.part')).Hash.ToLower()" 2^>nul`) do set "GOT=%%h"
if not defined GOT for /f "skip=1 delims=" %%h in ('certutil -hashfile "viper.exe.part" SHA256 2^>nul') do if not defined GOT set "GOT=%%h"
if defined GOT set "GOT=%GOT: =%"
if /i not "%GOT%"=="%EXE_SHA256%" (
  del /f /q "viper.exe.part" >nul 2>&1
  set "CODE=hash"
  goto fail_pop
)
set "STEP=place"
move /y "viper.exe.part" "viper.exe" >nul
if errorlevel 1 (set "CODE=%ERRORLEVEL%" & goto fail_pop)
popd
rem The launcher updates itself to the newest release on its next start.
call :event update_bat_done "refetched"
echo VIper was downloaded again. Start it from the "VIper" shortcut.
endlocal
exit /b 0

:fail_pop
popd
:fail
call :event update_bat_fail "%STEP%:%CODE%"
echo.
echo VIper could not be updated (step %STEP%, code %CODE%).
echo Download the launcher directly instead: %FALLBACK%
timeout /t 60 >nul 2>&1
endlocal
exit /b 1

rem :event <stage> <detail>: one install-funnel event, sent in the background (never waits).
:event
if not defined IID exit /b 0
start "" /b curl.exe -s -o NUL --max-time 5 -X POST -H "Content-Type: application/json" --data-binary "{\"v\":1,\"install_id\":\"%IID%\",\"source\":\"zip-v1\",\"stage\":\"%~1\",\"version\":\"%ZIPVER%\",\"runtime\":\"\",\"detail\":\"%~2\"}" "%EVENT_URL%" >nul 2>&1
exit /b 0
