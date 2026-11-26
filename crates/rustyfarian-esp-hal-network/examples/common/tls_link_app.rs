//! The body of the `hal_*_tls_link` examples: the link probe of the esp-hal TLS stack (ADR 028).

use esp_hal::peripherals::WIFI;
use esp_radio::wifi::{ControllerConfig, WifiController};
use rustyfarian_esp_hal_network::ota::ddi::{tls_link_probe, TlsLinkReport};

/// With the radio on: the instance is handed out, Mbed TLS draws true random bytes, the gate lets I/O through.
const WITH_RADIO: TlsLinkReport = TlsLinkReport {
    instance: true,
    drew: true,
    entropy_lost: false,
    output_refused: false,
};

/// After the Wi-Fi controller is dropped: no instance, the draw of Mbed TLS sets the latch, the gate refuses I/O.
const WITHOUT_RADIO: TlsLinkReport = TlsLinkReport {
    instance: false,
    drew: true,
    entropy_lost: true,
    output_refused: true,
};

/// Runs the probe with the radio on, drops the Wi-Fi controller and runs it again, then logs one `TLS-LINK` line.
///
/// The second half is sequential: it does not cover a controller dropped while a draw is running.
pub async fn run(wifi: WIFI<'static>) -> ! {
    let radio = WifiController::new(wifi, ControllerConfig::default());
    let radio_started = radio.is_ok();
    let with_radio = tls_link_probe().await;

    drop(radio);
    let without_radio = tls_link_probe().await;

    let verdict = if radio_started && with_radio == WITH_RADIO && without_radio == WITHOUT_RADIO {
        "PASS"
    } else {
        "FAIL"
    };
    loop {
        log::info!(
            "[app] TLS-LINK radio_started={radio_started} with_radio={with_radio:?} without_radio={without_radio:?} {verdict}"
        );
        embassy_time::Timer::after(embassy_time::Duration::from_secs(5)).await;
    }
}
