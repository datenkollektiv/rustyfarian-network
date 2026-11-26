//! Bench image of the esp-hal TLS hardware acceptance on the ESP32-C3 Super Mini (ADR 028, slice S1c): the TLS acceptance checks, then the DDI client over `https://`.
//!
//! The checks are `examples/common/tls_acceptance.rs` (the list and the expected verdicts are in its module docs); the DDI body is `examples/common/ddi_app.rs`, shared with `hal_c3_ddi`.
//! One boot runs the date, clock-unset and name cases against the lab proxy, the production JSON exchange with a request body over the 2 KiB outgoing TLS record, and then the DDI runtime, which downloads an assigned image over `https://`, verifies and activates it and reboots into it.
//! It logs one `[accept] <check>: PASS|FAIL|SKIP` line per check and one `[accept] TLS acceptance: PASS|FAIL|INCOMPLETE` summary.
//!
//! # Bench only
//!
//! It is never a release image: the acceptance checks run on every boot that is not the health check of a downloaded image.
//! The wall clock comes from `DDI_WALL_CLOCK_SECS`, a value fixed when the image is built, because this tier has no SNTP yet; a release image takes it from a time source.
//! The token is compiled into the image: never flash it outside the lab.
//!
//! # Lab setup
//!
//! ```sh
//! just ddi-lab-ca <dns-name> <ipv4>
//! DDI_LAB_PROXY_PORT=8443 just ddi-proxy-tls valid-dns
//! DDI_LAB_PROXY_PORT=8444 just ddi-proxy-tls wrong-host
//! DDI_LAB_PROXY_PORT=8445 just ddi-proxy-tls wrong-ca
//! ```
//!
//! Each proxy runs in its own terminal, one per leaf named in `DDI_TLS_PROBE_LEAVES`; the base URL's proxy serves a leaf the device accepts.
//! For the `deployment` and `feedback-over-2k` checks and the download, assign a set before the boot: `just ddi-bundle hal_c3_tls_acceptance <version>`, `just ddi-publish …` and `just ddi-assign …`.
//!
//! # Environment variables (set at compile time)
//!
//! | Variable | Default | Description |
//! |---|---|---|
//! | `WIFI_SSID` | (required) | Wi-Fi network name |
//! | `WIFI_PASS` | `""` | Wi-Fi password |
//! | `MQTT_HOST` | (required) | MQTT broker IPv4 literal or hostname |
//! | `MQTT_PORT` | `1883` | MQTT broker port; an invalid value falls back to 1883 with a warning |
//! | `MQTT_PASS` | unset | MQTT password of the device user; unset sends the username alone |
//! | `DDI_BASE_URL` | (required) | `https://<dns-name or ipv4>:<port>/DEFAULT`, the lab proxy with an accepted leaf |
//! | `DDI_CA_CERT` | (required) | PEM file of the lab CA (`tmp/ddi-lab-ca/ca.pem`), compiled in as the trust anchor; an absolute path, or one relative to the workspace root |
//! | `DDI_WALL_CLOCK_SECS` | (required) | Unix time in seconds, inside the lab leaves' windows; build with `DDI_WALL_CLOCK_SECS=$(date +%s)` |
//! | `DDI_TLS_PROBE_LEAVES` | unset | Extra lab proxies, `<port>:<leaf>` separated by commas, e.g. `8444:wrong-host,8445:wrong-ca` |
//! | `DDI_CONTROLLER_ID` | (required) | Device id `^[a-z0-9][a-z0-9-]{2,19}$`, also the MQTT username and client id |
//! | `DDI_TOKEN` | (required) | Target token, 32 to 64 lowercase hex; never logged |
//! | `FIRMWARE_VERSION` | (required) | `MAJOR.MINOR.PATCH` of this build |
//! | `DDI_DEMO_UNHEALTHY` | unset | `1` makes the health predicate always false, so the image is rolled back at the failure deadline |
//!
//! A missing or invalid value refuses the start with one `[app] refusing to start` line, and the device restarts after 5 s.
//!
//! # Build
//!
//! ```sh
//! DDI_WALL_CLOCK_SECS=$(date +%s) just build-example hal_c3_tls_acceptance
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
#[path = "common/tls_acceptance.rs"]
mod tls_acceptance;

esp_bootloader_esp_idf::esp_app_desc!();

/// The board name the configData reports: fixed when the image is built, never provisioned.
const BOARD: &str = "c3-supermini";

const _: () = assert!(Board::is_valid(BOARD));

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());

    // The heap of `hal_c3_ddi`: 72 KiB plus 32 KiB for one TLS session; the checks log the free
    // heap after each one for the measurement of the acceptance run.
    esp_alloc::heap_allocator!(size: 104 * 1024);

    // The firmware owns the scheduler (ADR 021): started first, so the boot instant of the
    // health policy is taken before Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    let boot = Instant::now();

    ddi_app::run(
        spawner,
        boot,
        BOARD,
        ddi_app::Nudge::Plain,
        peripherals.WIFI,
        peripherals.FLASH,
        async |stack| tls_acceptance::Acceptance::from_build()?.run(stack).await,
    )
    .await
}
