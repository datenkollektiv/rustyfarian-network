//! The deadline rule of a request that must wait for its turn before it connects.
//!
//! A tier that runs one request at a time (the ESP-IDF tier's HTTPS requests, ADR 027) queues the others, and the wait counts against the request's own deadline.
//! [`open_in_turn`] waits for the turn only as long as the deadline allows, and never connects once the time is spent: a request that got its turn too late reaches no server.
//! Nothing here reads a clock or blocks: the caller passes the time left and the claim, so the host tests drive the same rule with real threads.

use core::time::Duration;

/// Experimental: API may change before 1.0.
///
/// Why [`open_in_turn`] did not return a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnError<E> {
    /// The deadline passed before or while waiting for the turn, or right as it was granted; nothing was opened.
    Expired,
    /// The turn was granted in time and `open` failed with this error.
    Open(E),
}

/// Experimental: API may change before 1.0.
///
/// Waits for a turn within the time left, then opens with the time that is left after the wait.
///
/// `left` returns the time left of the request's deadline, `claim` waits for the turn for at most that time (`None` when it ran out first), and `open` gets the time left after the wait.
/// Pass the whole deadline, not one operation's timeout, as `left`: the turn may take all of it, and a caller with a per-operation timeout clips the connect's wait inside `open`.
/// `claim` is not called when no time is left, and `open` is not called when no time is left after the claim, so a request queued past its deadline opens nothing ([`TurnError::Expired`]).
/// The turn's guard is returned with the connection, so the turn lasts as long as the caller keeps both.
///
/// ```
/// use core::time::Duration;
/// use juggler::ota::ddi::{open_in_turn, TurnError};
///
/// let opened: Result<((), u32), TurnError<()>> =
///     open_in_turn(|| Duration::ZERO, |_| Some(()), |_| Ok(7));
/// assert_eq!(opened, Err(TurnError::Expired));
///
/// let opened: Result<((), Duration), TurnError<()>> =
///     open_in_turn(|| Duration::from_secs(5), |_| Some(()), Ok);
/// assert_eq!(opened, Ok(((), Duration::from_secs(5))));
/// ```
pub fn open_in_turn<G, C, E>(
    left: impl Fn() -> Duration,
    claim: impl FnOnce(Duration) -> Option<G>,
    open: impl FnOnce(Duration) -> Result<C, E>,
) -> Result<(G, C), TurnError<E>> {
    let before = left();
    if before.is_zero() {
        return Err(TurnError::Expired);
    }
    let turn = claim(before).ok_or(TurnError::Expired)?;
    let after = left();
    if after.is_zero() {
        return Err(TurnError::Expired);
    }
    open(after)
        .map(|conn| (turn, conn))
        .map_err(TurnError::Open)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::cell::Cell;
    use std::sync::{Condvar, Mutex, MutexGuard};
    use std::thread;
    use std::time::Instant;

    /// One holder at a time with a bounded wait, like the ESP-IDF tier's slot.
    struct Turn {
        taken: Mutex<bool>,
        freed: Condvar,
    }

    struct Held<'a>(&'a Turn);

    impl Drop for Held<'_> {
        fn drop(&mut self) {
            *self.0.taken.lock().unwrap() = false;
            self.0.freed.notify_one();
        }
    }

    impl Turn {
        fn new() -> Self {
            Self {
                taken: Mutex::new(false),
                freed: Condvar::new(),
            }
        }

        fn claim_within(&self, within: Duration) -> Option<Held<'_>> {
            let end = Instant::now() + within;
            let mut taken: MutexGuard<'_, bool> = self.taken.lock().unwrap();
            while *taken {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return None;
                }
                taken = self.freed.wait_timeout(taken, left).unwrap().0;
            }
            *taken = true;
            Some(Held(self))
        }
    }

    fn time_left(start: Instant, deadline: Duration) -> impl Fn() -> Duration {
        move || deadline.saturating_sub(start.elapsed())
    }

    #[test]
    fn a_request_queued_past_its_deadline_opens_nothing() {
        let turn = Turn::new();
        let opened = Cell::new(0);
        thread::scope(|scope| {
            let held = turn.claim_within(Duration::from_secs(1)).expect("free");
            let holder = scope.spawn(move || {
                thread::sleep(Duration::from_millis(80));
                drop(held);
            });
            let start = Instant::now();
            let result: Result<(Held<'_>, ()), TurnError<()>> = open_in_turn(
                time_left(start, Duration::from_millis(20)),
                |within| turn.claim_within(within),
                |_| {
                    opened.set(opened.get() + 1);
                    Ok(())
                },
            );
            assert!(matches!(result, Err(TurnError::Expired)));
            holder.join().unwrap();
        });
        assert_eq!(
            opened.get(),
            0,
            "an expired queued request must not connect"
        );
    }

    #[test]
    fn a_turn_granted_after_the_deadline_opens_nothing() {
        let opened = Cell::new(0);
        let start = Instant::now();
        let result: Result<((), ()), TurnError<()>> = open_in_turn(
            time_left(start, Duration::from_millis(10)),
            |within| {
                thread::sleep(within + Duration::from_millis(5));
                Some(())
            },
            |_| {
                opened.set(opened.get() + 1);
                Ok(())
            },
        );
        assert_eq!(result, Err(TurnError::Expired));
        assert_eq!(opened.get(), 0);
    }

    #[test]
    fn a_queued_request_opens_with_the_time_left_after_the_wait() {
        let turn = Turn::new();
        thread::scope(|scope| {
            let held = turn.claim_within(Duration::from_secs(1)).expect("free");
            let holder = scope.spawn(move || {
                thread::sleep(Duration::from_millis(30));
                drop(held);
            });
            let start = Instant::now();
            let deadline = Duration::from_secs(5);
            let result: Result<(Held<'_>, Duration), TurnError<()>> = open_in_turn(
                time_left(start, deadline),
                |within| turn.claim_within(within),
                Ok,
            );
            let (_held, wait) = result.expect("granted in time");
            assert!(wait < deadline && wait > Duration::from_secs(4));
            holder.join().unwrap();
        });
    }

    #[test]
    fn no_time_left_skips_the_claim_and_an_open_error_is_passed_on() {
        let claimed = Cell::new(false);
        let result: Result<((), ()), TurnError<()>> = open_in_turn(
            || Duration::ZERO,
            |_| {
                claimed.set(true);
                Some(())
            },
            |_| Ok(()),
        );
        assert_eq!(result, Err(TurnError::Expired));
        assert!(!claimed.get());

        let result: Result<((), ()), TurnError<&str>> =
            open_in_turn(|| Duration::from_secs(1), |_| Some(()), |_| Err("refused"));
        assert_eq!(result, Err(TurnError::Open("refused")));
    }
}
