@echo off
setlocal
for /f "usebackq tokens=*" %%I in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSROOT=%%I"
if not defined VSROOT exit /b 1
call "%VSROOT%\Common7\Tools\VsDevCmd.bat" -host_arch=x64 -arch=x64 -no_logo
if errorlevel 1 exit /b 1
cd /d "%RUNNER_TEMP%"
cl /nologo /EHsc /std:c++17 /O2 /MT /LD "%~dp0Thumbnail.cpp" /Fe:"%~1\ZnshThumbnail.dll" /link /EXPORT:DllGetClassObject /EXPORT:DllCanUnloadNow /IMPLIB:ZnshThumbnail.lib ole32.lib uuid.lib gdi32.lib windowscodecs.lib
if errorlevel 1 exit /b 1
cl /nologo /EHsc /std:c++17 /O2 /MT /DTHUMBNAIL_SMOKE "%~dp0Thumbnail.cpp" /Fe:ThumbnailSmoke.exe /link ole32.lib uuid.lib gdi32.lib shlwapi.lib
exit /b %errorlevel%
