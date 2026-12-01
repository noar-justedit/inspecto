@echo off
rem Build Windows d'inspecto sur un PC Windows (Rust + Visual Studio Build Tools + NSIS :
rem https://nsis.sourceforge.io, ou winget install NSIS.NSIS).
rem FFmpeg : telecharge au premier build (build LGPL BtbN).
rem Resultat : dist\windows\inspecto_vX.Y.Z_windows_setup.exe (les fichiers Mac de dist\ sont gardes).
setlocal
cd /d "%~dp0"
for /f "tokens=2 delims=:," %%v in ('findstr /c:"\"version\"" version.json') do set VERSION=%%~v
set VERSION=%VERSION: =%
set VERSION=%VERSION:"=%
where cargo >nul 2>nul || (echo Rust is not installed: https://rustup.rs & pause & exit /b 1)
rem NSIS : dans le PATH, sinon a son emplacement d'installation par defaut.
set MAKENSIS=
where makensis >nul 2>nul && set MAKENSIS=makensis
if not defined MAKENSIS if exist "%ProgramFiles(x86)%\NSIS\makensis.exe" set MAKENSIS="%ProgramFiles(x86)%\NSIS\makensis.exe"
if not defined MAKENSIS (echo NSIS missing: winget install NSIS.NSIS & pause & exit /b 1)
rem Version de FFmpeg lue dans scripts\fetch_ffmpeg.sh (seul endroit ou elle est fixee).
for /f "tokens=2 delims==" %%v in ('findstr /b "FFMPEG_VERSION=" scripts\fetch_ffmpeg.sh') do set FFV=%%~v
if not exist vendor\ffmpeg\win\ffprobe.exe (
  echo Downloading FFmpeg %FFV% LGPL...
  powershell -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference='Stop'; $z=Join-Path $env:TEMP 'inspecto_ffmpeg.zip'; $d=Join-Path $env:TEMP 'inspecto_ffmpeg'; Invoke-WebRequest -Uri 'https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-n%FFV%-latest-win64-lgpl-%FFV%.zip' -OutFile $z; if (Test-Path $d) { Remove-Item -Recurse -Force $d }; Expand-Archive $z $d; $b=Get-ChildItem $d -Directory | Select-Object -First 1; New-Item -ItemType Directory -Force 'vendor\ffmpeg\win' | Out-Null; Copy-Item (Join-Path $b.FullName 'bin\ffmpeg.exe'),(Join-Path $b.FullName 'bin\ffprobe.exe') 'vendor\ffmpeg\win'; if (Test-Path (Join-Path $b.FullName 'LICENSE.txt')) { Copy-Item (Join-Path $b.FullName 'LICENSE.txt') 'vendor\ffmpeg\win\LICENSE.txt' }; Remove-Item -Recurse -Force $d,$z" || (echo FFmpeg download failed & pause & exit /b 1)
)
set RUSTFLAGS=-C target-feature=+crt-static
cargo build --release -p inspecto-gui -p inspecto-cli || (pause & exit /b 1)
set OUT=dist\windows
set SETUP=%OUT%\inspecto_v%VERSION%_windows_setup.exe
if exist %OUT%\inspecto rmdir /s /q %OUT%\inspecto
if exist %SETUP% del %SETUP%
mkdir %OUT%\inspecto
copy target\release\inspecto-app.exe %OUT%\inspecto\inspecto.exe >nul
copy target\release\inspecto.exe %OUT%\inspecto\inspecto-cli.exe >nul
copy vendor\ffmpeg\win\ffmpeg.exe %OUT%\inspecto\ >nul
copy vendor\ffmpeg\win\ffprobe.exe %OUT%\inspecto\ >nul
copy THIRD_PARTY_NOTICES.md %OUT%\inspecto\ >nul
if exist vendor\ffmpeg\win\LICENSE.txt copy vendor\ffmpeg\win\LICENSE.txt %OUT%\inspecto\FFMPEG_LICENSE.txt >nul
%MAKENSIS% -V2 -DVERSION=%VERSION% -DSRC="%CD%\%OUT%\inspecto" -DOUTFILE="%CD%\%SETUP%" -DICON="%CD%\assets\icon\inspecto.ico" installer\windows\inspecto.nsi || (pause & exit /b 1)
echo Done: %SETUP%
pause
