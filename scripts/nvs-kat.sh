#!/usr/bin/env bash
set -euo pipefail
# nvs-kat.sh — known-answer check of juggler's NVS encryption against the ESP-IDF v6.1 tools
# Usage: scripts/nvs-kat.sh [OUTDIR]   (default: tmp/nvs-kat; it is wiped first)
#
# 1. The juggler test `kat_write_inputs` writes the generator CSVs.
# 2. ESP-IDF's `esp_idf_nvs_partition_gen` makes a random HMAC input key, the NVS keys derived
#    from it (`generate-key --key_protect_hmac --kp_hmac_inputkey`), a second random key, and a
#    plaintext, an encrypted and a version-1 image.
# 3. The juggler test `kat_against_the_idf_generator` checks `NvsKeys::derive` against the
#    generator's key file, the XTS output entry by entry, the probe, every value through
#    `esp-nvs` (plaintext and through the encrypting layer) before and after page reclamation,
#    and leaves esp-nvs-written images in OUTDIR/out.
# 4. ESP-IDF's `nvs_tool.py -i` checks every image in OUTDIR/out; its exit code says nothing,
#    so its output is compared with the lines a clean partition produces.
#
# Every key is drawn at run time and stays in OUTDIR; nothing here prints key material.
# Environment: IDF_PYTHON (default: the ESP-IDF v6.1 Python environment under ~/.espressif),
# NVS_TOOL (default: nvs_tool.py of ESP-IDF v6.1 under ~/.espressif/esp-idf).

cd "$(dirname "$0")/.."
out=${1:-tmp/nvs-kat}
py=${IDF_PYTHON:-"$HOME/.espressif/python_env/idf6.1_py3.14_env/bin/python"}
tool=${NVS_TOOL:-"$HOME/.espressif/esp-idf/v6.1/components/nvs_flash/nvs_partition_tool/nvs_tool.py"}
size=0x6000

if [ ! -x "$py" ] || ! "$py" -c 'import esp_idf_nvs_partition_gen' 2>/dev/null; then
    echo "ERROR: no ESP-IDF v6.1 Python with esp_idf_nvs_partition_gen at $py" >&2
    echo "  set IDF_PYTHON, or install ESP-IDF v6.1 (just setup idf) so ~/.espressif/python_env/idf6.1_* exists" >&2
    exit 1
fi
if [ ! -f "$tool" ]; then
    echo "ERROR: nvs_tool.py not found at $tool (set NVS_TOOL)" >&2
    exit 1
fi

rm -rf "$out"
mkdir -p "$out/out"
out=$(cd "$out" && pwd)
host=$(scripts/host-target.sh)
kat_test() {
    NVS_KAT_DIR="$out" cargo test --quiet --target "$host" -p juggler --no-default-features \
        --features nvs-encryption --lib "nvs::tests::kat::$1" -- --ignored --exact
}
gen() { "$py" -m esp_idf_nvs_partition_gen "$@" >/dev/null; }

kat_test kat_write_inputs
"$py" -c 'import os, sys; open(sys.argv[1], "wb").write(os.urandom(32))' "$out/hmac.bin"
gen generate-key --key_protect_hmac --kp_hmac_inputkey "$out/hmac.bin" --keyfile keys-hmac.bin --outdir "$out"
gen generate-key --keyfile keys-other.bin --outdir "$out"
gen generate "$out/in.csv" plain.bin "$size" --outdir "$out"
gen encrypt "$out/in.csv" enc.bin "$size" --inputkey "$out/keys/keys-hmac.bin" --outdir "$out"
gen generate --version 1 "$out/in-v1.csv" plain-v1.bin "$size" --outdir "$out"
kat_test kat_against_the_idf_generator

failed=0
checked=0
for image in "$out/plain.bin" "$out/plain-v1.bin" "$out"/out/*.bin; do
    report=$("$py" "$tool" -i -d none --color never "$image" 2>&1) || true
    unexpected=$(printf '%s\n' "$report" | grep -vE '^(Page no\. [0-9]+ 	CRC32: OK|Page Empty)?$' || true)
    checked=$((checked + 1))
    if [ -n "$unexpected" ]; then
        echo "FAIL nvs_tool.py: $(basename "$image")"
        printf '%s\n' "$report" | sed 's/^/  /'
        failed=$((failed + 1))
    else
        echo "ok   nvs_tool.py: $(basename "$image")"
    fi
done
if [ "$failed" -ne 0 ]; then
    echo "ERROR: nvs_tool.py reported problems in $failed of $checked images" >&2
    exit 1
fi
echo "nvs-kat: derivation, XTS vectors, probe and esp-nvs reads match the ESP-IDF v6.1 tools; nvs_tool.py clean on $checked images"
