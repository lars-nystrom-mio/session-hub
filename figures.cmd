@echo off
rem How the work went, per version of what sessions are told. The last seven days, or what is asked for:
rem figures 14, or figures 2027-01-01 2027-01-14.
rem The program has no console of its own, so what it prints is passed on.
"%~dp0target\app\session-hub.exe" figures %* 2>&1 | findstr "^"
