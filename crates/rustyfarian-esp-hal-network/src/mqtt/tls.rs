//! The `mqtts://` transport of the runner: an `mbedtls-rs` client session under `minimq`, over [`EntropyGate`] around the TCP socket (ADR 028, D8).
//!
//! `minimq` drops its `poll()` future whenever the live loop's `select3` picks a publish or a subscription instead, so a transport write can be cancelled at any await.
//! Mbed TLS keeps a record it could not send whole, and `mbedtls-rs` sends it before the next write; `minimq` then issues the cancelled bytes again, and they would go out twice.
//! [`MqttTlsStream`] keeps that case out of reach in two layers:
//!
//! * **Record fits:** a write first waits, without handing over a byte, until the TCP send buffer has room for a whole record ([`record_chunk`]), so Mbed TLS copies the record into the socket in the same poll and nothing stays suspended.
//! * **Latch:** [`IoGate`] marks a write open while Mbed TLS holds its bytes; a write left open by a cancelled future refuses every later read, write and flush, so the session ends instead of sending bytes twice.
//!
//! Nothing is read or written before one explicit handshake succeeded ([`MqttTlsStream::handshake`]), so no MQTT byte, the credentials included, leaves on a session that did not verify the broker.
//! The rules without I/O ([`record_chunk`], [`heap_admits`], [`heap_warn_due`], [`IoGate`]) are host-tested here; the stream builds only for the bare-metal targets.

/// Bytes of a TLS record beyond its plaintext that a write keeps free in the TCP send buffer: header, explicit nonce or IV, tag or MAC and padding.
///
/// The largest suite overhead is below 100 B; the margin keeps the record-fits rule independent of the negotiated suite.
pub(crate) const TLS_RECORD_OVERHEAD: usize = 256;

/// Largest plaintext of one outgoing record, the image-wide `ssl-out-content-len-2048` of `mbedtls-rs`.
pub(crate) const TLS_OUT_CONTENT_LEN: usize = 2048;

/// Shortest pause between two WARNs about a heap below the TLS reserve.
pub(crate) const HEAP_WARN_INTERVAL_MS: u64 = 60_000;

/// How much plaintext one write hands Mbed TLS: at most `len`, `max` and what leaves `overhead` free in a TCP send buffer with `free` bytes of room.
///
/// `None` while the room cannot take a record with any plaintext; the write then waits.
pub(crate) fn record_chunk(len: usize, free: usize, overhead: usize, max: usize) -> Option<usize> {
    if free <= overhead {
        return None;
    }
    Some(len.min(free - overhead).min(max))
}

/// Whether `free` bytes of heap admit an `mqtts://` attempt that needs `reserve`; a reserve of 0 admits every attempt.
pub(crate) fn heap_admits(free: usize, reserve: usize) -> bool {
    free >= reserve
}

/// Whether a heap refusal at `now_ms` is logged: the first one, and then one per [`HEAP_WARN_INTERVAL_MS`] after the last logged one at `last_ms`.
pub(crate) fn heap_warn_due(last_ms: Option<u64>, now_ms: u64) -> bool {
    match last_ms {
        None => true,
        Some(last) => now_ms.saturating_sub(last) >= HEAP_WARN_INTERVAL_MS,
    }
}

/// Why [`IoGate`] refused a read, write or flush.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IoRefusal {
    /// No handshake succeeded yet.
    NotReady,
    /// A write was cancelled while Mbed TLS held its bytes; the session must end.
    WriteInterrupted,
}

/// The I/O rule of one TLS session under `minimq`: nothing before the handshake, nothing after a write left open.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IoGate {
    /// One handshake succeeded.
    ready: bool,
    /// Mbed TLS took the bytes of a write that has not returned yet.
    write_open: bool,
}

impl IoGate {
    pub(crate) const fn new() -> Self {
        Self {
            ready: false,
            write_open: false,
        }
    }

    /// The handshake succeeded; I/O is admitted from now on.
    pub(crate) fn handshake_done(&mut self) {
        self.ready = true;
    }

    /// Checks one read, write or flush.
    ///
    /// A write left open is never cleared, so every later call is refused.
    pub(crate) fn admit(&self) -> Result<(), IoRefusal> {
        if self.write_open {
            Err(IoRefusal::WriteInterrupted)
        } else if !self.ready {
            Err(IoRefusal::NotReady)
        } else {
            Ok(())
        }
    }

    /// Checks one write and marks it open; the caller hands the bytes to Mbed TLS next.
    pub(crate) fn begin_write(&mut self) -> Result<(), IoRefusal> {
        self.admit()?;
        self.write_open = true;
        Ok(())
    }

    /// The write returned, with its count or an error.
    pub(crate) fn end_write(&mut self) {
        self.write_open = false;
    }
}

#[cfg(all(
    feature = "mqtt-tls",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32s3",
        feature = "esp32"
    )
))]
pub(crate) use stream::MqttTlsStream;

#[cfg(all(
    feature = "mqtt-tls",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32s3",
        feature = "esp32"
    )
))]
mod stream {
    use embassy_futures::select::select;
    use embassy_net::tcp::TcpSocket;
    use embassy_time::{Duration, Timer};
    use embedded_io_async::ErrorKind;
    use juggler::tls::VerifyResult;
    use mbedtls_rs::{Session, SessionError, TlsVersion};

    use super::{record_chunk, IoGate, IoRefusal, TLS_OUT_CONTENT_LEN, TLS_RECORD_OVERHEAD};
    use crate::tls::EntropyGate;

    /// How often a write re-checks the room in a TCP send buffer that is too full for a record.
    ///
    /// A full buffer also waits for the socket's write waker, but that waker never fires `Ready` once the socket has closed, so the poll is what notices a reset or a socket timeout.
    const ROOM_POLL: Duration = Duration::from_millis(10);

    /// The `minimq` transport of one `mqtts://` connection: an Mbed TLS client session over [`EntropyGate`] around the runner's socket.
    ///
    /// It borrows the socket, so the runner aborts the socket once the stream is dropped; dropping it frees the Mbed TLS state of the session (the two record buffers included).
    pub(crate) struct MqttTlsStream<'a> {
        session: Session<'a, EntropyGate<&'a mut TcpSocket<'static>>>,
        gate: IoGate,
    }

    impl<'a> MqttTlsStream<'a> {
        /// The stream of a session made by `crate::tls::client_session` on a connected socket; nothing is sent.
        pub(crate) fn new(session: Session<'a, EntropyGate<&'a mut TcpSocket<'static>>>) -> Self {
            Self {
                session,
                gate: IoGate::new(),
            }
        }

        /// The one TLS handshake of the stream, with the certificate and name checks; the caller bounds it.
        ///
        /// Not cancel-safe: a stream whose handshake was cancelled or failed is dropped, never used.
        pub(crate) async fn handshake(&mut self) -> Result<(), SessionError> {
            self.session.connect().await?;
            self.gate.handshake_done();
            Ok(())
        }

        /// The Mbed TLS verify result of the handshake: clear after an accepted certificate, the refusal flags after a refused one.
        pub(crate) fn verify_result(&self) -> VerifyResult {
            VerifyResult::new(self.session.tls_verification_details())
        }

        /// The negotiated TLS version, `None` before the handshake succeeded.
        pub(crate) fn tls_version(&self) -> Option<TlsVersion> {
            self.session.tls_version()
        }

        /// Checks one read, write or flush with the gate; a write left open is logged and ends the session.
        fn admit(&self) -> Result<(), SessionError> {
            self.gate.admit().map_err(refusal)
        }

        /// Waits until the TCP send buffer has room for a record with plaintext, and returns the room.
        ///
        /// Cancel-safe: it only looks at the socket and hands nothing over.
        async fn wait_for_room(&mut self) -> Result<usize, SessionError> {
            loop {
                // The gate is skipped on purpose: nothing is read or written here.
                let socket = self.session.stream().inner();
                if !socket.may_send() {
                    return Err(SessionError::Io(ErrorKind::NotConnected));
                }
                let free = socket.send_capacity().saturating_sub(socket.send_queue());
                if free > TLS_RECORD_OVERHEAD {
                    return Ok(free);
                }
                if free == 0 {
                    select(socket.wait_write_ready(), Timer::after(ROOM_POLL)).await;
                } else {
                    Timer::after(ROOM_POLL).await;
                }
            }
        }
    }

    /// The session error of a gate refusal; a write left open is logged here, once per refused call.
    fn refusal(refusal: IoRefusal) -> SessionError {
        match refusal {
            IoRefusal::NotReady => SessionError::Io(ErrorKind::NotConnected),
            IoRefusal::WriteInterrupted => {
                log::warn!("[mqtt] tls write interrupted; ending the session");
                SessionError::Io(ErrorKind::ConnectionAborted)
            }
        }
    }

    impl embedded_io_async::ErrorType for MqttTlsStream<'_> {
        type Error = SessionError;
    }

    impl embedded_io_async::Read for MqttTlsStream<'_> {
        /// Cancel-safe after the handshake: a dropped read keeps its partial state in the session (`mbedtls-rs` `MBio::read`).
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, SessionError> {
            self.admit()?;
            self.session.read(buf).await
        }
    }

    impl embedded_io_async::Write for MqttTlsStream<'_> {
        /// Waits for room for a whole record, then hands Mbed TLS at most what fits, so the write completes in the poll that takes the bytes.
        async fn write(&mut self, buf: &[u8]) -> Result<usize, SessionError> {
            self.admit()?;
            if buf.is_empty() {
                return Ok(0);
            }
            let free = self.wait_for_room().await?;
            let chunk = record_chunk(buf.len(), free, TLS_RECORD_OVERHEAD, TLS_OUT_CONTENT_LEN)
                .ok_or(SessionError::Io(ErrorKind::Other))?;
            self.gate.begin_write().map_err(refusal)?;
            let written = self.session.write(&buf[..chunk]).await;
            self.gate.end_write();
            written
        }

        /// Pushes what the socket holds; with every record in the socket this is the TCP flush.
        async fn flush(&mut self) -> Result<(), SessionError> {
            self.admit()?;
            self.session.flush().await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_chunk_waits_until_a_record_with_plaintext_fits() {
        assert_eq!(record_chunk(100, 0, 256, 2048), None);
        assert_eq!(record_chunk(100, 256, 256, 2048), None);
        assert_eq!(record_chunk(100, 257, 256, 2048), Some(1));
    }

    #[test]
    fn record_chunk_takes_the_smallest_of_length_room_and_record_size() {
        assert_eq!(record_chunk(100, 1536, 256, 2048), Some(100));
        assert_eq!(record_chunk(5000, 1536, 256, 2048), Some(1280));
        assert_eq!(record_chunk(5000, 4096, 256, 2048), Some(2048));
        assert_eq!(record_chunk(1280, 1536, 256, 2048), Some(1280));
        assert_eq!(record_chunk(0, 1536, 256, 2048), Some(0));
    }

    #[test]
    fn an_empty_tcp_send_buffer_takes_one_record_of_1280_bytes() {
        let chunk = record_chunk(
            usize::MAX,
            crate::mqtt::TCP_TX_BUFFER,
            TLS_RECORD_OVERHEAD,
            TLS_OUT_CONTENT_LEN,
        );
        assert_eq!(chunk, Some(1280));
    }

    #[test]
    fn heap_admits_at_the_reserve_and_not_below() {
        let reserve = 36 * 1024;
        assert!(!heap_admits(reserve - 1, reserve));
        assert!(heap_admits(reserve, reserve));
        assert!(heap_admits(reserve + 1, reserve));
    }

    #[test]
    fn heap_reserve_of_zero_admits_everything() {
        assert!(heap_admits(0, 0));
        assert!(heap_admits(usize::MAX, 0));
    }

    #[test]
    fn heap_warn_is_due_first_and_then_once_per_interval() {
        assert!(heap_warn_due(None, 0));
        assert!(!heap_warn_due(Some(1_000), 1_000));
        assert!(!heap_warn_due(
            Some(1_000),
            1_000 + HEAP_WARN_INTERVAL_MS - 1
        ));
        assert!(heap_warn_due(Some(1_000), 1_000 + HEAP_WARN_INTERVAL_MS));
        assert!(!heap_warn_due(Some(5_000), 1_000));
    }

    #[test]
    fn gate_refuses_all_io_before_the_handshake() {
        let mut gate = IoGate::new();
        assert_eq!(gate.admit(), Err(IoRefusal::NotReady));
        assert_eq!(gate.begin_write(), Err(IoRefusal::NotReady));
        assert_eq!(gate.admit(), Err(IoRefusal::NotReady));
    }

    #[test]
    fn gate_admits_io_after_the_handshake_and_a_completed_write_clears() {
        let mut gate = IoGate::new();
        gate.handshake_done();
        assert_eq!(gate.admit(), Ok(()));
        assert_eq!(gate.begin_write(), Ok(()));
        gate.end_write();
        assert_eq!(gate.admit(), Ok(()));
        assert_eq!(gate.begin_write(), Ok(()));
        gate.end_write();
        assert_eq!(gate, {
            let mut ready = IoGate::new();
            ready.handshake_done();
            ready
        });
    }

    #[test]
    fn a_write_left_open_refuses_every_later_read_write_and_flush() {
        let mut gate = IoGate::new();
        gate.handshake_done();
        assert_eq!(gate.begin_write(), Ok(()));
        assert_eq!(gate.admit(), Err(IoRefusal::WriteInterrupted));
        assert_eq!(gate.begin_write(), Err(IoRefusal::WriteInterrupted));
        assert_eq!(gate.admit(), Err(IoRefusal::WriteInterrupted));
    }

    #[test]
    fn default_gate_is_a_new_gate() {
        assert_eq!(IoGate::default(), IoGate::new());
    }
}
