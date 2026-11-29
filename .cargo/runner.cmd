@echo off
rem cargo resolves the runner program relative to .cargo/, not its arguments,
rem so this shim finds runner.ps1 next to itself.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0runner.ps1" %*
exit /b %ERRORLEVEL%
