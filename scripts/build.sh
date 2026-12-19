#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

usage() {
    echo 'Usage: scripts/build.sh [native|all|aarch64-apple-darwin|x86_64-unknown-linux-musl|x86_64-pc-windows-gnu]'
}

require_tool() {
    if ! command -v "$1" >/dev/null; then
        printf 'Required tool is missing: %s\n' "$1" >&2
        exit 1
    fi
}

build() {
    local target=$1 method=build binary=eet2-wrapper
    local target_dir=${CARGO_TARGET_DIR:-target}
    case "${2:-$target}" in
        aarch64-apple-darwin)
            require_tool xcrun
            xcrun --sdk macosx --show-sdk-path >/dev/null
            ;;
        x86_64-unknown-linux-musl)
            require_tool cargo-zigbuild
            require_tool zig
            method=zigbuild
            ;;
        x86_64-pc-windows-gnu)
            require_tool x86_64-w64-mingw32-gcc
            export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
            # cc-rs compiles C dependencies using the same MinGW toolchain.
            export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
            ;;
    esac
    case "$target" in
        *-windows-*) binary+=.exe ;;
    esac

    cargo "$method" --release --locked --bin eet2-wrapper --target "$target" --target-dir "$target_dir"
    mkdir -p "dist/$target"
    install -m 755 "$target_dir/$target/release/$binary" "dist/$target/$binary"
    printf 'Built %s\n' "dist/$target/$binary"
}

if (( $# > 1 )); then
    usage >&2
    exit 2
fi
case "${1:-native}" in
    -h|--help) usage ;;
    native)
        host=$(rustc -vV | sed -n 's/^host: //p')
        build "$host" native
        ;;
    all)
        build aarch64-apple-darwin
        build x86_64-unknown-linux-musl
        build x86_64-pc-windows-gnu
        ;;
    aarch64-apple-darwin|x86_64-unknown-linux-musl|x86_64-pc-windows-gnu)
        build "$1"
        ;;
    *)
        usage >&2
        exit 2
        ;;
esac
