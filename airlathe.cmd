@echo off
setlocal
set "PYTHONPATH=%~dp0;%PYTHONPATH%"
if not defined AIRLATHE_PYTHON if exist "%~dp0.venv\Scripts\python.exe" set "AIRLATHE_PYTHON=%~dp0.venv\Scripts\python.exe"
if not defined AIRLATHE_PYTHON if exist "%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\python\python.exe" set "AIRLATHE_PYTHON=%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\python\python.exe"
if not defined AIRLATHE_PYTHON set "AIRLATHE_PYTHON=python"
if "%~1"=="script" (
    "%AIRLATHE_PYTHON%" %2 %3 %4 %5 %6 %7 %8 %9
) else if exist "%~dp0core\target\release\airlathe.exe" (
    if not defined AIRLATHE_VST3_ADAPTER if exist "%~dp0native\airlathe_vst3.dll" set "AIRLATHE_VST3_ADAPTER=%~dp0native\airlathe_vst3.dll"
    "%~dp0core\target\release\airlathe.exe" --from-checkout %*
) else (
    "%AIRLATHE_PYTHON%" -m airlathe %*
)
exit /b %errorlevel%
