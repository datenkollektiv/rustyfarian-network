//! Host tests of the generic exchange: a scripted stream stands in for the socket or a TLS session.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use juggler::ota::ddi::BodyFailure;

use super::super::ddi::{Framing, HeadError};
use super::{read_body, send_and_read_head};

/// One scripted read.
enum Step {
    /// These bytes arrive; a short buffer takes a prefix and the rest stays for the next read.
    Data(&'static [u8]),
    /// The read fails.
    Fail,
}

/// A stream that answers reads from a script (the end of the script is the end of the stream) and records writes.
struct Script {
    reads: VecDeque<Step>,
    /// Every byte a write took.
    written: Vec<u8>,
    /// The bytes that left the stream: with `holds_writes`, only those written before the last flush.
    sent: Vec<u8>,
    /// Keep written bytes back until a flush, as a TLS session may; a read while bytes are kept back fails, because the server has not seen the whole request.
    holds_writes: bool,
    flush_fails: bool,
    /// Most bytes one write takes; 0 makes every write report 0 bytes.
    write_cap: usize,
    write_fails: bool,
    flushes: usize,
}

impl Script {
    fn new(reads: impl IntoIterator<Item = Step>) -> Self {
        Self {
            reads: reads.into_iter().collect(),
            written: Vec::new(),
            sent: Vec::new(),
            holds_writes: false,
            flush_fails: false,
            write_cap: usize::MAX,
            write_fails: false,
            flushes: 0,
        }
    }

    fn of(chunks: &[&'static [u8]]) -> Self {
        Self::new(chunks.iter().map(|c| Step::Data(c)))
    }
}

impl ErrorType for Script {
    type Error = ErrorKind;
}

impl Read for Script {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        if self.sent.len() < self.written.len() {
            return Err(ErrorKind::TimedOut);
        }
        match self.reads.pop_front() {
            None => Ok(0),
            Some(Step::Fail) => Err(ErrorKind::ConnectionReset),
            Some(Step::Data(data)) => {
                let n = data.len().min(buf.len());
                buf[..n].copy_from_slice(&data[..n]);
                if n < data.len() {
                    self.reads.push_front(Step::Data(&data[n..]));
                }
                Ok(n)
            }
        }
    }
}

impl Write for Script {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        if self.write_fails {
            return Err(ErrorKind::ConnectionReset);
        }
        let n = buf.len().min(self.write_cap);
        self.written.extend_from_slice(&buf[..n]);
        if !self.holds_writes {
            self.sent.extend_from_slice(&buf[..n]);
        }
        Ok(n)
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        if self.flush_fails {
            return Err(ErrorKind::ConnectionReset);
        }
        self.flushes += 1;
        self.sent.clone_from(&self.written);
        Ok(())
    }
}

/// The output of a future that never waits.
fn now<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(out) => out,
        Poll::Pending => panic!("the scripted stream never waits"),
    }
}

/// Everything the stream still holds.
fn drain(stream: &mut Script) -> Vec<u8> {
    let mut rest = Vec::new();
    let mut buf = [0u8; 7];
    loop {
        match now(stream.read(&mut buf)) {
            Ok(0) => return rest,
            Ok(n) => rest.extend_from_slice(&buf[..n]),
            Err(e) => panic!("{e:?}"),
        }
    }
}

const HEAD: &[u8] = b"GET /x HTTP/1.1\r\nHost: h\r\n\r\n";
const BODY: &[u8] = b"{\"id\":1}";

// ── send_and_read_head ──────────────────────────────────────────────────────

#[test]
fn request_parts_go_out_in_order_and_unchanged() {
    let mut stream = Script::of(&[b"HTTP/1.1 204 No Content\r\n\r\n"]);
    let head = now(send_and_read_head(&mut stream, &[HEAD, BODY])).unwrap();
    assert_eq!(head.status, 204);
    assert_eq!(stream.written, [HEAD, BODY].concat());
}

#[test]
fn request_survives_short_writes() {
    let mut stream = Script::of(&[b"HTTP/1.1 204 No Content\r\n\r\n"]);
    stream.write_cap = 3;
    now(send_and_read_head(&mut stream, &[HEAD, BODY])).unwrap();
    assert_eq!(stream.written, [HEAD, BODY].concat());
}

#[test]
fn request_is_flushed_once_after_the_last_part() {
    let mut stream = Script::of(&[b"HTTP/1.1 204 No Content\r\n\r\n"]);
    now(send_and_read_head(&mut stream, &[HEAD, BODY])).unwrap();
    assert_eq!(stream.flushes, 1);
}

#[test]
fn request_reaches_a_stream_that_holds_writes_until_the_flush() {
    // `embedded-io-async` lets a `Write` keep bytes until `flush`, and the TLS session does (ADR 028).
    let mut stream = Script::of(&[b"HTTP/1.1 204 No Content\r\n\r\n"]);
    stream.holds_writes = true;
    stream.write_cap = 5;
    let head = now(send_and_read_head(&mut stream, &[HEAD, BODY])).unwrap();
    assert_eq!(head.status, 204);
    assert_eq!(stream.sent, [HEAD, BODY].concat());
}

#[test]
fn flush_error_is_an_io_error() {
    let mut stream = Script::of(&[b"HTTP/1.1 204 No Content\r\n\r\n"]);
    stream.flush_fails = true;
    assert_eq!(
        now(send_and_read_head(&mut stream, &[HEAD, BODY])),
        Err(HeadError::Io)
    );
}

#[test]
fn head_split_across_reads_is_parsed() {
    let mut stream = Script::of(&[
        b"HTT",
        b"P/1.1 200 OK\r\nContent-Le",
        b"ngth: 8\r",
        b"\n\r",
        b"\n",
    ]);
    let head = now(send_and_read_head(&mut stream, &[HEAD])).unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(head.framing, Framing::Length(8));
}

#[test]
fn nothing_past_the_head_is_consumed() {
    // Head and body in one segment: the body must still be in the stream for the caller.
    let mut stream = Script::of(&[b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\n{\"id\":1}"]);
    now(send_and_read_head(&mut stream, &[HEAD])).unwrap();
    assert_eq!(drain(&mut stream), BODY);
}

#[test]
fn informational_head_is_skipped_and_the_body_left() {
    let mut stream = Script::of(&[
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\n{\"id\":1}",
    ]);
    let head = now(send_and_read_head(&mut stream, &[HEAD])).unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(drain(&mut stream), BODY);
}

#[test]
fn stream_end_before_the_head_ends_is_an_io_error() {
    let mut stream = Script::of(&[b"HTTP/1.1 200 OK\r\nContent-Le"]);
    assert_eq!(
        now(send_and_read_head(&mut stream, &[HEAD])),
        Err(HeadError::Io)
    );
}

#[test]
fn read_error_in_the_head_is_an_io_error() {
    let mut stream = Script::new([Step::Data(b"HTTP/1.1 200 OK\r\n"), Step::Fail]);
    assert_eq!(
        now(send_and_read_head(&mut stream, &[HEAD])),
        Err(HeadError::Io)
    );
}

#[test]
fn write_of_zero_bytes_is_an_io_error() {
    let mut stream = Script::of(&[b"HTTP/1.1 204 No Content\r\n\r\n"]);
    stream.write_cap = 0;
    assert_eq!(
        now(send_and_read_head(&mut stream, &[HEAD])),
        Err(HeadError::Io)
    );
}

#[test]
fn write_error_is_an_io_error() {
    let mut stream = Script::of(&[b"HTTP/1.1 204 No Content\r\n\r\n"]);
    stream.write_fails = true;
    assert_eq!(
        now(send_and_read_head(&mut stream, &[HEAD])),
        Err(HeadError::Io)
    );
}

#[test]
fn malformed_head_is_reported_as_such() {
    let mut stream = Script::of(&[b"SMTP ready\r\n\r\n"]);
    assert_eq!(
        now(send_and_read_head(&mut stream, &[HEAD])),
        Err(HeadError::Malformed)
    );
}

// ── read_body ───────────────────────────────────────────────────────────────

/// A wait that never runs out.
fn ample() -> Option<embassy_time::Duration> {
    Some(embassy_time::Duration::from_secs(5))
}

#[test]
fn length_body_split_across_reads_is_collected() {
    let mut stream = Script::of(&[b"{\"i", b"d\":", b"1}"]);
    let body = now(read_body(&mut stream, Framing::Length(8), ample));
    assert_eq!(body.as_deref(), Ok(BODY));
}

#[test]
fn length_body_stops_at_its_length() {
    let mut stream = Script::of(&[b"{\"id\":1}"]);
    now(read_body(&mut stream, Framing::Length(8), ample)).unwrap();
    // The body was complete, so the stream was not read again.
    assert!(stream.reads.is_empty());
    let mut stream = Script::new([Step::Data(b"{\"id\":1}"), Step::Fail]);
    assert!(now(read_body(&mut stream, Framing::Length(8), ample)).is_ok());
}

#[test]
fn chunked_body_is_decoded() {
    let mut stream = Script::of(&[b"3\r\n{\"i\r\n5\r", b"\nd\":1}\r\n0\r\n\r\n"]);
    let body = now(read_body(&mut stream, Framing::Chunked, ample));
    assert_eq!(body.as_deref(), Ok(BODY));
}

#[test]
fn close_delimited_body_ends_with_the_stream() {
    let mut stream = Script::of(&[b"{\"id\"", b":1}"]);
    let body = now(read_body(&mut stream, Framing::Close, ample));
    assert_eq!(body.as_deref(), Ok(BODY));
}

#[test]
fn empty_body_reads_nothing() {
    let mut stream = Script::new([Step::Fail]);
    let body = now(read_body(&mut stream, Framing::Empty, ample));
    assert_eq!(body.as_deref(), Ok(&[][..]));
    assert_eq!(stream.reads.len(), 1);
}

#[test]
fn stream_end_inside_a_length_body_is_a_length_mismatch() {
    let mut stream = Script::of(&[b"{\"id"]);
    assert_eq!(
        now(read_body(&mut stream, Framing::Length(8), ample)),
        Err(BodyFailure::LengthMismatch)
    );
}

#[test]
fn stream_end_inside_a_chunked_body_is_server_unreachable() {
    let mut stream = Script::of(&[b"3\r\n{\"i\r\n"]);
    assert_eq!(
        now(read_body(&mut stream, Framing::Chunked, ample)),
        Err(BodyFailure::ServerUnreachable)
    );
}

#[test]
fn read_error_in_the_body_is_server_unreachable() {
    let mut stream = Script::new([Step::Data(b"{\"id"), Step::Fail]);
    assert_eq!(
        now(read_body(&mut stream, Framing::Length(8), ample)),
        Err(BodyFailure::ServerUnreachable)
    );
}

#[test]
fn spent_deadline_is_a_timeout_before_the_next_read() {
    let mut stream = Script::of(&[b"{\"id", b"\":1}"]);
    let mut waits = 0;
    let wait = || {
        waits += 1;
        (waits == 1).then(ample).flatten()
    };
    assert_eq!(
        now(read_body(&mut stream, Framing::Length(8), wait)),
        Err(BodyFailure::Timeout)
    );
    // The second piece was never asked for.
    assert_eq!(stream.reads.len(), 1);
}

#[test]
fn declared_length_over_the_cap_fails_before_any_read() {
    let mut stream = Script::new([Step::Fail]);
    assert_eq!(
        now(read_body(&mut stream, Framing::Length(u64::MAX), ample)),
        Err(BodyFailure::TooLarge)
    );
    assert_eq!(stream.reads.len(), 1);
}

// The mock time driver is a host-only dev-dependency (not on `espidf`, see `Cargo.toml`).
#[cfg(not(target_os = "espidf"))]
#[test]
fn silent_peer_in_the_body_is_a_timeout() {
    use embassy_time::{Duration, MockDriver};

    /// A stream whose reads never complete.
    struct Silent;

    impl ErrorType for Silent {
        type Error = ErrorKind;
    }

    impl Read for Silent {
        async fn read(&mut self, _buf: &mut [u8]) -> Result<usize, ErrorKind> {
            core::future::pending().await
        }
    }

    let budget = Duration::from_secs(5);
    let mut stream = Silent;
    let mut fut = pin!(read_body(&mut stream, Framing::Length(8), || Some(budget)));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(fut.as_mut().poll(&mut cx).is_pending());
    MockDriver::get().advance(budget + Duration::from_millis(1));
    assert_eq!(
        fut.as_mut().poll(&mut cx),
        Poll::Ready(Err(BodyFailure::Timeout))
    );
}
