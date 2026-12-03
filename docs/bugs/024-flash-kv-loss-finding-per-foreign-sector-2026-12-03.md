---
id: 024
title: esp-hal record store reports a lost record once per foreign nvs sector
captured-on: 2026-12-03
doc-version: 1
status: open-defect
kind: defect
---

# Bug 024: esp-hal record store reports a lost record once per foreign nvs sector

## Symptom
After an ESP-IDF image ran on a board, the esp-hal DDI image reports 1005 `records_unreadable` on up to five consecutive boots instead of one, although every boot delivered and acknowledged the finding.

## Suspected Cause
`FlashKv::open` re-derives the lost-record finding from flash on every boot, and it checks only the sector right behind the newest snapshot and the sector the log rotates into next.
A foreign-data sector there (an ESP-IDF NVS page) raises the finding, the next commit erases only that one sector and moves the log into it, and the next boot then finds the following foreign sector.
With 6 `nvs` sectors that is up to 5 boots of 1005, one per foreign sector, whatever `acknowledge_record_loss` cleared.

## Linked Artefact
`crates/juggler/src/ota/persist/flash_kv.rs` (`open`, the `lost_in_target` check, `acknowledge_record_loss`).
Host reproduction kept out of the tree: `tmp/repro-flash-kv-foreign-sectors.rs`, a test to append to `crates/juggler/src/ota/persist/tests/flash_kv.rs`.
Bench logs of 2026-12-01 in `bench/runbook/ddi-tls-measure.md`; lore in `docs/project-lore.md` "Remote Bench".

## Reproduction Confidence
high

## Severity
medium

## Environment
`juggler` at 23c0628 (`hal-examples`), any esp-hal DDI image (`hal_*_ddi_tls`, `hal_*_ddi_tls_measure`); seen on the remote bench on the C6 (five boots) and the S3 (one), not on the C3, depending on where the ESP-IDF pages landed.
The same path hits a fleet device that moves from ESP-IDF to esp-hal firmware with its `nvs` partition intact.

## Expected Behaviour
One boot reports the loss as 1005, and after its acknowledgement no later boot raises it again for the same foreign data.

## Actual Behaviour
Each boot clears one foreign sector and the next boot raises the finding again, so up to five offered actions are spent on 1005 reports and never retrieved.

## Reproduction Steps
1. Append `tmp/repro-flash-kv-foreign-sectors.rs` to `crates/juggler/src/ota/persist/tests/flash_kv.rs`: a log in sector 0, sectors 1 to 5 filled with `0x00`.
2. Run `just test-ota`.
3. The test expects 1 boot that reports the loss and counts 5.

## Suggested Fix Area
`FlashKv::acknowledge_record_loss` (or the commit that stores the finding): erase every orphan sector, one that holds no valid snapshot, since nothing recoverable is lost there.
Keep the finding for a real loss behind the adopted snapshot; the host repro becomes the regression test.

## Owner

## Links
- `docs/project-lore.md` "Remote Bench" entry on the lost-record finding.
- `bench/runbook/ddi-tls-measure.md` NVS section (bench workaround: repeat until a boot logs no `a damaged record may have been newer` line).
- rustyfarian-bench request for a per-check partition erase (`erase = ["nvs", "ota_1"]`).

## Session Log
- 2026-12-01 — Found on the remote bench during the TLS measurement runs and reproduced on the host.
- 2026-12-03 — Captured as a defect via /bug.
