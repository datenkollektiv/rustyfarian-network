#!/usr/bin/env bash
set -euo pipefail
# check-no-credential-logging.sh — verify provisioning, bare-metal DDI and NVS logs never interpolate credentials or key material
# Usage: scripts/check-no-credential-logging.sh

# Flag a log macro line that names a credential outside a string literal: string
# literals are stripped first, so `info!("wifi_pass missing")` passes and
# `info!("{}", wifi_pass)` fails. Comment lines are ignored. Single-line calls only.
hits=$(grep -rnE 'log::(debug|info|warn|error)!' \
  crates/rustyfarian-esp-hal-network/src/provisioning/ \
  crates/rustyfarian-esp-hal-network/src/ota/ddi/ \
  crates/rustyfarian-esp-hal-network/src/ota/ddi.rs \
  crates/rustyfarian-esp-hal-network/examples/common/ddi_app.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_c3_ddi.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_c6_ddi.rs \
  crates/juggler/src/nvs/ \
  crates/rustyfarian-esp-hal-network/src/nvs/ \
  crates/rustyfarian-esp-hal-network/examples/common/nvs_store.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_c3_nvs_store.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_c6_nvs_store.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_esp32s3_nvs_store.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_esp32_nvs_store.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_c3_nvs_store_enc.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_c6_nvs_store_enc.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_esp32s3_nvs_store_enc.rs \
  crates/rustyfarian-esp-hal-network/examples/hal_esp32_nvs_store_enc.rs \
  crates/rustyfarian-esp-idf-network/src/nvs.rs \
  crates/rustyfarian-esp-idf-network/examples/common/nvs_store.rs \
  crates/rustyfarian-esp-idf-network/examples/idf_c3_nvs_store.rs \
  crates/rustyfarian-esp-idf-network/examples/idf_c6_nvs_store.rs \
  crates/rustyfarian-esp-idf-network/examples/idf_esp32s3_nvs_store.rs \
  crates/rustyfarian-esp-idf-network/examples/idf_esp32_nvs_store.rs \
  crates/rustyfarian-esp-idf-network/examples/idf_c3_nvs_store_enc.rs \
  crates/rustyfarian-esp-idf-network/examples/idf_c6_nvs_store_enc.rs \
  crates/rustyfarian-esp-idf-network/examples/idf_esp32s3_nvs_store_enc.rs \
  crates/rustyfarian-esp-idf-network/examples/idf_esp32_nvs_store_enc.rs \
  examples-shared/nvs_store_app.rs \
  | sed -E 's/"([^"\\]|\\.)*"//g' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' \
  | grep -E '\b(wifi_pass|mqtt_pass|ddi_token|body_str|body_in_buf|eky|tky|keys|bench_key|hmac_key)\b' || true)
if [ -n "$hits" ]; then
  echo "$hits"
  echo "ERROR: credential field or key material logged in provisioning, DDI or NVS code"
  exit 1
fi
