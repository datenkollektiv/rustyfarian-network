//! The hand-off of a DDI update between the ESP-IDF tier and the esp-hal tier (ADR 029): what the tier that leaves writes, what the tier that boots reads, and how the update ends at the server.
//!
//! Both tiers run this code over the same NVS namespace `ota` with the same key names and types (`persist::keys`, `OtaKv`), so the records themselves are tier-neutral by construction.
//! What a tier changes is only (1) what a power cut inside one NVS commit leaves, and (2) the hardware facts the tier reads.
//! (1) is modelled here by [`Tier::cut_outcome`] (`fault_kv::Outcome`: `esp-nvs` rolls a half-written commit forward, ESP-IDF rolls it back), and a remount is a copy of the surviving map, as a fresh mount by the other tier.
//! (2) is fixed by the callers: both tiers report `PendingVerify` for a new image and `Invalid` for the slot the bootloader fell back from (ESP-IDF `EspOta` states in `boot_facts.rs` `map_state`, the esp-hal otadata decoder `app_state` in `ota/activation.rs`, which has its own host tests).
//! The crash matrix (`crash_matrix.rs`) already cuts every commit of the outgoing sequence; this file adds what it does not check: the verdict that goes to the server, after the tier switch, and that it goes exactly once.

use alloc::format;

use super::support::*;
use crate::ota::ddi::wire::{ActionId, Finished, PollResponse, ProfileCode};
use crate::ota::ddi::AdmittedOffer;
use crate::ota::persist::fault_kv::{FaultKv, Outcome};
use crate::ota::persist::{
    note_boot_slot, reconcile_boot, BootDisposition, HardwareFacts, OtaStore, VerdictDelivery,
};
use crate::ota::SlotState;

#[derive(Debug, Clone, Copy)]
enum Tier {
    EspIdf,
    EspHal,
}

impl Tier {
    /// What this tier's NVS leaves of a commit cut by a power loss (`fault_kv::Outcome`, ADR 029 decision 10).
    fn cut_outcome(self) -> Outcome {
        match self {
            Tier::EspIdf => Outcome::Lost,
            Tier::EspHal => Outcome::Applied,
        }
    }
}

/// (the tier that downloads and restarts, the tier that boots the new image).
const SWITCHES: [(Tier, Tier); 2] = [(Tier::EspIdf, Tier::EspHal), (Tier::EspHal, Tier::EspIdf)];

fn id() -> ActionId {
    ActionId::parse("42").expect("canonical id")
}

fn offer() -> AdmittedOffer {
    let artifact =
        PollResponse::parse(br#"{"_links":{"deploymentBase":{"href":"http://h/fw.bin"}}}"#)
            .expect("poll")
            .deployment_base
            .expect("link");
    AdmittedOffer {
        action: id(),
        version: V_NEW,
        artifact,
        sha256: [0; 32],
        size: 1234,
        success_detail: None,
    }
}

/// A new mount of the same flash content, by whichever tier boots next.
fn remount(kv: &FaultKv) -> FaultKv {
    FaultKv::from_map(kv.snapshot())
}

/// The new image runs and awaits its health check.
fn new_pending() -> HardwareFacts {
    hw(
        SLOT_B,
        SlotState::PendingVerify,
        Some((SLOT_A, SlotState::Valid)),
    )
}

/// The new image runs and was marked valid.
fn new_valid() -> HardwareFacts {
    hw(SLOT_B, SlotState::Valid, Some((SLOT_A, SlotState::Valid)))
}

/// The bootloader fell back to the old image; the new slot is `Invalid`.
fn fell_back() -> HardwareFacts {
    hw(SLOT_A, SlotState::Valid, Some((SLOT_B, SlotState::Invalid)))
}

/// What the leaving tier writes for DDI action `42`: the attempt, then `att_boot` right before the restart.
///
/// With `cut`, the power goes inside that last commit (`mark_boot_selected`) and the outcome is the leaving tier's.
fn leaving_tier(kv: &FaultKv, cut: Option<Outcome>) {
    let mut s = store(kv);
    s.begin_ddi_attempt(&offer(), SLOT_B, false)
        .expect("the attempt begins");
    kv.reset_counters();
    if let Some(outcome) = cut {
        kv.cut_during(1, outcome);
    }
    let _ = s.mark_boot_selected();
    kv.revive();
    let want = match cut {
        Some(Outcome::Lost) => None,
        _ => Some(1),
    };
    assert_eq!(
        kv.u8_of("att_boot"),
        want,
        "the cut leaves what its outcome says"
    );
}

/// The early boot of the new image: the slot note, then the boot reconciliation.
fn new_image_boots(kv: &FaultKv) {
    let mut s = store(kv);
    let _ = note_boot_slot(&mut s, || Ok(SLOT_B));
    let out = reconcile_boot(&mut s, Ok(new_pending()), Some(V_NEW));
    assert_eq!(out.disposition, BootDisposition::AwaitHealthCheck);
}

/// The server must see exactly one success for action `42`, and the verdict never returns after its delivery.
fn assert_one_success_then_closed(kv: &FaultKv, tag: &str) {
    let mut s = store(kv);
    let pending = s
        .pending_verdict()
        .expect("readable")
        .unwrap_or_else(|| panic!("{tag}: the success verdict is lost"));
    assert_eq!(pending.finished(), Finished::Success, "{tag}");
    assert_eq!(pending.code(), None, "{tag}");
    assert!(!kv.has("att_ver"), "{tag}: the attempt is still stored");
    assert_eq!(
        s.mark_verdict_delivered(&id()),
        Ok(VerdictDelivery::Marked),
        "{tag}"
    );
    assert_eq!(
        s.mark_verdict_delivered(&id()),
        Ok(VerdictDelivery::NotPending),
        "{tag}: a second delivery"
    );
    for boot in 1..=2 {
        let kv = remount(kv);
        let mut s = store(&kv);
        reconcile_boot(&mut s, Ok(new_valid()), Some(V_NEW));
        assert_eq!(s.pending_verdict(), Ok(None), "{tag}: boot {boot}");
        assert_eq!(s.is_action_closed(&id()), Ok(true), "{tag}: boot {boot}");
    }
}

/// The server must see exactly one `1004 rolled_back` for action `42`, from the old image, and the version stays refused.
fn assert_one_rollback_then_closed(kv: &FaultKv, tag: &str) {
    let mut s = store(kv);
    let pending = s
        .pending_verdict()
        .expect("readable")
        .unwrap_or_else(|| panic!("{tag}: the rollback verdict is lost"));
    assert_eq!(pending.finished(), Finished::Failure, "{tag}");
    assert_eq!(pending.code(), Some(ProfileCode::RolledBack), "{tag}");
    assert_eq!(pending.detail_strs().first(), Some(&"rolled_back"), "{tag}");
    assert_eq!(s.refused(), Ok(Some(V_NEW)), "{tag}");
    assert_eq!(
        s.mark_verdict_delivered(&id()),
        Ok(VerdictDelivery::Marked),
        "{tag}"
    );
    assert_eq!(
        s.mark_verdict_delivered(&id()),
        Ok(VerdictDelivery::NotPending),
        "{tag}: a second delivery"
    );
    for boot in 1..=2 {
        let kv = remount(kv);
        let mut s = store(&kv);
        let out = reconcile_boot(&mut s, Ok(fell_back()), Some(V_OLD));
        assert_ne!(
            out.disposition,
            BootDisposition::ReportedRollback,
            "{tag}: boot {boot} reported again"
        );
        assert_eq!(s.pending_verdict(), Ok(None), "{tag}: boot {boot}");
        assert_eq!(s.refused(), Ok(Some(V_NEW)), "{tag}: boot {boot}");
        assert_eq!(s.is_action_closed(&id()), Ok(true), "{tag}: boot {boot}");
    }
}

#[test]
fn a_success_after_the_tier_switch_is_reported_once() {
    for (from, to) in SWITCHES {
        for cut in [None, Some(from.cut_outcome())] {
            let tag = format!("{from:?} -> {to:?}, cut {cut:?}");
            let kv = FaultKv::new();
            leaving_tier(&kv, cut);

            let kv = remount(&kv);
            new_image_boots(&kv);
            assert_eq!(kv.u8_of("att_act"), Some(1), "{tag}: the slot is noted");
            let mut s = store(&kv);
            assert_eq!(s.pending_verdict(), Ok(None), "{tag}: not before health");
            s.complete_attempt(V_NEW).expect("the health check passes");

            for switch in 0..3 {
                let kv = remount(&kv);
                let s = store(&kv);
                assert!(
                    s.pending_verdict().expect("readable").is_some(),
                    "{tag}: the verdict is lost by switch {switch}"
                );
            }
            assert_one_success_then_closed(&remount(&kv), &tag);
        }
    }
}

#[test]
fn a_power_cut_inside_the_new_tiers_boot_still_ends_as_one_success() {
    for (from, _) in SWITCHES {
        for cut in [None, Some(from.cut_outcome())] {
            let setup = |kv: &FaultKv| leaving_tier(kv, cut);
            let early = |s: &mut OtaStore<FaultKv>| {
                let _ = note_boot_slot(s, || Ok(SLOT_B));
                let _ = reconcile_boot(s, Ok(new_pending()), Some(V_NEW));
            };
            each_fault(&setup, &early, |kv, fault, n| {
                let tag = format!("{from:?} leaves, cut {cut:?}, boot {fault:?} at {n}");
                let kv = remount(kv);
                let mut s = store(&kv);
                let _ = note_boot_slot(&mut s, || Ok(SLOT_B));
                reconcile_boot(&mut s, Ok(new_pending()), Some(V_NEW));
                s.complete_attempt(V_NEW).expect("the health check passes");
                assert_one_success_then_closed(&kv, &tag);
            });

            let setup_healthy = |kv: &FaultKv| {
                leaving_tier(kv, cut);
                new_image_boots(kv);
            };
            let health = |s: &mut OtaStore<FaultKv>| {
                let _ = s.complete_attempt(V_NEW);
            };
            each_fault(&setup_healthy, &health, |kv, fault, n| {
                let tag = format!("{from:?} leaves, cut {cut:?}, health {fault:?} at {n}");
                let kv = remount(kv);
                reconcile_boot(&mut store(&kv), Ok(new_valid()), Some(V_NEW));
                assert_one_success_then_closed(&kv, &tag);
            });
        }
    }
}

#[test]
fn a_fall_back_to_the_old_image_reports_one_rolled_back() {
    for (old_tier, new_tier) in SWITCHES {
        for cut in [None, Some(old_tier.cut_outcome())] {
            for new_image_ran in [false, true] {
                let tag = format!(
                    "{old_tier:?} -> {new_tier:?}, cut {cut:?}, new image ran {new_image_ran}"
                );
                let kv = FaultKv::new();
                leaving_tier(&kv, cut);
                let kv = remount(&kv);
                if new_image_ran {
                    new_image_boots(&kv);
                }

                let kv = remount(&kv);
                let mut s = store(&kv);
                let out = reconcile_boot(&mut s, Ok(fell_back()), Some(V_OLD));
                assert_eq!(out.disposition, BootDisposition::ReportedRollback, "{tag}");
                assert_one_rollback_then_closed(&remount(&kv), &tag);
            }
        }
    }
}

#[test]
fn a_power_cut_inside_the_fall_back_boot_still_ends_as_one_rolled_back() {
    for (old_tier, _) in SWITCHES {
        for new_image_ran in [false, true] {
            let setup = |kv: &FaultKv| {
                leaving_tier(kv, None);
                if new_image_ran {
                    new_image_boots(kv);
                }
            };
            let fall_back = |s: &mut OtaStore<FaultKv>| {
                reconcile_boot(s, Ok(fell_back()), Some(V_OLD));
            };
            each_fault(&setup, &fall_back, |kv, fault, n| {
                let tag = format!(
                    "{old_tier:?} reports, new image ran {new_image_ran}, {fault:?} at {n}"
                );
                let kv = remount(kv);
                reconcile_boot(&mut store(&kv), Ok(fell_back()), Some(V_OLD));
                assert_one_rollback_then_closed(&kv, &tag);
            });
        }
    }
}

#[test]
fn a_reboot_between_the_record_and_its_delivery_keeps_the_verdict() {
    for (from, to) in SWITCHES {
        let tag = format!("{from:?} -> {to:?}");
        let kv = FaultKv::new();
        leaving_tier(&kv, None);
        let kv = remount(&kv);
        new_image_boots(&kv);
        store(&kv).complete_attempt(V_NEW).expect("healthy");
        let first = store(&kv).pending_verdict().expect("readable");
        assert!(first.is_some(), "{tag}");

        let mut kv = kv;
        for round in 0..4 {
            kv = remount(&kv);
            let mut s = store(&kv);
            reconcile_boot(&mut s, Ok(new_valid()), Some(V_NEW));
            assert_eq!(
                s.pending_verdict().expect("readable"),
                first,
                "{tag} {round}"
            );
        }
        assert_one_success_then_closed(&kv, &tag);
    }
}
