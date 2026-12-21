@echo off
setlocal
cd /d "%~dp0"
title Asterism - Windows Release Packaging
where cargo.exe >nul 2>nul
if errorlevel 1 (
  echo [ERROR] Rust Cargo was not found in PATH.
  if /I not "%GITHUB_ACTIONS%"=="true" pause
  exit /b 1
)
cargo run --release --locked --manifest-path "%~dp0egui-app\packaging\Cargo.toml" --bin asterism-packager -- %*
set "RESULT=%ERRORLEVEL%"
if not "%RESULT%"=="0" echo [ERROR] Packaging failed. Previous ZIP preserved.
if /I not "%GITHUB_ACTIONS%"=="true" pause
exit /b %RESULT%
