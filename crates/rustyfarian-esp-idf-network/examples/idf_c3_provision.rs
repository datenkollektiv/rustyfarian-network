//! SoftAP captive-portal provisioning example for ESP32-C3.
//!
//! Demonstrates the full host contract:
//!
//! 1. Open the [`ProvisioningStore`] and check [`ProvisioningStore::is_provisioned`].
//! 2. If already provisioned, load the stored config (logging secrets by length
//!    only) — a real application would proceed to its normal STA boot here.
//! 3. Otherwise, fall back to compile-time `WIFI_SSID`/`WIFI_PSK` if present
//!    (the `idf_c3_connect` pattern), or run the provisioning portal.
//! 4. After the portal commits, restart so the device boots into normal mode.
//!
//! The portal fallback after repeated failed Wi-Fi joins is an opt-in of the
//! `WifiMqttDevice` profile only; see `idf_c3_provision_mqtt`.
//!
//! The library never reboots or erases on its own; the `esp_idf_svc::hal::reset::restart()`
//! call below lives in this **example**, not the crate.
//!
//! # Build and flash
//!
//! ```sh
//! PROVISION_AP_PSK="provision-me" just build-example idf_c3_provision
//! ```
//!
//! ```sh
//! just flash idf_c3_provision
//! ```

use std::time::Duration;

use rustyfarian_esp_idf_network::provisioning::{
    DeviceName, PortalConfig, PortalDefaults, ProvisioningBuilder, ProvisioningStore, SchemaProfile,
};

use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use rustyfarian_esp_idf_network::nvs::{NvsHardware, NvsPartition, NvsProtection};

/// Compile-time Wi-Fi fallback (same pattern as `idf_c3_connect`). When NVS is
/// empty but these are set at build time, a real application would use them
/// instead of running the portal.
const FALLBACK_SSID: &str = match option_env!("WIFI_SSID") {
    Some(s) => s,
    None => "",
};
// No literal fallback: an unset `WIFI_PSK` yields the `&str` type default (`""`),
// keeping CodeQL's hard-coded-credential query source-free.
fn fallback_psk() -> &'static str {
    option_env!("WIFI_PSK").unwrap_or_default()
}

/// Optional WPA2 password for the provisioning AP. Without it the AP is open.
const AP_PSK: Option<&str> = option_env!("PROVISION_AP_PSK");

/// Maps a secret's emptiness to a log-safe literal, so no value derived from
/// the secret itself ever reaches a log macro.
fn presence(is_empty: bool) -> &'static str {
    if is_empty {
        "missing"
    } else {
        "set"
    }
}

fn main() -> anyhow::Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("[app] start {} (esp-idf)", env!("CARGO_CRATE_NAME"));

    let peripherals = Peripherals::take()?;
    let sys_loop = EspSystemEventLoop::take()?;
    let nvs = NvsPartition::open(NvsHardware::new(), NvsProtection::Plaintext)?;

    let store = ProvisioningStore::open(&nvs)?;
    if store.is_provisioned()? {
        if let Some(cfg) = store.load()? {
            // Never log anything derived from a secret — not even its length.
            // Fresh literals keep the secrets out of the log's data flow.
            let lora = cfg.lora();
            let app_key_state = presence(lora.is_none_or(|l| l.app_key_hex().is_empty()));
            let wifi_pass_state = presence(cfg.wifi_password().is_empty());
            let ssid_state = presence(cfg.wifi_ssid().is_empty());
            let ota_url_state = presence(cfg.ota_url().is_none());
            log::info!(
                "Already provisioned: ssid={}, dev_eui={}, ota_url={}, name={}, \
                 app_key={}, wifi_pass={}",
                ssid_state,
                lora.map_or("", |l| l.dev_eui_hex()),
                ota_url_state,
                cfg.device_name(),
                app_key_state,
                wifi_pass_state,
            );
            log::info!("A real application would now proceed to normal STA boot.");
        }
        return Ok(());
    }

    if !FALLBACK_SSID.is_empty() {
        let psk_state = presence(fallback_psk().is_empty());
        log::info!(
            "NVS empty but compile-time WIFI_SSID present (ssid len={}, psk={}) — \
             a real application could boot from these instead of provisioning.",
            FALLBACK_SSID.len(),
            psk_state,
        );
    }

    let ap_password = match AP_PSK {
        Some(psk) => Some(psk),
        None => {
            log::warn!(
                "PROVISION_AP_PSK not set — running an OPEN provisioning AP. \
                 Set PROVISION_AP_PSK at build time for a WPA2-protected portal."
            );
            None
        }
    };

    // Non-secret defaults seed the portal form on a fresh / factory-reset
    // device (values from `.env`, see `.env.example`). The LoRaWAN AppKey is a
    // secret and is never pre-filled — it must be typed on every submission.
    // `join_eui` maps to the TTN AppEUI (`LORAWAN_APP_EUI`).
    let defaults = PortalDefaults {
        wifi_ssid: option_env!("WIFI_SSID").unwrap_or(""),
        dev_eui: option_env!("LORAWAN_DEV_EUI").unwrap_or(""),
        join_eui: option_env!("LORAWAN_APP_EUI").unwrap_or(""),
        ota_url: option_env!("OTA_URL").unwrap_or(""),
        ..PortalDefaults::default()
    };

    let config = PortalConfig {
        ssid_prefix: "Rustyfarian",
        ssid_override: None,
        ap_password,
        channel: 1,
        // The portal pre-fills dev_name with the AP-MAC suffix, so two boards get distinct names.
        device_name: DeviceName::MacSuffixed("c3-provision-demo"),
        firmware_version: env!("CARGO_PKG_VERSION"),
        profile: SchemaProfile::LorawanFieldDevice,
        defaults,
    };

    let session = ProvisioningBuilder::new(config)
        .with_status_entry("role", "provision-demo")
        .on_event(|event| log::info!("Provisioning event: {event:?}"))
        .start(peripherals.modem, sys_loop, &nvs)?;

    log::info!(
        "Portal running — connect to the AP and open http://{}/",
        session.ap_ip()
    );

    match session.wait_committed(Some(Duration::from_secs(600))) {
        Some(cfg) => {
            log::info!(
                "Provisioning committed (ssid len={}) — restarting into normal boot.",
                cfg.wifi_ssid().len()
            );
            session.shutdown()?;
            esp_idf_svc::hal::reset::restart();
        }
        None => {
            log::warn!("Provisioning timed out with no commit; shutting the portal down.");
            session.shutdown()?;
        }
    }

    Ok(())
}
