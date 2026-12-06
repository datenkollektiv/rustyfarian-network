# Bench — ESP32-S3 DevKit

| Check | Example(s) | What it proves | Prerequisites |
|:--|:--|:--|:--|
| `connect` | `hal_esp32s3_connect_async` | DHCP lease, 20 s stable, relink after a router block | |
| `mqtt-lwt` | `hal_esp32s3_mqtt_lwt`, `idf_esp32s3_mqtt_lwt` | connect, ticks probed at the broker, reconnect after a router block | |
| `soak` | `hal_esp32s3_mqtt_lwt`, `idf_esp32s3_mqtt_lwt` | 10 min MQTT run, heap trend | |
| `mqtt-scenarios` | `hal_esp32s3_mqtt_lwt`, `idf_esp32s3_mqtt_lwt` | retained startup message, broker restart, router pause | build without `MQTT_SUSPEND_DEMO` |
| `suspend` | `hal_esp32s3_mqtt_lwt`, `idf_esp32s3_mqtt_lwt` | three suspend/resume cycles, no reconnect while suspended | build with `MQTT_SUSPEND_DEMO=1` |
| `provision` | `hal_esp32s3_provision_mqtt` | portal record with two extras survives a power cut | erase first, `PORTAL_SSID_OVERRIDE=bench-s3-portal` |
| `dns-subscribe` | `hal_esp32s3_mqtt_lwt` | broker by hostname, reconnect after a broker restart | `MQTT_HOST=bench-broker` |
| `dns-unresolvable` | `hal_esp32s3_mqtt_lwt` | unresolvable broker name, never connects, no reboot | `MQTT_HOST=no-such-broker.invalid` |
| `mqtts-acceptance` | `hal_esp32s3_mqtts_acceptance`, `idf_esp32s3_mqtts_acceptance` | `mqtts://` on both tiers (note 1) | (note 1) |
| `mqtts-refusal` | `hal_esp32s3_mqtts_acceptance`, `idf_esp32s3_mqtts_acceptance` | `mqtts://` on both tiers refuses a broker cert from another CA, never connects | as `mqtts-acceptance`, with `MQTTS_PORT=8449` and `MQTTS_ACCEPT_REFUSAL=1` |
| `ddi-tls-hal` | `hal_esp32s3_ddi_tls` | esp-hal DDI over `https://` (note 2) | (note 2) |
| `ddi-tls-measure-hal` | `hal_esp32s3_ddi_tls_measure` | esp-hal TLS heap and stack measurement, ADR 028 (note 3) | (note 3) |
| `mqtts-squeeze-hal` | `hal_esp32s3_ddi_tls_measure` | `mqtts://` through a squeezed TCP window, ADR 028 (note 4) | (note 4) |
| `nvs-store` | `idf_esp32s3_nvs_store`, `hal_esp32s3_nvs_store` | the OTA and provisioning stores in the `nvs` partition across both tiers, ADR 029; four submissions (ESP-IDF, esp-hal, ESP-IDF, then a read-only esp-hal clean check), values restored at the end | none; keeps `nvs`, run before any check that erases flash |
| `nvs-store-enc` | `idf_esp32s3_nvs_store_enc`, `hal_esp32s3_nvs_store_enc` | the same on the test partition `nvs_enc` with a throwaway bench key, and the refusal of a second key and of the plaintext reading, ADR 029; six submissions | `just nvs-bench-keys` first; job order and build variables in `nvs-store-enc.toml` |
| `nvs-store-refusal` | `idf_esp32s3_nvs_store`, `hal_esp32s3_nvs_store`, `idf_esp32s3_nvs_store_enc`, `hal_esp32s3_nvs_store_enc` | a mode change is refused through `NvsPartition::open` on both tiers: plaintext open of the encrypted test data, keyed open of plaintext data; no partition changes, ADR 029; five submissions | right after `nvs-store-enc`, same keys; job order, swapped table and build variables in `nvs-store-refusal.toml` |

1. `mqtts://` on both tiers.
   - Closed while the wall clock is unset, connects once it is set.
   - 20 QoS 1 messages and one 256-byte message round-trip (ADR 028, D8).
   - Prerequisites: lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `MQTT_HOST`, `DDI_CA_CERT`, `DDI_WALL_CLOCK_SECS`, `MQTTS_PORT=8448`, see header.
2. esp-hal DDI over `https://`.
   - With the `mqtts://` nudge (E3, B6).
   - SNTP wall clock, update over TLS, healthy with `mqtts://` up, heap reading.
   - Prerequisites: lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `just ddi-proxy-tls valid-ip` on 8443, an update assigned, `DDI_*`, `MQTT_HOST`, `MQTTS_PORT=8448`, see header.
3. esp-hal TLS heap and stack measurement.
   - Boot marks, idle heap with `mqtts://` up, handshake durations, heap and stack minimums through the update, the new image's idle heap.
   - Prerequisites: as `ddi-tls-hal`, with an update assigned after the nudge is registered, see `bench/runbook/ddi-tls-measure.md`.
4. `mqtts://` through a squeezed TCP window.
   - With a 10 ms QoS 0 publish stream.
   - 180 s with no panic, reboot, interrupted TLS write or transport stall, then the update.
   - Prerequisites: `just mqtts-squeeze` and `just mqtt-seq-check` on this machine, `MEASURE_PUBLISH_MS=10`, `MQTTS_PORT=8445`, see `bench/runbook/ddi-tls-measure.md`.

If output ends in `waiting for download`, unplug and replug the board without BOOT.
