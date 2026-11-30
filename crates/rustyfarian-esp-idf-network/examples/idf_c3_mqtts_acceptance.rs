//! Bench image of the ESP-IDF `mqtts://` hardware acceptance on the ESP32-C3 Super Mini (ADR 028, D8): the session verified against one compiled-in CA, gated on the wall clock.
//!
//! The checks are `examples/common/mqtts_acceptance.rs` (the list is in its module docs); this file only names the board.
//! It logs one `[accept] <check>: PASS|FAIL|SKIP` line per check and one `[accept] MQTT TLS acceptance: PASS|FAIL|INCOMPLETE` summary, the same lines as its esp-hal twin `hal_c3_mqtts_acceptance`.
//! `idf_c6_mqtts_acceptance` and `idf_esp32s3_mqtts_acceptance` run the same checks on the other bench boards.
//!
//! # Bench only
//!
//! It is never a release image: the wall clock comes from `DDI_WALL_CLOCK_SECS`, a value fixed when the image is built, and no SNTP runs, so the clock gate can be observed.
//! `scripts/build-example.sh` and `scripts/flash.sh` layer `sdkconfig.tls.defaults` (`CONFIG_MBEDTLS_HAVE_TIME_DATE=y`) on the image; without it the library refuses the anchor.
//!
//! # Lab setup
//!
//! ```sh
//! just ddi-lab-ca <dns-name> <ipv4>
//! LOCAL_MQTT_TLS=1 just mosquitto restart
//! ```
//!
//! The broker then serves the `valid-ip` leaf on 8448 and the `wrong-ca` leaf on 8449, next to the plain listener on 1883.
//!
//! # Environment variables (set at compile time)
//!
//! | Variable | Default | Description |
//! |---|---|---|
//! | `WIFI_SSID` | (required) | Wi-Fi network name |
//! | `WIFI_PASS` | `""` | Wi-Fi password |
//! | `MQTT_HOST` | (required) | IPv4 literal of the broker, the address the `valid-ip` leaf names |
//! | `MQTTS_PORT` | `8448` | TLS port of the broker, `8449` for refusal mode; an invalid value refuses the start |
//! | `DDI_CA_CERT` | (required) | PEM file of the lab CA (`tmp/ddi-lab-ca/ca.pem`), compiled in as the trust anchor; an absolute path, or one relative to the workspace root |
//! | `DDI_WALL_CLOCK_SECS` | (required) | Unix time in seconds, inside the lab leaves' windows; build with `DDI_WALL_CLOCK_SECS=$(date +%s)` |
//! | `MQTTS_ACCEPT_REFUSAL` | unset | `1` runs refusal mode (the `wrong-ca` listener) instead of the acceptance checks; any other value refuses the start |
//!
//! A missing or invalid value refuses the start with one `[app] refusing to start` line, and the device stays idle.
//! `MQTT_PORT`, `MQTT_CLIENT_ID`, `MQTT_USER` and `MQTT_PASS` are ignored: the broker is anonymous and the client id is derived from the MAC.
//! `just` loads `.env` automatically (`set dotenv-load`); a shell export takes precedence over `.env`, so keep each key in one place.
//!
//! # Build
//!
//! ```sh
//! DDI_WALL_CLOCK_SECS=$(date +%s) just build-example idf_c3_mqtts_acceptance
//! DDI_WALL_CLOCK_SECS=$(date +%s) MQTTS_ACCEPT_REFUSAL=1 MQTTS_PORT=8449 just build-example idf_c3_mqtts_acceptance
//! ```

#[path = "common/env.rs"]
mod env;
#[path = "common/mqtts_acceptance.rs"]
mod mqtts_acceptance;

fn main() -> anyhow::Result<()> {
    mqtts_acceptance::run()
}
