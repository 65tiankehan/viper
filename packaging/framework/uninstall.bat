@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem VIper Framework uninstaller: removes viper_asi.dll stubs and core DLLs.
rem Your mods (%LOCALAPPDATA%\VIper\mods) and saves are kept untouched.
if defined VIPER_HOME (set "VDIR=%VIPER_HOME%") else if defined LOCALAPPDATA (set "VDIR=%LOCALAPPDATA%\VIper") else set "VDIR=%USERPROFILE%\AppData\Local\VIper"
title VIper Framework Uninstaller
echo Removing VIper Framework loader stubs...

set "VIC_HOME=%LOCALAPPDATA%\victory"
if defined VICTORY_HOME set "VIC_HOME=%VICTORY_HOME%"
set "DAR_HOME=%LOCALAPPDATA%\darner"
if defined DARNER_HOME set "DAR_HOME=%DARNER_HOME%"

for %%p in (
  "%VIC_HOME%\mods\viper_asi.dll"
  "%DAR_HOME%\mods\viper_asi.dll"
  "%LOCALAPPDATA%\larp\mods\viper_asi.dll"
  "%LOCALAPPDATA%\clancy\mods\viper_asi.dll"
) do (
  if exist %%p (
    del /f /q %%p >nul 2>&1 && echo   Removed %%~p
  )
)

if exist "%VDIR%\core\" (
  rmdir /s /q "%VDIR%\core" >nul 2>&1 && echo   Removed %VDIR%\core
)

echo.
echo Done. Your mods in %VDIR%\mods\ were preserved.
echo If you manually placed xinput1_4.dll next to a runtime executable, remove it there as well.
pause
endlocal
exit /b 0
