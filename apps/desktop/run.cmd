@echo off
rem Lance Amethys Launcher depuis le dossier du script.
pushd "%~dp0"
cargo run --release --manifest-path Cargo.toml --bin amethys-launcher
set "EXIT_CODE=%ERRORLEVEL%"
popd
exit /b %EXIT_CODE%
