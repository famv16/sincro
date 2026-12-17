@echo off
rem Doble clic en Windows para compilar y crear el instalador.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0package_windows.ps1"
pause
