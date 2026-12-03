---
id: 026
title: The first SNTP answer of a boot sets the TLS clock unauthenticated
captured-on: 2026-12-03
doc-version: 1
status: open-defect
kind: defect
---

# Bug 026: The first SNTP answer of a boot sets the TLS clock unauthenticated

## Symptom
An on-path attacker who answers the first SNTP request after a boot chooses the wall clock anywhere from 2024-01-01 to 2036, and TLS certificate validity checks run against that time.

## Suspected Cause
SNTP is unauthenticated, and the first answer of a boot is checked only against the fixed `WALL_CLOCK_FLOOR_SECS` (2024-01-01) and `WALL_CLOCK_CEILING_SECS` (2036), not against the build date or a time kept across reboots.
`check_ntp_step` (since 2026-12-02, esp-hal) bounds only later answers of the same boot.
An authenticated source (NTS, Roughtime with a pinned key) is not available, and NTS needs a TLS session that itself needs a trusted clock.

## Linked Artefact
`crates/juggler/src/sntp.rs` (`check_ntp_time`, floor and ceiling); `crates/rustyfarian-esp-hal-network/examples/common/sntp.rs` ("Trust in the time"); the ESP-IDF examples' `EspSntp` in `crates/rustyfarian-esp-idf-network/examples/common/ddi_app.rs`.
PR #141 security review.

## Reproduction Confidence
high

## Severity
medium

## Environment
Both tiers at 23c0628 (`hal-examples`): `hal_*_ddi_tls` and `idf_*_ddi_tls` images, and any firmware following the READMEs' SNTP setup.

## Expected Behaviour
A boot refuses a first answer earlier than a trusted lower bound (the image's build time, or the newest time a previous boot trusted), so a server certificate that expired before that bound cannot pass.

## Actual Behaviour
Any first answer from 2024-01-01 on is accepted, so a certificate that expired after that date reads as valid when the attacker answers with a time inside its validity window.

## Reproduction Steps
1. Build `hal_c3_ddi_tls` with `NTP_SERVER` pointing at a lab NTP server under the tester's control.
2. Have that server answer the first request of a boot with 2024-06-01.
3. The helper sets the wall clock to that date, and TLS connects validate certificates against it.

## Suggested Fix Area
A build-time floor raised to the image's build date (small, but a build machine with a wrong clock makes images refuse the real time).
A trusted lower bound persisted in flash (the record store) and raised after each good sync, so a reboot cannot roll back past it.
Apply the same rule on both tiers (ADR 022); a far-future first answer still blocks TLS until reboot, a denial of service rather than a weaker check.

## Owner

## Links
- `docs/adr/027-ddi-transport-scope.md`, `docs/adr/028-esp-hal-ddi-tls-stack.md` (2026-12-02 entry) and `docs/features/ddi-client-v1.md` Constraints.
- [Bug 025](025-idf-sntp-resync-can-step-clock-back-2026-12-03.md): ESP-IDF re-syncs are not bounded either.

## Session Log
- 2026-12-02 — Left open by design in the PR #141 SNTP fix, which bounds only re-syncs on esp-hal.
- 2026-12-03 — Captured as a defect via /bug.
