//! The one TLS session of the DDI transport.
//!
//! One Mbed TLS session costs about 24 KB of heap (16 KiB in, 2 KiB out, plus state and the parsed anchor).
//! On a 104 KiB heap two sessions do not fit (ESP32-C3: `-0x7F00`; ESP32-S3: 1,760 B free and MQTT dropped), so the transport runs one session at a time.

use core::sync::atomic::{AtomicBool, Ordering};

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::{Mutex, MutexGuard};

/// The right to hold a TLS session, and a flag that a request was turned away because it was taken.
pub(crate) struct TlsSlot {
    lock: Mutex<CriticalSectionRawMutex, ()>,
    deferred: AtomicBool,
}

impl TlsSlot {
    pub(crate) const fn new() -> Self {
        Self {
            lock: Mutex::new(()),
            deferred: AtomicBool::new(false),
        }
    }

    /// Waits for the slot.
    pub(crate) async fn claim(&self) -> MutexGuard<'_, CriticalSectionRawMutex, ()> {
        self.lock.lock().await
    }

    /// Takes the slot if it is free.
    pub(crate) fn try_claim(&self) -> Option<MutexGuard<'_, CriticalSectionRawMutex, ()>> {
        self.lock.try_lock().ok()
    }

    /// Records that a request was refused because the slot was taken.
    ///
    /// Load and store only: the ESP32-C3 has no atomic read-modify-write.
    pub(crate) fn note_deferred(&self) {
        self.deferred.store(true, Ordering::Relaxed);
    }

    /// Returns whether a request was deferred since the last call, and clears the flag.
    pub(crate) fn take_deferred(&self) -> bool {
        let was = self.deferred.load(Ordering::Relaxed);
        self.deferred.store(false, Ordering::Relaxed);
        was
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embassy_futures::block_on;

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
    fn claim_succeeds_when_free() {
        let slot = TlsSlot::new();
        let guard = block_on(slot.claim());
        assert!(slot.try_claim().is_none());
        drop(guard);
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
