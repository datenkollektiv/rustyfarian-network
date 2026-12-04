---
id: 024
title: esp-hal record store reports a lost record once per foreign nvs sector
captured-on: 2026-12-03
doc-version: 4
status: closed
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
high

## Environment
`juggler` at 23c0628 (`hal-examples`), any esp-hal DDI image (`hal_*_ddi_tls`, `hal_*_ddi_tls_measure`); seen on the remote bench on the C6 (five boots) and the S3 (one) on 2026-12-01, and on the C3 after an update on 2026-12-04, depending on where the ESP-IDF pages landed.
The same path hits a fleet device that moves from ESP-IDF to esp-hal firmware with its `nvs` partition intact.

## Expected Behaviour
One boot reports the loss as 1005, and after its acknowledgement no later boot raises it again for the same foreign data.

## Actual Behaviour
Each boot clears one foreign sector and the next boot raises the finding again, so up to five offered actions are spent on 1005 reports and never retrieved.
The finding can also first appear on the boot after an update: the first boot of the remote-bench run on 2026-12-04 raised nothing, the update's own commits rotated the log into a foreign sector, and the updated image then reported 1005 `records_unreadable` for the action that had just installed it, while it logged `image 1.4.0 is healthy; the slot is marked valid`.
The server then most likely records a failed update for a device that runs the new image (not confirmed: the next run's target reset deleted the action).

## Reproduction Steps
1. Append `tmp/repro-flash-kv-foreign-sectors.rs` to `crates/juggler/src/ota/persist/tests/flash_kv.rs`: a log in sector 0, sectors 1 to 5 filled with `0x00`.
2. Run `just test-ota`.
3. The test expects 1 boot that reports the loss and counts 5.

## Suggested Fix Area
`FlashKv::acknowledge_record_loss` (or the commit that stores the finding): erase every orphan sector, one that holds no valid snapshot, since nothing recoverable is lost there.
Keep the finding for a real loss behind the adopted snapshot; the host repro becomes the regression test.
Erasing on acknowledgement does not cover the post-update case, where no finding was raised before the log reached the foreign sector: also check whether `open` (or the rotation) can tell foreign data from a committed snapshot, and never pin a finding raised mid-attempt on the attempt's own action.

## Fix
`FlashKv::open` marks every orphan sector that is neither the newest snapshot's sector nor the next as stale, and the first commit after the open erases those sectors once its snapshot has landed (`FlashKv::erase_stale`).
A newer snapshot can lie only behind the newest one or in the next sector, so a stale sector holds nothing to recover; a failed erase keeps the sector stale for the next commit.
Host tests in `crates/juggler/src/ota/persist/tests/flash_kv.rs`: `foreign_sectors_behind_the_log_raise_the_finding_on_one_boot_only` (the repro, 5 boots before), `a_log_rotating_into_foreign_sectors_raises_no_finding` (the post-update case), `a_power_cut_while_stale_sectors_are_erased_keeps_the_old_or_the_new_state`.

## Owner

## Links
- Run of 2026-12-04: `c3/ddi-tls-hal`, `hal_c3_ddi_tls` 1.4.0, action 36, after an `idf_c3_mqtts_acceptance` job on the same board (local log `tmp/ddi-tls-hal_c3_ddi_tls-20261204-025335.log`, lines 92 to 247).
- The `ddi-tls-hal` checks pass on this run: their step 5 matches `verdict for action … delivered` whichever verdict it was.
- `docs/project-lore.md` "Remote Bench" entry on the lost-record finding.
- `bench/runbook/ddi-tls-measure.md` NVS section (bench workaround: repeat until a boot logs no `a damaged record may have been newer` line).
- rustyfarian-bench request for a per-check partition erase (`erase = ["nvs", "ota_1"]`).

## Session Log
- 2026-12-01 — Found on the remote bench during the TLS measurement runs and reproduced on the host.
- 2026-12-03 — Captured as a defect via /bug.
- 2026-12-04 — Seen after an update on the C3 (wave 2026-12 bench pass): a healthy update was reported 1005; severity raised to high.
- 2026-12-04 — Fixed in the working tree (stale sectors erased by the first commit after an open), three host tests.
- 2026-12-04 — Bench, `ddi-tls-hal` 1.5.0 right after ESP-IDF jobs: C3 one 1005 boot (foreign data in the rotation target), then pass with no finding; C6 pass on the first run (five 1005 boots before); hawkBit shows actions 42 and 43 `finished`.
- 2026-12-04 — Closed: fix confirmed on the host tests and the C3/C6 bench.
