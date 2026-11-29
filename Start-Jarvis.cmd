@echo off
cd /d "%~dp0"
if exist "%~dp0Jarvis.exe" (
  start "" "%~dp0Jarvis.exe"
  exit /b 0
)
"%USERPROFILE%\.cargo\bin\cargo.exe" run --release --manifest-path src-tauri\Cargo.toml
if errorlevel 1 pause
