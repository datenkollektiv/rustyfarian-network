//! Interrupted commits across tiers (ADR 029, decision 10): a commit cut between its entry write and its bitmap update reads as the new value on `esp-nvs` and as the old one on ESP-IDF, and the next boot may run the other tier.
//!
//! The commit that matters most is `att_boot`: written after the boot slot was switched, its interrupted outcome is read by the image that boots next, the new one or, after a bootloader rollback, the old one.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::support::*;
use crate::ota::persist::fault_kv::{FaultKv, Outcome, Val};
use crate::ota::persist::{reconcile_boot, BootDisposition, OtaStore, SettleOutcome};
use crate::ota::wire::RollbackReason;
use crate::ota::SlotState;

const OUTCOMES: [Outcome; 2] = [Outcome::Applied, Outcome::Lost];

/// Commits of `begin_attempt` from a counter-only store, so the next commit is `att_boot`.
fn begin_commits(slot_was_invalid: bool) -> usize {
    let kv = FaultKv::new();
    put_counter(&kv, 4);
    kv.reset_counters();
    store(&kv)
        .begin_attempt(V_NEW, SLOT_B, slot_was_invalid)
        .unwrap();
    kv.commits()
}

/// The flash after `begin_attempt` and an `att_boot` commit cut with `outcome`.
fn after_cut_att_boot(outcome: Outcome, slot_was_invalid: bool) -> FaultKv {
    let n = begin_commits(slot_was_invalid) + 1;
    let kv = FaultKv::new();
    put_counter(&kv, 4);
    kv.reset_counters();
    kv.cut_during(n, outcome);
    let mut s = store(&kv);
    s.begin_attempt(V_NEW, SLOT_B, slot_was_invalid).unwrap();
    assert!(s.mark_boot_selected().is_err(), "the cut hits att_boot");
    kv.revive();
    assert_eq!(kv.has("att_boot"), outcome == Outcome::Applied);
    FaultKv::from_map(kv.snapshot())
}

fn boot_new(kv: &FaultKv, state: SlotState) -> BootDisposition {
    reconcile_boot(&mut store(kv), Ok(hw(SLOT_B, state, None)), Some(V_NEW)).disposition
}

fn boot_rolled_back(kv: &FaultKv) -> BootDisposition {
    reconcile_boot(
        &mut store(kv),
        Ok(hw(
            SLOT_A,
            SlotState::Valid,
            Some((SLOT_B, SlotState::Invalid)),
        )),
        Some(V_OLD),
    )
    .disposition
}

#[test]
fn att_boot_lost_after_switch_new_image_completes() {
    for outcome in OUTCOMES {
        let kv = after_cut_att_boot(outcome, false);
        assert_eq!(
            boot_new(&kv, SlotState::PendingVerify),
            BootDisposition::AwaitHealthCheck,
            "{outcome:?}"
        );
        assert_eq!(kv.u8_of("att_act"), Some(1), "{outcome:?}");
        // Health passed, the image was marked valid: the next boot completes the attempt.
        assert_eq!(
            boot_new(&kv, SlotState::Valid),
            BootDisposition::Settled(SettleOutcome::NoRequest),
            "{outcome:?}"
        );
        assert!(!kv.has("att_ver") && !kv.has("att_slot"), "{outcome:?}");
        assert!(!kv.has("rb") && !kv.has("rej_ver"), "{outcome:?}");
    }
}

#[test]
fn att_boot_lost_after_switch_rollback_reports_once() {
    for outcome in OUTCOMES {
        let kv = after_cut_att_boot(outcome, false);
        let id = kv.u32_of("att_id").unwrap();
        assert_eq!(
            boot_rolled_back(&kv),
            BootDisposition::ReportedRollback,
            "{outcome:?}"
        );
        assert_eq!(kv.u8_of("rb"), Some(1));
        assert_eq!(kv.u32_of("rb_id"), Some(id));
        assert_eq!(kv.str_of("rej_ver").as_deref(), Some("2.0.0"));
        kv.reset_counters();
        boot_rolled_back(&kv);
        assert_eq!(
            kv.commits(),
            0,
            "{outcome:?}: the second boot writes nothing"
        );
    }
}

/// With a target slot that was already `Invalid`, a lost `att_boot` cannot be told from a cut right before it: the old window of `reconcile` (no report when the new image dies before it marks itself activated), which a lost commit does not widen.
#[test]
fn att_boot_lost_with_an_invalid_target_slot_equals_a_cut_before_it() {
    let lost = after_cut_att_boot(Outcome::Lost, true);
    let before = {
        let n = begin_commits(true);
        let kv = FaultKv::new();
        put_counter(&kv, 4);
        kv.reset_counters();
        kv.cut_during(n, Outcome::Applied);
        let _ = store(&kv).begin_attempt(V_NEW, SLOT_B, true);
        kv.revive();
        FaultKv::from_map(kv.snapshot())
    };
    assert_eq!(lost.snapshot(), before.snapshot());
    assert_eq!(boot_rolled_back(&lost), boot_rolled_back(&before));
}

/// Every id a record still carries after any interrupted commit.
fn carried_ids(map: &BTreeMap<String, Val>) -> Vec<(String, u32)> {
    ["att_ctr", "att_id", "rb_id", "rq_id", "ddi_att"]
        .iter()
        .filter_map(|key| match map.get(*key) {
            Some(Val::U32(v)) => Some((String::from(*key), *v)),
            _ => None,
        })
        .collect()
}

/// A named sequence: its setup and its run.
type Sequence = (&'static str, fn(&FaultKv), fn(&mut OtaStore<FaultKv>));

/// Sequences that hand out or carry ids: an attempt, an operator request, its report, a report adopted without an id.
fn id_sequences() -> Vec<Sequence> {
    let v: Vec<Sequence> = alloc::vec![
        (
            "attempt",
            |kv| put_counter(kv, 4),
            |s| {
                if s.begin_attempt(V_NEW, SLOT_B, false).is_ok() {
                    let _ = s.mark_boot_selected();
                }
            }
        ),
        (
            "request+report",
            |_| {},
            |s| {
                let _ = s.note_rollback(RollbackReason::Operator, SLOT_B);
                let _ = s.settle_request(SLOT_A);
            }
        ),
        (
            "report adoption",
            |kv| {
                put_counter(kv, 6);
                kv.put_u8("rb", 1).put_str("rb_why", "unknown");
            },
            |s| {
                let _ = s.pending_report();
            },
        ),
    ];
    #[cfg(feature = "ota-ddi")]
    let v = {
        let mut v = v;
        v.push(("ddi attempt", |kv| put_counter(kv, 8), ddi_attempt));
        v
    };
    v
}

#[cfg(feature = "ota-ddi")]
fn ddi_attempt(s: &mut OtaStore<FaultKv>) {
    use crate::ota::ddi::wire::{ActionId, PollResponse};
    use crate::ota::ddi::AdmittedOffer;
    let artifact =
        PollResponse::parse(br#"{"_links":{"deploymentBase":{"href":"http://h/fw.bin"}}}"#)
            .expect("poll")
            .deployment_base
            .expect("link");
    let offer = AdmittedOffer {
        action: ActionId::parse("42").unwrap(),
        version: V_NEW,
        artifact,
        sha256: [0; 32],
        size: 1234,
        success_detail: None,
    };
    let _ = s.begin_ddi_attempt(&offer, SLOT_B, false);
}

#[test]
fn in_doubt_counter_never_reissues_a_carried_id() {
    for (name, setup, run) in id_sequences() {
        let total = total_commits(&setup, &run);
        for n in 1..=total {
            for outcome in OUTCOMES {
                let kv = FaultKv::new();
                setup(&kv);
                kv.reset_counters();
                kv.cut_during(n, outcome);
                run(&mut store(&kv));
                kv.revive();
                let map = kv.snapshot();
                let carried = carried_ids(&map);
                let ctx = format!("{name}: commit {n} {outcome:?}, carried {carried:?}");
                let next = store(&FaultKv::from_map(map))
                    .next_attempt_id()
                    .unwrap_or_else(|e| panic!("{ctx}: {e:?}"));
                for (key, id) in &carried {
                    assert!(next > *id, "{ctx}: next id {next} reissues {key} = {id}");
                }
            }
        }
    }
}
