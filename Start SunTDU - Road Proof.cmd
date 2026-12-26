@echo off
cd /d "%~dp0"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0Start SunTDU - Road Proof.ps1"
set "result=%errorlevel%"
pause
exit /b %result%
