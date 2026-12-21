@echo off
setlocal
rem Resolve the Korean EXE name without depending on the CMD code page.
set "ASTERISM_LAUNCH_DIR=%~dp0"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -Command "$ErrorActionPreference = 'Stop'; $exe = Join-Path $env:ASTERISM_LAUNCH_DIR ([string][char]0xBCC4 + [char]0xBB34 + [char]0xB9AC + '.exe'); if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { Write-Host '[ERROR] Extract the entire release ZIP before running.'; exit 1 }; Start-Process -FilePath $exe; exit 0"
exit /b %ERRORLEVEL%
