//! Bare-metal hardware example of the DDI OTA client over HTTPS on the ESP32-C3 Super Mini: the release path (`docs/features/ddi-client-v1.md`), the esp-hal twin of `idf_c3_ddi_tls`.
//!
//! The device polls a hawkBit-DDI server (the fleet DDI profile 0.4.0) over HTTPS, downloads and flashes the offered image, reboots into it and reports the result on the action's feedback endpoint.
//! An MQTT "poll now" nudge on `rustyfarian/ota/<controller-id>/nudge` wakes it early over `mqtts://`; the device publishes nothing under `rustyfarian/ota/#`.
//!
//! The body is shared with `hal_c3_ddi`, the plain-HTTP lab example (`examples/common/ddi_app.rs`), and the wall clock comes from the SNTP helper (`examples/common/sntp.rs`); this file names the board, sizes the heap and starts the scheduler.
//! `hal_c6_ddi_tls` and `hal_esp32s3_ddi_tls` run the same body on the other boards.
//! The difference to `hal_c3_ddi` is the feature set: this example is built without `ota-ddi-insecure-http`, so the image holds no plain-HTTP path and an `http://` base URL refuses the start.
//!
//! # TLS
//!
//! - The image carries exactly one trust anchor: the CA certificate in the PEM file `DDI_CA_CERT` names at build time; no provisioning input can change it.
//! - The server certificate must chain to that CA, name the host of `DDI_BASE_URL` and be inside its validity dates; anything else fails closed, with no plain-HTTP connection (ADR 028).
//! - Every TLS connect waits for the wall clock: once Wi-Fi is up the app asks `NTP_SERVER` (`sntp::set_clock_and_keep_syncing`), and the library refuses a connect until the clock is at or after 2024-01-01.
//! - The helper re-syncs every hour; without an answer it asks again after 60 s, doubling the pause up to an hour, and after a kiss-of-death it waits the hour.
//! - On a running image a late answer delays the polls and the nudge; on a new image no answer before the health failure deadline rolls it back, because health needs the `mqtts://` session (as on the ESP-IDF tier).
//! - The MQTT nudge rides on `mqtts://` (`mqtt-tls`), verified against the same trust anchor and the host of `MQTT_HOST`, on `MQTTS_PORT`; it never falls back to `mqtt://`, and each connect waits for the wall clock too.
//!
//! Passed the bench check `c3/ddi-tls-hal` on 2026-12-01 (update over `https://`, healthy with `mqtts://` up); the stack and heap measurements (ADR 028) are open.
//! The token is compiled into the image: treat the image as a secret, and rotate a token that was ever used over plain HTTP.
//!
//! # Fleet-side prerequisites
//!
//! - A DDI server reachable from the device segment over HTTPS, serving `<DDI_BASE_URL>/controller/v1/<DDI_CONTROLLER_ID>` with a certificate issued by the CA in `DDI_CA_CERT` for the host in `DDI_BASE_URL`; the base URL includes the tenant, e.g. `https://ddi.example/DEFAULT`.
//! - An NTP server the device can reach on UDP 123 (`NTP_SERVER`, default `pool.ntp.org`).
//! - A target with the id `DDI_CONTROLLER_ID` and the token `DDI_TOKEN` (32 to 64 lowercase hex, provisioned out of band).
//! - A software module with the metadata `chip` = `esp32c3` (and `downgrade=allowed` only for an operator downgrade), fed from the release bundle `just ddi-bundle hal_c3_ddi_tls <version>` writes to `tmp/ddi-bundle/`.
//! - An MQTT broker with a TLS listener whose certificate is issued by the CA in `DDI_CA_CERT` for the host in `MQTT_HOST`, a user named `DDI_CONTROLLER_ID` (client id bound to the username, no anonymous access) on which only the server principal may publish the nudge.
//!
//! # Environment variables (set at compile time)
//!
//! | Variable | Default | Description |
//! |---|---|---|
//! | `WIFI_SSID` | (required) | Wi-Fi network name |
//! | `WIFI_PASS` | `""` | Wi-Fi password |
//! | `MQTT_HOST` | (required) | MQTT broker IPv4 literal or hostname |
//! | `MQTTS_PORT` | `8883` | TLS port of the MQTT broker; an invalid value refuses the start (`MQTT_PORT` is the lab examples' plain port and is ignored here) |
//! | `MQTT_PASS` | unset | MQTT password of the device user; unset sends the username alone |
//! | `DDI_BASE_URL` | (required) | DDI base URL including the tenant, `https://<host>[:<port>]/DEFAULT` |
//! | `DDI_CA_CERT` | (required) | PEM file holding exactly one CA certificate, compiled in as the trust anchor; an absolute path, or one relative to the workspace root |
//! | `DDI_CONTROLLER_ID` | (required) | Device id `^[a-z0-9][a-z0-9-]{2,19}$`, also the MQTT username and client id |
//! | `DDI_TOKEN` | (required) | Target token, 32 to 64 lowercase hex; never logged |
//! | `FIRMWARE_VERSION` | (required) | `MAJOR.MINOR.PATCH` of this build; `just ddi-bundle` sets it |
//! | `NTP_SERVER` | `pool.ntp.org` | NTP server as `host` or `host:port` (port 123 by default); an IPv4 literal or a DNS name, no IPv6 |
//! | `DDI_DEMO_UNHEALTHY` | unset | `1` makes the health predicate always false, so the image is rolled back at the failure deadline; any other value is refused at startup |
//!
//! A missing or invalid value refuses the start with one `[app] refusing to start` line, and the device restarts after 5 s (a new image is then rolled back by the bootloader); `NTP_SERVER` is checked with the other values, before the boot is recorded.
//! `MQTT_CLIENT_ID` and `MQTT_USER` are ignored: the controller id is both.
//! `just` loads `.env` automatically (`set dotenv-load`); a shell export takes precedence over `.env`, so keep each key in one place.
//!
//! # Build, bundle and flash
//!
//! ```sh
//! just build-example hal_c3_ddi_tls
//! just ddi-bundle hal_c3_ddi_tls 1.0.0
//! just flash hal_c3_ddi_tls
//! ```

#![no_std]
#![no_main]

extern crate alloc;

use embassy_executor::Spawner;
use embassy_time::Instant;
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;
use rustyfarian_esp_hal_network::ota::ddi::Board;

#[path = "common/ddi_app.rs"]
mod ddi_app;
#[path = "common/env.rs"]
mod env;
#[path = "common/sntp.rs"]
mod sntp;

esp_bootloader_esp_idf::esp_app_desc!();

/// The board name the configData reports: fixed when the image is built, never provisioned.
const BOARD: &str = "c3-supermini";

const _: () = assert!(Board::is_valid(BOARD));

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());

    // 136 KiB, the ADR 028 estimate for the `mqtts://` session next to a DDI TLS session
    // (72 KiB plus 2 x 32 KiB), until the TLS heap and stack measurement (ADR 028) is done: 64 KiB in the RAM the bootloader leaves
    // behind (the C3 has about 64.8 KiB there) and 72 KiB in DRAM, so the main stack keeps more
    // DRAM than under the 104 KiB of `hal_c3_tls_acceptance`.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 72 * 1024);

    // The firmware owns the scheduler (ADR 021): started first, so the boot instant of the
    // health policy is taken before Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    let boot = Instant::now();

    ddi_app::run(
        spawner,
        boot,
        BOARD,
        ddi_app::Nudge::Tls,
        peripherals.WIFI,
        peripherals.FLASH,
        async |stack| {
            sntp::set_clock_and_keep_syncing(spawner, stack)
                .await
                .map_err(|e| alloc::format!("{e}"))
        },
    )
    .await
}
