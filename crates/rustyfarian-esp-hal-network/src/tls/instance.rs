//! The one Mbed TLS instance of the firmware, its random number generator and the gate in front of its socket (ADR 028).
//!
//! `mbedtls-rs` allows one [`Tls`] at a time and wants a `'static` generator for it; [`reference`] creates both on the first call and keeps them for the rest of the run.
//! The generator ([`RadioTrng`]) never holds an esp-hal `Trng`: esp-hal panics ("TRNG cannot be disabled while it's in use") when the last entropy source, here the radio, stops while one is alive, and `esp-radio` stops it under its own lock, on either core.
//! It reads the same hardware register and checks the entropy source around every read instead; a read without it latches [`entropy_lost`].
//! The generator cannot report that to Mbed TLS (the `rand_core` contract of `mbedtls-rs` is infallible), so [`EntropyGate`] sits between the session and the socket and refuses all I/O once the latch is set: nothing made from such bytes is sent.
//!
//! [`reference`] also installs the Mbed TLS wall clock and timer hooks next to the instance; the wall clock reads `set_wall_clock` and yields nothing until the app set it, so certificate checks fail closed.
//!
//! Every TLS session takes its instance from [`reference`] before every connect, and [`client_session`] builds it over [`EntropyGate`] with the one client configuration of this crate.

use alloc::boxed::Box;
use core::cell::Cell;
use core::convert::Infallible;
use core::ffi::c_int;
use core::sync::atomic::{AtomicBool, Ordering};

use critical_section::Mutex;
use embassy_net::tcp::TcpSocket;
use esp_hal::rng::{Rng, TrngSource};
use juggler::tls::{certificate_time, ServerName, TrustAnchor};
use mbedtls_rs::sys::hook::timer::{hook_timer, MbedtlsTimer};
use mbedtls_rs::sys::hook::wall_clock::{hook_wall_clock, MbedtlsWallClock};
use mbedtls_rs::sys::{mbedtls_ms_time_t, tm, MbedtlsError};
use mbedtls_rs::{
    AuthMode, Certificate, ClientSessionConfig, Session, SessionConfig, SessionError, Tls,
    TlsReference, TlsVersion, X509,
};
use rand_core::{TryCryptoRng, TryRng};

use super::clock::wall_clock_secs;

/// Set once the generator read without its entropy source, the radio; never cleared.
static ENTROPY_LOST: AtomicBool = AtomicBool::new(false);

/// The one [`Tls`] of the firmware, `None` until [`reference`] created it.
static TLS: Mutex<Cell<Option<&'static Tls<'static>>>> = Mutex::new(Cell::new(None));

/// The generator handed to Mbed TLS: the hardware random number generator, true random while the radio runs.
///
/// It holds no `Trng`, so dropping the Wi-Fi controller during a read cannot trip esp-hal's assertion, on any core.
/// The entropy source is checked before and after the read, and the latch is set before the bytes are handed back; a radio that stops and starts again inside one read is not seen, and a start takes far longer than a read.
struct RadioTrng;

impl RadioTrng {
    fn fill(dst: &mut [u8]) {
        let before = TrngSource::is_enabled();
        Rng::new().read(dst);
        if !(before && TrngSource::is_enabled()) {
            ENTROPY_LOST.store(true, Ordering::Relaxed);
        }
    }
}

impl TryRng for RadioTrng {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        let mut bytes = [0u8; 4];
        Self::fill(&mut bytes);
        Ok(u32::from_le_bytes(bytes))
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        let mut bytes = [0u8; 8];
        Self::fill(&mut bytes);
        Ok(u64::from_le_bytes(bytes))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        Self::fill(dst);
        Ok(())
    }
}

impl TryCryptoRng for RadioTrng {}

/// The wall clock hook of Mbed TLS: the clock cell the app fills with `set_wall_clock`, the same reading the TLS clock gate checks first.
///
/// It yields `None` until the app set the clock and for a reading below the floor of the gate, which Mbed TLS treats as expired and not yet valid, so certificate checks fail closed.
struct WallClockHook;

impl MbedtlsWallClock for WallClockHook {
    fn instant(&self) -> Option<tm> {
        let time = certificate_time(wall_clock_secs())?;
        Some(tm {
            tm_sec: c_int::from(time.sec),
            tm_min: c_int::from(time.min),
            tm_hour: c_int::from(time.hour),
            tm_mday: c_int::from(time.mday),
            tm_mon: c_int::from(time.mon),
            tm_year: time.year,
            tm_wday: c_int::from(time.wday),
            tm_yday: c_int::from(time.yday),
            tm_isdst: 0,
        })
    }
}

/// The monotonic timer hook of Mbed TLS, milliseconds since boot from the embassy time driver.
///
/// Mbed TLS uses it for durations and, as seconds since boot, for the time field of the TLS 1.2 ClientHello; certificate dates come from [`WallClockHook`].
struct TimerHook;

impl MbedtlsTimer for TimerHook {
    fn now(&self) -> mbedtls_ms_time_t {
        mbedtls_ms_time_t::try_from(embassy_time::Instant::now().as_millis())
            .unwrap_or(mbedtls_ms_time_t::MAX)
    }
}

static WALL_CLOCK: WallClockHook = WallClockHook;
static TIMER: TimerHook = TimerHook;

/// Why [`reference`] has no Mbed TLS instance to hand out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TlsUnavailable {
    /// The radio is off, so the hardware generator has no entropy source.
    NoEntropy,
    /// The app created an `mbedtls-rs` `Tls` of its own; only one can exist.
    InstanceTaken,
}

/// Whether the generator ever served a request while the radio was off.
///
/// The flag stays set until the reset: [`EntropyGate`] refuses the I/O of every session, and [`reference`] hands out nothing.
pub(crate) fn entropy_lost() -> bool {
    ENTROPY_LOST.load(Ordering::Relaxed)
}

/// The Mbed TLS instance every session of the firmware borrows, created on the first call.
///
/// It is refused while the radio is off and after [`entropy_lost`]: a session must never start on a generator without its entropy source.
pub(crate) fn reference() -> Result<TlsReference<'static>, TlsUnavailable> {
    if entropy_lost() || !TrngSource::is_enabled() {
        return Err(TlsUnavailable::NoEntropy);
    }
    critical_section::with(|cs| {
        let slot = TLS.borrow(cs);
        if let Some(tls) = slot.get() {
            return Ok(tls.reference());
        }
        // Both are zero-sized, so leaking them takes nothing from the heap.
        let rng: &'static mut RadioTrng = Box::leak(Box::new(RadioTrng));
        let tls = Tls::new(rng).map_err(|_| TlsUnavailable::InstanceTaken)?;
        let tls: &'static Tls<'static> = Box::leak(Box::new(tls));
        // SAFETY: both hooks hold nothing and read only statics, so they stay valid for the run, and they are in place before the first `TlsReference` leaves this function, hence before any X.509 use.
        unsafe {
            hook_timer(Some(&TIMER));
            hook_wall_clock(Some(&WALL_CLOCK));
        }
        slot.set(Some(tls));
        Ok(tls.reference())
    })
}

/// The error of an [`EntropyGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateError<E> {
    /// The generator read without its entropy source; the stream was not touched.
    EntropyLost,
    /// The error of the stream.
    Io(E),
}

impl<E: core::fmt::Debug> core::fmt::Display for GateError<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::EntropyLost => f.write_str("entropy source lost"),
            Self::Io(error) => write!(f, "{error:?}"),
        }
    }
}

impl<E: core::fmt::Debug> core::error::Error for GateError<E> {}

impl<E: embedded_io_async::Error> embedded_io_async::Error for GateError<E> {
    fn kind(&self) -> embedded_io_async::ErrorKind {
        match self {
            Self::EntropyLost => embedded_io_async::ErrorKind::Other,
            Self::Io(error) => error.kind(),
        }
    }
}

/// The stream a TLS session runs over: `stream`, with every read, write and flush refused once [`entropy_lost`] is true.
///
/// Mbed TLS draws its random bytes before it writes what it made from them, and the latch is set inside that draw, so the check in front of each write keeps such output off the socket.
pub(crate) struct EntropyGate<T> {
    stream: T,
}

impl<T> EntropyGate<T> {
    pub(crate) fn new(stream: T) -> Self {
        Self { stream }
    }

    /// The stream behind the gate, for the TCP connect and the abort of the socket; never for I/O, which must pass the gate.
    pub(crate) fn inner(&mut self) -> &mut T {
        &mut self.stream
    }

    fn check<E>() -> Result<(), GateError<E>> {
        if entropy_lost() {
            Err(GateError::EntropyLost)
        } else {
            Ok(())
        }
    }
}

impl<T: embedded_io_async::ErrorType> embedded_io_async::ErrorType for EntropyGate<T> {
    type Error = GateError<T::Error>;
}

impl<T: embedded_io_async::Read> embedded_io_async::Read for EntropyGate<T> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        Self::check()?;
        self.stream.read(buf).await.map_err(GateError::Io)
    }
}

impl<T: embedded_io_async::Write> embedded_io_async::Write for EntropyGate<T> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        Self::check()?;
        self.stream.write(buf).await.map_err(GateError::Io)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Self::check()?;
        self.stream.flush().await.map_err(GateError::Io)
    }
}

/// Why [`client_session`] made no session; nothing was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetupError {
    /// Mbed TLS refused the trust anchor.
    TrustAnchor(MbedtlsError),
    /// Mbed TLS refused the session configuration, or found no heap for the session.
    Session(SessionError),
}

impl core::fmt::Display for SetupError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TrustAnchor(e) => write!(f, "trust anchor: {e}"),
            Self::Session(e) => write!(f, "session: {e}"),
        }
    }
}

/// The client session of one connect on the unconnected `socket`, over [`EntropyGate`]; nothing is sent.
///
/// It parses `anchor` as the only trusted CA and sets `name` as the server name.
/// The three checks are spelled out rather than left to the upstream defaults: the certificate is required and verified, the name is checked, and TLS 1.2 is the floor (TLS 1.3 is used when the server offers it).
/// The caller takes `tls` from [`reference`] right before (ADR 028: before every connect) and runs one explicit handshake before any read or write.
pub(crate) fn client_session<'a, 's>(
    tls: TlsReference<'a>,
    socket: &'a mut TcpSocket<'s>,
    anchor: &TrustAnchor,
    name: &'a ServerName,
) -> Result<Session<'a, EntropyGate<&'a mut TcpSocket<'s>>>, SetupError> {
    let ca = Certificate::new(X509::PEM(anchor.as_cstr())).map_err(SetupError::TrustAnchor)?;
    let config = SessionConfig::Client(ClientSessionConfig {
        ca_chain: Some(ca),
        server_name: Some(name.as_cstr()),
        auth_mode: AuthMode::Required,
        min_version: TlsVersion::Tls1_2,
        skip_hostname_verification: false,
        ..ClientSessionConfig::new()
    });
    Session::new(tls, EntropyGate::new(socket), &config).map_err(SetupError::Session)
}
