//! Hardware example of the DDI OTA client over HTTPS on the ESP32-C6-DevKitC-1: the release path (`docs/features/ddi-client-v1.md`).
//!
//! The device polls a hawkBit-DDI server (the fleet DDI profile 0.4.0) over HTTPS, downloads and flashes the offered image, reboots into it and reports the result on the action's feedback endpoint.
//! An MQTT "poll now" nudge on `rustyfarian/ota/<controller-id>/nudge` wakes it early; the device publishes nothing under `rustyfarian/ota/#`.
//!
//! The body is shared with `idf_c6_ddi`, the plain-HTTP lab example, and with `idf_c3_ddi_tls` (`examples/common/ddi_app.rs`); this file only names the board.
//! The difference is the feature set: this example is built without `ota-ddi-insecure-http`, so the image holds no plain-HTTP path and an `http://` base URL refuses the start.
//!
//! # TLS
//!
//! - The image carries exactly one trust anchor: the CA certificate in the PEM file `DDI_CA_CERT` names at build time; no provisioning input can change it.
//! - The server certificate must chain to that CA, name the host of `DDI_BASE_URL` and be inside its validity dates; anything else fails closed, with no plain-HTTP connection.
//! - TLS 1.2 is the minimum (the mbedTLS of ESP-IDF has nothing older).
//! - The OTA overlay `sdkconfig.ota.defaults` sets `CONFIG_MBEDTLS_HAVE_TIME_DATE=y`; without it the library refuses `https://`.
//! - Every TLS connect waits for the wall clock: the app starts SNTP, and the library refuses a connect until the clock is at or after 2024-01-01, with one WARN per boot.
//! - A new image that gets no SNTP answer before the health failure deadline is rolled back, because health needs the `mqtts://` session.
//! - The MQTT nudge rides on `mqtts://` (`mqtt-tls`), verified against the same trust anchor and the host of `MQTT_HOST`, on `MQTTS_PORT`; it never falls back to `mqtt://`, and each connect waits for the wall clock too.
//!
//! Passed the bench check `c6/ddi-tls-idf` on 2026-12-01 (update over `https://`, healthy with `mqtts://` up); the refusal rows of the HTTPS acceptance list and the stack and heap measurements (S4) of the feature doc are open.
//! The token is compiled into the image: treat the image as a secret, and rotate a token that was ever used over plain HTTP.
//!
//! # Fleet-side prerequisites
//!
//! - A DDI server reachable from the device segment over HTTPS, serving `<DDI_BASE_URL>/controller/v1/<DDI_CONTROLLER_ID>` with a certificate issued by the CA in `DDI_CA_CERT` for the host in `DDI_BASE_URL`; the base URL includes the tenant, e.g. `https://ddi.example/DEFAULT`.
//! - An NTP server the device can reach (SNTP uses the ESP-IDF default, `pool.ntp.org`).
//! - A target with the id `DDI_CONTROLLER_ID` and the token `DDI_TOKEN` (32 to 64 lowercase hex, provisioned out of band).
//! - A software module with the metadata `chip` = `esp32c6` (and `downgrade=allowed` only for an operator downgrade), fed from the release bundle `just ddi-bundle idf_c6_ddi_tls <version>` writes to `tmp/ddi-bundle/`.
//! - An MQTT broker with a TLS listener whose certificate is issued by the CA in `DDI_CA_CERT` for the host in `MQTT_HOST`, a user named `DDI_CONTROLLER_ID` (client id bound to the username, no anonymous access) on which only the server principal may publish the nudge.
//!
//! # Environment variables (set at compile time)
//!
//! | Variable | Default | Description |
//! |---|---|---|
//! | `WIFI_SSID` | (required) | Wi-Fi network name |
//! | `WIFI_PASS` | `""` | Wi-Fi password |
//! | `MQTT_HOST` | (required) | MQTT broker IP or hostname |
//! | `MQTTS_PORT` | `8883` | TLS port of the MQTT broker; an invalid value refuses the start (`MQTT_PORT` is the lab examples' plain port and is ignored here) |
//! | `MQTT_PASS` | unset | MQTT password of the device user; unset sends the username alone |
//! | `DDI_BASE_URL` | (required) | DDI base URL including the tenant, `https://<host>[:<port>]/DEFAULT` |
//! | `DDI_CA_CERT` | (required) | PEM file holding exactly one CA certificate, compiled in as the trust anchor; an absolute path, or one relative to the workspace root |
//! | `DDI_CONTROLLER_ID` | (required) | Device id `^[a-z0-9][a-z0-9-]{2,19}$`, also the MQTT username and client id |
//! | `DDI_TOKEN` | (required) | Target token, 32 to 64 lowercase hex; never logged |
//! | `FIRMWARE_VERSION` | (required) | `MAJOR.MINOR.PATCH` of this build; `just ddi-bundle` sets it |
//! | `DDI_DEMO_UNHEALTHY` | unset | `1` makes the health predicate always false, so the image is rolled back at the failure deadline; any other value is refused at startup |
//!
//! A missing or invalid value refuses the start with one `[app] refusing to start` line, and the device restarts after 5 s (a new image is then rolled back by the bootloader).
//! `MQTT_CLIENT_ID` and `MQTT_USER` are ignored: the controller id is both.
//! `just` loads `.env` automatically (`set dotenv-load`); a shell export takes precedence over `.env`, so keep each key in one place.
//!
//! # Build, bundle and flash
//!
//! ```sh
//! just build-example idf_c6_ddi_tls
//! just ddi-bundle idf_c6_ddi_tls 1.0.0
//! just flash idf_c6_ddi_tls
//! ```
//!
//! `just flash` needs the rollback-enabled OTA bootloader, which `scripts/ensure-bootloader.sh --ota c6` builds; it is unvalidated on C6 hardware until the DDI bench run.

use std::time::Instant;

use rustyfarian_esp_idf_network::ota::ddi::Board;

#[path = "common/ddi_app.rs"]
mod ddi_app;
#[path = "common/env.rs"]
mod env;

/// The board name the configData reports: fixed when the image is built, never provisioned.
const BOARD: &str = "c6-devkitc1";

const _: () = assert!(Board::is_valid(BOARD));

fn main() -> anyhow::Result<()> {
    let boot = Instant::now();
    ddi_app::run(boot, BOARD, ddi_app::Nudge::Tls)
}
