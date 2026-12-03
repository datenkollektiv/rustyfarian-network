---
id: 025
title: ESP-IDF SNTP re-sync can step the TLS clock back without bound
captured-on: 2026-12-03
doc-version: 1
status: open-defect
kind: defect
---

# Bug 025: ESP-IDF SNTP re-sync can step the TLS clock back without bound

## Symptom
On the ESP-IDF tier a spoofed SNTP re-sync can move the system clock back by any amount above the 2024-01-01 floor, so an expired server certificate can read as valid again.

## Suspected Cause
The ESP-IDF examples set the system clock with esp-idf-svc `EspSntp::new_default`, whose periodic re-syncs apply any answer, and the TLS stack reads that clock.
The esp-hal helper refuses such a step since 2026-12-02 (`juggler::sntp::check_ntp_step`, at most `MAX_NTP_STEP_BACK` = 5 s back), and the ESP-IDF tier has no equivalent.
Code reading, not reproduced with a spoofed server.

## Linked Artefact
`crates/rustyfarian-esp-idf-network/examples/common/ddi_app.rs` (`EspSntp::new_default`, `wait_for_clock`); `crates/rustyfarian-esp-idf-network/README.md` SNTP snippet.
Rule to reuse: `crates/juggler/src/sntp.rs` (`check_ntp_step`); PR #141 security review.

## Reproduction Confidence
medium

## Severity
medium

## Environment
`rustyfarian-esp-idf-network` at 23c0628 (`hal-examples`), every `idf_*_ddi_tls` image and any firmware that follows the README's `EspSntp` snippet; ESP-IDF v6.1.

## Expected Behaviour
Once SNTP has set the clock in a boot, a later answer may move it back by at most `MAX_NTP_STEP_BACK`, as on the esp-hal tier (ADR 022 parity).

## Actual Behaviour
Every re-sync answer above the floor and below the ceiling sets the system clock, wherever it lies relative to the current time.

## Reproduction Steps
1. Build and run `idf_c3_ddi_tls` against a lab NTP server under the tester's control.
2. Let the first sync set the correct time, then have the server answer a later re-sync with a time a year earlier.
3. The system clock and the certificate validity check follow the earlier time.

## Suggested Fix Area
The time-sync notification of `EspSntp` (esp-idf-svc `SntpConf` with a sync callback, or `sntp_set_time_sync_notification_cb`) or a custom sync function that runs `check_ntp_step` before `settimeofday`.
If the callback cannot refuse a step, record the limit in the ESP-IDF README and ADR 027 instead of claiming parity.

## Owner

## Links
- `docs/adr/027-ddi-transport-scope.md` and `docs/features/ddi-client-v1.md` Constraints (residual clock risk).
- [Bug 026](026-first-sntp-answer-is-unauthenticated-2026-12-03.md): the first answer of a boot, on both tiers.

## Session Log
- 2026-12-02 — Recorded as a tier gap while fixing the PR #141 SNTP spoofing finding on esp-hal.
- 2026-12-03 — Captured as a defect via /bug.
