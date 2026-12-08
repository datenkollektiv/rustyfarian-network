# ADR 029: NVS Is the Shared Store on Both Tiers

## Status

Accepted (2026-12-08); proposed 2026-12-05, implemented for 0.10.0 (2026-12-07).

- It supersedes [ADR 015](015-esp-hal-provisioning.md) §4 and its "On declining NVS interop" consequence, and it extends [ADR 022](022-tier-parity-one-async-api.md) to on-flash state.
- The implementation follows the maintainer decisions of 2026-12-05 and 2026-12-06; see Implementation (2026-12-07) for what ran on hardware.
- The refined page-level `Mixed` rule (decision 9) was adopted by the maintainer on 2026-12-07; its residual blind spot stays open.
- The feature gate, a DDI switch in both directions, passed on 2026-12-09 on the remote bench (both directions, C3 and C6) and, with the consumer-board run of 2026-12-07, was closed by the maintainer; it gated the feature's release sign-off, not the design.
- Required before 0.10.0 (2026-12-08): the DDI tier switch in both directions, with the prepared `ddi-tls-switch` checks for C3 and C6, which passed on 2026-12-09; accepted limits and roadmap items: see Open Questions.
- The eFuse key proof (the `HmacKey` source on hardware, both tiers) is a separate roadmap item and gates only the production key source.
- The feature doc is [tier-neutral-stores-v1](../features/tier-neutral-stores-v1.md).
- A pending LTE proposal from a consumer also uses the number 029 and needs renumbering if it is taken.

## Context

[ADR 015](015-esp-hal-provisioning.md) §4 chose a hand-rolled A/B record store in a dedicated non-NVS partition.
It declined NVS on bare metal because no crate implemented the NVS format, and it accepted that "a cross-tier firmware swap re-provisions the device".

That reason no longer holds, because `esp-nvs` 0.6.3 implements the format for bare metal, and the spike below read ESP-IDF data on hardware.
The goal is firmware that switches between the tiers by a DDI update, in both directions, with no USB and no portal visit; a swap that re-provisions the device does not fit that goal.

Before 0.10.0 an esp-hal image destroyed ESP-IDF NVS data.
`open_records` in `crates/rustyfarian-esp-hal-network/src/ota/records.rs` was hard-wired to the first partition of subtype `nvs` and stored a `FlashKv` log there, and the first commit of an empty store erased every non-blank sector.

The ESP-IDF OTA record backend is `EspNvsKv` (`crates/rustyfarian-esp-idf-network/src/ota/store.rs`).
The ESP-IDF provisioning store is `ProvisioningStore` over NVS namespace `rf_prov`.
Both tiers map `ota_0` and `ota_1` to slot ids 0 and 1, and any other label to the factory slot.

## Decision

1. One on-flash format on both tiers is the default, not an opt-in, because few devices are in the wild.
2. The format is ESP-IDF NVS in the standard `nvs` partition.
   The ESP-IDF tier stays as it is, and esp-hal reads and writes NVS through the `esp-nvs` crate (0.6.3, MIT OR Apache-2.0).
   The standard stays in use, with factory NVS images and partition-generator tooling, and no import or new partition-table rows are needed.
3. The code abstraction is the two `juggler` traits `OtaKv` and `ProvisioningKv`, with one esp-hal backend for each over `esp-nvs`.
   Both tiers use the same namespaces and keys: `ota` for OTA records and `rf_prov` for the provisioning record (`juggler::provisioning::kv_store::NVS_NAMESPACE`).
4. The two home-grown esp-hal formats are removed in the same release.
   These are the `FlashKv` record log (`juggler` feature `ota-flash-kv`, `crates/juggler/src/ota/persist/flash_kv.rs`, used by `src/ota/records.rs` of the hal crate) and the provisioning TLV record with the A/B double-buffered store of ADR 015 §4 (`juggler` feature `flash-store`).
5. There is no migration for existing esp-hal devices.
   None are in the wild, and an existing one is re-provisioned through the portal; its old record log in `nvs` is discarded by the sweep (decision 12), and the provisioning TLV region at its raw offset is left alone.
   A pre-0.10.0 provisioning record that sits on the `nvs` partition's range is refused at every open as `Unreadable::Foreign` until `nvs` is erased once, with nothing written; the sweep never erases it (host-tested 2026-12-08).
   So erasing `nvs` sanitises only a device provisioned through NVS alone; an upgraded esp-hal device also needs its old TLV region wiped, or a full-chip erase and re-provisioning when that offset is unknown.
6. NVS encryption is part of this feature on both tiers, opt-in per image.
   The encryption code lives in this repository, and `esp-nvs` is not patched, forked or vendored.
   - The on-flash format is exactly ESP-IDF v6.1 NVS encryption: XTS-AES-256 per 32-byte entry, header and bitmap in plaintext, CRCs over the plaintext, with software AES (`aes` 0.8).
   - The key scheme is ESP-IDF's HMAC eFuse derivation on the ESP32-C3, C6 and S3; the classic ESP32 is plaintext only.
   - The eFuse key proof is a roadmap item (2026-12-06); this round proves format, layer and probe with throwaway test keys only.
   - Approval is split (maintainer decision, 2026-12-06): format, layer and probe are approved once the hardware steps without eFuse pass on the remote bench.
7. The change is breaking for consumers of both tiers and ships in 0.10.0.
8. There is one handle type, `NvsPartition`, on both tiers, opened as `NvsPartition::open(hardware, protection)`.
   `NvsProtection` is a shared `juggler` value, `Plaintext` (the default) or `HmacKey(HmacKeyId)`, and it is `#[non_exhaustive]`.
   `open_records`, `ProvisioningStore::open`, the ESP-IDF provisioning builder, `WifiMqttBoot::load*` and the portal runners take `&NvsPartition` on both tiers, and the hardware argument is the only tier difference; there is no `From<EspDefaultNvsPartition>` shortcut.
   The ESP-IDF radio managers keep taking `Option<EspDefaultNvsPartition>`, which the ESP-IDF-only `NvsPartition::esp_partition()` supplies (a tier gap, ADR 022).
9. A read-only pre-mount probe runs before every mount, on both tiers, and nothing is written when it refuses.
   - The rule is "64 bits of verified checksum evidence, misses never veto", from the host spike.
   - Classes are `Blank`, `Empty`, `Plaintext`, `Encrypted` and `Unreadable` (`Foreign`, `Mismatch`, `Weak`, `Ambiguous`, `Mixed`); decisions are `Accept`, `AcceptNoEvidence` and `Refuse`.
   - A refusal is `NvsOpenRefusal::Probe(class)` and carries the class found.
   - A mode change (plaintext to encrypted or back) on a provisioned device is refused, with no migration and nothing written.
   - Only a keyed open tries both readings, so the class of a mode change depends on its direction: a keyed open of a plaintext partition finds `Plaintext`, and a plaintext open of an encrypted one finds `Mismatch`, the class of a wrong key.
   - The page-level check refuses a verified reading as `Mixed` when a valid page holds WRITTEN entries with no hit and at least one stray miss, that is a miss not continuing a run of orphan payload after an erased entry (refined rule, 2026-12-07, see Consequences).
10. Neither tier ever generates or burns a key, and a slot whose purpose is not HMAC_UP, or that software can read (`RD_DIS` not set), is refused on both tiers.
    - On ESP-IDF a guard runs in front of NVS init: sdkconfig check, a check that nothing mounted NVS before it, the eFuse slot check, the key derivation with `esp_hmac_calculate`, the keyed probe over `esp_partition_read_raw`, and then ESP-IDF's own NVS does the encryption.
    - For `HmacKey` the guard registers a key scheme whose key generation always fails, so `nvs_flash_init` can never reach its automatic key burn.
    - On an image built with `CONFIG_NVS_ENCRYPTION`, the guard deregisters, before its first check, the key scheme ESP-IDF registered at startup, so a refused open leaves no path to that burn either; a later `nvs_flash_init` fails with `ESP_ERR_INVALID_ARG` (compile-checked with the overlay only, never run).
    - On esp-hal the keys come from our own bounded 32-byte HMAC_UP register sequence with the HMAC, SHA and DS clocks (maintainer decision E1), not from the esp-hal driver, whose waits are unbounded.
11. ESP-IDF mounts with `take_with(false)`, so a full partition or a newer NVS version is reported (`NvsOpenError::NeedsErase`) and never erased.
    esp-hal mounts `esp-nvs` with purge off in plaintext mode and on in encrypted mode.
    With purge off, an erased or replaced plaintext value, a credential included, stays readable until its page is reclaimed, while ESP-IDF v6.1 zeroes erased entries; a factory reset that must leave no credential erases the `nvs` row.
12. The old esp-hal record log is removed by a sweep at the first open, on both tiers.
    A sector is erased only on positive recognition: a CRC-valid first snapshot, or a sealed but unmarked one, re-checked right before its erase.
    A valid NVS page, a blank sector and anything outside the `nvs` row are never erased.
    The sweep runs after the probe accepted, when the partition holds a valid NVS page or when every non-blank sector is old log.
    Beside any other sector (foreign data, a torn first snapshot) it waits (`Sweep::Deferred`) and erases nothing; the manual fallback is to erase `nvs` once.
13. Test keys come from the bench-only feature `nvs-encryption-bench-key` on both tiers, never from a public raw-key API.
    The key comes from `NVS_BENCH_KEY` at build time, never from a literal, and an empty or malformed value is refused at open.
    `NvsProtection::BenchKey` opens only the test partition `nvs_enc` (`partitions.nvs-enc-bench.csv`), never `nvs`.
    `just check-no-bench-key` fails `just verify` and the release recipes when a publish configuration enables the feature.
14. OTA record writes tolerate either outcome of a lost bitmap update on either tier: every key a sequence writes may read its old or its new value after a power cut (host-tested in `ota::persist::tests::in_doubt`).

## Spike Evidence (2026-12-05)

<details>
<summary>Host, build and hardware results of the spike</summary>

- Host: an image written by the ESP-IDF v6.1 NVS partition generator was read by `esp-nvs`, including u8, u32, strings (one spanning several entries) and an empty string.
- Host: images written and modified by `esp-nvs`, including 5000 rewrites in a 6-page partition, passed the integrity check of ESP-IDF v6.1 `nvs_tool.py`.
- Build: `esp-nvs` builds for `riscv32imc`, `riscv32imac` and `xtensa-esp32s3` bare metal without its chip features.
- Build: the chip features need `esp-storage` below 0.10, while the workspace pins `=0.10.0`, so the backend supplies its own `NorFlash` and a software CRC32 (`esp_nvs::platform::software_crc32`).
- Hardware: remote bench, ESP32-C3 Super Mini, 2026-12-05, check `c3/nvs-spike`, examples `idf_c3_nvs_spike` and `hal_c3_nvs_spike`.
- Hardware: C3 ran three jobs in a row (the ESP-IDF image wrote keys, the esp-hal image read them and wrote its own, the ESP-IDF image read the esp-hal keys); all values matched in both directions, including a key that each tier overwrote in turn.
- Hardware: the C3 partition held namespaces of earlier bench jobs and four full pages; `esp-nvs` reported no corrupted page, and opening took 996 bytes of heap.
- Hardware: ESP32-C6-DevKitC-1, 2026-12-05, check `c6/nvs-spike`, examples `idf_c6_nvs_spike` and `hal_c6_nvs_spike`, with the same three jobs and all values matched in both directions.
- Hardware: on the C6, `esp-nvs` reported 4 of 6 pages as corrupted (504 illegal entries) and still read and wrote correctly in the remaining pages, and opening took 996 bytes of heap; the ESP-IDF job before and after that run also worked.
- Hardware: ESP32-S3 DevKit, 2026-12-06, check `s3/nvs-spike`, examples `idf_esp32s3_nvs_spike` and `hal_esp32s3_nvs_spike`, with the same three jobs and all values matched in both directions.
- Hardware: on the S3, the partition already held ESP-IDF's `nvs.net80211`, `phy` and `misc` namespaces from earlier bench jobs plus four full pages; `esp-nvs` reported no corrupted page, opening took 1144 bytes of heap, and reading and writing beside the Wi-Fi/PHY namespaces is covered.
- Not covered: power loss during a write on real flash, and whether the cross-tier boot reconciliation closes an update with success.
- Dependency risk: `esp-nvs` has one maintainer, 13 releases, and its latest release is from 2026-10-22.
- Correction (2026-12-06): the spike examples' flash wrappers called the inherent `FlashStorage::write` and `read` of `esp-storage` 0.10, which shadow the `NorFlash` trait methods.
  The inherent `write` reads, erases and rewrites the whole 4 KB sector, so every esp-hal write in the 2026-12-05 and 2026-12-06 plaintext cross-tier runs (C3, C6 and S3) went through a sector rewrite, not a NOR write, and the values still matched.
  The 996 B heap figure and the C6's "4 of 6 pages corrupted" were measured on that path; the C6 rerun on the NOR path (2026-12-06) still found the same 4 corrupted pages, so the sector rewrite did not cause them, and the old record log stays the likely cause, not a proven one.
  The library's own `SharedFlash` calls the trait methods and is not affected; the spike wrappers now call `NorFlash::write` and `ReadNorFlash::read` explicitly.

</details>

### Bench Round (2026-12-06)

<details>
<summary>Remote bench results without eFuse</summary>

- Plaintext cross-tier on the C3 passed in both directions with the fixed wrappers (esp-hal read ESP-IDF's keys, and ESP-IDF read esp-hal's), with 0 corrupted pages and 1036 B of heap to open.
- Encryption round trip on a dedicated test partition `nvs_enc` (data, nvs, 0x12000, 0x8000 bytes), with throwaway test keys supplied by the firmware, on the ESP32-C3, ESP32-C6, ESP32-S3 and classic ESP32 WROOM-32.
- ESP-IDF wrote with its own NVS encryption (`nvs_flash_secure_init_partition`), esp-hal read through the encrypting layer under unpatched `esp-nvs`, overwrote, added and deleted keys, and ESP-IDF read every value back on all four chips.
- The first runs on C6, S3 and ESP32 used the sector-rewrite path; all four chips were rerun on the NOR path with the fix and passed in both directions, plaintext and encrypted (layer counters: 0 refused writes, 0 unaligned accesses, 0 erases).
- The test partition held byte-identical contents on all four chips after the same job.
- Fail-closed: on all four chips, esp-hal and ESP-IDF images with a wrong key, and in plaintext mode, were refused (probe class `Mismatch`) and did not mount; the partition hash was unchanged in 16 of 16 cases, and a following ESP-IDF readback with the right key read every value.
- esp-radio did not write to `nvs` in the Wi-Fi connect, suspend and reconnect sequence: the raw hash of the default `nvs` partition was unchanged on all four chips.
- Cost on six used pages (esp-hal): probe about 180–245 ms, open about 175–240 ms, and the open kept 1180 B of heap; the ESP-IDF probe took 95–180 ms, plus 19–44 ms for secure init.
- With the free heap cut to 16900 B before the open, 15720 B remained; the maintainer accepted that headroom on 2026-12-06, it is monitored, and a measurement with a real TLS session is a roadmap item.
- The stack figures include esp-storage's 4 KB read buffer and are not production figures.
- The classic ESP32 also passed the plaintext cross-tier check; it has no HMAC peripheral, and its production key source (flash encryption with an `nvs_keys` partition) stays out of scope.
- Not done: a host decrypt of a flash dump (the bench cannot read flash back), power loss during a layer write on hardware, the ESP-IDF wrong-key mount control, the cross-tier lost-bitmap job on `ota` keys, and the page-level plaintext "mixed" refusal.

</details>

## Host Spike (2026-12-06)

This round ran on the host only, and nothing ran on hardware.

- The encrypting layer under unpatched `esp-nvs` 0.6.3 uses the ESP-IDF v6.1 NVS encryption format, reads images written by ESP-IDF's generator, and its writes pass ESP-IDF's tools.
- About 86,000 power-cut cases per configuration, covering every write and erase cut and torn byte prefixes, gave the same value-level results with and without the layer; no defect was found in the layer.
- One encryption-specific case appeared under a sampled partial-erase model in a 4-page partition: a page was left "not blank but not initialised".
- Without a pre-mount probe, `esp-nvs` opens with a wrong key or wrong mode and returns success, marking every entry erased.
- The read-only probe accepted the right key or mode and refused the wrong one in every case, writing nothing when refusing.
- Known gap: in plaintext mode a partition that mixes plaintext and encrypted pages is accepted, so a page-level check is needed.
- A blank partition says nothing about the key.
- `esp-nvs` 0.6.3 has power-cut recovery gaps of its own (a torn page header left with a bad CRC, torn recovery leaving orphan entries, partial erases losing keys), identical without encryption; they are reported upstream with minimal reproductions, and `esp-nvs` is not patched.
- Cross-tier: after a power cut between a complete entry write and its bitmap update, `esp-nvs` mostly keeps the new value while ESP-IDF keeps the old one (ESP-IDF side modelled from its source, not executed).
- Opening a dedicated partition with caller-supplied keys (`nvs_flash_secure_init_partition`) links without turning NVS encryption on, on the C3, C6 and S3.
- The esp-hal flash cost of the layer plus software AES is at most about 20 KB.

## Implementation (2026-12-07)

- `juggler::nvs` holds the pure half: the probe, the old-log recognition and sweep (`pre_mount`), the ESP-IDF guard decision, the cipher, the key derivation and the encrypting `NorFlash` layer.
- `rustyfarian-esp-hal-network` mounts `esp-nvs` behind `nvs::NvsPartition` (backends `NvsOtaKv` and `NvsProvisioningKv`); `rustyfarian-esp-idf-network` puts its guard in front of ESP-IDF's NVS in `nvs::NvsPartition`.
- The `FlashKv` record log (`ota-flash-kv`), the provisioning TLV store (`flash-store`) and `OtaKv::newer_record_lost` are removed.
- The spike examples and their bench checks are removed; they stay in commit `f69eab8`, which the Spike Evidence above refers to.
- `just nvs-kat` checks the cipher and the key derivation against the ESP-IDF v6.1 generator and validates images with `nvs_tool.py`.
- 2026-12-08: `ota::persist::tests::cross_tier` in `juggler` tests the cross-tier boot reconciliation on the host, the characterisation tests in the esp-hal crate's `nvs/tests.rs` pin the refusal of an old provisioning record on the `nvs` range, and the single-leg switch checks `ddi-tls-switch` and `ddi-tls-switch-mirror` for C3 and C6 are added but have not run.
- 2026-12-09: on the remote bench at commit `a75cbda` (no library source changed against it), the checks `ddi-tls-switch` and `ddi-tls-switch-mirror` passed 6 of 6 steps on the ESP32-C3 Super Mini and the ESP32-C6-DevKitC-1, so the DDI switch ran in both directions on both chips with update 1.2.0 against lab hawkBit 1.2.0; on every leg the new tier's first boot opened `nvs` in plaintext, read the attempt record the other tier wrote, marked the image healthy and delivered one verdict, which the lab server showed as `finished`.

<details>
<summary>Hardware runs of the implementation (2026-12-06 and 2026-12-07)</summary>

- Remote bench, 2026-12-06: `hal_c3_nvs_store` and `hal_c6_nvs_store` passed three times each.
- Remote bench, 2026-12-06/07: the cross-tier check `nvs-store` (ESP-IDF writes, esp-hal checks and writes, ESP-IDF checks and restores) passed on the C3, C6, S3 and classic ESP32; on the C3 an existing provisioning record read the same on both tiers, the probe took 8 to 18 ms, and the mount kept about 1.0 to 1.7 KB of heap.
- Remote bench, 2026-12-06/07: the encrypted check `nvs-store-enc` passed on the C3, C6 and S3; values crossed the tiers on `nvs_enc`, a second key was refused by `NvsPartition::open` on both tiers with `nvs` and `nvs_enc` unchanged, and the plaintext reading of `nvs_enc` was refused by a raw probe call on the ESP-IDF tier only, not through `NvsPartition::open` (`NvsProtection::Plaintext` always opens `nvs`).
- Remote bench, 2026-12-07, after the review fixes (refined `Mixed` rule, stock key scheme disarmed): `nvs-store`, now ending on a read-only esp-hal `clean` job, passed again on the C3, C6, S3 and classic ESP32, and `nvs-store-enc` on the C3, C6 and S3.
- The new check `nvs-store-refusal` passed on the C3, C6 and S3: through `NvsPartition::open` on both tiers, a plaintext open of the encrypted test data was refused as `unreadable (mismatch)` and a keyed open of plaintext data as `plaintext`, with every hashed region unchanged; it uses the swapped bench table `partitions.nvs-store-swap.csv`, which labels the test region `nvs`, so the default `nvs` region is only hashed, never opened.
- On the classic ESP32 an `HmacKey` open was refused with `Unsupported::NoHmacPeripheral` on both tiers (`bench/esp32/nvs-store-enc.toml`), with `nvs` unchanged.
- Not run on hardware: the `HmacKey` path on either tier, the old-log sweep on the ESP-IDF tier and of a partition holding only old-log sectors (the esp-hal sweep beside a valid NVS page ran once, on the C6 on 2026-12-06, erasing 4 sectors), the ESP-IDF `MountedOutsideGuard` and `NeedsErase` paths, and the DDI tier switch on a consumer board (the switch ran on the bench C3 and C6 on 2026-12-09, see the implementation list above).

</details>

## Consequences

### Positive

- One on-flash format serves both tiers, so OTA records and provisioning data stay with the firmware across a tier switch.
- The ESP-IDF standard stays in use, so the factory NVS and partition tooling apply to esp-hal devices too.
- No import logic and no new partition-table rows are needed, and two home-grown formats and their tests are removed.

### Negative

- esp-hal takes a dependency on `esp-nvs` 0.6.3, which has one maintainer, and its NVS backend needs `alloc`.
- Existing esp-hal devices must be re-provisioned, their old record log is discarded, and devices that carry the old log keep only part of their `nvs` partition usable until those pages are erased.
- `esp-nvs` 0.6.3 has no NVS encryption, so the encrypting layer and the probe are our own code to maintain.
- `esp-nvs` 0.6.3 power-cut recovery gaps are inherited by esp-hal, and they also occur without encryption.
- The cross-tier lost-bitmap difference constrains the OTA record write order, which must tolerate either outcome on both tiers.
- The OTA key layout becomes a cross-tier contract, so a key change touches both tiers (see [ADR 018](018-ota-consumer-runtime-in-library.md)).
- The cross-tier reconcile path is verified on the host (`ota::persist::tests::cross_tier`, 2026-12-08) and on hardware in both directions on the C3 and C6 (2026-12-09); a cross-tier fall-back is host-tested only.
- A pre-0.10.0 esp-hal provisioning record on the `nvs` range is refused at every open until `nvs` is erased once, so the portal cannot store a record before then; firmware should tell the user when `NvsPartition::open` is refused (host-tested 2026-12-08).
- The page-level `Mixed` check as first written (any valid page with WRITTEN entries and no hit) refused the right key or mode on torn-blob pages of real `esp-nvs` power cuts.
  The refined rule (2026-12-07) does not count a miss that continues a run of orphan payload after an erased entry, as long as the erased entry's span when it verifies as a header, up to the next blank or verified entry when it does not.
  On the host it refuses no right reading in the step 2 corpora, the verifier's F1 and F2 sweeps and the in-tree power-cut sweep, and it refuses verifier case E (plaintext pages beside encrypted ones); it has not run on hardware, and the maintainer adopted it on 2026-12-07.
- Residual risk: a page of the other reading whose every WRITTEN run follows an erased entry (its first item rewritten or deleted) looks like orphan payload, so a plaintext open still accepts it and the mount erases those entries.
- The esp-hal `HmacKey` path is our own register code and ships unverified on hardware until the eFuse key proof.
- After an `esp-nvs` flash error the esp-hal store refuses writes for the rest of the boot; ESP-IDF has no such state.
- A full `KvProvisioningStore::save` over an existing record is not atomic: a power cut can leave a readable record that mixes old and new fields, now read by both tiers.
- The last erase of the old-log-only sweep relies on a torn erase only clearing bits; a flash that leaves other garbage there could leave the store refused until `nvs` is erased.
- Firmware on ESP-IDF must call `NvsPartition::open` before anything else touches NVS; a direct `EspDefaultNvsPartition::take()` bypasses the guard.

## Alternatives Considered

- **Own formats on both tiers, as the request proposed.**
  This is a `FlashKv` log and a provisioning TLV record in labelled partitions on ESP-IDF, with a one-time, rollback-safe import from NVS.
  Rejected: it leaves the ESP-IDF standard, and it needs import logic and new partitions.
- **Pluggable backends, with NVS as the ESP-IDF default and the shared format optional.**
  Rejected: only opted-in devices could switch tiers.
- **Keep the two home-grown esp-hal formats as non-default backends.**
  Rejected: they are removed in the same release instead.
- **Import the old provisioning record or the old log.**
  Rejected: see decision 5.
- **Document plaintext NVS as a limit.**
  Rejected by the maintainer, who chose encryption as part of this feature.
- **Contribute NVS encryption upstream to `esp-nvs`.**
  Rejected by the maintainer; the code stays in this repository.

## Open Questions

- Answered 2026-12-09, the feature gate (required before 0.10.0 on 2026-12-08): the DDI switch passed in both directions on the bench C3 and C6 with `ddi-tls-switch` and `ddi-tls-switch-mirror` at commit `a75cbda`, and the maintainer closed the gate with the consumer-board run of 2026-12-07.
- Accepted limit (2026-12-08): the `HmacKey` path on hardware (both tiers) is open until the eFuse key proof, a roadmap item; the feature is labelled experimental until then.
- Answered 2026-12-08: the maintainer requires only the DDI tier switch in both directions, with serial evidence from a known commit, before design approval; the other bench steps not done (see Bench Round and Implementation) are accepted limits or roadmap items.
- Accepted limit (2026-12-08): the remaining blind spot of the refined page-level `Mixed` rule (decision 9) is open; closing it is a roadmap item, for example running the keyed reading in plaintext firmware when an HMAC_UP slot exists.
- Accepted limit (2026-12-08): one encryption-specific case under a sampled partial-erase model (a page left not blank but not initialised) is open.
- Answered 2026-12-09, the cross-tier reconcile question: verified on hardware in both directions on the C3 and C6 with the switch checks; the fall-back case is host-tested only and stays a roadmap item.
- Old esp-hal provisioning record inside `nvs` (2026-12-08): refused as foreign at every open and never erased, which is accepted for 0.10.0 with the one-time erase of `nvs` documented; the positive-recognition sweep is a roadmap item.
- Accepted limits and roadmap items (2026-12-08): the old-log sweep on the ESP-IDF tier and on an old-log-only partition, the ESP-IDF `MountedOutsideGuard` and `NeedsErase` paths, the cross-tier lost-bitmap job on `ota` keys, and a host decrypt of a flash dump are roadmap items; the ESP-IDF wrong-key mount control, power loss during a layer write, and the page-level `Mixed` refusal on hardware with its blind spot are accepted limits.
- Wi-Fi/PHY data in the shared partition is covered for reads and writes on the S3 only.
- Accepted limit (2026-12-08): the fallback if `esp-nvs` loses its maintainer is open; the pin is exact (`=0.6.3`), and a bump reruns `just nvs-kat` and the host tests.
- The classic ESP32 production key source (flash encryption with an `nvs_keys` partition) stays out of scope.
- Answered 2026-12-06: the key scheme is ESP-IDF's HMAC eFuse derivation on the ESP32-C3, C6 and S3 (decision 6), the encrypted open's heap on the C3 (1180 B, 15720 B left from 16900 B) is accepted and monitored with a real-TLS recheck on the roadmap, and the old record log's sectors are removed by the sweep of decision 12.

## References

- [ADR 015](015-esp-hal-provisioning.md) — the hand-rolled store and the NVS interop decline that this ADR supersedes.
- [ADR 018](018-ota-consumer-runtime-in-library.md) — the `OtaKv` trait and the NVS key layout of the OTA records.
- [ADR 022](022-tier-parity-one-async-api.md) — tier parity, extended here to on-flash state.
- [ADR 027](027-ddi-transport-scope.md) and [ADR 028](028-esp-hal-ddi-tls-stack.md) — the DDI transport that the tier switch runs on.
- [tier-neutral-stores-v1](../features/tier-neutral-stores-v1.md) — the feature doc, with the decisions table and the State checklist.
- `crates/juggler/src/ota/persist/kv.rs` and `crates/juggler/src/provisioning/kv_store.rs` — the `OtaKv` and `ProvisioningKv` traits.
- `crates/juggler/src/nvs/` — the probe, the old-log sweep, the guard decision and the encryption.
- `crates/rustyfarian-esp-hal-network/src/nvs/` and `crates/rustyfarian-esp-idf-network/src/nvs.rs` — the two `NvsPartition` implementations.
