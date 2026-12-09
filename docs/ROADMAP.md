# Roadmap

*Last updated: December 2026*

## Context

Both tiers build on wave `2026-12b`, the stack of `2026-12`.
The bare-metal tier pins `esp-hal =1.2.3` and `esp-radio =1.0.0-beta.1`, a pre-release to re-pin to `1.0.0` when it ships.
The ESP-IDF tier pins `esp-idf-svc 0.54`, `esp-idf-hal 0.48` and `esp-idf-sys 0.39`, and builds against ESP-IDF v6.1.
Tier parity (ADR 022) is the primary API goal, with both tiers on shared `juggler` cores.
For history, see `CHANGELOG.md` and `docs/features/archive/`.

## Forward plan

```mermaid
%%{init: {
  "theme": "base",
  "themeVariables": {
    "cScale0": "#e8f5e9",
    "cScaleLabel0": "#2e7d32",
    "cScale1": "#c8f7c5",
    "cScaleLabel1": "#1b5e20",
    "cScale2": "#fff3cd",
    "cScaleLabel2": "#7a5a00",
    "cScale3": "#e3f2fd",
    "cScaleLabel3": "#0d47a1"
  }
}}%%

timeline
    title rustyfarian-network Roadmap

    Ready     : Wi-Fi portal fallback — credential and network-absent counters reopen the portal after repeated failed boots, IDF first, builds on the reason vocabulary (feature-doc)
              : ESP-NOW scan-burst TX power — scan boosts to max, near-field peers fail (feature-doc)
              : Portal defaults from build-time env — one helper builds the defaults for three consumers (feature-doc)
              : Tier-neutral stores on NVS — implemented for 0.10.0 with opt-in encryption on both tiers (experimental, HmacKey unverified on hardware), nvs-store bench checks passed on C3 C6 S3 and ESP32, design approved and ADR 029 accepted on 2026-12-08, and the feature gate closed on 2026-12-09 with the DDI tier switch passing in both directions on C3 and C6 (feature-doc)
    Near term : LoRa hardware validation deferred from 0.7.0 — Heltec V3 ESP32-S3 bench run, plus bug 007 (LoRa forces a critical-section provider)
              : LoRa pure-side polish — LoraConfig builder + from_hex_strings Result return
              : README 2D crate-status table — protocols × HAL tiers with maturity per cell, also fixes the stale stub text and the Wi-Fi/MQTT-only vision line
              : juggler scope ADR — document the cross-cutting catch-all rule for the consolidated pure crate
              : .cargo/config.toml setup detection — detect missing config in justfile, clearer first-build errors
              : LED/timeout dedup — extract the status-LED pulse and timeout-poll loop shared by the ESP-IDF Wi-Fi paths and MqttBuilder.build_and_wait
              : OTA download progress callback — user-facing progress for the OTA session
              : Upstream asks — esp-radio WifiController stop and start, esp-idf-svc inbound retain and QoS (from tier capability closure)
              : Provisioning tier parity — async wait_committed on IDF, one on_event shape, esp-hal boot helpers load_with_reentry and run_wifi_mqtt_portal (ADR 022)
              : OTA tier parity — one manager name and remaining method differences left (OtaSession, EspHalOtaManager) (ADR 022)
              : DDI OTA client — hardware run owed for portal identity and token provisioning, a provisioned DDI base URL, and hardware rows for several review fixes (feature-doc ddi-client-v1)
              : esp-hal DDI bench rerun — plain-HTTP DDI bench rerun on C3 and C6 (c3/ddi-hal, c6/ddi-hal) on the current transport, owed since the generic socket I/O change (critical-path S7a)
              : DDI TLS leftovers — foreign-origin link case of the HTTPS acceptance list on hardware
              : Remote DDI bench checks — replace local-only setup, teardown, host run and probe steps so rustyfarian-bench v0.9.0 accepts c3/ddi-idf, c3/ddi-hal and c6/ddi-idf remotely
              : Ladder closure code leftovers — TxCore Ignored action, hal connect timeout, OtaState next_state deprecation (archived ladder-closure gaps)
              : NVS encryption eFuse key proof — burn a known HMAC key into one bench board, check that esp-hal derives the same keys as ESP-IDF, then the round trip on the default nvs partition, proves the HmacKey path of both tiers, irreversible, needs espefuse on the remote bench (feature-doc tier-neutral-stores-v1)
              : NVS mixed-page rule — the refined probe rule, adopted 2026-12-07, refuses encrypted pages beside plaintext ones on the host, a rerun of the step-3 power-cut images is still open, and a page whose every entry run follows an erased entry still passes, for example run the keyed reading when an HMAC_UP slot exists (feature-doc tier-neutral-stores-v1)
              : NVS encryption heap recheck — measure the encrypted store open beside a real TLS session on the ESP32-C3, ballast run left 15.7 KB free, accepted and monitored (feature-doc tier-neutral-stores-v1)
              : NVS guard paths on hardware — MountedOutsideGuard, NeedsErase and the old-log sweep on ESP-IDF and on an old-log-only partition, small test images on the remote bench (feature-doc tier-neutral-stores-v1)
              : Cross-tier power-cut job on ota keys — needs switchable board power on the bench (feature-doc tier-neutral-stores-v1)
              : Host decrypt of an NVS flash dump — needs read-back of flash from the remote bench, a rustyfarian-bench request (feature-doc tier-neutral-stores-v1)
              : Purge in esp-hal plaintext NVS mode — erased credentials stay on flash until page reclamation while ESP-IDF zeroes them, a documented tier gap (feature-doc tier-neutral-stores-v1)
              : Old esp-hal provisioning record inside nvs — recognise the pre-0.10.0 TLV record positively and sweep it like the old record log, so boards that kept it at the nvs offset open without a manual erase, and until then 0.10.0 keeps the refusal and documents the one-time erase (feature-doc tier-neutral-stores-v1)
              : Cross-tier fall-back on hardware — an unhealthy image after a tier switch must report 1004 rolled_back from the old tier, host-tested in juggler, needs an unhealthy bundle on the DDI lab bench (feature-doc tier-neutral-stores-v1)
              : esp-hal provisioning default identity — DEFAULT_IDENTITY is still Open with a stale no-DDI-client comment while ESP-IDF defaults to Ddi with ota-ddi, a tier parity fix (feature-doc tier-neutral-stores-v1)

    Mid term  : LoRa TTN OTAA validation — first downlink (FPort 10) and session persistence remain (runbook)
              : OTA security model doc — threat model and signed-manifest question
              : Contract tests beyond Wi-Fi and MQTT — ADR 022 conformance suites for LoRa and ESP-NOW
              : LoRa post-adoption backlog — PartialEq on responses, heapless Deque FIFO in the mock, CRC-32 in restore_from_sleep, LorawanDevice process wiring
              : Portal peer MACs — ESP-NOW peers collected in the provisioning portal, plus an ESP-NOW-only profile, design questions open (feature-doc)
              : Boot policy helper — pure decision for the load, portal and restart flow, waits for a consumer (feature-doc)
              : Next release hardware test — ladder closure bench gaps plus the ESP-IDF v6.1 chip checks (C6 coexistence soak, C6 and classic ESP32 chip checks, attended router steps)

    Long term : Full EspHalLoraRadio hardware driver (after TTN validation)
```

---

## Code deep-dive findings (June 2026, re-checked 2026-11-11)

The June review covered all crates before the juggler consolidation.
The rows were re-checked against the code on 2026-11-11 with the resolved ones removed.

|  # | Area                | Finding                                                                                     | Tracked                                                    |
|---:|:--------------------|:--------------------------------------------------------------------------------------------|:-----------------------------------------------------------|
|  7 | espnow-pure         | Both drivers build events with `EspNowEvent::try_new`, which never truncates. | Hygiene batch |
|  9 | lora-pure           | juggler's `LorawanDevice::process()` still returns `NoUpdate`. | Mid term (LoRa, with the deferred hardware validation) |
| 10 | Pure layer          | Five juggler modules still return `&'static str` errors. | Near term (folded into pure-scope ADR)                     |

- `espnow-pure` (row 7): the public `EspNowEvent::new` still panics in debug and truncates in release, so deprecate it.
- `lora-pure` (row 9): the `PhyRxTx` bridge is unwired.
- `lora-pure` (row 9): the hardware-proven join path is `LorawanTimeline` plus `lorawan-device` in the ESP-IDF join example.
- `lora-pure` (row 9): the wrapper is therefore either wired or retired.
- `Pure layer` (row 10): the five modules are wifi, provisioning boot and ssid, and mqtt host and subscriptions, which return errors beside concrete enums and `LorawanError<E>`.

Positive findings worth keeping in mind (no action):

- `rustyfarian-esp-hal-network` OTA module's hand-rolled HTTP/1.1 parser is the security high-water mark (host tests covering RFC 7230 smuggling vectors).
- MQTT's SUBACK-deadlock avoidance (resolved via `MqttBuilder::subscribe`) and its `Weak`-based event-loop shutdown are solid.
- ESP-NOW's failed-scan recovery keeps the last known channel by design; since ADR 025 a stale pin is corrected by the coordinator's probe reply on the next scan, and PeerLink rescans after 20 unacknowledged sends.

---

## Midterm detail

TTN v3 EU868 OTAA validation checklist: [runbooks/ttn-otaa-validation.md](runbooks/ttn-otaa-validation.md).
Ladder closure gaps: [features/archive/ladder-closure-v1.md](features/archive/ladder-closure-v1.md#remaining-gaps-and-deferrals).
ESP-IDF v6.1 deferred chip checks: [features/archive/esp-idf-v6-1-upgrade-v1.md](features/archive/esp-idf-v6-1-upgrade-v1.md#open-items).
