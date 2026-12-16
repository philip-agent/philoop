@echo off
setlocal
if not defined PHILOOP_VST3_ADAPTER if exist "%~dp0native\philoop_vst3.dll" set "PHILOOP_VST3_ADAPTER=%~dp0native\philoop_vst3.dll"
"%~dp0..\target\release\philoop-render.exe" %*
exit /b %errorlevel%
