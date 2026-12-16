@echo off
setlocal
if not defined AIRLATHE_VST3_ADAPTER if exist "%~dp0native\airlathe_vst3.dll" set "AIRLATHE_VST3_ADAPTER=%~dp0native\airlathe_vst3.dll"
"%~dp0..\target\release\philoop-render.exe" %*
exit /b %errorlevel%
