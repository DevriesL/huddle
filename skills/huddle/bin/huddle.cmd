@echo off
rem huddle launcher: runs windows-amd64\huddle.exe next to this script. The
rem release zip contains it. The skill as "npx skills" installs it does not:
rem then the launcher downloads the release named in checksums.txt and uses it
rem only if its SHA-256 matches.
setlocal DisableDelayedExpansion

set "ARCH=%PROCESSOR_ARCHITECTURE%"
if /I "%PROCESSOR_ARCHITEW6432%"=="AMD64" set "ARCH=AMD64"

if /I not "%ARCH%"=="AMD64" (
  echo huddle: unsupported Windows architecture "%ARCH%" ^(supported: windows/amd64^). 1>&2
  exit /b 127
)

set "BIN_DIR=%~dp0windows-amd64"
set "BIN=%BIN_DIR%\huddle.exe"
set "SYS=%SystemRoot%\System32"
set "RELEASES=https://github.com/DevriesL/huddle/releases"
set "WANT="
set "ZIP="
set "TMP_DIR="
set "STAGED="
for /f "usebackq tokens=1,2" %%A in (`%SYS%\findstr.exe /c:"-windows-x64.zip" "%~dp0checksums.txt" 2^>nul`) do (
  set "WANT=%%A"
  set "ZIP=%%B"
)
set "VERSION="
if defined ZIP set "VERSION=%ZIP:huddle-=%"
if defined ZIP set "VERSION=%VERSION:-windows-x64.zip=%"

if not exist "%BIN%" goto fetch
rem Updating the skill cannot replace a huddle.exe that is running, so an
rem install also checks that it is the release this skill belongs to.
if /I not "%~1"=="install" goto run
if not defined ZIP goto run
set "HAVE="
for /f "usebackq delims=" %%V in (`""%BIN%" version" 2^>nul`) do set "HAVE=%%V"
if "%HAVE%"=="%VERSION%" goto run

:fetch
if not defined ZIP (
  echo huddle: missing binary "%BIN%". 1>&2
  goto failed
)
if defined HUDDLE_DOWNLOAD_BASE (
  set "URL=%HUDDLE_DOWNLOAD_BASE%/v%VERSION%/%ZIP%"
) else (
  set "URL=%RELEASES%/download/v%VERSION%/%ZIP%"
)
set "UNIQUE=%RANDOM%%RANDOM%"
set "TMP_DIR=%TEMP%\huddle-download-%UNIQUE%"
mkdir "%TMP_DIR%" 2>nul
rem Two launchers started in the same second get the same random numbers.
if errorlevel 1 if exist "%TMP_DIR%" (goto fetch) else (goto failed)
echo huddle: downloading huddle %VERSION% for windows-x64 from %URL% 1>&2
"%SYS%\curl.exe" -fsSL --retry 2 --connect-timeout 15 --max-time 300 -o "%TMP_DIR%\huddle.zip" "%URL%"
if errorlevel 1 (
  echo huddle: could not download %URL% 1>&2
  goto failed
)
set "GOT="
for /f "usebackq skip=1 delims=" %%H in (`%SYS%\certutil.exe -hashfile "%TMP_DIR%\huddle.zip" SHA256`) do if not defined GOT set "GOT=%%H"
set "GOT=%GOT: =%"
if /I not "%GOT%"=="%WANT%" (
  echo huddle: %ZIP% does not match its checksum ^(expected %WANT%, got %GOT%^); it was not installed. 1>&2
  goto failed
)
"%SYS%\tar.exe" -xf "%TMP_DIR%\huddle.zip" -C "%TMP_DIR%"
if errorlevel 1 (
  echo huddle: could not unpack %ZIP% 1>&2
  goto failed
)
if not exist "%BIN_DIR%" mkdir "%BIN_DIR%" 2>nul
rem Next to its destination first, so that the final move is a rename.
set "STAGED=%BIN%.%UNIQUE%"
move /y "%TMP_DIR%\huddle\bin\windows-amd64\huddle-startup.exe" "%BIN_DIR%\huddle-startup.exe" >nul 2>nul
move /y "%TMP_DIR%\huddle\bin\windows-amd64\huddle.exe" "%STAGED%" >nul 2>nul

rem Several launchers may get here at once: one that finds the right program in
rem place uses it. A virus scanner may also hold a new file for a moment.
set "TRY=0"
:place
set "HAVE="
set "SEEN="
if exist "%BIN%" set "SEEN=1"
if defined SEEN for /f "usebackq delims=" %%V in (`""%BIN%" version" 2^>nul`) do set "HAVE=%%V"
if "%HAVE%"=="%VERSION%" goto placed
if "%TRY%"=="6" (
  echo huddle: could not write "%BIN%" 1>&2
  goto failed
)
if not "%TRY%"=="0" "%SYS%\ping.exe" -n 2 127.0.0.1 >nul
set /a TRY+=1
rem Windows lets a running program be renamed, but not overwritten.
if defined SEEN move /y "%BIN%" "%TMP_DIR%\old%TRY%.exe" >nul 2>nul
move /y "%STAGED%" "%BIN%" >nul 2>nul
goto place

:placed
if exist "%STAGED%" del /q "%STAGED%" 2>nul
rmdir /s /q "%TMP_DIR%" 2>nul

:run
rem On one line, which cmd reads at once: "huddle update" replaces this file.
"%BIN%" %* & exit /b

:failed
if defined STAGED if exist "%STAGED%" del /q "%STAGED%" 2>nul
if defined TMP_DIR rmdir /s /q "%TMP_DIR%" 2>nul
echo huddle: you can also download the zip for windows-x64 from %RELEASES%, extract it and run huddle\bin\huddle.cmd install 1>&2
exit /b 127
