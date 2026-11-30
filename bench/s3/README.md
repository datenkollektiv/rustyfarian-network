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
| `tls-link` | `hal_esp32s3_tls_link` | Mbed TLS draws random bytes with the radio on and after the Wi-Fi controller drop, the entropy latch sets and the socket gate refuses I/O; no TLS session (ADR 028) | none (no network, no build variables) |
| `mqtts-acceptance` | `hal_esp32s3_mqtts_acceptance`, `idf_esp32s3_mqtts_acceptance` | `mqtts://` on both tiers: closed while the wall clock is unset, connects once it is set, 20 QoS 1 messages and one 256-byte message round-trip (ADR 028, D8) | lab CA (`just ddi-lab-ca`), `LOCAL_MQTT_TLS=1 just mosquitto up`, `MQTT_HOST`, `DDI_CA_CERT`, `DDI_WALL_CLOCK_SECS`, `MQTTS_PORT=8448`, see header |
| `mqtts-refusal` | `hal_esp32s3_mqtts_acceptance`, `idf_esp32s3_mqtts_acceptance` | `mqtts://` on both tiers refuses a broker certificate from another CA and never connects | as `mqtts-acceptance`, with `MQTTS_PORT=8449` and `MQTTS_ACCEPT_REFUSAL=1` |

If output ends in `waiting for download`, unplug and replug the board without BOOT.
