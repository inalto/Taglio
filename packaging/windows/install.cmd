@echo off
rem Installs Taglio for the current user. "install.cmd -Remove" removes it again.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" %*
if errorlevel 1 pause
