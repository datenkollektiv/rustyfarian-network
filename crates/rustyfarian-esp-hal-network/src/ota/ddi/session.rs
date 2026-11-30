//! The TLS session of the esp-hal DDI transport: an `mbedtls-rs` client session over [`EntropyGate`] around the TCP socket (ADR 028).
//!
//! [`TlsConnection`] is the second [`DdiConnection`] next to the plain TCP socket, so the request path and the artifact download run the same code over it.
//! One connection serves one connect: [`TlsConnection::new`] takes the Mbed TLS instance from [`tls::reference`], parses the compiled-in trust anchor and sets the server name, all before the TCP connect.
//! The server certificate must chain to that anchor and name the configured host, with TLS 1.2 as the floor; there is no way to switch a check off.
//! Nothing is read or written before one explicit handshake succeeded, so no request byte, the token included, leaves on a session that did not verify the server.
//!
//! The rules without I/O (the server name, the reading of the verify result, the error mapping) are `juggler::ota::ddi::{ServerName, VerifyResult, TlsFailure}`, host-tested there; this file only performs them.
//! The transport maps the cases before the connect through `TlsFailure`; a failed handshake takes the transport's generic connect-error arm (`ServerUnreachable` as well), and `TlsFailure` only names it in the log.
//! It has no host test, because Mbed TLS builds only for the bare-metal targets; the hardware acceptance (`hal_*_tls_acceptance`) covers it on the ESP32-C3, ESP32-C6 and ESP32-S3.
//! [`tls_acceptance_probe`] is the entry point of that acceptance run.

use alloc::vec;
use core::fmt;

use embassy_net::tcp::TcpSocket;
use embassy_net::{IpEndpoint, Stack};
use embassy_time::{with_timeout, Instant};
use embedded_io_async::ErrorKind;
use juggler::ota::ddi::{tls_clock_gate, ServerName, TlsFailure, TrustAnchor, VerifyResult};
use mbedtls_rs::{Session, SessionError};

use super::resolve::{resolve, ResolveError};
use crate::ota::manager::{to_embassy, DdiConnection};
use crate::tls::{self, wall_clock_secs, EntropyGate, TlsUnavailable};

/// Receive buffer of the acceptance probe's socket, as the request socket of the transport.
const PROBE_RX_BYTES: usize = 2048;
/// Transmit buffer of the acceptance probe's socket, as the request socket of the transport.
const PROBE_TX_BYTES: usize = 1024;
/// How long the acceptance probe waits for its close-notify, and then for its RST, to leave.
const PROBE_CLOSE_WAIT: embassy_time::Duration = embassy_time::Duration::from_millis(500);

// The flag values `juggler` names are the ones of this Mbed TLS build.
const _: () = assert!(VerifyResult::EXPIRED == mbedtls_rs::sys::MBEDTLS_X509_BADCERT_EXPIRED);
const _: () = assert!(VerifyResult::NOT_YET_VALID == mbedtls_rs::sys::MBEDTLS_X509_BADCERT_FUTURE);
const _: () =
    assert!(VerifyResult::NAME_MISMATCH == mbedtls_rs::sys::MBEDTLS_X509_BADCERT_CN_MISMATCH);
const _: () =
    assert!(VerifyResult::NOT_TRUSTED == mbedtls_rs::sys::MBEDTLS_X509_BADCERT_NOT_TRUSTED);

/// Logs why a TLS connect did not start and hands the case back; nothing was sent.
fn not_started(failure: TlsFailure, detail: impl fmt::Display) -> TlsFailure {
    log::error!("DDI TLS not started ({}): {}", failure, detail);
    failure
}

/// The TLS server name of `host`, the configured host of the endpoint: a NUL-terminated copy for Mbed TLS, which checks the certificate against it and sends it as SNI.
///
/// A host that cannot be a server name (an IPv6 literal, a forbidden character) is logged by its case and is [`TlsFailure::ServerName`].
pub(crate) fn server_name(host: &str) -> Result<ServerName, TlsFailure> {
    ServerName::new(host).map_err(|e| not_started(TlsFailure::ServerName, e))
}

/// Logs one ERROR when the entropy source was lost, after a TLS exchange failed: the gate then refused the I/O of the session, and the error it reported does not say so.
pub(crate) fn note_entropy_loss() {
    if tls::entropy_lost() {
        log::error!(
            "DDI TLS: the entropy source (the radio) was lost; every TLS connect is refused until the reset"
        );
    }
}

/// Why [`TlsConnection`]'s connect failed; only logged, and read by the acceptance probe.
#[derive(Debug, Clone, Copy)]
pub(crate) enum TlsConnectError {
    /// The wall clock was not set right before the connect; nothing was connected.
    ClockNotSet,
    /// The TCP connect failed; no TLS byte was sent.
    Tcp(embassy_net::tcp::ConnectError),
    /// The TLS handshake failed: the error of the session and the Mbed TLS verify result read right after it.
    Handshake {
        error: SessionError,
        verify: VerifyResult,
    },
}

/// One TLS connection of the DDI transport: an Mbed TLS client session over [`EntropyGate`] around `socket`.
///
/// It borrows the socket, so the caller closes or aborts the socket once the connection is dropped; dropping the connection frees the Mbed TLS state of the session (the two record buffers included).
pub(crate) struct TlsConnection<'a, 's> {
    session: Session<'a, EntropyGate<&'a mut TcpSocket<'s>>>,
    /// The server name, for the log.
    host: &'a str,
    /// One handshake succeeded and the session was neither closed nor aborted; reads and writes are refused otherwise.
    ready: bool,
    /// `connect` passes the TLS clock gate first; only the acceptance probe switches it off.
    clock_gated: bool,
    /// `connect` was refused by the clock gate.
    clock_refused: bool,
}

impl<'a, 's> TlsConnection<'a, 's> {
    /// The session of one connect on the unconnected `socket`; nothing is sent.
    ///
    /// It takes the Mbed TLS instance from [`tls::reference`] (ADR 028: before every connect), and [`tls::client_session`] parses `anchor` as the only trusted CA and sets `name` as the server name.
    /// The three checks are spelled out rather than left to the upstream defaults: the certificate is required and verified, the name is checked, and TLS 1.2 is the floor (TLS 1.3 is used when the server offers it).
    /// A refusal is logged by its case; the caller maps it with `TlsFailure::transport_error` or `TlsFailure::download_error`.
    pub(crate) fn new(
        socket: &'a mut TcpSocket<'s>,
        anchor: TrustAnchor,
        name: &'a ServerName,
    ) -> Result<Self, TlsFailure> {
        let tls = tls::reference().map_err(|e| match e {
            TlsUnavailable::NoEntropy => not_started(
                TlsFailure::NoEntropy,
                "the radio is off, or the entropy source was lost earlier",
            ),
            TlsUnavailable::InstanceTaken => not_started(
                TlsFailure::InstanceTaken,
                "the app created the one Mbed TLS instance itself",
            ),
        })?;
        let session = tls::client_session(tls, socket, &anchor, name)
            .map_err(|e| not_started(TlsFailure::Setup, e))?;
        Ok(Self {
            session,
            host: name.as_str(),
            ready: false,
            clock_gated: true,
            clock_refused: false,
        })
    }

    /// Lets `connect` run with the wall clock unset, so Mbed TLS itself must refuse the certificate; for the acceptance probe only.
    fn without_clock_gate(mut self) -> Self {
        self.clock_gated = false;
        self
    }

    /// Whether `connect` was refused because the wall clock was not set; the transport reports it as its clock error rather than as an unreachable server.
    pub(crate) fn clock_refused(&self) -> bool {
        self.clock_refused
    }

    /// The TCP socket under the session, for the connect and the abort only; all I/O goes through the session and its gate.
    fn socket(&mut self) -> &mut TcpSocket<'s> {
        self.session.stream().inner()
    }

    /// The Mbed TLS verify result of the last handshake: clear after an accepted certificate, the refusal flags after a refused one.
    pub(crate) fn verify_result(&self) -> VerifyResult {
        VerifyResult::new(self.session.tls_verification_details())
    }

    /// Sends the TLS close-notify, best effort; the caller bounds the wait and closes the socket afterwards.
    ///
    /// The connection takes no I/O afterwards, also when the caller drops this future early.
    pub(crate) async fn close(&mut self) {
        if self.ready {
            self.ready = false;
            let _ = self.session.close().await;
        }
    }

    /// The TLS clock gate of `connect`, unless the acceptance probe switched it off; a refusal is latched for [`clock_refused`](Self::clock_refused).
    fn pass_clock_gate(&mut self) -> Result<(), TlsConnectError> {
        if self.clock_gated && tls_clock_gate(wall_clock_secs()).is_err() {
            self.clock_refused = true;
            log::error!(
                "DDI TLS connect to {} refused: the wall clock is not set any more",
                self.host
            );
            return Err(TlsConnectError::ClockNotSet);
        }
        Ok(())
    }

    /// Refuses I/O without a successful handshake.
    ///
    /// The upstream `read`, `write` and `flush` each start a handshake of their own when none succeeded, which would retry a failed one implicitly; this keeps every byte behind the one explicit handshake of `connect`.
    fn check_ready(&self) -> Result<(), SessionError> {
        if self.ready {
            Ok(())
        } else {
            Err(SessionError::Io(ErrorKind::NotConnected))
        }
    }
}

impl DdiConnection for TlsConnection<'_, '_> {
    type ConnectError = TlsConnectError;

    /// The TCP connect, then the TLS handshake with the certificate and name checks; the caller bounds both with one wait.
    ///
    /// A failed handshake logs the Mbed TLS verify result and the wall clock reading at that moment, so a `notAfter` refusal (`expired`), a `notBefore` refusal (`not_yet_valid`) and an unset clock (`no_verdict`, wall clock `None`) read differently.
    /// A handshake that failed before the server certificate arrived reads `none`.
    ///
    /// The clock gate is passed again here, before the TCP connect and before the handshake: the transport checked it before waits (the socket buffers, the name lookup) during which the app can replace the clock, and the TCP connect is one more.
    /// The handshake reads the clock through the wall clock hook, which yields no date below the floor, so a clock replaced during the handshake fails the certificate check; that failure is reported as the clock refusal too.
    async fn connect(&mut self, endpoint: IpEndpoint) -> Result<(), TlsConnectError> {
        self.pass_clock_gate()?;
        TcpSocket::connect(self.socket(), endpoint)
            .await
            .map_err(TlsConnectError::Tcp)?;
        self.pass_clock_gate()?;
        let handshake_started = Instant::now();
        match self.session.connect().await {
            Ok(()) => {
                self.ready = true;
                log::info!(
                    "[ota] DDI TLS: handshake with {} done ({:?}) in {} ms",
                    self.host,
                    self.session.tls_version(),
                    handshake_started.elapsed().as_millis()
                );
                Ok(())
            }
            Err(error) => {
                // Read before any other session call, so it is the result of this handshake.
                let verify = self.verify_result();
                // The gate's refusal arrives as a plain I/O error kind, so the latch tells the cases apart.
                let failure = if tls::entropy_lost() {
                    TlsFailure::EntropyLost
                } else {
                    TlsFailure::Handshake
                };
                log::error!(
                    "DDI TLS handshake with {} failed ({}): {}, verify result {}, wall clock {:?}",
                    self.host,
                    failure,
                    error,
                    verify,
                    wall_clock_secs()
                );
                if self.clock_gated && tls_clock_gate(wall_clock_secs()).is_err() {
                    self.clock_refused = true;
                }
                Err(TlsConnectError::Handshake { error, verify })
            }
        }
    }

    /// Aborts the TCP socket with a RST and waits for it to leave; no TLS alert is sent, and the connection takes no I/O afterwards.
    async fn abort(&mut self) {
        self.ready = false;
        let socket = self.socket();
        TcpSocket::abort(socket);
        let _ = TcpSocket::flush(socket).await;
    }
}

impl embedded_io_async::ErrorType for TlsConnection<'_, '_> {
    type Error = SessionError;
}

impl embedded_io_async::Read for TlsConnection<'_, '_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, SessionError> {
        self.check_ready()?;
        self.session.read(buf).await
    }
}

impl embedded_io_async::Write for TlsConnection<'_, '_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, SessionError> {
        self.check_ready()?;
        self.session.write(buf).await
    }

    async fn flush(&mut self) -> Result<(), SessionError> {
        self.check_ready()?;
        self.session.flush().await
    }
}

/// Not API: how one [`tls_acceptance_probe`] call ended.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsAcceptanceOutcome {
    /// The handshake succeeded: the certificate chains to the anchor, names the host and is inside its validity window.
    Accepted,
    /// The TCP connect succeeded and the handshake failed; `error_code` and `verify_result` say why.
    Refused,
    /// No session was created: the host cannot be a server name, the radio is off, the app holds the Mbed TLS instance, or the session setup failed.
    /// The name lookup runs first, so with the radio off only an IPv4 literal gets here; a DNS name ends as `Unreachable` or `TimedOut`.
    NotStarted,
    /// The name lookup or the TCP connect failed.
    Unreachable,
    /// The name lookup, or the TCP connect with the handshake, outlasted the timeout.
    TimedOut,
}

/// Not API: what one [`tls_acceptance_probe`] call saw.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsAcceptanceReport {
    /// How the probe ended.
    pub outcome: TlsAcceptanceOutcome,
    /// The wall clock reading right before the connect, the one the Mbed TLS wall clock hook hands out; `None` until `set_wall_clock`.
    pub wall_clock_secs: Option<u64>,
    /// Whether the TLS clock gate would let the transport connect with that reading; the probe connects either way.
    pub clock_gate_open: bool,
    /// The Mbed TLS error code of a failed handshake; `None` for an I/O error and for every other outcome.
    pub error_code: Option<i32>,
    /// The Mbed TLS verify result (`MBEDTLS_X509_BADCERT_*` flags): 0 once accepted, the flags of a refusal, `u32::MAX` when Mbed TLS gave no verdict or no handshake ran.
    pub verify_result: u32,
    /// The entropy latch after the probe.
    pub entropy_lost: bool,
}

/// Not API: the acceptance probe of the TLS session (ADR 028), for the `hal_*_tls_acceptance` bench images.
///
/// It resolves `host`, connects to `port` and runs the TLS handshake of the transport's own session code against `anchor`, then closes; it sends no request and no token.
/// It does not pass the TLS clock gate, which is the point: with the wall clock unset it reaches X.509 verification, where Mbed TLS itself must refuse the certificate.
/// With `set_wall_clock` set it shows the in-window acceptance and the `notBefore` and `notAfter` refusals the same way; the failed handshake also logs the verify result.
/// The name lookup waits at most `timeout`, and so do the TCP connect and the handshake together.
/// It takes two record buffers of heap like every TLS session.
#[doc(hidden)]
pub async fn tls_acceptance_probe(
    stack: Stack<'static>,
    host: &str,
    port: u16,
    anchor: TrustAnchor,
    timeout: core::time::Duration,
) -> TlsAcceptanceReport {
    let wall_clock = wall_clock_secs();
    let report = |outcome, error_code, verify_result| {
        let report = TlsAcceptanceReport {
            outcome,
            wall_clock_secs: wall_clock,
            clock_gate_open: tls_clock_gate(wall_clock).is_ok(),
            error_code,
            verify_result,
            entropy_lost: tls::entropy_lost(),
        };
        log::info!("[ota] DDI TLS acceptance probe: {:?}", report);
        report
    };
    let no_handshake = |outcome| report(outcome, None, VerifyResult::NO_VERDICT);

    let Ok(name) = server_name(host) else {
        return no_handshake(TlsAcceptanceOutcome::NotStarted);
    };
    let address = match resolve(stack, host, timeout).await {
        Ok(address) => address,
        Err(ResolveError::Timeout) => return no_handshake(TlsAcceptanceOutcome::TimedOut),
        Err(ResolveError::Unreachable) => return no_handshake(TlsAcceptanceOutcome::Unreachable),
    };
    let mut rx = vec![0u8; PROBE_RX_BYTES];
    let mut tx = vec![0u8; PROBE_TX_BYTES];
    let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);

    let (outcome, error_code, verify_result) = {
        let Ok(connection) = TlsConnection::new(&mut socket, anchor, &name) else {
            return no_handshake(TlsAcceptanceOutcome::NotStarted);
        };
        let mut connection = connection.without_clock_gate();
        let connected = with_timeout(
            to_embassy(timeout),
            connection.connect(IpEndpoint::new(address, port)),
        )
        .await;
        match connected {
            Ok(Ok(())) => {
                let verify = connection.verify_result();
                let _ = with_timeout(PROBE_CLOSE_WAIT, connection.close()).await;
                (TlsAcceptanceOutcome::Accepted, None, verify.flags())
            }
            // Not reached: the probe switched the clock gate off above.
            Ok(Err(TlsConnectError::ClockNotSet)) => (
                TlsAcceptanceOutcome::NotStarted,
                None,
                VerifyResult::NO_VERDICT,
            ),
            Ok(Err(TlsConnectError::Tcp(e))) => {
                log::error!("DDI TLS acceptance probe: TCP connect failed: {:?}", e);
                (
                    TlsAcceptanceOutcome::Unreachable,
                    None,
                    VerifyResult::NO_VERDICT,
                )
            }
            Ok(Err(TlsConnectError::Handshake { error, verify })) => {
                let code = match error {
                    SessionError::MbedTls(e) => Some(e.code()),
                    SessionError::Io(_) => None,
                };
                (TlsAcceptanceOutcome::Refused, code, verify.flags())
            }
            Err(_) => (
                TlsAcceptanceOutcome::TimedOut,
                None,
                VerifyResult::NO_VERDICT,
            ),
        }
    };
    socket.abort();
    let _ = with_timeout(PROBE_CLOSE_WAIT, socket.flush()).await;
    report(outcome, error_code, verify_result)
}
