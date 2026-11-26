//! The TLS stack every TLS session of this crate shares (ADR 028, D8): the one Mbed TLS instance, its random number generator, the gate in front of a session's socket and the wall clock.
//!
//! The DDI transport's `https://` session (`ota::ddi`) and the MQTT client's `mqtts://` session (`mqtt`, `mqtt-tls`) take all of it from here, so a firmware without OTA builds the same session.
//! The rules without I/O (the trust anchor, the server name, the clock floor, the verify result) are `juggler::tls`.
//!
//! [`set_wall_clock`] is the clock source of this tier: it has no wall clock of its own, so the app hands the Unix time in, and until then every TLS connect is refused.
//! The ESP-IDF tier reads the system clock instead, which the app's SNTP sets; this function is the named ADR 022 gap for that.
//!
//! Enabled by the `tls` feature (`ota-ddi` and `mqtt-tls` enable it); it builds Mbed TLS from source and needs `CLANG_PATH` (ADR 028).

mod clock;
#[cfg(all(
    feature = "tls",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32",
        feature = "esp32s3"
    )
))]
mod instance;

#[cfg(feature = "tls")]
pub use clock::set_wall_clock;
#[cfg(all(
    feature = "tls",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32",
        feature = "esp32s3"
    )
))]
pub(crate) use clock::wall_clock_secs;
#[cfg(all(
    feature = "ota-ddi",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32",
        feature = "esp32s3"
    )
))]
pub(crate) use instance::GateError;
#[cfg(all(
    feature = "mqtt-tls",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32",
        feature = "esp32s3"
    )
))]
pub(crate) use instance::SetupError;
#[cfg(all(
    feature = "tls",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32",
        feature = "esp32s3"
    )
))]
pub(crate) use instance::{client_session, entropy_lost, reference, EntropyGate, TlsUnavailable};
