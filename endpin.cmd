@echo off
setlocal
set "PYTHONPATH=%~dp0;%PYTHONPATH%"
if not defined ENDPIN_PYTHON if exist "%~dp0.venv\Scripts\python.exe" set "ENDPIN_PYTHON=%~dp0.venv\Scripts\python.exe"
if not defined ENDPIN_PYTHON if exist "%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\python\python.exe" set "ENDPIN_PYTHON=%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\python\python.exe"
if not defined ENDPIN_PYTHON set "ENDPIN_PYTHON=python"
if "%~1"=="script" (
    "%ENDPIN_PYTHON%" %2 %3 %4 %5 %6 %7 %8 %9
) else (
    "%ENDPIN_PYTHON%" -m endpin %*
)
exit /b %errorlevel%
