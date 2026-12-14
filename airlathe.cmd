@echo off
setlocal
if not defined AIRLATHE_VST3_ADAPTER if exist "%~dp0native\airlathe_vst3.dll" set "AIRLATHE_VST3_ADAPTER=%~dp0native\airlathe_vst3.dll"
"%~dp0core\target\release\airlathe.exe" %*
exit /b %errorlevel%
