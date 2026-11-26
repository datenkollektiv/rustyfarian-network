//! The wall clock of the esp-hal TLS sessions: this tier has none, so the app hands the Unix time in once its time source (SNTP, a GNSS fix, an RTC) answered.
//!
//! The reading feeds the TLS clock gate (`juggler::tls::clock_is_set`, for DDI `juggler::ota::ddi::tls_clock_gate`, ADR 027, ADR 028): until the app set the clock, every TLS connect is refused.
//! The arithmetic is `juggler::tls::WallClockAnchor`; this file only stores the anchor behind a critical section (the ESP32-C3 has no atomic 64-bit store).

use core::cell::Cell;
use core::time::Duration;

use critical_section::Mutex;
use juggler::tls::WallClockAnchor;

/// The anchor of the wall clock, `None` until the app set it.
pub(crate) struct ClockCell(Mutex<Cell<Option<WallClockAnchor>>>);

impl ClockCell {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Cell::new(None)))
    }

    /// Stores `unix_secs` as the time at the monotonic `uptime`; a later call replaces the anchor.
    pub(crate) fn set(&self, unix_secs: u64, uptime: Duration) {
        critical_section::with(|cs| {
            self.0
                .borrow(cs)
                .set(Some(WallClockAnchor::new(unix_secs, uptime)));
        });
    }

    /// The seconds since the Unix epoch at the monotonic `uptime`, `None` until [`set`](Self::set) was called.
    pub(crate) fn secs(&self, uptime: Duration) -> Option<u64> {
        critical_section::with(|cs| self.0.borrow(cs).get()).map(|anchor| anchor.now(uptime))
    }
}

/// The one wall clock of the firmware.
#[cfg(feature = "tls")]
static WALL_CLOCK: ClockCell = ClockCell::new();

/// The monotonic time since boot.
#[cfg(feature = "tls")]
fn uptime() -> Duration {
    Duration::from_micros(embassy_time::Instant::now().as_micros())
}

/// Experimental: API may change before 1.0.
///
/// Sets the wall clock of the TLS sessions (the DDI client's `https://`) to `unix_secs`, the seconds since the Unix epoch right now.
///
/// This tier has no wall clock of its own: the app calls this whenever its time source answered (SNTP over the station stack, a GNSS fix, an RTC), and the library adds the monotonic time that passed since.
/// The TLS clock gate reads it: until the first call, and for a value below `WALL_CLOCK_FLOOR_SECS`, every TLS connect is refused with `DdiTransportError::ClockNotSet`.
/// The ESP-IDF tier reads the system clock instead, which the app's SNTP sets; this function is the named ADR 022 gap for that.
#[cfg(feature = "tls")]
pub fn set_wall_clock(unix_secs: u64) {
    WALL_CLOCK.set(unix_secs, uptime());
}

/// The wall clock reading for the TLS clock gate, `None` until [`set_wall_clock`] was called.
#[cfg(feature = "tls")]
pub(crate) fn wall_clock_secs() -> Option<u64> {
    WALL_CLOCK.secs(uptime())
}

#[cfg(test)]
mod tests {
    use super::*;
    use juggler::ota::ddi::{civil_time, tls_clock_gate, DdiTransportError, WALL_CLOCK_FLOOR_SECS};

    #[test]
    fn no_reading_maps_to_none() {
        let clock = ClockCell::new();
        assert_eq!(civil_time(clock.secs(Duration::from_secs(5))), None);
    }

    #[test]
    fn a_reading_after_a_set_maps_to_the_calendar() {
        let clock = ClockCell::new();
        clock.set(WALL_CLOCK_FLOOR_SECS, Duration::from_secs(10));
        let time = civil_time(clock.secs(Duration::from_secs(10 + 3_661))).unwrap();
        assert_eq!((time.year, time.mon, time.mday), (124, 0, 1));
        assert_eq!((time.hour, time.min, time.sec), (1, 1, 1));
    }

    #[test]
    fn unset_until_the_app_sets_it() {
        let clock = ClockCell::new();
        assert_eq!(clock.secs(Duration::from_secs(100)), None);
        assert_eq!(
            tls_clock_gate(clock.secs(Duration::from_secs(100))),
            Err(DdiTransportError::ClockNotSet)
        );
    }

    #[test]
    fn follows_the_uptime_after_a_set() {
        let clock = ClockCell::new();
        clock.set(WALL_CLOCK_FLOOR_SECS + 10, Duration::from_secs(30));
        assert_eq!(
            clock.secs(Duration::from_secs(30)),
            Some(WALL_CLOCK_FLOOR_SECS + 10)
        );
        assert_eq!(
            clock.secs(Duration::from_secs(90)),
            Some(WALL_CLOCK_FLOOR_SECS + 70)
        );
        assert_eq!(tls_clock_gate(clock.secs(Duration::from_secs(90))), Ok(()));
    }

    #[test]
    fn a_later_set_replaces_the_anchor_and_a_low_value_still_fails_the_gate() {
        let clock = ClockCell::new();
        clock.set(WALL_CLOCK_FLOOR_SECS, Duration::from_secs(1));
        clock.set(5, Duration::from_secs(2));
        assert_eq!(clock.secs(Duration::from_secs(4)), Some(7));
        assert_eq!(
            tls_clock_gate(clock.secs(Duration::from_secs(4))),
            Err(DdiTransportError::ClockNotSet)
        );
    }
}
