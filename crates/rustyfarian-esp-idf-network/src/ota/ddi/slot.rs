//! The one TLS session of the DDI transport.
//!
//! One mbedTLS session costs about 24 KB of heap, and esp-mqtt over `mqtts://` already holds one, so on a small chip (ESP32-C3) a request and a download together do not fit.
//! The transport therefore runs one DDI TLS session at a time: a request that finds the download holding the slot is turned away, and a download waits for a request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The right to hold a DDI TLS session, and a flag that a request was turned away because it was taken.
#[derive(Debug, Default)]
pub(super) struct TlsSlot {
    taken: Mutex<bool>,
    freed: Condvar,
    deferred: AtomicBool,
}

/// The slot, held; dropping it frees the slot and wakes a waiting download.
#[derive(Debug)]
pub(super) struct SlotGuard<'a>(&'a TlsSlot);

impl TlsSlot {
    pub(super) const fn new() -> Self {
        Self {
            taken: Mutex::new(false),
            freed: Condvar::new(),
            deferred: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, bool> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the slot if it is free.
    pub(super) fn try_claim(&self) -> Option<SlotGuard<'_>> {
        let mut taken = self.lock();
        if *taken {
            None
        } else {
            *taken = true;
            Some(SlotGuard(self))
        }
    }

    /// Waits for the slot for at most `within` (`None` waits without a limit); `None` when the time ran out first.
    pub(super) fn claim_within(&self, within: Option<Duration>) -> Option<SlotGuard<'_>> {
        let end = within.and_then(|within| Instant::now().checked_add(within));
        let mut taken = self.lock();
        while *taken {
            taken = match end {
                None => self
                    .freed
                    .wait(taken)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(end) => {
                    let left = end.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    self.freed
                        .wait_timeout(taken, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
        *taken = true;
        Some(SlotGuard(self))
    }

    /// Records that a request was refused because the slot was taken.
    pub(super) fn note_deferred(&self) {
        self.deferred.store(true, Ordering::Relaxed);
    }

    /// Returns whether a request was deferred since the last call, and clears the flag.
    pub(super) fn take_deferred(&self) -> bool {
        self.deferred.swap(false, Ordering::Relaxed)
    }
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        *self.0.lock() = false;
        self.0.freed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn try_claim_is_refused_while_held_and_granted_after_drop() {
        let slot = TlsSlot::new();
        let guard = slot.try_claim();
        assert!(guard.is_some());
        assert!(slot.try_claim().is_none());
        drop(guard);
        assert!(slot.try_claim().is_some());
    }

    #[test]
    fn claim_within_times_out_while_held() {
        let slot = TlsSlot::new();
        let _held = slot.try_claim();
        assert!(slot.claim_within(Some(Duration::from_millis(20))).is_none());
        assert!(slot.claim_within(Some(Duration::ZERO)).is_none());
    }

    #[test]
    fn claim_within_gets_the_slot_a_holder_frees() {
        let slot = TlsSlot::new();
        thread::scope(|scope| {
            let held = slot.try_claim().expect("a fresh slot is free");
            let waiter = scope.spawn(|| slot.claim_within(None).is_some());
            thread::sleep(Duration::from_millis(20));
            drop(held);
            assert!(waiter.join().unwrap());
        });
    }

    #[test]
    fn deferred_is_taken_once() {
        let slot = TlsSlot::new();
        slot.note_deferred();
        assert!(slot.take_deferred());
        assert!(!slot.take_deferred());
    }

    #[test]
    fn fresh_slot_is_not_deferred() {
        assert!(!TlsSlot::new().take_deferred());
    }
}
