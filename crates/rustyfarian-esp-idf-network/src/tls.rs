//! The TLS rules of this tier that the DDI transport and the `mqtts://` session share (ADR 028, D8).
//!
//! The policy itself (the trust anchor, the server name, the clock floor) is `juggler::tls`; this module only reads what the image and the clock say.

use std::time::{SystemTime, UNIX_EPOCH};

/// Whether this image can verify a server certificate in full.
///
/// mbedTLS checks the validity dates only with `CONFIG_MBEDTLS_HAVE_TIME_DATE`, which ESP-IDF leaves off by default, and `CONFIG_ESP_TLS_SKIP_SERVER_CERT_VERIFY` is a test-only switch no TLS image may carry.
/// Without the first, or with the second, a TLS session (`https://` DDI, `mqtts://`) is refused rather than served with a weaker check.
pub(crate) const TLS_AVAILABLE: bool =
    cfg!(esp_idf_mbedtls_have_time_date) && !cfg!(esp_idf_esp_tls_skip_server_cert_verify);

/// The raw clock reading in seconds since the Unix epoch, set or not, for the TLS clock gate, which applies the floor (`juggler::tls::clock_is_set`) itself; `None` only for a clock before 1970.
pub(crate) fn wall_clock_secs() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}
