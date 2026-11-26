//! The link probe of the TLS stack (ADR 028): [`tls_link_probe`] stays until the `hal_*_tls_link` examples are removed.
//!
//! The stack itself (the Mbed TLS instance, its generator and the gate in front of the socket) is `crate::tls`, shared with every other TLS session.

use crate::tls::{entropy_lost, reference, EntropyGate, GateError};

/// A stream that is never connected, for [`tls_link_probe`].
struct Unconnected;

impl embedded_io_async::ErrorType for Unconnected {
    type Error = embedded_io_async::ErrorKind;
}

impl embedded_io_async::Read for Unconnected {
    async fn read(&mut self, _buf: &mut [u8]) -> Result<usize, Self::Error> {
        Err(embedded_io_async::ErrorKind::NotConnected)
    }
}

impl embedded_io_async::Write for Unconnected {
    async fn write(&mut self, _buf: &[u8]) -> Result<usize, Self::Error> {
        Err(embedded_io_async::ErrorKind::NotConnected)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Err(embedded_io_async::ErrorKind::NotConnected)
    }
}

/// Not API: what one [`tls_link_probe`] call saw.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsLinkReport {
    /// The Mbed TLS instance was handed out (the radio runs and the latch is clear).
    pub instance: bool,
    /// Mbed TLS drew 32 bytes through its generator callback (`psa_generate_random`).
    pub drew: bool,
    /// The latch after the draw.
    pub entropy_lost: bool,
    /// A write through the gate was refused by the gate, not by the stream.
    pub output_refused: bool,
}

/// Not API: the link probe of ADR 028, removed with the `hal_*_tls_link` examples now that the TLS session passed its hardware acceptance.
///
/// It asks for the Mbed TLS instance, lets Mbed TLS draw from the generator through its own callback, writes one byte through the gate and reports what happened.
/// With the radio off the draw still runs (once an earlier call created the instance), so it sets the latch for good.
/// It also keeps the calls a client session makes in the image, so the build fails at link time when a C library symbol of Mbed TLS is missing or defined twice; that code never runs.
#[doc(hidden)]
pub async fn tls_link_probe() -> TlsLinkReport {
    use embedded_io_async::Write;
    use mbedtls_rs::{Certificate, ClientSessionConfig, Session, SessionConfig, X509};

    let tls = reference().ok();
    let mut seed = [0u8; 32];
    // SAFETY: plain C calls; the buffer is valid for the length passed.
    let drew = unsafe {
        mbedtls_rs::sys::psa_crypto_init() == 0
            && mbedtls_rs::sys::psa_generate_random(seed.as_mut_ptr(), seed.len()) == 0
    };
    let output_refused =
        EntropyGate::new(Unconnected).write(&[0]).await == Err(GateError::EntropyLost);

    if let Some(tls) = tls.filter(|_| core::hint::black_box(false)) {
        let config = SessionConfig::Client(ClientSessionConfig {
            ca_chain: Certificate::new(X509::PEM(c"")).ok(),
            server_name: Some(c"unconnected.invalid"),
            ..ClientSessionConfig::new()
        });
        if let Ok(mut session) = Session::new(tls, EntropyGate::new(Unconnected), &config) {
            let mut byte = [0u8; 1];
            let _ = session.connect().await;
            let _ = session.tls_verification_details();
            let _ = session.write(&byte).await;
            let _ = session.flush().await;
            let _ = session.read(&mut byte).await;
            let _ = session.close().await;
        }
    }
    TlsLinkReport {
        instance: tls.is_some(),
        drew,
        entropy_lost: entropy_lost(),
        output_refused,
    }
}
