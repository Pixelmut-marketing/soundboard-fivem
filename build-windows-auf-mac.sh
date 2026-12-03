#!/bin/sh
# Baut das Windows-Programm auf dem Mac (ohne Installer). Braucht llvm-mingw und das Rust-Ziel x86_64-pc-windows-gnullvm.
set -e
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:${LLVM_MINGW:-$HOME/Library/Caches/soundboard-build/llvm-mingw}/bin:$PATH"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
# Keine Pfade dieses Rechners in der Programmdatei
S=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME/.cargo/registry/src=crates${S}--remap-path-prefix=$PWD=soundboard${S}--remap-path-prefix=$HOME/.rustup=rust${S}--remap-path-prefix=$HOME=home"
cargo build -p soundboard --release --target x86_64-pc-windows-gnullvm "$@"
