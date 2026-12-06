#!/usr/bin/env bash
set -euo pipefail
# check-nvs-enc-image.sh — refuse to flash or submit an ESP-IDF image built with NVS encryption
# Usage: scripts/check-nvs-enc-image.sh <example> [idf_dir]
#
# An image built with the HMAC NVS encryption overlay (sdkconfig.nvs-enc-hmac.defaults) carries ESP-IDF's stock
# key scheme, which burns a random HMAC_UP key into a blank eFuse block whenever nvs_flash_init runs outside the
# NvsPartition::open guard (ADR 029). Such an image may only reach a board whose key block is already burnt.
#
# Reads every esp-idf-sys sdkconfig of the example's target under <idf_dir> (the build just made is one of them)
# and fails when one sets CONFIG_NVS_ENCRYPTION=y or CONFIG_NVS_SEC_KEY_PROTECT_USING_HMAC=y, unless
# NVS_KEY_BURNT_BOARD names the example's chip (c3, c6, esp32, esp32s3): the explicit opt-in for a key-burnt board.
# A stale encrypted sdkconfig fails too; `just clean-idf-sys` removes it.
# hal_* examples have no sdkconfig and pass. scripts/flash.sh runs this after every ESP-IDF build, so both
# `just flash` and `just pi-submit` (through `just save-image`) refuse such an image.

if [ $# -lt 1 ]; then
    printf 'Usage: %s <example> [idf_dir]\n' "$0" >&2
    exit 2
fi

example="$1"
idf_dir="${2:-target/idf}"

case "$example" in
    idf_*) ;;
    *)
        printf 'check-nvs-enc-image: %s is not an ESP-IDF example, nothing to check\n' "$example"
        exit 0
        ;;
esac

chip=$(printf '%s' "$example" | cut -d_ -f2)
case "$chip" in
    c3) target="riscv32imc-esp-espidf" ;;
    c6) target="riscv32imac-esp-espidf" ;;
    esp32) target="xtensa-esp32-espidf" ;;
    esp32s3) target="xtensa-esp32s3-espidf" ;;
    *)
        printf 'check-nvs-enc-image: unknown chip "%s" in example "%s"\n' "$chip" "$example" >&2
        exit 1
        ;;
esac

found=0
encrypted=()
for cfg in "$idf_dir/$target"/*/build/esp-idf-sys-*/out/sdkconfig; do
    [ -e "$cfg" ] || continue
    found=1
    if grep -qxE 'CONFIG_NVS_ENCRYPTION=y|CONFIG_NVS_SEC_KEY_PROTECT_USING_HMAC=y' "$cfg"; then
        encrypted+=("$cfg")
    fi
done

if [ "$found" -eq 0 ]; then
    printf 'check-nvs-enc-image: no esp-idf-sys sdkconfig for %s under %s; build the example first\n' "$target" "$idf_dir" >&2
    exit 1
fi

if [ "${#encrypted[@]}" -eq 0 ]; then
    printf 'check-nvs-enc-image: ok, no %s sdkconfig under %s enables NVS encryption\n' "$target" "$idf_dir"
    exit 0
fi

printf '%s\n' "${encrypted[@]}"
if [ "${NVS_KEY_BURNT_BOARD:-}" = "$chip" ]; then
    printf 'check-nvs-enc-image: NVS encryption enabled above; allowed by NVS_KEY_BURNT_BOARD=%s (the board key block must already be burnt)\n' "$chip" >&2
    exit 0
fi
printf 'check-nvs-enc-image: the sdkconfig above enables NVS encryption; its image can burn an eFuse key on a blank board.\n' >&2
printf '  Run just clean-idf-sys, or set NVS_KEY_BURNT_BOARD=%s only for a board whose HMAC key block is already burnt.\n' "$chip" >&2
exit 1
