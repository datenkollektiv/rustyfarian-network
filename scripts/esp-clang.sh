#!/usr/bin/env bash
set -euo pipefail
# esp-clang.sh — the C toolchain of the bare-metal ota-ddi build: mbedtls-rs-sys compiles Mbed TLS with CMake and a clang (ADR 028)
# Usage: scripts/esp-clang.sh <path|install|cmake>
#   path     print the clang that builds Mbed TLS and exit 0; exit 1 with a hint when none is usable
#   install  download and unpack the pinned esp-clang when `path` finds none; a no-op otherwise
#   cmake    check CMake >= 3.19 and make, print their versions and exit 0
#
# A usable clang lists the riscv32 and xtensa back ends in `--print-targets`. Apple clang lists neither, and the
# build then fails inside CMake, so the justfile recipes export CLANG_PATH from `path`. Espressif's esp-clang, the
# one ESP-IDF v6.1 installs into the same directory, has both.
# ESP_CLANG_INSTALL_DIR overrides the install root (default ~/.espressif/tools/esp-clang), e.g. for a CI cache.

# The pinned release. ESP-IDF v6.1 installs the same tag, so both share one copy.
ESP_CLANG_TAG="esp-21.1.3_20260408"
ESP_CLANG_URL="https://github.com/espressif/llvm-project/releases/download/$ESP_CLANG_TAG"
CMAKE_MIN="3.19"
root="${ESP_CLANG_INSTALL_DIR:-$HOME/.espressif/tools/esp-clang}"
work_dir=""

die() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

# clang_usable <clang>: an executable clang whose --print-targets lists both the riscv32 and the xtensa back end
clang_usable() {
    local targets
    [ -x "$1" ] || return 1
    targets="$("$1" --print-targets 2>/dev/null)" || return 1
    grep -Eq '^[[:space:]]*riscv32[[:space:]]' <<< "$targets" && grep -Eq '^[[:space:]]*xtensa[[:space:]]' <<< "$targets"
}

# find_clang: print the first usable clang and return 0; return 1 when there is none.
# CLANG_PATH, when set, is the only candidate (an explicit choice is never silently replaced).
find_clang() {
    if [ -n "${CLANG_PATH:-}" ]; then
        clang_usable "$CLANG_PATH" || return 1
        printf '%s\n' "$CLANG_PATH"
        return 0
    fi
    local c
    shopt -s nullglob
    local espup=("$HOME"/.rustup/toolchains/esp/xtensa-esp32-elf-clang/*/esp-clang/bin/clang)
    local others=("$root"/*/esp-clang/bin/clang)
    shopt -u nullglob
    while IFS= read -r c; do
        [ -n "$c" ] || continue
        if clang_usable "$c"; then
            printf '%s\n' "$c"
            return 0
        fi
    done < <(
        printf '%s\n' "$root/$ESP_CLANG_TAG/esp-clang/bin/clang"
        printf '%s\n' ${espup[@]+"${espup[@]}"}
        printf '%s\n' ${others[@]+"${others[@]}"} | sort -rV
    )
    return 1
}

# host_platform: the release asset suffix for this machine
host_platform() {
    case "$(uname -s)-$(uname -m)" in
        Darwin-arm64) printf 'aarch64-apple-darwin' ;;
        Darwin-x86_64) printf 'x86_64-apple-darwin' ;;
        Linux-x86_64) printf 'x86_64-linux-gnu' ;;
        Linux-aarch64) printf 'aarch64-linux-gnu' ;;
        *) die "no esp-clang release for $(uname -s) $(uname -m)" ;;
    esac
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{ print $1 }'
    else
        shasum -a 256 "$1" | awk '{ print $1 }'
    fi
}

# check_sha256 <file> <checksum file> <asset name>: fails closed unless <file> has the release's sha256 for <asset name>
check_sha256() {
    local file="$1" sums="$2" asset="$3" expected actual
    expected="$(awk -v f="$asset" '!/^#/ { name = $2; sub(/^\*/, "", name); if (name == f) print $1 }' "$sums")"
    [ -n "$expected" ] || die "no sha256 for $asset in its release checksum file"
    actual="$(sha256_of "$file")"
    [ "$actual" = "$expected" ] || die "sha256 mismatch for $asset: expected $expected, got $actual"
}

# install_pinned: download the pinned asset into a work dir under the install root, verify it, unpack it and move
# esp-clang/ into place. The work dir sits next to the target so the final move is a rename; it is removed on exit.
install_pinned() {
    local asset_version platform asset
    asset_version="${ESP_CLANG_TAG#esp-}"
    platform="$(host_platform)"
    asset="clang-esp-${asset_version}-${platform}.tar.xz"
    mkdir -p "$root"
    work_dir="$(mktemp -d "$root/.download.XXXXXX")"
    trap 'rm -rf "$work_dir"' EXIT
    printf 'Downloading %s from %s ...\n' "$asset" "$ESP_CLANG_URL"
    curl -fsSL --retry 3 -o "$work_dir/checksum.sha256" "$ESP_CLANG_URL/clang-esp-${asset_version}-checksum.sha256"
    curl -fsSL --retry 3 -o "$work_dir/$asset" "$ESP_CLANG_URL/$asset"
    check_sha256 "$work_dir/$asset" "$work_dir/checksum.sha256" "$asset"
    mkdir "$work_dir/unpack"
    tar -xJf "$work_dir/$asset" -C "$work_dir/unpack"
    [ -x "$work_dir/unpack/esp-clang/bin/clang" ] || die "$asset does not unpack to esp-clang/bin/clang"
    mkdir -p "$root/$ESP_CLANG_TAG"
    rm -rf "$root/$ESP_CLANG_TAG/esp-clang"
    mv "$work_dir/unpack/esp-clang" "$root/$ESP_CLANG_TAG/esp-clang"
    clang_usable "$root/$ESP_CLANG_TAG/esp-clang/bin/clang" || die "installed clang does not run or lacks the riscv32 and xtensa back ends (check its shared libraries)"
}

cmd_path() {
    local found
    if found="$(find_clang)"; then
        printf '%s\n' "$found"
    elif [ -n "${CLANG_PATH:-}" ]; then
        die "CLANG_PATH=$CLANG_PATH is not a clang with riscv32 and xtensa back ends; unset it or point it at an esp-clang"
    else
        die "no esp-clang with riscv32 and xtensa back ends found; run: just setup clang"
    fi
}

cmd_install() {
    local found
    if found="$(find_clang)"; then
        printf 'esp-clang present: %s\n' "$found"
        return 0
    fi
    [ -z "${CLANG_PATH:-}" ] || die "CLANG_PATH=$CLANG_PATH is not usable; unset it so the pinned esp-clang can be installed"
    install_pinned
    printf 'esp-clang installed: %s\n' "$root/$ESP_CLANG_TAG/esp-clang/bin/clang"
}

cmd_cmake() {
    local v
    command -v cmake >/dev/null 2>&1 || die "cmake not found (need $CMAKE_MIN or newer); install: brew install cmake (macOS) or sudo apt-get install cmake (Linux)"
    v="$(cmake --version | sed -n 's/^cmake version //p' | head -1)"
    [ "$(printf '%s\n' "$CMAKE_MIN" "$v" | sort -V | head -1)" = "$CMAKE_MIN" ] || die "cmake $v is older than $CMAKE_MIN; install a newer cmake (brew upgrade cmake, or a newer apt package)"
    command -v make >/dev/null 2>&1 || die "make not found; install: xcode-select --install (macOS) or sudo apt-get install make (Linux)"
    printf 'cmake %s, make found\n' "$v"
}

usage() {
    printf 'Usage: %s <path|install|cmake>\n' "$0" >&2
}

main() {
    case "${1:-}" in
        path) cmd_path ;;
        install) cmd_install ;;
        cmake) cmd_cmake ;;
        *) usage; exit 2 ;;
    esac
}

# Sourced by the checks below to reach the helpers; executed by the justfile and doctor.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    main "$@"
fi
