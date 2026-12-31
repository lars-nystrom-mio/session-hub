@echo off
rem Fetch the newest version, build it, end the running one and start the new one. Work under way goes on.
rem What runs is a copy, since Windows can't replace a program that is running.
setlocal
cd /d "%~dp0"
rem cmd reads a block whole, so fetching may change this file.
(
    git pull --ff-only
    if errorlevel 1 (
        pause
        exit /b 1
    )
    if not exist target\app\session-hub.exe if exist target\release\session-hub.exe (
        rem It may have been started with cargo run.
        start "" /wait target\release\session-hub.exe quit
    )
    cargo build --release --locked
    if errorlevel 1 (
        if not exist crates\app\modules\own\mod.rs (
            pause
            exit /b 1
        )
        rem A module that no longer fits must not hold back a new version.
        echo.
        echo That didn't build. Trying again without your modules in crates\app\modules\own.
        set "SESSION_HUB_MODULES=none"
        cargo build --release --locked
        if errorlevel 1 (
            pause
            exit /b 1
        )
        rem What the app starts would inherit it.
        set "SESSION_HUB_MODULES="
        set "LEFT_OUT=1"
    )
    if exist target\app\session-hub.exe start "" /wait target\app\session-hub.exe quit
    if not exist target\app mkdir target\app
    for /l %%i in (1,1,15) do if exist target\app\session-hub.exe (
        del target\app\session-hub.exe 2>nul
        rem The window may still be closing.
        if exist target\app\session-hub.exe ping -n 2 127.0.0.1 >nul
    )
    copy /y target\release\session-hub.exe target\app\session-hub.exe >nul
    if errorlevel 1 (
        echo The old program is still running. Close its window and try again.
        pause
        exit /b 1
    )
    start "" target\app\session-hub.exe
    if defined LEFT_OUT (
        echo.
        echo The new version runs WITHOUT your modules, since they didn't build. The errors are above, from the first build.
        echo Mend them in crates\app\modules\own and run update.cmd again.
        pause
    )
    exit /b 0
)
