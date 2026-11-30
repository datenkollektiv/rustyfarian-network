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
| `mqtts-acceptance` | `hal_esp32s3_mqtts_acceptance`, `idf_esp32s3_mqtts_acceptance` | `mqtts://` on both tiers: closed while the wall clock is unset, connects once it is set, 20 QoS 1 messages and one 256-byte message round-trip (ADR 028, D8) | lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `MQTT_HOST`, `DDI_CA_CERT`, `DDI_WALL_CLOCK_SECS`, `MQTTS_PORT=8448`, see header |
| `mqtts-refusal` | `hal_esp32s3_mqtts_acceptance`, `idf_esp32s3_mqtts_acceptance` | `mqtts://` on both tiers refuses a broker certificate from another CA and never connects | as `mqtts-acceptance`, with `MQTTS_PORT=8449` and `MQTTS_ACCEPT_REFUSAL=1` |
| `ddi-tls-hal` | `hal_esp32s3_ddi_tls` | esp-hal DDI over `https://` with the `mqtts://` nudge (E3, B6): SNTP wall clock, update over TLS, healthy with `mqtts://` up, heap reading | lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `just ddi-proxy-tls valid-ip` on 8443, an update assigned, `DDI_*`, `MQTT_HOST`, `MQTTS_PORT=8448`, see header |
| `ddi-tls-measure-hal` | `hal_esp32s3_ddi_tls_measure` | esp-hal TLS heap and stack measurement (ADR 028): boot marks, idle heap with `mqtts://` up, handshake durations, heap and stack minimums through the update, the new image's idle heap | as `ddi-tls-hal`, with an update assigned after the nudge is registered, see `bench/runbook/ddi-tls-measure.md` |
| `mqtts-squeeze-hal` | `hal_esp32s3_ddi_tls_measure` | `mqtts://` through a squeezed TCP window with a 10 ms QoS 0 publish stream (ADR 028): 180 s with no panic, reboot, interrupted TLS write or transport stall, then the update | `just mqtts-squeeze` and `just mqtt-seq-check` on this machine, `MEASURE_PUBLISH_MS=10`, `MQTTS_PORT=8445`, see `bench/runbook/ddi-tls-measure.md` |

If output ends in `waiting for download`, unplug and replug the board without BOOT.
