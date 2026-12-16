@echo off
rem Build the benchmark binary for fast-anything verification trials.
rem CARGO_TARGET_DIR may point at a shared target directory to reuse dependency builds.
setlocal
set "TD=%CARGO_TARGET_DIR%"
if "%TD%"=="" set "TD=target"
rem A shared CARGO_TARGET_DIR can make cargo treat another checkout's artifact as
rem fresh; bump the crate root mtime so notepadrs itself is always recompiled.
copy /b src\lib.rs +,, src\lib.rs >nul
cargo build --release --bin notepadrs-bench
if errorlevel 1 exit /b 1
copy /Y "%TD%\release\notepadrs-bench.exe" "notepadrs-bench.exe" >nul
