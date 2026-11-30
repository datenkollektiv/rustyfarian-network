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
| `ddi-idf` | `idf_c3_ddi` | DDI OTA against a lab server: forced update, `up_to_date` and chip gate (1007), cancel and reset mid-download, rollback (1004) and its sticky refusal, wrong sha256 (1002), each row probed on the server | lab DDI server (`DDI_MGMT_*`), local broker, seven bundles published with `just ddi-publish`, see header |
| `ddi-hal` | `hal_c3_ddi` | the `ddi-idf` chain step for step on the esp-hal tier, same patterns, only the example names differ | as `ddi-idf`, with `hal_*` bundles |
| `mqtts-acceptance` | `hal_c3_mqtts_acceptance`, `idf_c3_mqtts_acceptance` | `mqtts://` on both tiers: closed while the wall clock is unset, connects once it is set, 20 QoS 1 messages and one 256-byte message round-trip (ADR 028, D8) | lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `MQTT_HOST`, `DDI_CA_CERT`, `DDI_WALL_CLOCK_SECS`, `MQTTS_PORT=8448`, see header |
| `mqtts-refusal` | `hal_c3_mqtts_acceptance`, `idf_c3_mqtts_acceptance` | `mqtts://` on both tiers refuses a broker certificate from another CA and never connects | as `mqtts-acceptance`, with `MQTTS_PORT=8449` and `MQTTS_ACCEPT_REFUSAL=1` |
| `ddi-tls-hal` | `hal_c3_ddi_tls` | esp-hal DDI over `https://` with the `mqtts://` nudge (E3): SNTP wall clock, update over TLS, healthy with `mqtts://` up, heap reading | lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `just ddi-proxy-tls valid-ip` on 8443, an update assigned, `DDI_*`, `MQTT_HOST`, `MQTTS_PORT=8448`, see header |
| `ddi-tls-idf` | `idf_c3_ddi_tls` | ESP-IDF DDI over `https://` with the `mqtts://` nudge (S1a, S3): `EspSntp` clock, update over TLS, healthy with `mqtts://` up | lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `just ddi-proxy-tls valid-ip` on 8443, an update assigned, `DDI_*`, `MQTT_HOST`, `MQTTS_PORT=8448`, see header |
| `ddi-tls-measure-hal` | `hal_c3_ddi_tls_measure` | esp-hal TLS heap and stack measurement (ADR 028): boot marks, idle heap with `mqtts://` up, handshake durations, heap and stack minimums through the update, the new image's idle heap | as `ddi-tls-hal`, with an update assigned after the nudge is registered, see `bench/runbook/ddi-tls-measure.md` |
| `ddi-tls-measure-idf` | `idf_c3_ddi_tls` | ESP-IDF heap and stack marks of the release image (ADR 028): the download stack and heap minimums at the restart, the status line after the update, the `mqtts://` connect timing | as `ddi-tls-idf`, see `bench/runbook/ddi-tls-measure.md` |
| `mqtts-squeeze-hal` | `hal_c3_ddi_tls_measure` | `mqtts://` through a squeezed TCP window with a 10 ms QoS 0 publish stream (ADR 028): 180 s with no panic, reboot, interrupted TLS write or transport stall, then the update | `just mqtts-squeeze` and `just mqtt-seq-check` on this machine, `MEASURE_PUBLISH_MS=10`, `MQTTS_PORT=8445`, see `bench/runbook/ddi-tls-measure.md` |

The scenario checks and the default-scenario checks (`espnow-power-cycle`, `espnow-peer-session`, `espnow-soak`) need different `ESPNOW_SCENARIO` settings; see the headers.
Holding BOOT through a reset enters download mode; press RST again without BOOT.
The `ddi-idf` and `ddi-hal` checks of the C3 and the C6 can run at the same time because they share the lab proxy; the first run to end leaves it up for the other, and a run that died without its teardown leaves a file in `tmp/bench-ddi-proxy.users/`, so delete that directory; a proxy that was already running when the first run started is borrowed and never stopped by a run.
