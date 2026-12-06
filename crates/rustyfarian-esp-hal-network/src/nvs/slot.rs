//! The one-open-per-boot slot of the mounted NVS.
//!
//! [`fill_once`] keeps the slot locked from the empty-slot check until it is filled, so two callers (on two cores, or a task and an interrupt handler) can never both probe, sweep and mount the partition.
//! The lock is an async mutex taken with `try_lock` only: it masks interrupts while it is taken or released, never while it is held, so the flash work inside does not run with interrupts masked.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;

/// A slot that holds the mounted partition once it is open.
pub(crate) type Slot<T> = Mutex<CriticalSectionRawMutex, Option<T>>;

/// Why [`fill_once`] did not fill the slot.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FillError<E> {
    /// The slot is already filled, or another call holds it; `work` did not run.
    Taken,
    /// `work` failed; the slot stays empty, so a later call may try again.
    Work(E),
}

/// Runs `work` with `slot` locked and stores the value it returns; `work`'s second value is handed back to the caller.
///
/// `work` never runs when the slot is filled or locked by another call, so a losing caller touches no flash.
pub(crate) fn fill_once<T, R, E>(
    slot: &Slot<T>,
    work: impl FnOnce() -> Result<(T, R), E>,
) -> Result<R, FillError<E>> {
    let Ok(mut guard) = slot.try_lock() else {
        return Err(FillError::Taken);
    };
    if guard.is_some() {
        return Err(FillError::Taken);
    }
    let (value, rest) = work().map_err(FillError::Work)?;
    *guard = Some(value);
    Ok(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    #[test]
    fn a_competing_open_fails_before_any_work() {
        let slot: Slot<u32> = Mutex::new(None);
        let held = slot.try_lock().unwrap();
        let ran = Cell::new(false);
        let result = fill_once(&slot, || {
            ran.set(true);
            Ok::<_, ()>((1, ()))
        });
        assert_eq!(result, Err(FillError::Taken));
        assert!(!ran.get(), "the losing open must not touch flash");
        drop(held);
    }

    #[test]
    fn work_runs_with_the_slot_locked() {
        let slot: Slot<u32> = Mutex::new(None);
        let nested = fill_once(&slot, || {
            let inner = fill_once(&slot, || Ok::<_, ()>((2, ())));
            Ok::<_, ()>((1, inner))
        })
        .unwrap();
        assert_eq!(nested, Err(FillError::Taken));
        assert_eq!(*slot.try_lock().unwrap(), Some(1));
    }

    #[test]
    fn a_failed_open_leaves_the_slot_empty_for_a_retry() {
        let slot: Slot<u32> = Mutex::new(None);
        assert_eq!(
            fill_once(&slot, || Err::<(u32, ()), _>("probe refused")),
            Err(FillError::Work("probe refused"))
        );
        assert!(slot.try_lock().unwrap().is_none());
        assert_eq!(fill_once(&slot, || Ok::<_, ()>((7, ()))), Ok(()));
        assert_eq!(*slot.try_lock().unwrap(), Some(7));
    }

    #[test]
    fn a_second_open_after_success_does_not_run_work() {
        let slot: Slot<u32> = Mutex::new(None);
        fill_once(&slot, || Ok::<_, ()>((1, ()))).unwrap();
        let ran = Cell::new(false);
        let again = fill_once(&slot, || {
            ran.set(true);
            Ok::<_, ()>((2, ()))
        });
        assert_eq!(again, Err(FillError::Taken));
        assert!(!ran.get());
        assert_eq!(*slot.try_lock().unwrap(), Some(1));
    }
}
