@echo off
rem virgil-dante Virgil check: runs virgil-check.ps1 in this folder as administrator.
powershell -NoProfile -ExecutionPolicy Bypass -Command "Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile -ExecutionPolicy Bypass -NoExit -File \"%~dp0virgil-check.ps1\"'"
rem If administrator rights were refused or Windows blocked the start, say why.
if errorlevel 1 pause
