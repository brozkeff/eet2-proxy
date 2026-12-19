#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo 'Usage: scripts/check.sh [--imports-only] [artifact ...]'
}

find_tool() {
    local candidate
    for candidate in "$@"; do
        if command -v "$candidate" >/dev/null; then
            printf '%s\n' "$candidate"
            return
        fi
    done
    printf 'Install one of these tools to inspect binary imports: %s\n' "$*" >&2
    return 1
}

check_imports() {
    local artifact=$1 format reader headers dynamic imports
    case "$artifact" in
        -*) artifact="./$artifact" ;;
    esac
    format=$(LC_ALL=C file -b -- "$artifact")
    case "$format" in
        'ELF 64-bit'*'x86-64'*)
            reader=$(find_tool llvm-readelf readelf greadelf)
            headers=$(LC_ALL=C "$reader" -lW "$artifact")
            dynamic=$(LC_ALL=C "$reader" -dW "$artifact")
            if [[ "$headers" == *INTERP* || "$dynamic" == *'(NEEDED)'* ]]; then
                printf 'Expected a static x86-64 ELF binary: %s\n' "$artifact" >&2
                return 1
            fi
            ;;
        PE32+*'x86-64'*)
            reader=$(find_tool x86_64-w64-mingw32-objdump llvm-objdump objdump)
            imports=$(LC_ALL=C "$reader" -p "$artifact" | awk '/DLL Name:/ {print tolower($NF)}')
            if [[ -z "$imports" ]]; then
                printf 'Could not read Windows DLL imports: %s\n' "$artifact" >&2
                return 1
            fi
            if grep -Eq '^(libgcc_s_.*|libstdc\+\+-[0-9]+|libwinpthread-[0-9]+|libssl.*|libcrypto.*)\.dll$' <<<"$imports"; then
                printf 'Unexpected runtime DLL in %s:\n%s\n' "$artifact" "$imports" >&2
                return 1
            fi
            ;;
        'Mach-O 64-bit executable arm64'*)
            reader=$(find_tool otool)
            imports=$("$reader" -L "$artifact")
            if grep -Eiq '/lib(ssl|crypto)[.-]' <<<"$imports"; then
                printf 'Unexpected OpenSSL import in %s:\n%s\n' "$artifact" "$imports" >&2
                return 1
            fi
            ;;
        *)
            printf 'Unsupported artifact format for %s: %s\n' "$artifact" "$format" >&2
            return 1
            ;;
    esac
    printf 'Checked imports for %s\n' "$artifact"
}

case "${1:-}" in
    -h|--help)
        usage
        exit
        ;;
    --imports-only)
        shift
        if (( $# == 0 )); then
            usage >&2
            exit 2
        fi
        ;;
    *)
        (
            cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
            cargo fmt --all -- --check
            cargo clippy --locked --all-targets --all-features -- -D warnings
            cargo test --locked --all-targets --all-features
        )
        ;;
esac

for artifact in "$@"; do
    check_imports "$artifact"
done
