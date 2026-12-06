# Bench — ESP32-C3 SuperMini

| Check | Example(s) | What it proves | Prerequisites |
|:--|:--|:--|:--|
| `connect` | `hal_c3_connect_async` | DHCP lease, 20 s stable, relink after a router block | |
| `mqtt` | `idf_c3_mqtt` | retained `online`, heartbeats, reconnect after a router block | |
| `mqtt-lwt` | `hal_c3_mqtt_lwt` | connect, ticks probed at the broker, reconnect after a router block | |
| `soak` | `hal_c3_mqtt_lwt` | 10 min MQTT run, heap trend | |
| `reentry` | `idf_c3_provision_mqtt` | BOOT hook: short press reopens the portal, long press erases | provisioned board |
| `espnow-cancel` | `idf_c3_espnow_scout`, `hal_c3_espnow_peer` | cancelled scans refind the coordinator on one channel | coordinator board, `ESPNOW_SCENARIO=cancel`, MACs |
| `espnow-flood` | `idf_c3_espnow_scout`, `hal_c3_espnow_peer` | floods of `send_acked` end, each followed by a good send | coordinator board, `ESPNOW_SCENARIO=flood`, MACs |
| `espnow-shutdown` | `idf_c3_espnow_scout`, `hal_c3_espnow_peer` | shutdown mid-scan, no reboot | coordinator board, `ESPNOW_SCENARIO=shutdown`, MACs |
| `espnow-shutdown-queued` | `idf_c3_espnow_scout`, `hal_c3_espnow_peer` | shutdown with queued sends, all `Shutdown` | coordinator board, `ESPNOW_SCENARIO=shutdown-queued`, MACs |
| `espnow-txpower` | `idf_c3_espnow_scout`, `hal_c3_espnow_peer` | scans leave the TX power unchanged | coordinator board, `ESPNOW_SCENARIO=txpower`, MACs |
| `espnow-power-cycle` | `idf_c3_espnow_scout` | scout survives a coordinator power cycle | `idf_c6_espnow_coordinator`, `COORDINATOR_MAC` |
| `espnow-soak` | `hal_c3_espnow_peer` | 30 min at 100 ms, failures below 1 %, rescans across channels | coordinator board, `ESPNOW_PEER_MAC` |
| `espnow-peer-session` | `hal_c3_espnow_peer`, `idf_c3_espnow_peer` | `PeerSession` relinks after a coordinator power cycle | C6 coordinator (IDF or esp-hal), `ESPNOW_PEER_MAC` |
| `ddi-idf` | `idf_c3_ddi` | DDI OTA chain (note 1) | lab DDI server (note 1) |
| `ddi-hal` | `hal_c3_ddi` | `ddi-idf` chain on esp-hal (note 2) | as `ddi-idf`, with `hal_*` bundles |
| `mqtts-acceptance` | `hal_c3_mqtts_acceptance`, `idf_c3_mqtts_acceptance` | `mqtts://` on both tiers (note 3) | (note 3) |
| `mqtts-refusal` | `hal_c3_mqtts_acceptance`, `idf_c3_mqtts_acceptance` | `mqtts://` on both tiers refuses a broker cert from another CA, never connects | as `mqtts-acceptance`, with `MQTTS_PORT=8449` and `MQTTS_ACCEPT_REFUSAL=1` |
| `ddi-tls-hal` | `hal_c3_ddi_tls` | esp-hal DDI over `https://` (note 4) | (note 4) |
| `ddi-tls-idf` | `idf_c3_ddi_tls` | ESP-IDF DDI over `https://` (note 5) | (note 5) |
| `ddi-tls-measure-hal` | `hal_c3_ddi_tls_measure` | esp-hal TLS heap and stack measurement, ADR 028 (note 6) | (note 6) |
| `ddi-tls-measure-idf` | `idf_c3_ddi_tls` | ESP-IDF heap and stack marks of the release image, ADR 028 (note 7) | as `ddi-tls-idf`, see `bench/runbook/ddi-tls-measure.md` |
| `mqtts-squeeze-hal` | `hal_c3_ddi_tls_measure` | `mqtts://` through a squeezed TCP window, ADR 028 (note 8) | (note 8) |
| `nvs-store` | `idf_c3_nvs_store`, `hal_c3_nvs_store` | the OTA and provisioning stores in the `nvs` partition across both tiers, ADR 029; four submissions (ESP-IDF, esp-hal, ESP-IDF, then a read-only esp-hal clean check), values restored at the end | none; keeps `nvs`, run before any check that erases flash |
| `nvs-store-enc` | `idf_c3_nvs_store_enc`, `hal_c3_nvs_store_enc` | the same on the test partition `nvs_enc` with a throwaway bench key, and the refusal of a second key and of the plaintext reading, ADR 029; six submissions | `just nvs-bench-keys` first; job order and build variables in `nvs-store-enc.toml` |
| `nvs-store-refusal` | `idf_c3_nvs_store`, `hal_c3_nvs_store`, `idf_c3_nvs_store_enc`, `hal_c3_nvs_store_enc` | a mode change is refused through `NvsPartition::open` on both tiers: plaintext open of the encrypted test data, keyed open of plaintext data; no partition changes, ADR 029; five submissions | right after `nvs-store-enc`, same keys; job order, swapped table and build variables in `nvs-store-refusal.toml` |

1. DDI OTA against a lab server: forced update, `up_to_date` and chip gate (1007), cancel and reset mid-download, rollback (1004) and its sticky refusal, wrong sha256 (1002).
   - Each row probed on the server.
   - Prerequisites: lab DDI server (`DDI_MGMT_*`), local broker, seven bundles published with `just ddi-publish`, see header.
2. The `ddi-idf` chain, step for step, on the esp-hal tier.
   - Same patterns, only the example names differ.
3. `mqtts://` on both tiers.
   - Closed while the wall clock is unset, connects once it is set.
   - 20 QoS 1 messages and one 256-byte message round-trip (ADR 028, D8).
   - Prerequisites: lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `MQTT_HOST`, `DDI_CA_CERT`, `DDI_WALL_CLOCK_SECS`, `MQTTS_PORT=8448`, see header.
4. esp-hal DDI over `https://`.
   - With the `mqtts://` nudge (E3).
   - SNTP wall clock, update over TLS, healthy with `mqtts://` up, heap reading.
   - Prerequisites: lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `just ddi-proxy-tls valid-ip` on 8443, an update assigned, `DDI_*`, `MQTT_HOST`, `MQTTS_PORT=8448`, see header.
5. ESP-IDF DDI over `https://`.
   - With the `mqtts://` nudge (S1a, S3).
   - `EspSntp` clock, update over TLS, healthy with `mqtts://` up.
   - Prerequisites: lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `just ddi-proxy-tls valid-ip` on 8443, an update assigned, `DDI_*`, `MQTT_HOST`, `MQTTS_PORT=8448`, see header.
6. esp-hal TLS heap and stack measurement.
   - Boot marks, idle heap with `mqtts://` up, handshake durations, heap and stack minimums through the update, the new image's idle heap.
   - Prerequisites: as `ddi-tls-hal`, with an update assigned after the nudge is registered, see `bench/runbook/ddi-tls-measure.md`.
7. ESP-IDF heap and stack marks of the release image.
   - The download stack and heap minimums at the restart.
   - The status line after the update.
   - The `mqtts://` connect timing.
8. `mqtts://` through a squeezed TCP window.
   - With a 10 ms QoS 0 publish stream.
   - 180 s with no panic, reboot, interrupted TLS write or transport stall, then the update.
   - Prerequisites: `just mqtts-squeeze` and `just mqtt-seq-check` on this machine, `MEASURE_PUBLISH_MS=10`, `MQTTS_PORT=8445`, see `bench/runbook/ddi-tls-measure.md`.

The scenario checks and the default-scenario checks (`espnow-power-cycle`, `espnow-peer-session`, `espnow-soak`) need different `ESPNOW_SCENARIO` settings; see the headers.
Holding BOOT through a reset enters download mode; press RST again without BOOT.
The `ddi-idf` and `ddi-hal` checks of the C3 and the C6 can run at the same time because they share the lab proxy; the first run to end leaves it up for the other, and a run that died without its teardown leaves a file in `tmp/bench-ddi-proxy.users/`, so delete that directory; a proxy that was already running when the first run started is borrowed and never stopped by a run.
