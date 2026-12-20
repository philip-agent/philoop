@echo off
setlocal
"%~dp0..\target\release\philoop-render.exe" %*
exit /b %errorlevel%
