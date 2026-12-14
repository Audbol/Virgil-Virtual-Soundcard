@echo off
rem virgil-dante: runs dc-capture.ps1 in this folder as administrator.
powershell -NoProfile -ExecutionPolicy Bypass -Command "Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile -ExecutionPolicy Bypass -NoExit -File \"%~dp0dc-capture.ps1\"'"
if errorlevel 1 pause
