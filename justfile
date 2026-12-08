# Rustyfarian Network — development tasks
#
# ESP-IDF crates require the ESP-IDF toolchain (`just setup`).
# The consolidated pure crate (`juggler`) compiles and tests on any
# host without the ESP toolchain.
# Run `just setup` to initialize the environment.

# load .env file (LoRaWAN and WiFi credentials, MQTT config)
set dotenv-load

# list available recipes (default)
_default:
    @just --list

# host target, used to override the workspace ESP-IDF target for pure-logic tests
host_target := `scripts/host-target.sh`

# bare-metal target for HAL crates (publish / dry-run)
hal_target := "riscv32imac-unknown-none-elf"
hal_c6_target := "riscv32imac-unknown-none-elf"
hal_c3_target := "riscv32imc-unknown-none-elf"
hal_s3_target := "xtensa-esp32s3-none-elf"

# ESP-IDF target (publish / dry-run)
idf_target := "riscv32imac-esp-espidf"

# serial port for espflash; honoured verbatim if set, otherwise scripts/detect-port.sh
# narrows espflash auto-detect to USB serial devices (usbmodem/usbserial on macOS,
# ttyUSB/ttyACM on Linux) so paired Bluetooth ports do not get picked; with several
# boards attached, `just flash`/`run` pick the one whose chip matches the example name
# and the monitor reuses the port flashed last (remembered in target/espflash-ports).
export ESPFLASH_PORT := env("ESPFLASH_PORT", "")

ramdisk := "/Volumes/RustBuilds"
hal_dir := if shell('scripts/ramdisk-mounted.sh "$1"', ramdisk) == "true" { ramdisk + "/targets/hal/" + file_name(justfile_directory()) } else { "target/hal" }
idf_dir := if shell('scripts/ramdisk-mounted.sh "$1"', ramdisk) == "true" { ramdisk + "/targets/idf/" + file_name(justfile_directory()) } else { "target/idf" }

# Guided bench runner: a local rustyfarian-bench checkout if RUSTYFARIAN_BENCH points at one,
# otherwise the pinned release from GitHub (the scenarios need >= v0.5.0 for `probe`, `run`, `setup`/`teardown` and prompt placeholders,
# `pi-submit` needs >= v0.6.0 for `submit` and the `image` command).
bench_dir := env("RUSTYFARIAN_BENCH", "")
bench := if bench_dir != "" { 'uv run --project "' + bench_dir + '" rustyfarian-bench' } else { "uvx --from git+https://github.com/datenkollektiv/rustyfarian-bench@v0.9.0 rustyfarian-bench" }

# act: a local rustyfarian-ci checkout if RUSTYFARIAN_CI points at one, otherwise the pushed @v1.
ci_dir := env("RUSTYFARIAN_CI", "")
ci_repo_flag := if ci_dir != "" { '--local-repository "datenkollektiv/rustyfarian-ci@v1=' + absolute_path(ci_dir) + '"' } else { "" }

# critical-path map: an agents-toolbox checkout that holds skills/critical-path/critical_path.py (no public fallback).
toolbox_dir := env("AGENTS_TOOLBOX", "")

# SOPS-encrypted dotenv secrets (git-ignored, see .sops.yaml); the age key comes from .envrc
secrets_env := justfile_directory() / "shared-secrets/secrets.env"

# ── env ───────────────────────────────────────────────────────────────────

# show RAM disk status, resolved target dirs, sccache, required/optional tooling, MQTT broker reachability (.env), and the optional router automation (just router)
[group('env')]
doctor:
    @scripts/doctor.sh "{{ ramdisk }}" "{{ hal_dir }}" "{{ idf_dir }}" "{{ secrets_env }}"

# manage the RAM disk: just ramdisk attach | detach
[group('env')]
ramdisk action:
    @scripts/ramdisk.sh "{{ action }}"

# edit the SOPS-encrypted secrets (ROUTER_* for `just router`) in $EDITOR; creates the file on first use
[group('env')]
secrets-edit:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p "$(dirname "{{ secrets_env }}")"
    rc=0
    sops "{{ secrets_env }}" || rc=$?
    # 200 is sops' "file has not been modified", not an error
    if [ "$rc" -eq 200 ]; then
        exit 0
    fi
    exit "$rc"

# decrypt the secrets file in place for hand edits; leaves PLAINTEXT on disk until `just encrypt` (`just secrets-edit` avoids that); no-op when already plaintext
[group('env')]
[confirm("Decrypt the secrets file IN PLACE? It stays PLAINTEXT on disk until `just encrypt` (hint: `just secrets-edit` edits without writing plaintext). Do you really want to run this? [y/N]")]
decrypt:
    #!/usr/bin/env bash
    set -euo pipefail
    f="{{ secrets_env }}"
    [ -f "$f" ] || { echo "decrypt: $f is missing" >&2; exit 1; }
    if ! grep -q '^sops_version=' "$f"; then
        echo "decrypt: $f is already plaintext"
        exit 0
    fi
    sops --decrypt --in-place "$f"
    chmod 600 "$f"
    echo "decrypt: $f is PLAINTEXT now; run 'just encrypt' when done"

# encrypt the secrets file in place for the recipients in .sops.yaml; no-op when already encrypted
[group('env')]
encrypt:
    #!/usr/bin/env bash
    set -euo pipefail
    f="{{ secrets_env }}"
    [ -f "$f" ] || { echo "encrypt: $f is missing" >&2; exit 1; }
    if grep -q '^sops_version=' "$f"; then
        echo "encrypt: $f is already encrypted"
        exit 0
    fi
    sops --encrypt --in-place "$f"
    chmod 600 "$f"
    echo "encrypt: $f is encrypted"

# re-encrypt every file in shared-secrets/ for the recipients in .sops.yaml (run after a recipient change)
[group('env')]
secrets-updatekeys:
    #!/usr/bin/env bash
    set -euo pipefail
    shopt -s nullglob
    for f in "{{ justfile_directory() }}"/shared-secrets/*; do
        sops updatekeys -y "$f"
    done

# ── build ──────────────────────────────────────────────────────────────────

# build the entire workspace (release)
[group('build')]
build:
    cargo build --release

# check the entire workspace
[group('build')]
check:
    cargo check

# check the wifi domain of the consolidated ESP-IDF network crate
[group('build')]
check-wifi:
    cargo check -p rustyfarian-esp-idf-network --features wifi --target-dir {{ idf_dir }}

# check the mqtt domain of the consolidated ESP-IDF network crate, without and with mqtt-tls
[group('build')]
check-mqtt:
    cargo check -p rustyfarian-esp-idf-network --features wifi,mqtt --target-dir {{ idf_dir }}
    cargo check -p rustyfarian-esp-idf-network --features wifi,mqtt-tls --target-dir {{ idf_dir }}

# check the esp-idf lora domain of the consolidated ESP-IDF network crate
[group('build')]
check-lora:
    cargo check -p rustyfarian-esp-idf-network --features lora --target-dir {{ idf_dir }}

# check the consolidated pure crate with all features (no ESP-IDF required)
[group('build')]
check-pure:
    cargo check -p juggler --all-features

# check the pure lora feature (no ESP-IDF required)
[group('build')]
check-lora-pure:
    cargo check -p juggler --features lora

# check the pure wifi feature (no ESP-IDF required)
[group('build')]
check-wifi-pure:
    cargo check -p juggler --features wifi

# check the pure espnow feature (no ESP-IDF required)
[group('build')]
check-espnow-pure:
    cargo check -p juggler --features espnow

# check the pure ota feature (no ESP-IDF required)
[group('build')]
check-ota-pure:
    cargo check -p juggler --no-default-features --features ota

# check the DDI JSON codec is no_std + alloc clean (no ESP-IDF required)
[group('build')]
check-ota-ddi-pure:
    cargo check -p juggler --no-default-features --features ota-ddi --target {{ hal_c3_target }} -Zbuild-std=core,alloc

# check the NVS probe and the NVS encryption are no_std clean without alloc, and the shared provisioning store with alloc (no ESP-IDF required)
[group('build')]
check-nvs-pure:
    cargo check -p juggler --no-default-features --features nvs --target {{ hal_c3_target }} -Zbuild-std=core
    cargo check -p juggler --no-default-features --features nvs-encryption --target {{ hal_c3_target }} -Zbuild-std=core
    cargo check -p juggler --no-default-features --features provisioning-kv --target {{ hal_c3_target }} -Zbuild-std=core,alloc

# lint the NVS module and the shared provisioning store and their host tests, without std (the workspace clippy never enables them)
[group('build')]
clippy-nvs-pure:
    cargo clippy -p juggler --no-default-features --features nvs --all-targets --target {{ host_target }} -- -D warnings
    cargo clippy -p juggler --no-default-features --features nvs-encryption-bench-key,mock --all-targets --target {{ host_target }} -- -D warnings
    cargo clippy -p juggler --no-default-features --features provisioning-kv --all-targets --target {{ host_target }} -- -D warnings

# check the pure provisioning feature (no ESP-IDF required)
[group('build')]
check-provisioning-pure:
    cargo check -p juggler --features provisioning

# check the esp-idf ota domain (boot-slot control, record store)
[group('build')]
check-ota-idf:
    cargo check -p rustyfarian-esp-idf-network --features ota --target-dir {{ idf_dir }}

# type-check (clippy) the esp-idf ota unit tests; they cannot run on the host (esp-idf-sys)
[group('build')]
clippy-ota-tests:
    cargo clippy -p rustyfarian-esp-idf-network --features ota --tests --target-dir {{ idf_dir }} -- -D warnings

# lint the pure ota and ota-ddi code and their host tests (the workspace clippy never enables them)
[group('build')]
clippy-ota-pure:
    cargo clippy -p juggler --features ota --all-targets --target {{ host_target }} -- -D warnings
    cargo clippy -p juggler --features ota-ddi --all-targets --target {{ host_target }} -- -D warnings

# lint all pure juggler code incl. the ESP-NOW scan machine, with every host-testable feature
[group('build')]
clippy-pure:
    cargo clippy -p juggler --features mock,std,provisioning,provisioning-kv,ota-ddi,nvs-encryption-bench-key,espnow,embassy --all-targets --target {{ host_target }} -- -D warnings

# check the esp-idf DDI transport, without and with the plain-HTTP lab opt-in, and the DDI runtime next to wifi and mqtt (the nudge build)
[group('build')]
check-ota-ddi-idf:
    cargo check -p rustyfarian-esp-idf-network --features ota-ddi --target-dir {{ idf_dir }}
    cargo check -p rustyfarian-esp-idf-network --features ota-ddi-insecure-http --target-dir {{ idf_dir }}
    cargo check -p rustyfarian-esp-idf-network --features wifi,mqtt,ota-ddi --target-dir {{ idf_dir }}

# lint the esp-idf DDI transport, without and with the plain-HTTP lab opt-in (it cannot run on the host)
[group('build')]
clippy-ota-ddi-idf:
    cargo clippy -p rustyfarian-esp-idf-network --features ota-ddi --lib --tests --target-dir {{ idf_dir }} -- -D warnings
    cargo clippy -p rustyfarian-esp-idf-network --features ota-ddi-insecure-http --lib --tests --target-dir {{ idf_dir }} -- -D warnings

# lint the esp-idf DDI runtime next to wifi and mqtt (the nudge build), without the plain-HTTP lab opt-in and with mqtt-tls incl. the idf_c3_ddi_tls and idf_c6_ddi_tls examples, and with it incl. the idf_c3_ddi and idf_c6_ddi examples, then all four with both features as a combined build sees them (it cannot run on the host)
[group('build')]
clippy-ota-ddi-mqtt-idf:
    cargo clippy -p rustyfarian-esp-idf-network --features wifi,mqtt-tls,ota-ddi --lib --tests --example idf_c3_ddi_tls --example idf_c6_ddi_tls --target-dir {{ idf_dir }} -- -D warnings
    cargo clippy -p rustyfarian-esp-idf-network --features wifi,mqtt,ota-ddi-insecure-http --lib --tests --example idf_c3_ddi --example idf_c6_ddi --target-dir {{ idf_dir }} -- -D warnings
    cargo clippy -p rustyfarian-esp-idf-network --features wifi,mqtt-tls,ota-ddi-insecure-http --example idf_c3_ddi --example idf_c6_ddi --example idf_c3_ddi_tls --example idf_c6_ddi_tls --target-dir {{ idf_dir }} -- -D warnings

# lint the esp-idf mqtts:// acceptance images (idf_c3_mqtts_acceptance, idf_c6_mqtts_acceptance, idf_esp32s3_mqtts_acceptance) with wifi and mqtt-tls alone (it cannot run on the host)
[group('build')]
clippy-mqtts-acceptance-idf:
    cargo clippy -p rustyfarian-esp-idf-network --features wifi,mqtt-tls --example idf_c3_mqtts_acceptance --example idf_c6_mqtts_acceptance --example idf_esp32s3_mqtts_acceptance --target-dir {{ idf_dir }} -- -D warnings

# check the esp-idf provisioning domain of the consolidated ESP-IDF network crate
[group('build')]
check-provisioning:
    cargo check -p rustyfarian-esp-idf-network --features provisioning --target-dir {{ idf_dir }}

# type-check (clippy) the esp-idf provisioning unit tests (they cannot run on the host)
[group('build')]
clippy-provisioning-tests:
    cargo clippy -p rustyfarian-esp-idf-network --features provisioning --tests --target-dir {{ idf_dir }} -- -D warnings

# type-check (clippy) the esp-idf provisioning + mqtt unit tests, incl. the WifiMqttBoot boot helper (they cannot run on the host)
[group('build')]
clippy-provisioning-mqtt-tests:
    cargo clippy -p rustyfarian-esp-idf-network --features provisioning,mqtt --tests --target-dir {{ idf_dir }} -- -D warnings

# check the esp-idf espnow domain of the consolidated ESP-IDF network crate
[group('build')]
check-espnow:
    cargo check -p rustyfarian-esp-idf-network --features espnow --target-dir {{ idf_dir }}

# lint the esp-idf espnow worker, its host-less unit tests and the six ESP-NOW examples (none can run on the host)
[group('build')]
clippy-espnow:
    cargo clippy -p rustyfarian-esp-idf-network --features espnow,wifi --lib --tests --example idf_c3_espnow_coordinator --example idf_c6_espnow_coordinator --example idf_c3_espnow_peer --example idf_c3_espnow_scout --example idf_c3_espnow_scout_promisc --example idf_c3_espnow_sta_scout --target-dir {{ idf_dir }} -- -D warnings

# Fully cleans esp-idf-sys before AND after: switching sdkconfig variants forces a CMake reconfigure.
# ESP_IDF_SDKCONFIG_DEFAULTS paths MUST be absolute: embuild does not resolve relative overlay
# lists against the workspace root (relative silently applies neither file → false pass).
[doc('check that --features wifi still compiles with SoftAP disabled (STA-only consumers)')]
[group('build')]
check-sta-only:
    cargo clean -p esp-idf-sys --target-dir {{ idf_dir }}
    ESP_IDF_SDKCONFIG_DEFAULTS="{{ justfile_directory() }}/sdkconfig.defaults;{{ justfile_directory() }}/sdkconfig.sta-only.defaults" \
        cargo check -p rustyfarian-esp-idf-network --features wifi --target-dir {{ idf_dir }}
    cargo clean -p esp-idf-sys --target-dir {{ idf_dir }}

# check the ESP-IDF network crate with all features enabled together
[group('build')]
check-idf-all:
    cargo check -p rustyfarian-esp-idf-network --all-features --target-dir {{ idf_dir }}

# check the always-compiled NVS guard of the esp-idf crate alone, with the HMAC key scheme (nvs-encryption), and with the stores and the bench key (the idf_*_nvs_store_enc build)
[group('build')]
check-nvs-idf:
    cargo check -p rustyfarian-esp-idf-network --target-dir {{ idf_dir }}
    cargo check -p rustyfarian-esp-idf-network --features nvs-encryption --target-dir {{ idf_dir }}
    cargo check -p rustyfarian-esp-idf-network --features ota,provisioning,nvs-encryption-bench-key --target-dir {{ idf_dir }}

# lint the esp-idf NVS guard (alone and with nvs-encryption) and the idf_*_nvs_store and idf_*_nvs_store_enc examples, including the ESP32 HmacKey refusal image (they cannot run on the host)
[group('build')]
clippy-nvs-idf:
    cargo clippy -p rustyfarian-esp-idf-network --lib --tests --target-dir {{ idf_dir }} -- -D warnings
    cargo clippy -p rustyfarian-esp-idf-network --features nvs-encryption --lib --tests --target-dir {{ idf_dir }} -- -D warnings
    cargo clippy -p rustyfarian-esp-idf-network --features ota,provisioning --lib --tests --example idf_c3_nvs_store --example idf_c6_nvs_store --example idf_esp32s3_nvs_store --example idf_esp32_nvs_store --target-dir {{ idf_dir }} -- -D warnings
    cargo clippy -p rustyfarian-esp-idf-network --features ota,provisioning,nvs-encryption-bench-key --lib --tests --example idf_c3_nvs_store_enc --example idf_c6_nvs_store_enc --example idf_esp32s3_nvs_store_enc --target-dir {{ idf_dir }} -- -D warnings
    cargo clippy -p rustyfarian-esp-idf-network --features ota,provisioning,nvs-encryption --example idf_esp32_nvs_store_enc --target-dir {{ idf_dir }} -- -D warnings

# Builds in its own target dir, removed afterwards, so no esp-idf-sys of the default dir is ever configured with NVS encryption
# (a later `just build-example` or `pi-submit` would otherwise reuse it: an HMAC_UP image). ESP_IDF_SDKCONFIG_DEFAULTS paths
# are absolute (embuild applies no relative overlay). Afterwards every sdkconfig of the default idf dir must lack CONFIG_NVS_ENCRYPTION=y.
[doc('build idf_c3_nvs_store with the HMAC NVS encryption overlay and key block <key_id> in a scratch dir, check its sdkconfig; never flashed')]
[group('build')]
check-idf-nvs-enc-overlay key_id:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{ key_id }}" in [0-5]) ;; *) echo "check-idf-nvs-enc-overlay: key_id must be an eFuse key block 0 to 5" >&2; exit 2 ;; esac
    root="{{ justfile_directory() }}"
    dir="{{ idf_dir }}-nvs-enc-overlay"
    case "$dir" in /*) ;; *) dir="$root/$dir" ;; esac
    rm -rf "$dir"
    mkdir -p "$dir"
    trap 'rm -rf "$dir"' EXIT
    printf 'CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID=%s\n' "{{ key_id }}" > "$dir/sdkconfig.nvs-enc-key-id.defaults"
    ESP_IDF_SDKCONFIG_DEFAULTS="$root/sdkconfig.defaults;$root/sdkconfig.nvs-enc-hmac.defaults;$dir/sdkconfig.nvs-enc-key-id.defaults" MCU=esp32c3 \
        cargo build --release --target riscv32imc-esp-espidf --target-dir "$dir" -p rustyfarian-esp-idf-network \
        --features ota,provisioning,nvs-encryption --example idf_c3_nvs_store
    cfg=$(ls "$dir"/riscv32imc-esp-espidf/release/build/esp-idf-sys-*/out/sdkconfig | head -1)
    for want in 'CONFIG_NVS_ENCRYPTION=y' 'CONFIG_NVS_SEC_KEY_PROTECT_USING_HMAC=y' 'CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID={{ key_id }}'; do
        grep -qx "$want" "$cfg" || { echo "check-idf-nvs-enc-overlay: $want missing in $cfg" >&2; exit 1; }
        echo "ok   $want"
    done
    for other in {{ idf_dir }}/*/*/build/esp-idf-sys-*/out/sdkconfig; do
        [ -e "$other" ] || continue
        if grep -qx 'CONFIG_NVS_ENCRYPTION=y' "$other"; then
            echo "check-idf-nvs-enc-overlay: $other enables NVS encryption; run just clean-idf-sys before any flash" >&2
            exit 1
        fi
    done
    echo "ok   no esp-idf-sys of {{ idf_dir }} enables NVS encryption"

# check all ESP-IDF domains (per-domain isolation gaps that --all-features masks)
[group('build')]
check-idf: check-wifi check-mqtt check-lora check-espnow check-ota-idf check-ota-ddi-idf check-provisioning check-nvs-idf check-idf-all

# check the consolidated HAL network crate stub (no-default-features, host)
[group('build')]
check-hal-stub:
    cargo check -p rustyfarian-esp-hal-network --no-default-features --target-dir {{ hal_dir }}

alias check-ota-hal := check-hal-stub
alias check-provisioning-hal := check-hal-stub

# check the esp-hal provisioning crate cross-compiles cleanly to both bare-metal targets
[group('build')]
check-provisioning-hal-embassy:
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features provisioning,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features provisioning,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}

# check the esp-hal NVS partition (nvs, with provisioning and ota) on ESP32-C3, C6, S3 and the classic ESP32, with nvs-encryption where supported
[group('build')]
check-nvs-hal:
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features nvs,esp32c3,unstable,rt --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features nvs,flash-size-fallback,esp32c3,unstable,rt --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target xtensa-esp32-none-elf -p rustyfarian-esp-hal-network --no-default-features --features nvs,flash-size-fallback,esp32,unstable,rt --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,esp32s3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32s3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target xtensa-esp32-none-elf -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,esp32,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target xtensa-esp32-none-elf -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32,unstable,rt,embassy --target-dir {{ hal_dir }}

# lint the esp-hal NVS partition and the hal_*_nvs_store examples on ESP32-C3 (no atomic read-modify-write), C6, S3 and the classic ESP32, with nvs-encryption where supported
[group('build')]
clippy-nvs-hal:
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features nvs,esp32c3,unstable,rt -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features nvs,flash-size-fallback,esp32c3,unstable,rt -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32s3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target xtensa-esp32-none-elf -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,esp32c3,unstable,rt,embassy --example hal_c3_nvs_store --example hal_c3_provision_mqtt -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption-bench-key,esp32c3,unstable,rt,embassy --example hal_c3_nvs_store_enc -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption-bench-key,esp32c6,unstable,rt,embassy --example hal_c6_nvs_store --example hal_c6_nvs_store_enc --example hal_c6_provision_mqtt -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption-bench-key,esp32s3,unstable,rt,embassy --example hal_esp32s3_nvs_store --example hal_esp32s3_nvs_store_enc -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target xtensa-esp32-none-elf -p rustyfarian-esp-hal-network --no-default-features --features ota,provisioning,nvs-encryption,esp32,unstable,rt,embassy --example hal_esp32_nvs_store --example hal_esp32_nvs_store_enc -- -D warnings

# check the esp-hal ota crate with chip + embassy features (ESP32-C6 + ESP32-C3)
[group('build')]
check-ota-hal-embassy:
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}

# check the esp-hal DDI client (ota-ddi, ota-ddi-insecure-http; with wifi+mqtt also on ESP32-S3) and the hal_c3_ddi / hal_c6_ddi and hal_*_tls_acceptance examples on ESP32-C6, ESP32-C3 and ESP32-S3
[group('build')]
check-ota-ddi-hal:
    #!/usr/bin/env bash
    set -euo pipefail
    CLANG_PATH="$(scripts/esp-clang.sh path)"
    export CLANG_PATH
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota-ddi,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota-ddi,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota-ddi-insecure-http,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota-ddi-insecure-http,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32s3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32c3,unstable,rt,embassy --example hal_c3_ddi --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32c6,unstable,rt,embassy --example hal_c6_ddi --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi,esp32c3,unstable,rt,embassy --example hal_c3_tls_acceptance --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi,esp32c6,unstable,rt,embassy --example hal_c6_tls_acceptance --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi,esp32s3,unstable,rt,embassy --example hal_esp32s3_tls_acceptance --target-dir {{ hal_dir }}

# lint the esp-hal DDI client on ESP32-C6, ESP32-C3 (no atomic read-modify-write) and ESP32-S3 (Xtensa)
[group('build')]
clippy-ota-ddi-hal:
    #!/usr/bin/env bash
    set -euo pipefail
    CLANG_PATH="$(scripts/esp-clang.sh path)"
    export CLANG_PATH
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota-ddi,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota-ddi,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota-ddi-insecure-http,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota-ddi,esp32s3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32s3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32c3,unstable,rt,embassy --example hal_c3_ddi -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi-insecure-http,esp32c6,unstable,rt,embassy --example hal_c6_ddi -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi,esp32c3,unstable,rt,embassy --example hal_c3_tls_acceptance -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi,esp32c6,unstable,rt,embassy --example hal_c6_tls_acceptance -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,ota-ddi,esp32s3,unstable,rt,embassy --example hal_esp32s3_tls_acceptance -- -D warnings

# run the bare-metal network crate's host tests (HTTP parser, provisioning substrate, OTA, provisioning)
[group('test & lint')]
test-hal:
    cargo test --target {{ host_target }} -p rustyfarian-esp-hal-network --no-default-features

alias test-dhcp := test-hal
alias test-http := test-hal
alias test-dns := test-hal
alias test-ota-hal := test-hal
alias test-provisioning-hal := test-hal
alias test-lora-hal := test-hal

# check the esp-hal lora domain cross-compiles for ESP32-C6 (bare-metal)
[group('build')]
check-lora-hal:
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features lora,esp32c6,rt --target-dir {{ hal_dir }}

alias check-wifi-hal := check-hal-stub

# check the esp-hal wifi crate with the opt-in `embassy` feature (ESP32-C6 + ESP32-C3)
[group('build')]
check-wifi-hal-embassy:
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,esp32c6,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,esp32c3,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target xtensa-esp32-none-elf -p rustyfarian-esp-hal-network --no-default-features --features wifi,esp32,rt,embassy --target-dir {{ hal_dir }}

# check all HAL domains of the consolidated network crate
[group('build')]
check-mqtt-hal-embassy:
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}

# check the esp-hal mqtts:// build (mqtt-tls) and the hal_*_mqtts_acceptance, hal_*_sntp, hal_*_ddi_tls and hal_*_ddi_tls_measure images on ESP32-C3 (no atomic read-modify-write), ESP32-C6 and ESP32-S3 (Xtensa); it builds Mbed TLS, so the recipe exports CLANG_PATH
[group('build')]
check-mqtt-tls-hal:
    #!/usr/bin/env bash
    set -euo pipefail
    CLANG_PATH="$(scripts/esp-clang.sh path)"
    export CLANG_PATH
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt-tls,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt-tls,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt-tls,esp32s3,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32c3,unstable,rt,embassy --example hal_c3_mqtts_acceptance --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32c6,unstable,rt,embassy --example hal_c6_mqtts_acceptance --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32s3,unstable,rt,embassy --example hal_esp32s3_mqtts_acceptance --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32c3,unstable,rt,embassy --example hal_c3_sntp --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32c6,unstable,rt,embassy --example hal_c6_sntp --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32s3,unstable,rt,embassy --example hal_esp32s3_sntp --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,esp32c3,unstable,rt,embassy --example hal_c3_ddi_tls --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,esp32c6,unstable,rt,embassy --example hal_c6_ddi_tls --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,esp32s3,unstable,rt,embassy --example hal_esp32s3_ddi_tls --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,bench-heap-stats,esp32c3,unstable,rt,embassy --example hal_c3_ddi_tls_measure --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,bench-heap-stats,esp32c6,unstable,rt,embassy --example hal_c6_ddi_tls_measure --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,bench-heap-stats,esp32s3,unstable,rt,embassy --example hal_esp32s3_ddi_tls_measure --target-dir {{ hal_dir }}

# lint the esp-hal mqtts:// build (mqtt-tls) on ESP32-C3, ESP32-C6 and ESP32-S3, plus mqtt-tls next to ota-ddi on ESP32-C3 and the DDI examples built with mqtt-tls (hal_c3_ddi, hal_c6_ddi, hal_esp32s3_tls_acceptance) and the hal_*_mqtts_acceptance, hal_*_sntp, hal_*_ddi_tls and hal_*_ddi_tls_measure images; exports CLANG_PATH for Mbed TLS
[group('build')]
clippy-mqtt-tls-hal:
    #!/usr/bin/env bash
    set -euo pipefail
    CLANG_PATH="$(scripts/esp-clang.sh path)"
    export CLANG_PATH
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt-tls,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt-tls,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt-tls,esp32s3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt-tls,ota-ddi,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,mqtt-tls,ota-ddi-insecure-http,esp32c3,unstable,rt,embassy --example hal_c3_ddi -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,mqtt-tls,ota-ddi-insecure-http,esp32c6,unstable,rt,embassy --example hal_c6_ddi -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt,mqtt-tls,ota-ddi,esp32s3,unstable,rt,embassy --example hal_esp32s3_tls_acceptance -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32c3,unstable,rt,embassy --example hal_c3_mqtts_acceptance -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32c6,unstable,rt,embassy --example hal_c6_mqtts_acceptance -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32s3,unstable,rt,embassy --example hal_esp32s3_mqtts_acceptance -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32c3,unstable,rt,embassy --example hal_c3_sntp -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32c6,unstable,rt,embassy --example hal_c6_sntp -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,esp32s3,unstable,rt,embassy --example hal_esp32s3_sntp -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,esp32c3,unstable,rt,embassy --example hal_c3_ddi_tls -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,esp32c6,unstable,rt,embassy --example hal_c6_ddi_tls -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,esp32s3,unstable,rt,embassy --example hal_esp32s3_ddi_tls -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,bench-heap-stats,esp32c3,unstable,rt,embassy --example hal_c3_ddi_tls_measure -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,bench-heap-stats,esp32c6,unstable,rt,embassy --example hal_c6_ddi_tls_measure -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,mqtt-tls,ota-ddi,bench-heap-stats,esp32s3,unstable,rt,embassy --example hal_esp32s3_ddi_tls_measure -- -D warnings

# guard: a plain mqtt build on ESP32-C3 must not pull mbedtls-rs (plain mqtt:// needs no esp-clang)
[group('build')]
check-mqtt-no-tls-hal:
    #!/usr/bin/env bash
    set -euo pipefail
    tree="$(cargo tree --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt,esp32c3,unstable,rt,embassy -e features)"
    if ! grep -q 'minimq v' <<< "$tree"; then
        echo "check-mqtt-no-tls-hal: minimq missing from the plain mqtt tree; the tree query is wrong" >&2
        exit 1
    fi
    if grep -q 'mbedtls-rs' <<< "$tree"; then
        echo "check-mqtt-no-tls-hal: the plain mqtt build pulls mbedtls-rs:" >&2
        grep 'mbedtls-rs' <<< "$tree" | sort -u >&2
        exit 1
    fi
    echo "check-mqtt-no-tls-hal: plain mqtt pulls no mbedtls-rs"

# check the esp-hal ESP-NOW driver cross-compiles for ESP32-C6 and ESP32-C3 (ADR 020)
[group('build')]
check-espnow-hal:
    cargo check -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features espnow,esp32c6,unstable,rt,embassy --target-dir {{ hal_dir }}
    cargo check -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features espnow,esp32c3,unstable,rt,embassy --target-dir {{ hal_dir }}

[group('build')]
check-hal: check-wifi-hal-embassy check-lora-hal check-ota-hal-embassy check-ota-ddi-hal check-provisioning-hal-embassy check-mqtt-hal-embassy check-mqtt-no-tls-hal check-mqtt-tls-hal check-espnow-hal check-nvs-hal

# check juggler compiles without the `std` feature (ADR 014 §2 no_std surface)
[group('build')]
check-network-pure-no-std:
    cargo check -p juggler --no-default-features
    cargo check -p juggler --no-default-features --features tls
    cargo check -p juggler --no-default-features --features nvs
    cargo check -p juggler --no-default-features --features nvs-encryption
    cargo check -p juggler --no-default-features --features provisioning-kv

# Lints all six domains (wifi, mqtt, espnow, lora, ota, provisioning) on both RISC-V targets, plus the Xtensa targets that support them.
# `-Zbuild-std=core,alloc` overrides the workspace [unstable] build-std default.
[doc('run clippy on the esp-hal network crate (bare-metal targets: ESP32-C6, ESP32-C3, ESP32-S3, ESP32)')]
[group('build')]
clippy-hal: clippy-ota-ddi-hal clippy-mqtt-tls-hal clippy-nvs-hal
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features lora,esp32c6,rt -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features lora,esp32c3,rt -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features provisioning,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features provisioning,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features wifi,esp32s3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features ota,esp32s3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features provisioning,esp32s3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features espnow,esp32c6,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features espnow,esp32c3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c6_target }} -p rustyfarian-esp-hal-network --no-default-features --features espnow,esp32c6,unstable,rt,embassy --example hal_c6_espnow_sta_coordinator -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_c3_target }} -p rustyfarian-esp-hal-network --no-default-features --features espnow,esp32c3,unstable,rt,embassy --example hal_c3_espnow_peer -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features mqtt,esp32s3,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target {{ hal_s3_target }} -p rustyfarian-esp-hal-network --no-default-features --features provisioning,esp32s3,unstable,rt,embassy --example hal_esp32s3_provision_mqtt -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target xtensa-esp32-none-elf -p rustyfarian-esp-hal-network --no-default-features --features wifi,esp32,unstable,rt,embassy -- -D warnings
    cargo clippy -Zbuild-std=core,alloc --target xtensa-esp32-none-elf -p rustyfarian-esp-hal-network --no-default-features --features mqtt,esp32,unstable,rt,embassy -- -D warnings

# ── test & lint ───────────────────────────────────────────────────────────

# run clippy on the entire workspace
[group('test & lint')]
clippy:
    cargo clippy --all-targets --workspace -- -D warnings

# format all code
[group('test & lint')]
fmt:
    cargo fmt

# check formatting without modifying files
[group('test & lint')]
fmt-check:
    cargo fmt -- --check

# build rustdoc for all crates
[group('test & lint')]
doc:
    cargo doc --workspace --no-deps

# build juggler rustdoc on the host with rustdoc warnings as errors (all features, like docs.rs, so every intra-doc link resolves)
[group('test & lint')]
doc-juggler:
    RUSTDOCFLAGS="-D warnings" cargo doc --target {{ host_target }} -p juggler --all-features --no-deps

# build and open docs in browser
[group('test & lint')]
doc-open:
    cargo doc --workspace --no-deps --open

# validate Mermaid diagrams in markdown via mermaid-cli (requires Node.js/npx)
[group('test & lint')]
lint-docs:
    scripts/lint-docs.sh

# check dependency licenses, advisories, and bans
[group('test & lint')]
deny:
    cargo deny check

# audit dependencies for known security advisories (RUSTSEC)
[group('test & lint')]
audit:
    cargo audit

# check requirements and pins against the declared wave (needs a rustyfarian-ci checkout in RUSTYFARIAN_CI)
[group('test & lint')]
wave *args:
    RUSTYFARIAN_CI="${RUSTYFARIAN_CI:?set RUSTYFARIAN_CI to a rustyfarian-ci checkout}" rustyfarian-cli wave check {{ args }}

# The known exception (build-only `embuild`) is suppressed via
# `[package.metadata.cargo-machete] ignored` in Cargo.toml with justification comments.
[doc('find unused declared dependencies across the workspace')]
[group('test & lint')]
machete:
    cargo machete --with-metadata

# update dependencies (pass package flags to update specific crates, e.g. just update -p pennant)
[group('test & lint')]
update *args:
    cargo update {{ args }}

# run platform-independent backoff unit tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-backoff:
    cargo test --target {{ host_target }} -p juggler backoff

# run platform-independent MQTT unit tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-mqtt:
    cargo test --target {{ host_target }} -p juggler --features std mqtt
    cargo test --target {{ host_target }} -p juggler --features std wait_list

# run subscriber-thread and connect-thread deadlock regression tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-subscriber-thread:
    cargo test --target {{ host_target }} -p juggler --features std -- subscriber_thread connect_thread

# run platform-independent Wi-Fi unit tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-wifi:
    cargo test --target {{ host_target }} -p juggler --features mock
    cargo test --target {{ host_target }} -p juggler --features wifi,std wifi::
    cargo test --target {{ host_target }} -p juggler --features wifi,std one_app_both_tiers

# run platform-independent LoRa unit tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-lora:
    cargo test --target {{ host_target }} -p juggler --features lora,mock

# run platform-independent ESP-NOW unit tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-espnow: test-wifi
    cargo test --target {{ host_target }} -p juggler --features espnow,mock,std espnow::

# run platform-independent OTA unit tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-ota:
    cargo test --target {{ host_target }} -p juggler --features ota
    cargo test --target {{ host_target }} -p juggler --features ota-ddi

# run platform-independent provisioning unit tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-provisioning:
    cargo test --target {{ host_target }} -p juggler --features provisioning,provisioning-kv,std
    cargo test --target {{ host_target }} -p juggler --features provisioning,provisioning-kv,std,lora
    cargo test --target {{ host_target }} -p juggler --no-default-features --features provisioning-kv

# run the NVS probe, old-log sweep and NVS encryption unit tests: plaintext only, with the encryption, and the bench-key parser (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test-nvs:
    cargo test --target {{ host_target }} -p juggler --no-default-features --features nvs nvs::
    cargo test --target {{ host_target }} -p juggler --no-default-features --features nvs-encryption nvs::
    cargo test --target {{ host_target }} -p juggler --no-default-features --features nvs-encryption-bench-key -- nvs::keys:: nvs::tests::guard::
    cargo test --target {{ host_target }} -p juggler --no-default-features --features nvs-encryption,mock --test public_paths

# known-answer check of the NVS encryption against the ESP-IDF v6.1 generator and nvs_tool.py (needs the ESP-IDF v6.1 Python environment, IDF_PYTHON)
[group('test & lint')]
nvs-kat:
    scripts/nvs-kat.sh

# run all platform-independent unit tests (host toolchain, no ESP-IDF needed)
[group('test & lint')]
test: test-backoff test-mqtt test-subscriber-thread test-wifi test-lora test-espnow test-ota test-provisioning test-nvs test-hal

# ── examples ──────────────────────────────────────────────────────────────

# list all available hardware examples
[group('examples')]
examples:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "Available examples (use with: just run <example>):"
    echo ""
    for f in crates/*/examples/*.rs; do
        name=$(basename "$f" .rs)
        crate=$(echo "$f" | cut -d/ -f2)
        printf "  %-40s  (%s)\n" "$name" "$crate"
    done

# build a named example (chip and crate auto-detected from example name)
[group('examples')]
build-example example:
    scripts/build-example.sh "{{ example }}" "{{ hal_dir }}" "{{ idf_dir }}"

# build every example of both tier crates (discovered from examples/*.rs, common/ skipped) via build-example;
# optional filter = example name prefix (e.g. `hal_`, `idf_c3`); stops at the first failure unless KEEP_GOING=1
[doc('build every example of both tier crates via build-example (optional filter = example name prefix)')]
[group('examples')]
build-all-examples filter="":
    #!/usr/bin/env bash
    names=()
    for f in crates/rustyfarian-esp-idf-network/examples/*.rs crates/rustyfarian-esp-hal-network/examples/*.rs; do
        [ -e "$f" ] || continue
        name=$(basename "$f" .rs)
        case "$name" in
            {{ filter }}*) names+=("$name") ;;
        esac
    done
    total=${#names[@]}
    if [ "$total" -eq 0 ]; then
        echo "build-all-examples: no example matches prefix '{{ filter }}'" >&2
        exit 1
    fi
    passed=()
    failed=()
    i=0
    for name in "${names[@]}"; do
        i=$((i + 1))
        echo "==> [$i/$total] $name"
        if just build-example "$name"; then
            passed+=("$name")
        else
            failed+=("$name")
            [ -n "${KEEP_GOING:-}" ] || break
        fi
    done
    echo
    echo "build-all-examples: ${#passed[@]} built, ${#failed[@]} failed, $((total - ${#passed[@]} - ${#failed[@]})) not attempted (of $total)"
    for name in "${failed[@]}"; do
        echo "  FAILED: $name"
    done
    [ ${#failed[@]} -eq 0 ]

# build one Xtensa ESP-IDF wifi+mqtt example per chip (esp32, esp32s3); `just verify-idf` compiles only RISC-V, and the Xtensa
# LLVM backend once failed here with "Cannot scavenge register without an emergency spill slot"
[doc('build one Xtensa ESP-IDF wifi+mqtt example per chip (esp32, esp32s3)')]
[group('examples')]
build-xtensa-idf-mqtt:
    just build-example idf_esp32_mqtt
    just build-example idf_esp32s3_mqtt_lwt

# ensure the IDF-built bootloader of the pinned ESP-IDF is cached for the chip (variant: generic | ota)
[group('examples')]
ensure-bootloader chip variant="generic":
    scripts/ensure-bootloader.sh {{ if variant == "ota" { "--ota" } else { "" } }} "{{ chip }}" "{{ idf_dir }}"

# build and flash a named example (chip and crate auto-detected from example name)
[group('examples')]
flash example:
    scripts/flash.sh "{{ example }}" "{{ hal_dir }}" "{{ idf_dir }}"

# build a named example and save its merged whole-flash image to <image>: the IDF-built bootloader at 0x0, the partition
# table and the app, with the same chip, bootloader and partition table as `just flash`, padded to the flash size (blanks
# NVS and otadata). It is the bench `image` command: `rustyfarian-bench submit` uploads the file and the remote bench
# writes it with `espflash write-bin 0x0`. An image can hold Wi-Fi credentials (build-time `option_env!`), and the
# bench keeps uploaded images in its outbox until cleared by hand
[doc('build a named example and save its merged whole-flash image (bootloader at 0x0) to a file')]
[group('examples')]
save-image example image:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p "$(dirname "{{ image }}")"
    # exit 1 = inside the repo and not ignored; 0 = ignored, 128 = outside the repo
    rc=0
    git check-ignore -q "{{ image }}" 2>/dev/null || rc=$?
    if [ "$rc" -eq 1 ]; then
        printf 'save-image: %s would be tracked by git and may hold Wi-Fi credentials; save it under tmp/ or outside the repo\n' "{{ image }}" >&2
        exit 1
    fi
    FLASH_SAVE_IMAGE="{{ image }}" scripts/flash.sh "{{ example }}" "{{ hal_dir }}" "{{ idf_dir }}"

# `flash`, `save-image` and so `pi-submit` run this after every ESP-IDF build: an image with CONFIG_NVS_ENCRYPTION or the HMAC
# key protection can burn an eFuse key on a blank board (ADR 029); NVS_KEY_BURNT_BOARD=<chip> allows it for a key-burnt board only
[doc('fail when the built ESP-IDF sdkconfig of <example> enables NVS encryption, unless NVS_KEY_BURNT_BOARD names its chip')]
[group('examples')]
check-nvs-enc-image example:
    scripts/check-nvs-enc-image.sh "{{ example }}" "{{ idf_dir }}"

# build, flash, and open the serial monitor (run without args to list examples)
[group('examples')]
run *example:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -z "{{ example }}" ]; then
        just examples
    else
        just flash "{{ example }}"
        scripts/espflash.sh monitor --non-interactive
    fi

# erase flash (NVS + app), rebuild from clean, flash, and monitor
[group('examples')]
fresh-run example:
    just clean
    just erase-flash
    just run {{ example }}

# erase entire flash (NVS, app, bootloader) — fixes stale WiFi credentials and corrupt state
[confirm("Erase the ENTIRE flash (NVS, app, bootloader) on the connected device? [y/N]")]
[group('examples')]
erase-flash:
    scripts/espflash.sh erase-flash

# open the serial monitor for an already-flashed device
[group('examples')]
monitor:
    scripts/espflash.sh monitor --non-interactive

# show the USB serial port espflash would pick and identify the attached chip
[group('examples')]
ports:
    #!/usr/bin/env bash
    set -euo pipefail
    port="$(scripts/detect-port.sh)"
    if [ -n "$port" ]; then
        printf 'Port: %s\n' "$port"
        scripts/espflash.sh board-info
    fi

# guided hardware check: `just bench c3 mqtt-lwt`, `just bench hal_esp32s3_mqtt_lwt`, `just bench c3` (see bench/README.md)
[group('examples')]
bench target *args:
    {{ bench }} --repo . run "{{ target }}" {{ args }}

# submit a bench check to the remote bench, e.g. `just pi-submit c3 hal_c3_connect_async --wait`: rustyfarian-bench
# `submit` builds the example, saves its image with `just save-image` and uploads it; the bench URL, token and optional
# CA come from the secrets file (RUSTYFARIAN_BENCH_URL, RUSTYFARIAN_BENCH_TOKEN, RUSTYFARIAN_BENCH_CA_B64), see
# scripts/bench-remote-env.sh
[doc('submit a bench check to the remote bench (URL, token and CA from the secrets file)')]
[group('examples')]
[positional-arguments]
pi-submit board example *args:
    scripts/bench-remote-env.sh "{{ secrets_env }}" {{ bench }} --repo . submit "$@"

# generate the two throwaway bench keys of one `nvs-store-enc` check into <dir> from real entropy: k1.hex for the check, k2.hex for
# its refusal job (128 hex digits each, passed to the builds as NVS_BENCH_KEY, see bench/c3/nvs-store-enc.toml); prints short hashes only
[doc('generate the two throwaway NVS bench keys of one nvs-store-enc check (prints short hashes only)')]
[group('examples')]
nvs-bench-keys dir="tmp/nvs-bench-keys":
    #!/usr/bin/env bash
    set -euo pipefail
    umask 077
    mkdir -p "{{ dir }}"
    for k in k1 k2; do
        openssl rand -hex 64 | tr -d '\n' > "{{ dir }}/$k.hex"
        printf '%s  %s/%s.hex  sha256 %s\n' "$k" "{{ dir }}" "$k" "$(shasum -a 256 "{{ dir }}/$k.hex" | cut -c1-8)"
    done

# list the bench scenarios
[group('examples')]
bench-list:
    {{ bench }} --repo . list

# probe the connected boards (chip and MAC per port)
[group('examples')]
bench-detect:
    {{ bench }} detect

# watch an MQTT example's topics with timestamps and the retain flag (`retain=1` is a replay at subscribe, `retain=0` a live message; MQTT_* from the dotenv file); target: hal (default), idf, all, a prefix such as a client id, or a filter with + or #; seconds > 0 stops after that long, e.g. `just mqtt-watch idf 30`
[group('examples')]
mqtt-watch target="" seconds="0":
    #!/usr/bin/env bash
    set -euo pipefail
    prefix="$(scripts/mqtt-topic.sh "{{ target }}")"
    case "$prefix" in *[+#]*) filter="$prefix" ;; *) filter="$prefix/#" ;; esac
    stop=()
    [ "{{ seconds }}" != "0" ] && stop=(-W "{{ seconds }}")
    rc=0
    mosquitto_sub -h "${MQTT_HOST}" -p "${MQTT_PORT:-1883}" ${MQTT_USER:+-u "$MQTT_USER"} ${MQTT_PASS:+-P "$MQTT_PASS"} -t "$filter" -F '%I %t retain=%r %p' ${stop[@]+"${stop[@]}"} || rc=$?
    # -W ends with code 27 when the time is up; that is the expected end of a timed watch.
    [ "$rc" -eq 0 ] || [ "$rc" -eq 27 ] || exit "$rc"

# publish one message to <prefix>/<topic> on the dotenv broker; target as for mqtt-watch, e.g. `just mqtt-pub cmd hello` or `just mqtt-pub cmd ping idf`
[group('examples')]
mqtt-pub topic message target="":
    mosquitto_pub -h "${MQTT_HOST}" -p "${MQTT_PORT:-1883}" ${MQTT_USER:+-u "$MQTT_USER"} ${MQTT_PASS:+-P "$MQTT_PASS"} -t "$(scripts/mqtt-topic.sh "{{ target }}")/{{ topic }}" -m "{{ message }}"

# publish <count> numbered messages (msg-1 … msg-N) to <prefix>/<topic> back to back, a message-load test; target as for mqtt-watch, e.g. `just mqtt-burst cmd 50`
[group('examples')]
mqtt-burst topic count target="":
    seq 1 {{ count }} | sed 's/^/msg-/' | mosquitto_pub -h "${MQTT_HOST}" -p "${MQTT_PORT:-1883}" ${MQTT_USER:+-u "$MQTT_USER"} ${MQTT_PASS:+-P "$MQTT_PASS"} -t "$(scripts/mqtt-topic.sh "{{ target }}")/{{ topic }}" -l

# print the retained <prefix>/status value once (expects `online` while the device is up); target as for mqtt-watch, e.g. `just mqtt-status idf`
[group('examples')]
mqtt-status target="":
    mosquitto_sub -h "${MQTT_HOST}" -p "${MQTT_PORT:-1883}" ${MQTT_USER:+-u "$MQTT_USER"} ${MQTT_PASS:+-P "$MQTT_PASS"} -t "$(scripts/mqtt-topic.sh "{{ target }}")/status" -C 1 -W 5

# block, unblock or check a bench board on the router, e.g. `just router block {mac}` from a bench step; acts only on ROUTER_BENCH_MACS (ROUTER_* from the SOPS secrets, see scripts/router.sh)
[group('examples')]
router action mac:
    @scripts/router.sh "{{ action }}" "{{ mac }}" "{{ secrets_env }}"

# submit the provisioning form with x_* extras to a running SoftAP portal (WIFI_*, MQTT_*, OTA_URL, DEVICE_NAME from the dotenv file); positional args, e.g. `just portal-save 192.168.4.1 8 13 64`; extras 9, key_len 14 or value_len 65 exceed the caps and return 400; key_len must be at least 5
[group('examples')]
portal-save host="192.168.4.1" extras="2" key_len="6" value_len="8":
    scripts/portal-save.sh "{{ host }}" "{{ extras }}" "{{ key_len }}" "{{ value_len }}"

# ── maintenance ───────────────────────────────────────────────────────────

# clean build artifacts (target/ide, hal and idf target dirs) and scratch output in tmp/
[group('maintenance')]
clean:
    cargo clean --target-dir target/ide
    cargo clean --target-dir {{ hal_dir }}
    cargo clean --target-dir {{ idf_dir }}
    find tmp -mindepth 1 -maxdepth 1 ! -name .gitkeep -exec rm -rf {} +

# remove every esp-idf-sys build (all triples and profiles in target/, target/ide and the idf dir); run once after changing ESP_IDF_VERSION, whose stale bootloader CMake cache otherwise fails with "does not match the source"
[group('maintenance')]
clean-idf-sys:
    rm -rf target/*/*/build/esp-idf-sys-* target/*/*/*/build/esp-idf-sys-* {{ idf_dir }}/*/*/build/esp-idf-sys-*

# clean only the ESP-IDF crate's build artifacts (needed after sdkconfig changes or chip switch)
[group('maintenance')]
clean-idf:
    cargo clean -p rustyfarian-esp-idf-network --target-dir {{ idf_dir }}
    rm -rf {{ idf_dir }}/riscv32imac-esp-espidf/release/build/esp-idf-sys-*/
    rm -rf {{ idf_dir }}/riscv32imc-esp-espidf/release/build/esp-idf-sys-*/

# clean only the bare-metal (esp-hal) target dir — frees the shared RAM disk without forcing an ESP-IDF rebuild
[group('maintenance')]
clean-hal:
    cargo clean --target-dir {{ hal_dir }}

# check that provisioning and bare-metal DDI logs (library and examples) never interpolate credential field names
[group('maintenance')]
check-no-credential-logging:
    scripts/check-no-credential-logging.sh

# check that no publish configuration (default features, published feature graph, docs.rs metadata, real `cargo publish` lines) enables the bench-only NVS key feature; verification builds with --all-features are not counted
[group('maintenance')]
check-no-bench-key:
    scripts/check-no-bench-key.sh

# check that library boundaries are respected (no restarts in OTA store, no reboots in provisioning)
[group('maintenance')]
check-library-never-reboots:
    scripts/check-library-never-reboots.sh

# local critical-path map (git-ignored var/critical-path/critical-path.json): just critical-path check | compute | render [--max-nodes N]; needs AGENTS_TOOLBOX
[group('maintenance')]
critical-path action="render" *args:
    @test -n "{{ toolbox_dir }}" || { echo "error: set AGENTS_TOOLBOX to an agents-toolbox checkout" >&2; exit 1; }
    python3 -I "{{ toolbox_dir }}/skills/critical-path/critical_path.py" {{ action }} var/critical-path/critical-path.json {{ args }}

# ── ota ───────────────────────────────────────────────────────────────────

# build a DDI example (idf_*, or hal_{c3,c6,esp32s3}_*: the S3 has the *_ddi_tls and *_tls_acceptance images) with FIRMWARE_VERSION=version and write the fleet's release bundle (<name>.bin, .bin.sha256, .bin.version, .bin.chip) to tmp/ddi-bundle/
[group('ota')]
ddi-bundle example version:
    scripts/ddi-bundle.sh "{{ example }}" "{{ version }}" "{{ hal_dir }}" "{{ idf_dir }}"

# The ddi-* recipes below are the operator side of the DDI lab (scripts/ddi-lab.sh): the hawkBit Management API
# subset the fleet DDI profile 0.4.0 §7 names as its reference binding. DDI_MGMT_URL, DDI_MGMT_USER, DDI_MGMT_PASS
# and DDI_CONTROLLER_ID come from the dotenv file or the shell; the credentials have no default and are never printed.

# enable target-token auth and the 30 s polling interval on the lab server (tenant keys; a server without them answers 400 and is left as is)
[group('ota')]
ddi-tenant-init:
    scripts/ddi-lab.sh tenant-init

# create the device's target (DDI_CONTROLLER_ID) on the lab server with the token in DDI_TOKEN, or set that token on the existing target
[group('ota')]
ddi-ensure-target:
    scripts/ddi-lab.sh ensure-target

# delete and recreate the device's target with DDI_TOKEN, so the lab server forgets the installed set of the last bench run (a fleet-owned target: use ddi-quiesce and new versions instead)
[group('ota')]
ddi-target-reset:
    scripts/ddi-lab.sh target-reset

# upload a bundle from tmp/ddi-bundle/ as a software module with its artifact and target-visible chip metadata, then create its distribution set, e.g. `just ddi-publish idf_c3_ddi 1.1.0 [--tampered] [--downgrade-allowed]`
[group('ota')]
[positional-arguments]
ddi-publish example version *flags:
    scripts/ddi-lab.sh publish "$@"

# the upload half of ddi-publish (module, artifact, chip metadata); prints module=<id>
[group('ota')]
[positional-arguments]
ddi-upload example version *flags:
    scripts/ddi-lab.sh upload "$@"

# the set half of ddi-publish (a distribution set from the uploaded module); prints set=<id>
[group('ota')]
[positional-arguments]
ddi-set example version *flags:
    scripts/ddi-lab.sh set "$@"

# assign a published set to the device's target, forced; prints action=<id>; `--nudge` publishes the MQTT poll-now nudge, e.g. `just ddi-assign idf_c3_ddi 1.1.0 --nudge`
[group('ota')]
[positional-arguments]
ddi-assign example version *flags:
    scripts/ddi-lab.sh assign "$@"

# cancel an action of the device's target (default: the newest open one); `--force` also force-quits it, `--nudge` wakes the device, e.g. `just ddi-cancel --nudge`
[group('ota')]
[positional-arguments]
ddi-cancel *args:
    scripts/ddi-lab.sh cancel "$@"

# cancel and force-quit every open action of the device's target
[group('ota')]
ddi-quiesce:
    scripts/ddi-lab.sh quiesce

# one line with an action's state and last reported code, `action=<id> type=<type> status=<status> code=<n|none> detail=<text|none>` (default: the newest action)
[group('ota')]
[positional-arguments]
ddi-action *action:
    scripts/ddi-lab.sh action "$@"

# print that line whenever it changes, polled every 2 s, until killed: the probe of the bench DDI checks
[group('ota')]
[positional-arguments]
ddi-watch *action:
    scripts/ddi-lab.sh watch "$@"

# publish the MQTT poll-now nudge on rustyfarian/ota/<DDI_CONTROLLER_ID>/nudge (MQTT_* from the dotenv file)
[group('ota')]
ddi-nudge:
    scripts/ddi-lab.sh nudge

# run the lab proxy the device's DDI_BASE_URL points at (http://<this machine>:DDI_LAB_PROXY_PORT/DEFAULT, default port 8090): forwards to DDI_LAB_UPSTREAM (default DDI_MGMT_URL), throttles artifacts to DDI_LAB_PROXY_RATE B/s (default 20480) and corrupts `-tampered` ones; with DDI_LAB_PROXY_CERT and DDI_LAB_PROXY_KEY (PEM files) it listens with TLS 1.2 or newer instead and the base URL is https://
[group('ota')]
ddi-proxy:
    scripts/ddi-lab.sh proxy

# run the lab proxy over TLS with a leaf of `just ddi-lab-ca` (DDI_LAB_CA_DIR, default tmp/ddi-lab-ca), e.g. `just ddi-proxy-tls valid-dns` or `just ddi-proxy-tls expired`; port, upstream and rate as for ddi-proxy
[group('ota')]
ddi-proxy-tls leaf="valid-dns":
    scripts/ddi-lab.sh proxy-tls "{{ leaf }}"

# write a throwaway lab CA (ECDSA P-256, SHA-256) and the accepted and refused server leaves of the TLS acceptance run for the name and address the device reaches the proxy under, into tmp/ddi-lab-ca/; prints which file is which and the path of the CA PEM the firmware compiles in; `--force` replaces an existing set
[group('ota')]
[positional-arguments]
ddi-lab-ca dns_name ipv4 *flags:
    scripts/ddi-lab-ca.sh "$@"

# rebuild the host half of the DDI TLS lab after tmp/ was emptied: `ca [--force]` writes the lab CA for this machine (LAB_IPV4, default the address of the default route; LAB_DNS, default <local host name>.local), `vars` writes the missing tmp/ddi-tls-<board>-vars.sh, `listeners` checks that the TLS proxy (DDI_LAB_PROXY_PORT, default 8443) and the broker's TLS listener (LOCAL_MQTTS_PORT, default 8448) answer at the valid-ip leaf's address
[group('ota')]
[positional-arguments]
ddi-lab-host action *flags:
    @scripts/ddi-lab-host.sh "$@"

# one step of the DDI tier-switch bench checks with the board's lab variables set: `publish`, `leg-hal`, `assign-hal`, `leg-idf`, `assign-idf` or `action` for board c3 or c6 and the update's version (bench/runbook/ddi-tls.md)
[group('ota')]
[positional-arguments]
ddi-tls-switch board step version:
    @scripts/ddi-tls-switch.sh "$@"

# loopback check of the TLS lab proxy with curl --cacert and its own CA in tmp/ddi-lab-tls-check/: every leaf is accepted or refused as expected, TLS 1.1 and plain HTTP are refused, and with DDI_MGMT_* set a DDI poll through the proxy returns https links (reported as not run otherwise); DDI_LAB_TLS_CHECK_PORT (default 18490)
[group('ota')]
ddi-lab-tls-check:
    scripts/ddi-lab-tls-check.sh

# Port: LOCAL_MQTT_PORT (default 1883); `up` prints the MQTT_HOST and MQTT_PORT to use.
# LOCAL_MQTT_TLS=1 adds the mqtts:// listeners of the MQTT TLS acceptance run on LOCAL_MQTTS_PORT (default 8448,
# valid-ip leaf) and LOCAL_MQTTS_REFUSAL_PORT (default 8449, wrong-ca leaf) from DDI_LAB_CA_DIR (`just ddi-lab-ca`).
[doc('manage a local test MQTT broker: just mosquitto up | down | status | restart')]
[group('ota')]
mosquitto action:
    @scripts/mosquitto.sh "{{ action }}"

# squeeze relay for the TLS heap and stack measurement (ADR 028): listens on port (free in 8444-8447; 8443 is the DDI lab proxy, 8448/8449 the broker TLS listeners) and forwards TLS bytes unread to 127.0.0.1:LOCAL_MQTTS_PORT (default 8448); SO_RCVBUF rcvbuf bytes (0 = kernel default; macOS ignores it for the window, so the squeeze comes from the stall length against a fast QoS 0 sender), device reads paced at rate bytes/s (0 = unpaced) and stalled for stall_for s every stall_every s; Ctrl-C prints a summary, e.g. `just mqtts-squeeze 8445 0 30 8`
[group('ota')]
mqtts-squeeze port="8445" rcvbuf="0" stall_every="30" stall_for="8" rate="0":
    python3 -I scripts/tcp-squeeze-relay.py "{{ port }}" "127.0.0.1:${LOCAL_MQTTS_PORT:-8448}" --rcvbuf "{{ rcvbuf }}" --rate "{{ rate }}" --stall-every "{{ stall_every }}" --stall-for "{{ stall_for }}"

# check the measure MQTT sequence stream on the broker (bench-measure/# on MQTT_HOST, default 127.0.0.1:1883) until Ctrl-C or --duration SECS; --stdin reads captured `topic payload` lines; the stream is QoS 0, so gaps are informative and duplicates or out-of-order arrivals are a warning; --strict also fails on those, --self-test runs the built-in checks; exits 1 on a corrupt payload, e.g. `just mqtt-seq-check --duration 600`
[group('ota')]
[positional-arguments]
mqtt-seq-check *args:
    python3 -I scripts/mqtt-seq-check.py "$@"

# summarise the local mosquitto log (target/mosquitto/mosquitto.log, read-only) since SINCE (unix epoch, HH:MM today, or YYYY-MM-DD HH:MM[:SS]) with an optional client-id or IP filter; exits 1 on an MQTT protocol error or malformed packet, e.g. `just mosquitto-report 08:00 idf-mqtts-a12ac5`
[group('ota')]
[positional-arguments]
mosquitto-report since *args:
    python3 -I scripts/mosquitto-log-report.py "$@"

# Port: LOCAL_HAWKBIT_PORT (default 18090), loopback only; the in-memory state is lost on `down`.
# `up` prints the DDI_MGMT_* values to export for the `ddi-*` recipes.
[doc('manage the local hawkBit 1.2.0 DDI server in Docker: just hawkbit up | down | status | restart')]
[group('ota')]
hawkbit action:
    @scripts/hawkbit.sh "{{ action }}"

# ── ci ────────────────────────────────────────────────────────────────────

# local pre-commit gate: format (modifies files), then verify
[group('ci')]
pre-commit: fmt verify

# read-only, offline, host-only gate: format check, host lints and host tests
[group('ci')]
verify: fmt-check clippy-pure clippy-ota-pure clippy-nvs-pure check-no-credential-logging check-no-bench-key check-library-never-reboots test

# ESP-IDF device checks and lints on the workspace default RISC-V target (needs the ESP toolchain)
[group('ci')]
verify-idf: check check-ota-pure clippy check-idf clippy-provisioning-tests clippy-provisioning-mqtt-tests clippy-ota-ddi-idf clippy-ota-ddi-mqtt-idf clippy-mqtts-acceptance-idf clippy-espnow clippy-nvs-idf

# bare-metal esp-hal device checks (needs the ESP toolchain for -Zbuild-std)
[group('ci')]
verify-hal: check-hal check-ota-ddi-pure check-nvs-pure

# CI-equivalent: verify, deny, then the device gates
[group('ci')]
ci: verify deny verify-idf verify-hal

# CI job (fmt.yml): format check on stable, no ESP toolchain
[group('ci')]
ci-fmt: fmt-check

# CI job (rust.yml): cargo-deny licenses, advisories, bans and sources, on stable
[group('ci')]
ci-deny: deny

# CI job (rust.yml): all platform-independent host unit tests, on stable
[group('ci')]
ci-test: test

# CI job (clippy.yml): lint the pure juggler crate on the host, on stable, and keep the bench-only NVS key out of every publish configuration
[group('ci')]
ci-clippy: clippy-pure clippy-ota-pure clippy-nvs-pure check-no-bench-key

# CI job (rust.yml): workspace check, the pure OTA and NVS checks, and the ESP-IDF NVS guard on the ESP-IDF default target
[group('ci')]
ci-check: check check-ota-pure check-ota-ddi-pure check-ota-ddi-idf check-nvs-pure check-nvs-idf

# CI job (rust.yml): check the Wi-Fi STA-only build with SoftAP disabled (ESP-IDF)
[group('ci')]
ci-check-sta-only: check-sta-only

# CI job (clippy.yml): lint the whole workspace on the ESP-IDF default target
[group('ci')]
ci-clippy-idf: clippy

# CI job (clippy.yml): lint the bare-metal esp-hal tier on its own C3/C6/S3/classic ESP32 targets
[group('ci')]
ci-clippy-hal: clippy-hal

# CI job (rust.yml): build the ESP-IDF and bare-metal smoke examples
[group('ci')]
ci-build-examples:
    just build-example idf_c3_connect
    just build-example hal_c3_connect_async

# CI job (audit.yml): cargo-audit advisories
[group('ci')]
ci-audit: audit

# CI job: check requirements and pins against the declared wave
[group('ci')]
ci-wave: wave

# run the CI jobs locally via act: all jobs, or one (`just act fmt`; requires Docker + act)
[group('ci')]
act job="":
    #!/usr/bin/env bash
    set -euo pipefail
    for j in {{ if job == "" { "fmt clippy test deny audit clippy-idf clippy-hal check check-sta-only build-examples" } else { job } }}; do
        act -j "$j" --pull=false -P ubuntu-latest=catthehacker/ubuntu:act-latest {{ ci_repo_flag }}
    done

# ── release ───────────────────────────────────────────────────────────────

# pre-flight release validation: version lockstep, verify, package contents, and `cargo publish --dry-run`
[group('release')]
release-publish-validate: check-no-bench-key
    scripts/release-validate.sh

# check semver compatibility against v0.9.0 tag (tool-checkable crates only; manual review for cross-target crates)
[group('release')]
semver:
    scripts/release-semver-check.sh

# juggler gets a full `cargo publish --dry-run` (host-buildable); the two -network crates get
# `cargo package --list` because their `cargo publish --dry-run` resolves `juggler ^0.7` against
# the crates.io index, which only succeeds AFTER juggler is published — their real dry-run therefore
# happens as the ordered publish proceeds.
[doc('pre-publish packaging validation (needs a clean tree)')]
[group('release')]
release-dry-run: check-no-bench-key
    cargo publish --dry-run -p juggler --target {{ host_target }} --all-features
    cargo package --list -p rustyfarian-esp-idf-network > /dev/null
    cargo package --list -p rustyfarian-esp-hal-network > /dev/null

# verify IDF network crate packages cleanly against IDF target (no upload; requires espup)
[group('release')]
release-dry-run-idf: check-no-bench-key
    cargo +esp publish --dry-run -p rustyfarian-esp-idf-network --target {{ idf_target }} --target-dir {{ idf_dir }}

# verify HAL network crate packages cleanly against bare-metal target (no upload)
[group('release')]
release-dry-run-hal: check-no-bench-key
    cargo publish --dry-run -p rustyfarian-esp-hal-network -Zbuild-std=core,alloc --target {{ hal_target }} --target-dir {{ hal_dir }}

# publish pure crate (juggler) to crates.io
[confirm]
[group('release')]
release-publish crate: check-no-bench-key
    cargo publish -p {{ crate }} --target {{ host_target }}

# publish IDF network crate to crates.io (requires espup)
[confirm]
[group('release')]
release-publish-idf: check-no-bench-key
    cargo +esp publish -p rustyfarian-esp-idf-network --target {{ idf_target }} --target-dir {{ idf_dir }}

# publish HAL network crate to crates.io
[confirm]
[group('release')]
release-publish-hal: check-no-bench-key
    cargo publish -p rustyfarian-esp-hal-network -Zbuild-std=core,alloc --target {{ hal_target }} --target-dir {{ hal_dir }}

# ── setup ─────────────────────────────────────────────────────────────────

# install what a fresh clone is missing: component esp (ESP-IDF toolchain, ldproxy, espflash), tools (cargo-deny, cargo-audit) or clang (esp-clang for the bare-metal Mbed TLS build, plus cmake 3.19+ and make, which it checks but does not install); empty = all; idempotent; ends with doctor
[group('setup')]
setup component="":
    #!/usr/bin/env bash
    set -euo pipefail
    ensure() { command -v "$1" >/dev/null 2>&1 || cargo install --locked --target {{ host_target }} "$2"; }
    case "{{ component }}" in
        ""|esp|tools|clang) ;;
        *) echo "setup: unknown component '{{ component }}' (use esp, tools or clang)" >&2; exit 1 ;;
    esac
    if [ -z "{{ component }}" ] || [ "{{ component }}" = esp ]; then
        ensure espup espup
        if ! rustup toolchain list | awk '/^esp/ { found = 1 } END { exit !found }'; then
            echo "Installing ESP-IDF toolchain..."
            espup install
        fi
        ensure ldproxy ldproxy
        ensure espflash espflash
    fi
    if [ -z "{{ component }}" ] || [ "{{ component }}" = tools ]; then
        ensure cargo-deny cargo-deny
        ensure cargo-audit cargo-audit
    fi
    if [ -z "{{ component }}" ] || [ "{{ component }}" = clang ]; then
        scripts/esp-clang.sh install
        scripts/esp-clang.sh cmake
    fi
    just doctor
