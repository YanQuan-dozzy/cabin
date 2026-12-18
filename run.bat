@echo off
rem One-click build and launch. Double-click friendly; bypasses PowerShell execution policy.
rem Keep this file ASCII-only: cmd re-reads batch files byte-wise, so a mid-file chcp + UTF-8 text breaks parsing.
cd /d "%~dp0"

set "EXTRA="
if /I "%~1"=="--release" set "EXTRA=-Release"

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0run.ps1" %EXTRA%
if errorlevel 1 (
    echo.
    echo [cabin] build or launch failed, press any key to close...
    pause >nul
)
