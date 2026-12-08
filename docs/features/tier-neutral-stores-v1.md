---
gate: hardware
gate-note: closed 2026-12-09, the DDI switch passed in both directions on the C3 and C6 on the remote bench (`ddi-tls-switch`, `ddi-tls-switch-mirror`), with the consumer-board run of 2026-12-07; the eFuse proof, heap recheck, the remaining mixed-page blind spot, the provisioning record across a switch and the cross-tier fall-back on hardware are roadmap items
desk-work: available
---

# Feature: Tier-neutral stores on NVS v1

This feature lets firmware switch between the ESP-IDF and esp-hal tiers by a DDI update, in both directions, with no USB and no portal visit.
Both tiers keep OTA records and provisioning data in the standard `nvs` partition, and esp-hal reads and writes it through `esp-nvs` ([ADR 029](../adr/029-nvs-shared-store-on-both-tiers.md)).

## Decisions
|  Decision | Reason | Rejected Alternative |
|----------:|:-------|:---------------------|
| One on-flash format on both tiers, by default | Few devices are in the wild | Opt-in shared format, so only opted-in devices switch |
| ESP-IDF NVS in the standard `nvs` partition; esp-hal via `esp-nvs` 0.6.3 | ESP-IDF compatible, no import or new rows; spike passed on C3, C6 and S3 | Own formats on both tiers; own bare-metal format (ADR 015 §4) |
| `juggler` traits `OtaKv`, `ProvisioningKv`; namespaces `ota`, `rf_prov` | One seam per store; same keys make persisted state exchangeable | None recorded |
| Remove `ota-flash-kv` and `flash-store` in the same release | Two home-grown formats stop being maintained | Keep them as non-default backends for one release |
| No migration; esp-hal devices are re-provisioned | Existing esp-hal devices are not in the wild | Import the old provisioning record or the old log |
| NVS encryption on esp-hal is part of this feature | Maintainer chose the ambitious option | Document plaintext NVS as a limit |
| Encryption is our code, `esp-nvs` unpatched; its power-cut gaps go upstream | Maintainer decisions, 2026-12-05 and 2026-12-06 | Contribute encryption upstream; patch `esp-nvs` now |
| Breaking for consumers of both tiers, in 0.10.0 | Planned after 0.9.0 is published | None recorded |
| The eFuse key burn is not in this round, a roadmap item | Irreversible; remote bench `espefuse` support unknown | Burn a key on a board now |
| OTA record write order tolerates either outcome of a lost bitmap update | Cross-tier difference found by the host spike | None recorded |
| Format, layer and probe approved after the non-eFuse hardware steps | Maintainer decision, 2026-12-06; eFuse tests gate only the key source | None recorded |
| Encrypted open heap headroom accepted and monitored | 15.7 KB left in the ballast run; real-TLS recheck is a roadmap item | Open the store before TLS starts |
| One `NvsPartition::open(hardware, protection)`; `esp_partition()` ESP-IDF only | Tier parity; hardware is the only difference; managers keep signatures | `From<EspDefaultNvsPartition>` shortcut; changed manager signatures |
| Encryption opt-in per image; ESP-IDF's HMAC eFuse scheme on C3, C6 and S3 | No key ever generated or burned | Flash-encryption `nvs_keys` partition |
| Own bounded HMAC_UP register sequence on esp-hal | The esp-hal driver waits without a bound | Patch esp-hal |
| Probe before every mount; ESP-IDF mounts with `take_with(false)` | Wrong key or mode erases every entry; a full partition is reported, not erased | Trust the mount; `take()`, which erases |
| Page-level `Mixed` check refuses, orphan payload after erased entry excepted | Plain check refused right key on torn-blob pages | Count `Mixed` only and accept the blind spot |
| Refined `Mixed` rule adopted; blind spot kept as residual risk | Step-2 corpus refuses no right reading; host tests pass | Count `Mixed` only |
| Old-log sweep by positive recognition only, also on old-log-only partitions | Never erase NVS data or other-tier pages; full old rings must open | Leave the old log; erase `nvs` by hand on such boards |
| Test keys from bench feature `nvs-encryption-bench-key`, on `nvs_enc` only | No raw-key API; default `nvs` stays plaintext | A public raw-key constructor |
| Design approved; only the DDI tier switch run is required before 0.10.0 | Maintainer decision, 2026-12-08; other unrun paths are accepted limits or roadmap items | Require every unrun bench step |
| Old provisioning record on the `nvs` range: refusal kept, one-time erase documented | Only firmware that chose that range is affected; host-tested 2026-12-08 | Recognise and sweep it in 0.10.0 |
| Feature gate closed on the bench C3 and C6 runs plus the consumer-board run | Maintainer decision, 2026-12-09; serial evidence from commit `a75cbda` | Wait for a consumer-board rerun on released crates |

## Constraints
- No esp-hal code path may erase or reformat NVS data of the other tier.
- Across tiers the outcomes are those of one tier: success after health, and 1004 `rolled_back` from the old image after a bootloader rollback, with the rolled-back version kept refused.
- OTA record writes tolerate an old or new value after a lost bitmap update on either tier.
- No token, password or PSK reaches a log.
- Tier parity follows ADR 022: same names, arguments and return types on both tiers.
- Tier gaps (ADR 022): `NvsPartition::esp_partition()`, `NvsOpenError::MountedOutsideGuard`, `ota::open_store` and `open_store_in` exist on ESP-IDF only; `NvsOtaKv::open_in`, `KvError::CODE_BUSY` and `SharedFlash::with` (experimental, 2026-12-08) exist on esp-hal only.
- Tier gaps (ADR 022): the classic ESP32 has no HMAC peripheral, so `HmacKey` is refused there on both tiers; on the ESP32-C3, C6 and S3 an esp-hal `HmacKey` open without `NvsHardware::with_hmac` is refused with `Unsupported::HmacPeripheralNotProvided`.
- Tier note (ADR 022): the esp-hal provisioning default identity is still `Open` while ESP-IDF defaults to `Ddi` with `ota-ddi`; the parity fix is a roadmap item.

## Open Questions
- [x] The feature gate, closed 2026-12-09: the DDI switch passed in both directions on the bench C3 and C6 with `ddi-tls-switch` and `ddi-tls-switch-mirror` (6 of 6 steps each, commit `a75cbda`), and the maintainer closed the gate on these runs with the consumer-board run of 2026-12-07.
- [ ] Roadmap items (2026-12-08), not run on hardware: the old-log sweep on the ESP-IDF tier and on a partition holding only old-log sectors, the ESP-IDF `MountedOutsideGuard` and `NeedsErase` paths, the cross-tier lost-bitmap job on `ota` keys, and a host decrypt of a flash dump; the ESP-IDF wrong-key mount control and power loss during a layer write are accepted limits.
- [ ] Accepted limit (2026-12-08): the `HmacKey` path on hardware, on both tiers, stays unproven until the eFuse key proof (a roadmap item); the feature is labelled experimental until then, and the classic ESP32 production key source stays out of scope.
- [ ] Accepted limit (2026-12-08): the page-level plaintext "mixed" refusal has not run on hardware, and its blind spot is open; closing it is a roadmap item, for example by running the keyed reading in plaintext firmware when an HMAC_UP slot exists.
- [ ] Accepted limit (2026-12-08): residual risk, a page of the other reading whose every WRITTEN run follows an erased entry is accepted in plaintext mode, and the mount erases those entries; closing it is a roadmap item.
- [x] A board whose old provisioning record sits inside `nvs` is refused as foreign at every open (host-tested 2026-12-08); accepted for 0.10.0 with the one-time erase of `nvs` documented, and the positive-recognition sweep is a roadmap item.
- [x] Whether the cross-tier boot reconciliation closes an update with success: verified on hardware 2026-12-09 in both directions on C3 and C6; the fall-back case is host-tested only, a roadmap item.
- [ ] Accepted limit (2026-12-08): the fallback if `esp-nvs` loses its maintainer is open; the pin is exact (`=0.6.3`).
- [ ] Accepted limit (2026-12-08): a sampled partial erase left one encryption-specific page "not blank but not initialised" in a 4-page partition; that case is open.
- [x] Answered 2026-12-08: the maintainer requires only the DDI tier switch in both directions, with serial evidence from a known commit, before design approval; the single-leg checks are prepared and have not run, and the other unrun steps are accepted limits or roadmap items.
- [ ] Wi-Fi/PHY data in the shared partition is covered for reads and writes on the S3 only.
- [x] Key scheme: ESP-IDF's HMAC eFuse derivation on the ESP32-C3, C6 and S3 (2026-12-06); encryption owner: our layer in this repository, `esp-nvs` not patched, forked or vendored (2026-12-05).
- [x] `esp-radio` did not write to `nvs` in the Wi-Fi connect, suspend and reconnect sequence on all four chips (2026-12-06).
- [x] Slot labels: `ota_0` and `ota_1` map to slots 0 and 1 on both tiers, others to the factory slot.

## State
- [x] Design approved (2026-12-08)
- [x] Core implementation
- [x] Tests passing
- [x] Documentation updated

## Migration (0.10.0)
Firmware on either tier opens NVS once at boot, first, and passes the handle to the stores.

```rust
let nvs = NvsPartition::open(hardware, NvsProtection::Plaintext)?;
let records = open_records(&nvs)?;
let store = ProvisioningStore::open(&nvs)?;
```

- ESP-IDF: `hardware` is `NvsHardware::new()`, and the Wi-Fi, SoftAP and ESP-NOW managers take `nvs.esp_partition()` (an `Option`) instead of `EspDefaultNvsPartition::take()`.
- esp-hal: `hardware` is `NvsHardware::new(SharedFlash::new(peripherals.FLASH)?)`, and `ProvisioningBuilder::start` takes `&nvs`.
- esp-hal devices are re-provisioned through the portal, and the provisioning TLV region at its raw offset is left alone.
- A pre-0.10.0 esp-hal provisioning record placed on the `nvs` partition's range is refused as foreign at every open (`Unreadable::Foreign`), so `NvsPartition::open` fails on every boot and nothing is written; the sweep never erases it, and the portal cannot store a record until `nvs` is erased (host-tested 2026-12-08).
- Recovery is one erase of `nvs`, with `espflash erase-parts` (the image's partition table, label `nvs`) or `just erase-flash`, followed by re-provisioning; when the old region was the `nvs` row, this erase also removes the old credentials, and firmware should tell the user when the open is refused.
- The first open erases the old record log's sectors and logs `[nvs] erased N sectors`; the esp-hal sweep beside a valid NVS page ran once, on the C6 on 2026-12-06, erasing 4 sectors.
- A log that waits (`Sweep::Deferred`) is cleared by erasing `nvs` once, with `espflash erase-parts` (the image's partition table, label `nvs`) or `just erase-flash`.
- A full wipe erases `nvs`, plus the old TLV region on a device upgraded from esp-hal firmware before 0.10.0, or the whole chip when that offset is unknown.
- esp-hal plaintext mode runs `esp-nvs` with purge off, so erased or replaced credentials stay on flash until page reclamation, while ESP-IDF v6.1 zeroes them.
- A plaintext mode change reads as `Mismatch`, the class of a wrong key, and the other direction reads as `Plaintext`.
- The other residual risks (esp-hal write refusal after an `esp-nvs` flash error, a non-atomic provisioning save, the torn last erase of the old-log-only sweep, a direct `take()` bypassing the ESP-IDF guard) are in ADR 029 Consequences.

## Session Log
- 2026-12-05 — Requested from rustyfarian-rgb-clock (request `rustyfarian-network-tier-neutral-stores`); feature doc created, design agreed with the maintainer, ADR 029 proposed.
- 2026-12-06 — C6 and S3 cross-tier runs passed, host spike passed with an approval split, eFuse key proof moved to the roadmap; remote bench round passed the encryption round trip and refusal on four chips and the plaintext C3 rerun with fixed wrappers; implementation plan accepted (maintainer decisions E1 to E15); juggler core, then the esp-hal tier, bench `nvs-store` passed on C3 and C6.
- 2026-12-07 — ESP-IDF tier, `nvs-store` passed on C3, C6, S3 and ESP32, `nvs-store-enc` on C3, C6 and S3, `FlashKv`, `flash-store` and the spikes removed, `check-no-bench-key` added; review fixes (refined `Mixed` rule, host only, stock ESP-IDF key scheme disarmed before any refusal, `Geometry` and `HmacPeripheralNotProvided` errors), then a library-level bench round with `nvs-store`, `nvs-store-enc` and `nvs-store-refusal` on C3, C6 and S3, and `HmacKey` refused on the ESP32; the maintainer adopted the refined `Mixed` rule and its follow-ups are on the roadmap.
- 2026-12-08 — Maintainer accepted ADR 029 and the design; only the DDI tier switch in both directions is required before 0.10.0, with the single-leg `ddi-tls-switch` checks for C3 and C6 prepared and not yet run; cross-tier boot reconciliation and the old provisioning record refusal are host-tested, other unrun paths are accepted limits or roadmap items, encryption is labelled experimental, and `SharedFlash::with` is public on esp-hal.
- 2026-12-09 — The DDI switch checks `ddi-tls-switch` and `ddi-tls-switch-mirror` passed 6 of 6 steps on the C3 and C6 on the remote bench at commit `a75cbda` (update 1.2.0, lab hawkBit 1.2.0), in both directions on both chips; on every leg the new tier's first boot opened `nvs` in plaintext, read the attempt record the other tier wrote, marked the image healthy and delivered its verdict; earlier C3 runs failed on lab setup and check patterns, not on the firmware; the maintainer closed the feature gate on these runs and the consumer-board run of 2026-12-07.
