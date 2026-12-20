@echo off
setlocal DisableDelayedExpansion
if /i not "%~1"=="/s" goto help
if not "%~3"=="" goto help
if "%~2"=="" goto defaults
"%~dp0workstation-setup.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /NOFORCECLOSEAPPLICATIONS /DIR="%~2"
exit /b %errorlevel%
:defaults
"%~dp0workstation-setup.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /NOFORCECLOSEAPPLICATIONS
exit /b %errorlevel%
:help
echo Usage: Install-Workstation.cmd /s [destination]
exit /b 2
