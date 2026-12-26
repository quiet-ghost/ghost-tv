@echo off
setlocal EnableExtensions DisableDelayedExpansion

set "APP=%~dp0"
set "DLL=%~dp0libmpv-2.dll"
set "URL=https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip"
set "ZIP_SHA256=8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce"
set "DLL_SHA256=94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4"
rem Full paths, so a same-named program in this folder or on PATH never runs instead.
set "CURL=%SystemRoot%\System32\curl.exe"
set "TAR=%SystemRoot%\System32\tar.exe"
set "CERTUTIL=%SystemRoot%\System32\certutil.exe"
set "FINDSTR=%SystemRoot%\System32\findstr.exe"
set "REG=%SystemRoot%\System32\reg.exe"
rem Only the saved demo sets these, so ones inherited from the caller are dropped.
set "GTV_BLOOD_PROFILE="
set "GTV_BLOOD_SCHEME="

rem Only these words are accepted, and none of the caller's text reaches the player.
rem Brackets rather than %~2, so that an empty "" still counts as an argument.
set "DEMO="
set "SAVE="
set "SAVE_IN="
if not [%2]==[] goto usage
if [%1]==[] goto mode_default
if /i "%~1"=="default" goto mode_default
if /i "%~1"=="off" goto mode_off
if /i "%~1"=="shown" goto mode_shown
if /i "%~1"=="audio" goto mode_audio
if /i "%~1"=="once" goto mode_once
if /i "%~1"=="once-off" goto mode_once_off
if /i "%~1"=="once-shown" goto mode_once_shown
if /i "%~1"=="demo" goto mode_demo
if /i "%~1"=="demo-temp" goto mode_demo_temp
if /i "%~1"=="prepare" goto mode_prepare
goto usage

:mode_default
set "ACTION=play"
set "ARGS=--loop"
goto start

:mode_off
set "ACTION=play"
set "ARGS=--loop --no-overlay"
goto start

:mode_shown
set "ACTION=play"
set "ARGS=--loop --show-controls"
goto start

:mode_audio
set "ACTION=play"
set "ARGS=--loop --audio"
goto start

:mode_once
set "ACTION=play"
set "ARGS="
goto start

:mode_once_off
set "ACTION=play"
set "ARGS=--no-overlay"
goto start

:mode_once_shown
set "ACTION=play"
set "ARGS=--show-controls"
goto start

:mode_demo
set "ACTION=play"
set "ARGS=--demo"
set "DEMO=1"
set "SAVE=1"
goto start

:mode_demo_temp
set "ACTION=play"
set "ARGS=--demo"
set "DEMO=1"
goto start

:mode_prepare
set "ACTION=prepare"
goto start

:usage
echo Usage: Play.cmd [prepare ^| default ^| off ^| shown ^| audio ^| once ^| once-off ^| once-shown ^| demo ^| demo-temp]
echo   prepare     download and check libmpv-2.dll; needed once
echo   default     loop, muted; the same as no argument
echo   off         loop, muted, no on-screen controls
echo   shown       loop, muted, controls always shown
echo   audio       loop with sound
echo   once        play the clip once, muted
echo   once-off    once, muted, no on-screen controls
echo   once-shown  once, muted, controls always shown
echo   demo        offline browse, watch and mini player, muted; saves its settings and library
echo   demo-temp   the same demo, saving nothing
exit /b 2

:start
call :new_work || exit /b 1
call :%ACTION%
set "RC=%errorlevel%"
call :cleanup
exit /b %RC%

:prepare
if exist "%DLL%" goto prepared_before
if not exist "%CURL%" goto no_tools
if not exist "%TAR%" goto no_tools
pushd "%WORK%" || goto no_temp
call :fetch
set "RC=%errorlevel%"
popd
exit /b %RC%

:prepared_before
call :verify_dll || goto bad_dll
echo libmpv-2.dll is already here and matches the pinned file. Nothing was downloaded.
exit /b 0

rem Runs inside the temporary folder. Nothing reaches the player folder until both checks pass.
:fetch
echo Downloading the official libmpv 0.42.0 LGPL build from github.com.
rem -q comes first so a user's curl config cannot change the request.
"%CURL%" -q --fail --location --proto "=https" --proto-redir "=https" --progress-bar --output libmpv.zip "%URL%" || goto download_failed
set "CHECK=libmpv.zip"
set "EXPECTED=%ZIP_SHA256%"
call :verify || goto bad_zip
"%TAR%" -xf libmpv.zip libmpv-2.dll || goto extract_failed
set "CHECK=libmpv-2.dll"
set "EXPECTED=%DLL_SHA256%"
call :verify || goto extract_failed
if exist "%DLL%" goto appeared
copy /b libmpv-2.dll "%DLL%" >nul || goto copy_failed
call :verify_dll || goto copy_failed
echo Ready. Run Play.cmd to start the player.
exit /b 0

:play
if not exist "%APP%BloodPlayer.exe" goto incomplete
if not exist "%APP%fixture.mp4" goto incomplete
if defined DEMO for /l %%I in (0,1,11) do (
    if not exist "%APP%offline\cover-%%I.bgra" goto incomplete
    if not exist "%APP%offline\scene-%%I.mp4" goto incomplete
)
if not exist "%DLL%" goto need_prepare
call :verify_dll || goto bad_dll
rem Read now, while LOCALAPPDATA and the registry tools still see your own account.
if defined SAVE call :saved_demo
rem The player gets its own folders, so apart from the saved demo it reads and writes none of your settings.
mkdir "%WORK%\run" "%WORK%\home" "%WORK%\roaming" "%WORK%\local" "%WORK%\temp" "%WORK%\mpv" || goto no_temp
copy /b "%APP%fixture.mp4" "%WORK%\run\fixture.mp4" >nul || goto no_temp
if defined DEMO mkdir "%WORK%\run\offline" || goto no_temp
if defined DEMO for /l %%I in (0,1,11) do (
    copy /b "%APP%offline\cover-%%I.bgra" "%WORK%\run\offline\cover-%%I.bgra" >nul || goto no_temp
    copy /b "%APP%offline\scene-%%I.mp4" "%WORK%\run\offline\scene-%%I.mp4" >nul || goto no_temp
)
set "HOME=%WORK%\home"
set "USERPROFILE=%WORK%\home"
set "APPDATA=%WORK%\roaming"
set "LOCALAPPDATA=%WORK%\local"
set "TEMP=%WORK%\temp"
set "TMP=%WORK%\temp"
set "MPV_HOME=%WORK%\mpv"
set "XDG_CONFIG_HOME=%WORK%\roaming"
set "XDG_DATA_HOME=%WORK%\roaming"
set "XDG_CACHE_HOME=%WORK%\local"
set "XDG_STATE_HOME=%WORK%\local"
pushd "%WORK%\run" || goto no_temp
rem Set last, so that only the player is given the saved demo's folder.
if defined SAVE_IN set "GTV_BLOOD_PROFILE=%SAVE_IN%"
set "SAVE_IN="
"%APP%BloodPlayer.exe" %ARGS%
set "RC=%errorlevel%"
popd
if not "%RC%"=="0" echo BloodPlayer.exe failed with exit code %RC%. Any message above says why.
exit /b %RC%

rem The demo's own folder and the app colour mode. The player is dark unless told otherwise.
:saved_demo
if not defined LOCALAPPDATA goto no_state
"%REG%" query "HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize" /v AppsUseLightTheme >"%WORK%\theme.txt" 2>nul
"%FINDSTR%" /e /c:"0x1" "%WORK%\theme.txt" >nul && set "GTV_BLOOD_SCHEME=light"
rem Set after those tools ran. The player creates the folder, after refusing links on the way to it.
set "SAVE_IN=%LOCALAPPDATA%\ghost-tv-blood-demo"
exit /b 0

:no_state
echo LOCALAPPDATA is not set, so this demo will save nothing.
exit /b 0

:verify_dll
set "CHECK=%DLL%"
set "EXPECTED=%DLL_SHA256%"

rem Succeeds only if a whole line of certutil's output is the expected SHA-256 of CHECK.
:verify
"%CERTUTIL%" -hashfile "%CHECK%" SHA256 >"%WORK%\digest.txt" 2>nul || exit /b 1
"%FINDSTR%" /i /x /c:"%EXPECTED%" "%WORK%\digest.txt" >nul || exit /b 1
exit /b 0

rem mkdir fails on an existing folder, so cleanup only ever removes one made here.
:new_work
set "TRIES=0"
:new_work_retry
set "WORK=%TEMP%\BloodPlayer-%RANDOM%-%RANDOM%"
mkdir "%WORK%" 2>nul && exit /b 0
set /a TRIES+=1
if %TRIES% lss 5 goto new_work_retry
goto no_temp

:cleanup
rmdir /s /q "%WORK%" 2>nul
if exist "%WORK%\" echo Could not remove the temporary folder "%WORK%". You can delete it by hand.
exit /b 0

:no_temp
echo Could not set up a temporary folder. Nothing was played or installed. Check free space and your TEMP setting, then try again.
exit /b 1

:no_tools
echo prepare needs curl.exe and tar.exe from Windows 10 version 1803 or later. See README.md.
exit /b 1

:download_failed
echo Download failed. Nothing was installed. Check your connection, then run Play.cmd prepare again.
exit /b 1

:bad_zip
echo The download does not match the pinned SHA-256. Nothing was installed. Run Play.cmd prepare again.
exit /b 1

:extract_failed
echo Could not extract the pinned libmpv-2.dll. Nothing was installed. Check free space and antivirus messages, then try again.
exit /b 1

:appeared
echo libmpv-2.dll appeared in the player folder during prepare and was left alone. Run Play.cmd prepare again to check it.
exit /b 1

:copy_failed
echo Could not copy a good libmpv-2.dll into "%APP%". Delete any libmpv-2.dll left there, check that the folder is writable, then run Play.cmd prepare again.
exit /b 1

:incomplete
echo BloodPlayer.exe, fixture.mp4 or an offline demo file is missing next to Play.cmd. Extract the whole download again.
exit /b 1

:need_prepare
echo libmpv-2.dll is missing. Run Play.cmd prepare to download and check it.
exit /b 1

:bad_dll
echo The libmpv-2.dll next to Play.cmd is not the pinned file, so it was not used or changed. Move or delete it, then run Play.cmd prepare.
exit /b 1
