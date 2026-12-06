# Bench — ESP32 WROOM-32 DevKit / Adafruit Feather V2

The console is UART0 through the USB-UART bridge, which also resets the chip.
Record the exact board (WROOM-32 DevKit or Feather V2) with each result.

| Check | Example(s) | What it proves | Prerequisites |
|:--|:--|:--|:--|
| `connect` | `hal_esp32_connect_async` | DHCP lease, 20 s stable, relink after a router block | |
| `mqtt` | `idf_esp32_mqtt` | retained `online`, heartbeats, reconnect after a router block | |
| `mqtt-lwt` | `hal_esp32_mqtt_lwt` | connect, ticks probed at the broker, reconnect after a router block | |
| `soak` | `hal_esp32_mqtt_lwt` | 10 min MQTT run, heap trend | |
| `nvs-store` | `idf_esp32_nvs_store`, `hal_esp32_nvs_store` | the OTA and provisioning stores in the `nvs` partition across both tiers, ADR 029; four submissions (ESP-IDF, esp-hal, ESP-IDF, then a read-only esp-hal clean check), values restored at the end | none; keeps `nvs`, run before any check that erases flash |
| `nvs-store-enc` | `idf_esp32_nvs_store_enc`, `hal_esp32_nvs_store_enc` | an `HmacKey` open is refused with `Unsupported::NoHmacPeripheral` on both tiers and changes no partition (no HMAC peripheral), ADR 029; two submissions | after `nvs-store`; build variable in `nvs-store-enc.toml` |
