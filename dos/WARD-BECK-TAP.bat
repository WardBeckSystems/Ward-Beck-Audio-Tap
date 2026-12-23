@echo off
rem WARD BECK TAP, DOS release: no installation. Double-click this file.
rem It needs Windows 10.0 or higher; it starts the Tap from this folder and shows its text screen.
rem   WARD-BECK-TAP.bat          the Tap, then its text screen (close the screen with Q; the Tap stops with it)
rem   WARD-BECK-TAP.bat tui      only the text screen of a Tap that already runs
rem   WARD-BECK-TAP.bat tap      only the Tap, in this window
setlocal
title WARD BECK TAP
cd /d "%~dp0"

rem the version check: Windows 10.0 or higher
for /f "tokens=4 delims=. " %%a in ('ver') do set "WINDOWS_MAJOR=%%a"
if not defined WINDOWS_MAJOR set "WINDOWS_MAJOR=0"
if %WINDOWS_MAJOR% LSS 10 (
  echo WARD BECK TAP needs Windows 10.0 or higher.
  ver
  pause
  exit /b 1
)

if not exist "ward-beck-audio-tap.exe" (
  echo ward-beck-audio-tap.exe is not in this folder: %~dp0
  pause
  exit /b 1
)

if /i "%~1"=="tui" goto screen
if /i "%~1"=="tap" goto tap

rem the Tap in its own minimised window, and its text screen here
start "WARD BECK TAP" /min "%~dp0ward-beck-audio-tap.exe"
echo Starting the Tap ...
for /l %%n in (1,1,20) do (
  powershell -NoProfile -Command "try { (Invoke-WebRequest -UseBasicParsing -TimeoutSec 1 http://127.0.0.1:8467/api/status).StatusCode } catch { exit 1 }" >nul 2>&1 && goto screen
  timeout /t 1 /nobreak >nul
)

:screen
"%~dp0ward-beck-audio-tap.exe" --tui
if /i "%~1"=="tui" exit /b %errorlevel%
rem leaving the text screen stops the Tap this file started
taskkill /im ward-beck-audio-tap.exe /f >nul 2>&1
exit /b 0

:tap
"%~dp0ward-beck-audio-tap.exe"
pause
