#!/usr/bin/env bash
# 리눅스에서 윈도우용 실행 파일과 설치 프로그램을 만듭니다.
# 필요: rustup target add x86_64-pc-windows-gnu, apt install gcc-mingw-w64-x86-64 nsis
set -euo pipefail
cd "$(dirname "$0")"
cargo test --lib
cargo build --release --target x86_64-pc-windows-gnu
mkdir -p dist
makensis -V2 -INPUTCHARSET UTF8 installer/ramjigi.nsi
ls -l dist
