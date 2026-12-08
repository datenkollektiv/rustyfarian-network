#!/usr/bin/env bash
set -euo pipefail
# build-example.sh — build a named example (no flash)
# Usage: scripts/build-example.sh <example> [hal_dir [idf_dir]]
#   example: idf_{chip}_{feature} or hal_{chip}_{name}
#   e.g. idf_c3_connect, idf_c3_mqtt, idf_esp32_mqtt, hal_c3_connect_async, hal_esp32s3_join
#
# Chip and crate are auto-detected from the example name.
# MCU and Cargo target are set per chip so the image matches the physical hardware.
# Required features are read from the example's required-features in Cargo.toml.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Get required-features for an example from its Cargo.toml
# Arguments: example_name crate_dir
# Output: comma-separated features (e.g., "wifi,mqtt")
# Exit: 1 if not found
get_example_features_from_toml() {
    local example_name="$1"
    local crate_dir="$2"

    if [ ! -f "$crate_dir/Cargo.toml" ]; then
        printf 'ERROR: %s/Cargo.toml not found\n' "$crate_dir" >&2
        return 1
    fi

    local in_example=0 found_example=0 features=""

    while IFS= read -r line; do
        # Check if entering an [[example]] block
        if [[ "$line" == "[[example]]" ]]; then
            in_example=1
            found_example=0
            features=""
            continue
        fi

        if [ $in_example -eq 1 ]; then
            # Check if this is the example we want
            if [[ "$line" =~ ^name\ =\ \"([^\"]+)\" ]]; then
                if [ "${BASH_REMATCH[1]}" = "$example_name" ]; then
                    found_example=1
                else
                    in_example=0
                fi
            fi

            # Extract required-features if we found the right example
            if [ $found_example -eq 1 ]; then
                if [[ "$line" =~ ^required-features\ =\ \[(.*)\] ]]; then
                    features="${BASH_REMATCH[1]}"
                    break
                fi
            fi

            # Stop if we hit another [[...]] that's not [[example]]
            if [[ "$line" =~ ^\[\[ && ! "$line" =~ ^\[\[example\]\] ]]; then
                in_example=0
            fi
        fi
    done < "$crate_dir/Cargo.toml"

    if [ -z "$features" ]; then
        printf 'ERROR: Example "%s" not found or has no required-features in %s/Cargo.toml\n' \
            "$example_name" "$crate_dir" >&2
        return 1
    fi

    # Convert TOML array format to comma-separated
    # Input: "wifi", "mqtt"  →  Output: wifi,mqtt
    features=$(printf '%s' "$features" | tr -d '"' | tr -d ' ')
    printf '%s' "$features"
}

if [ $# -lt 1 ]; then
    printf 'Usage: %s <example>\n  example: idf_{chip}_{feature} or hal_{chip}_{name}\n  e.g. idf_c3_connect, idf_c3_mqtt, idf_esp32_mqtt, hal_c3_connect_async, hal_esp32s3_join\n' "$0" >&2
    exit 2
fi

example="$1"
hal_dir="${2:-target/hal}"
idf_dir="${3:-target/idf}"

# Extract prefix to determine HAL type
prefix=$(printf '%s' "$example" | cut -d_ -f1)

case "$prefix" in
    idf)
        # All ESP-IDF examples live in the consolidated rustyfarian-esp-idf-network crate.
        # Read required-features from Cargo.toml [[example]] block.
        pkg="rustyfarian-esp-idf-network"
        pkg_dir="crates/$pkg"

        idf_features=$(get_example_features_from_toml "$example" "$pkg_dir") || exit 1

        # If this example requires OTA, apply the OTA sdkconfig overlay (rollback + custom partition table).
        # The overlay is layered on sdkconfig.defaults via ESP_IDF_SDKCONFIG_DEFAULTS.
        if printf '%s' "$idf_features" | grep -q "ota"; then
            # Get the workspace root (parent of this script's directory)
            workspace_root="$(cd "$SCRIPT_DIR/.." && pwd)"
            ota_sdkconfig="$workspace_root/sdkconfig.ota.defaults"
            if [ -f "$ota_sdkconfig" ]; then
                # The partition-table path must be absolute (ESP-IDF resolves a relative one against the
                # generated esp-idf-sys project, not the workspace), so it is written to a generated
                # overlay instead of being hard-coded in the committed sdkconfig.ota.defaults.
                mkdir -p "$idf_dir"
                # cargo writes CACHEDIR.TAG only into a target dir it creates itself, and `cargo clean` refuses one without it.
                [ -f "$idf_dir/CACHEDIR.TAG" ] || printf 'Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n# For information about cache directory tags see https://bford.info/cachedir/\n' > "$idf_dir/CACHEDIR.TAG"
                case "$idf_dir" in /*) idf_dir_abs="$idf_dir" ;; *) idf_dir_abs="$workspace_root/$idf_dir" ;; esac
                ota_partitions_overlay="$idf_dir_abs/sdkconfig.ota-partitions.defaults"
                printf 'CONFIG_PARTITION_TABLE_CUSTOM_FILENAME="%s"\n' "$workspace_root/partitions.ota.csv" > "$ota_partitions_overlay"
                export ESP_IDF_SDKCONFIG_DEFAULTS="$workspace_root/sdkconfig.defaults;$ota_sdkconfig;$ota_partitions_overlay"
            fi
        elif printf '%s' "$idf_features" | grep -q "mqtt-tls"; then
            # An mqtt-tls example without OTA needs CONFIG_MBEDTLS_HAVE_TIME_DATE (off in ESP-IDF), which the OTA
            # overlay carries for OTA examples. Both paths are absolute: embuild applies neither a relative base
            # nor a relative overlay.
            workspace_root="$(cd "$SCRIPT_DIR/.." && pwd)"
            tls_sdkconfig="$workspace_root/sdkconfig.tls.defaults"
            if [ ! -f "$tls_sdkconfig" ]; then
                printf 'Error: %s not found; an mqtt-tls image needs it.\n' "$tls_sdkconfig" >&2
                exit 1
            fi
            export ESP_IDF_SDKCONFIG_DEFAULTS="$workspace_root/sdkconfig.defaults;$tls_sdkconfig"
        fi

        # Detect chip and set MCU / Cargo target
        chip=$(printf '%s' "$example" | cut -d_ -f2)
        case "$chip" in
            c3)      mcu="esp32c3";  target="riscv32imc-esp-espidf"   ;;
            c6)      mcu="esp32c6";  target="riscv32imac-esp-espidf"  ;;
            esp32)   mcu="esp32";    target="xtensa-esp32-espidf"     ;;
            esp32s3) mcu="esp32s3";  target="xtensa-esp32s3-espidf"   ;;
            *) printf 'Unknown chip "%s" in example "%s". Name must follow idf_{c3|c6|esp32|esp32s3}_{feature}.\n' "$chip" "$example" >&2; exit 1 ;;
        esac

        printf 'Building %s for %s (MCU=%s, features=%s)...\n' "$example" "$target" "$mcu" "$idf_features"

        if [ "$mcu" = "esp32" ] || [ "$mcu" = "esp32s3" ]; then
            # shellcheck source=/dev/null
            source "$SCRIPT_DIR/xtensa-toolchain.sh"
            setup_xtensa_toolchain
            MCU="$mcu" cargo +esp build --release --target "$target" --target-dir "$idf_dir" --features "$idf_features" --example "$example" -p "$pkg"
        else
            MCU="$mcu" cargo build --release --target "$target" --target-dir "$idf_dir" --features "$idf_features" --example "$example" -p "$pkg"
        fi
        ;;

    hal)
        # All bare-metal HAL examples live in the consolidated rustyfarian-esp-hal-network crate.
        # Read required-features from Cargo.toml [[example]] block.
        pkg="rustyfarian-esp-hal-network"
        pkg_dir="crates/$pkg"

        hal_features=$(get_example_features_from_toml "$example" "$pkg_dir") || exit 1

        # Detect chip and set Cargo target
        chip=$(printf '%s' "$example" | cut -d_ -f2)
        case "$chip" in
            c3)     target="riscv32imc-unknown-none-elf";  mcu="esp32c3"  ;;
            c6)     target="riscv32imac-unknown-none-elf"; mcu="esp32c6"  ;;
            esp32)  target="xtensa-esp32-none-elf";        mcu="esp32"    ;;
            esp32s3) target="xtensa-esp32s3-none-elf";     mcu="esp32s3"  ;;
            *) printf 'Unknown chip "%s" in example "%s". Name must follow hal_{c3|c6|esp32|esp32s3}_{name}.\n' "$chip" "$example" >&2; exit 1 ;;
        esac

        # An ota-ddi or mqtt-tls build compiles Mbed TLS with a clang that has the riscv32 and xtensa back ends (scripts/esp-clang.sh)
        if printf '%s' "$hal_features" | grep -Eq "ota-ddi|mqtt-tls"; then
            CLANG_PATH="$("$SCRIPT_DIR/esp-clang.sh" path)"
            export CLANG_PATH
        fi

        printf 'Building %s for bare-metal %s (MCU=%s)...\n' "$example" "$target" "$mcu"

        # Build commands differ by chip: esp32 requires Xtensa toolchain
        if [ "$mcu" = "esp32" ] || [ "$mcu" = "esp32s3" ]; then
            # shellcheck source=/dev/null
            source "$SCRIPT_DIR/xtensa-toolchain.sh"
            setup_xtensa_toolchain
            cargo +esp build --release -Zbuild-std=core,alloc --target "$target" --target-dir "$hal_dir" --no-default-features --features "$hal_features" --example "$example" -p "$pkg"
        else
            # RISC-V bare-metal: override the workspace [unstable] build-std (which
            # defaults to "std") with core + alloc only.  alloc is needed by crates
            # like esp-radio that use alloc::string::String.
            cargo build --release -Zbuild-std=core,alloc --target "$target" --target-dir "$hal_dir" --no-default-features --features "$hal_features" --example "$example" -p "$pkg"
        fi
        ;;

    *)
        printf 'Error: example name must start with "idf_" or "hal_".\n' >&2
        printf 'Usage: %s <example>\n  example: idf_{chip}_{feature} or hal_{chip}_{name}\n  e.g. idf_c3_connect, idf_c3_mqtt, idf_esp32_mqtt, hal_c3_connect_async, hal_esp32s3_join\n' "$0" >&2
        exit 1
        ;;
esac
