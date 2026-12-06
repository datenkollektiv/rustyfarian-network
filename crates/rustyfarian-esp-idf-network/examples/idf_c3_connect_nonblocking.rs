//! Non-blocking Wi-Fi connect example for ESP32-C3.
//!
//! Demonstrates [`WiFiConfig::connect_nonblocking`]: [`WiFiManager::init`] returns
//! immediately after initiating association.
//! The firmware calls [`WiFiManager::wait_connected_timeout`] to block until the link is up.
//!
//! `WIFI_SSID` and `WIFI_PASS` must be set as environment variables **at build time**.
//! With [direnv](https://direnv.net/) and a populated `.envrc`, these are set automatically.
//!
//! # Components
//!
//! - ESP32-C3 development board
//! - USB cable
//!
//! # Build and Flash
//!
//! ```sh
//! WIFI_SSID="MyNetwork" WIFI_PASS="<your-password>" just build-example idf_c3_connect_nonblocking
//! ```
//!
//! ```sh
//! just flash idf_c3_connect_nonblocking
//! ```

use rustyfarian_esp_idf_network::wifi::{WiFiConfig, WiFiConfigExt, WiFiManager};

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use rustyfarian_esp_idf_network::nvs::{NvsHardware, NvsPartition, NvsProtection};

const SSID: &str = match option_env!("WIFI_SSID") {
    Some(s) => s,
    None => "",
};
// No literal fallback: an unset `WIFI_PASS` yields the `&str` type default (`""`),
// keeping CodeQL's hard-coded-credential query source-free.
fn password() -> &'static str {
    option_env!("WIFI_PASS").unwrap_or_default()
}

fn main() -> anyhow::Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("[app] start {} (esp-idf)", env!("CARGO_CRATE_NAME"));

    let peripherals = Peripherals::take()?;
    let sys_loop = EspSystemEventLoop::take()?;
    let nvs = NvsPartition::open(NvsHardware::new(), NvsProtection::Plaintext)?;

    let config = WiFiConfig::new(SSID, password())
        .connect_nonblocking()
        .with_peripherals(peripherals.modem, sys_loop, nvs.esp_partition());
    let wifi = WiFiManager::init(config)?;

    let ip = wifi.wait_connected_timeout(30_000)?;
    log::info!("Wi-Fi connected — IP: {}", ip);

    Ok(())
}
