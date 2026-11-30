# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `rustyfarian-esp-hal-network` DDI (hawkBit) OTA client behind `ota-ddi` with the ESP-IDF tier's names as `async fn`, plain HTTP only under the `ota-ddi-insecure-http` lab opt-in ([ddi-client-v1](docs/features/ddi-client-v1.md)).
- `juggler` `ota-flash-kv`: a power-loss-safe `FlashKv` record store over any `NorFlash`, which the bare-metal tier keeps in the `nvs` data partition.
- `juggler` `DdiWorker`, `DownloadFlow` and `HealthFlow` machines, checked row by row against the reference DDI scenarios, plus `just ddi-bundle` support for `hal_c3_*` and `hal_c6_*` images.
- `rustyfarian-esp-idf-network` DDI client over HTTPS with one compiled-in `TrustAnchor` (`DdiTransportConfig::with_trust_anchor`), host name verification, TLS 1.2 or later and a wall-clock gate, plus the HTTPS-only `idf_c3_ddi_tls` and `idf_c6_ddi_tls` examples; not yet run on hardware ([ADR 027](docs/adr/027-ddi-transport-scope.md)).
- `rustyfarian-esp-hal-network` bench images `hal_c3_tls_acceptance`, `hal_c6_tls_acceptance` and `hal_esp32s3_tls_acceptance` for the TLS hardware acceptance, and the `hal_*_ddi` examples compile in `DDI_CA_CERT` like the ESP-IDF ones ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- `juggler` shared TLS policy (`select_security`, `TrustAnchor`, `tls_clock_gate`) with the new `ClockNotSet` errors (`clock_not_set`), and `rustyfarian-esp-hal-network` `ota::ddi::set_wall_clock`; the esp-hal `https://` path that uses it is in [ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md) (`mbedtls-rs`).
- `rustyfarian-esp-idf-network` `mqtt-tls`: `MqttBuilder::with_trust_anchor` opens `mqtts://` verified against one compiled-in CA, with no `mqtt://` fallback and a wall-clock gate before every connect; `idf_c3_ddi_tls` and `idf_c6_ddi_tls` take the nudge over it on `MQTTS_PORT` (default 8883), not yet run on hardware ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- `rustyfarian-esp-hal-network` `mqtt-tls` opens `mqtts://` with the same `MqttBuilder::with_trust_anchor`, one verified Mbed TLS session per connection under `minimq`, behind the shared `tls` feature and `tls::set_wall_clock`; not yet run on hardware ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- `juggler` `MqttConfig::with_tls_heap_reserve` sets the free heap an `mqtts://` attempt needs before it starts (a check, not a reservation), with `DEFAULT_MQTT_TLS_HEAP_RESERVE` at 36 KiB on `rustyfarian-esp-hal-network` and 0 on `rustyfarian-esp-idf-network`.
- `juggler` `sntp` module with `NtpServer::parse` (an IPv4 literal or DNS name, port 123 by default) and `check_ntp_time`, which accepts only 2024-01-01 up to `WALL_CLOCK_CEILING_SECS` (2036-02-07, the end of NTP era 0), the host-tested rules of the esp-hal SNTP helper.
- `rustyfarian-esp-hal-network` SNTP example helper (`examples/common/sntp.rs`, `sntpc` 0.11) that sets `tls::set_wall_clock` from the build-time `NTP_SERVER`, with the smoke images `hal_c3_sntp`, `hal_c6_sntp` and `hal_esp32s3_sntp`; not yet run on hardware ([ddi-client-v1](docs/features/ddi-client-v1.md)).

### Changed

- The DDI transport types (`DdiTransportConfig`, `DdiTransportError`, `DdiStackMarks`) live in `juggler::ota::ddi` and stay re-exported at their `rustyfarian-esp-idf-network` paths.
- `rustyfarian-esp-hal-network` `ota-ddi` turns on `embassy-net` DNS and raises `STA_SOCKET_COUNT`, so firmware that sizes `StackResources` by hand must use the constant.
- **Breaking:** both tiers require `pennant 0.9`, `rustyfarian-esp-idf-ws2812 0.9` and `rustyfarian-esp-hal-ws2812 0.9` (the `rustyfarian-ws2812 v0.9.0` wave), so a driver implementing `pennant 0.7` `StatusLed` no longer satisfies the trait.
- Firmware that follows the wave with its own WS2812 driver gets the ESP-IDF `Ws2812Rmt` returning its own `Error` instead of `anyhow::Error`, and the esp-hal driver's Embassy dependencies behind `embassy` instead of `async`.
- **Breaking:** `juggler::ota::ddi::check_scheme` is replaced by `select_security`, and `DdiTransportConfig` gains the public field `trust_anchor`.
- **Breaking:** an ESP-IDF image that uses an `https://` DDI base URL must be built with `CONFIG_MBEDTLS_HAVE_TIME_DATE=y`, or the transport refuses it with `TlsUnavailable`.
- `rustyfarian-esp-hal-network` `ota-ddi` links Mbed TLS next to `esp-radio` without a libc shim and gives it a generator that never holds a `Trng`, with a gate that keeps output off the socket once the entropy source is lost; the `hal_*_tls_link` probe examples link on the C3, C6 and S3 (`just link-tls-hal`) and the `tls-link` bench check passed on all three ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- `rustyfarian-esp-hal-network` `ota-ddi` installs the Mbed TLS wall clock and timer hooks when it creates the one `Tls`, and the wall clock yields nothing until the app called `set_wall_clock`, so certificate checks fail closed ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- `rustyfarian-esp-hal-network` `ota-ddi` now depends on `mbedtls-rs` `=0.4.0` and builds Mbed TLS from source, so building it needs a clang with the target's back end (`CLANG_PATH`, `just setup clang`), CMake 3.19 or newer and `make` ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- `rustyfarian-esp-hal-network` `ota-ddi` has the TLS session code for `https://` requests and downloads (the compiled-in `TrustAnchor`, host name verification, TLS 1.2 or later) and logs the Mbed TLS verify result of a failed handshake, and it passed the hardware acceptance on C3, C6 and S3 on 2026-11-29 ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- `juggler::ota::ddi` gains `ServerName`, `VerifyResult`, `TlsFailure`, `certificate_time` and `DdiEndpoint::host`, the host-tested parts of a tier's TLS session ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- The workspace builds Mbed TLS with 2 KiB outgoing records (`ssl-out-content-len-2048`), and the `hal_c3_ddi` example heap grows from 72 KiB to 104 KiB, an estimate for one TLS session.
- `rustyfarian-esp-hal-network` `ota-ddi` serves `https://` over Mbed TLS with one compiled-in trust anchor (`DdiTransportConfig::with_trust_anchor`) and a wall clock that the app sets with `ota::ddi::set_wall_clock` ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md), [ddi-client-v1](docs/features/ddi-client-v1.md)).
- `rustyfarian-esp-hal-network` `mqtt-tls` needs the same esp-clang as `ota-ddi` (`CLANG_PATH`, CMake 3.19 or newer) and is not supported on the classic ESP32 ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- **Breaking:** `rustyfarian-esp-hal-network` `MqttError` gains the `InvalidServerName(ServerNameError)` variant, which `MqttBuilder::build` returns for a broker host that is not a TLS server name, so an exhaustive `match` on it needs a new arm, also in plain-MQTT firmware.
- `TrustAnchor`, `ServerName` and the wall-clock floor move to the always-compiled `juggler::tls` and stay re-exported from `juggler::ota::ddi`.
- **Breaking:** `rustyfarian-esp-hal-network` bumps the workspace `embassy-net` pin from `=0.8.0` to `=0.9.1` (`embassy-sync` 0.8 and `smoltcp` 0.13), which changes TCP timing for the MQTT runner and the DDI transport, so the bench must recheck them, and firmware that depends on `embassy-net` directly must move to 0.9 (`UdpSocket::send_to_with` closures return `(usize, R)`) ([ddi-client-v1](docs/features/ddi-client-v1.md)).

### Removed

- **Breaking:** the MQTT OTA wire and runtime deprecated in 0.8.0 are removed, with the `ota-wire` and `ota-ddi-bench-mqtt-wire` features, `juggler::ota::runtime`, the ESP-IDF `ota::runtime` and the `idf_c3_ota_runtime` example ([ADR 018](docs/adr/018-ota-consumer-runtime-in-library.md)).
- **Breaking:** both tiers drop the URL pull API, `OtaSession::fetch_and_apply*` on ESP-IDF and `EspHalOtaManager::fetch_and_apply*` with `with_expected_chip`, `hal_c3_ota` and `hal_esp32s3_ota` on esp-hal, where `with_deadline` now needs `ota-ddi`.
- Migrate to the DDI client (`ota-ddi`), the only download path on both tiers ([ddi-client-v1](docs/features/ddi-client-v1.md)).

### Fixed

- `rustyfarian-esp-hal-network` `ota-ddi` runs one TLS session at a time, so a poll during a download is refused and retried instead of exhausting the heap on the C3 and S3 (rerun on C3, C6 and S3, [ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- A download that waits for its socket buffers or that TLS session waits only as long as its deadline allows and counts the wait as elapsed download time, so an attempt the wait outlasted ends with `DownloadTimeout`, or `Cancelled` after an accepted cancel, before it connects.

## [0.8.0] - 2026-11-24

### Added

- `rustyfarian-esp-idf-network` DDI (hawkBit) OTA client behind `ota-ddi`, a plain-HTTP lab opt-in (`ota-ddi-insecure-http`) until TLS lands ([ddi-client-v1](docs/features/ddi-client-v1.md)).
- `rustyfarian-esp-idf-network` opt-in Wi-Fi portal fallback for the `WifiMqttDevice` profile ([wifi-portal-fallback-v1](docs/features/wifi-portal-fallback-v1.md)).
- `WiFiManager::ip()` and an inherent async `MqttHandle::publish` on both tiers (ADR 022).

### Changed

- **Breaking:** `rustyfarian-esp-idf-network` builds against ESP-IDF v6.1 (picolibc by default, esp-mqtt as the managed `espressif/mqtt` component), so firmware sets `ESP_IDF_VERSION = "v6.1"`.
- **Breaking:** the ESP-IDF tier matches esp-hal: async `wait_connected()`, `is_connected() -> bool`, `&[u8]` payloads for `try_publish`, the sync publish renamed `enqueue`, and `DisconnectReason` as an enum.
- **Breaking:** the MQTT OTA wire moves behind its own `ota-wire` feature, `OtaError` becomes `#[non_exhaustive]` with the DDI variants, and `Version::parse` accepts only plain `MAJOR.MINOR.PATCH`.

### Deprecated

- The MQTT OTA wire and runtime (`ota-wire`), in favour of the DDI client and to be removed in a later release (ADR 018 amendment 2026-11-24).
- `rustyfarian-esp-hal-network` `WifiLink`, `AsyncWifiHandle::wait_for_ip` and `MqttHandle::publish_with`, in favour of the names the ESP-IDF tier shares.

### Removed

- **Breaking:** `rustyfarian-esp-idf-network` removes the items deprecated in 0.7.0, among them `MqttManager`, `with_default_startup_message()` and `WiFiManager::link_state()`.
- **Breaking:** `juggler` removes `WifiDriver`, the old OTA action machines and the ESP-NOW `DeferredRestore` and `ScanConfig::probe_data`.

### Fixed

- `rustyfarian-esp-idf-network` portal runners report a save or factory reset that finishes during shutdown as committed instead of `PortalExitedWithoutCommit`.
- The workspace requires `heapless 0.9.4`, which fixes nine unsound advisories (RUSTSEC-2026-0574 to 0582).

## [0.7.0] - 2026-11-12

### Added

- Tier parity (ADR 022, ADR 023): Wi-Fi, MQTT, ESP-NOW, OTA, provisioning and LoRa logic of both tiers now runs on shared `juggler` cores, so one application body compiles against either tier crate ([tier-parity-v1](docs/features/archive/tier-parity-v1.md)).
- `rustyfarian-esp-hal-network` `mqtt` feature (ADR 019): async MQTT 5 client over `minimq` for `esp32c3`, `esp32c6`, `esp32s3` and `esp32`, with LWT, re-subscribe, auto-reconnect and non-blocking `try_publish*` ([esp-hal-mqtt-v1](docs/features/archive/esp-hal-mqtt-v1.md)).
- `rustyfarian-esp-hal-network` `espnow` feature (ADR 020, `esp32c3` and `esp32c6`): `EspHalEspNow` implements `EspNowDriver` and `EspNowLink` ([esp-hal-espnow-v1](docs/features/archive/esp-hal-espnow-v1.md)).

### Changed

- **Breaking:** station TX power defaults to `juggler::wifi::STATION_TX_POWER_DEFAULT` (`TxPowerLevel::Low`, 8.5 dBm) on both tiers, so firmware that wants the old ESP-IDF level passes `with_tx_power(TxPowerLevel::Medium)`.
- **Breaking:** `rustyfarian-esp-idf-network` `MqttBuilder::build(&wifi)` and `build_and_wait(&wifi, &mut led)` take the Wi-Fi link, and the client is created once the station has an IP.
- **Breaking:** `rustyfarian-esp-hal-network` `ProvisioningBuilder::start(spawner, timg0, sw_int, wifi, store, rng)` brings the SoftAP up itself, so the caller's `ApConfig` and `init_softap_async` calls are deleted.

### Deprecated

- `rustyfarian-esp-idf-network` `mqtt::MqttManager`: use `MqttBuilder` and `MqttHandle`.
- `rustyfarian-esp-idf-network` `MqttBuilder::with_default_startup_message()`: use `with_startup_message(topic, payload, qos, retain)`.
- `juggler::wifi::WifiDriver`: no tier implements it, so use the ADR 022 link traits.

### Removed

- `rustyfarian-esp-idf-network` `MqttHandle::is_connected()` and `build_and_wait()` no longer have a "helper-spawn failure" mode, since no connect thread is spawned.

### Fixed

- `rustyfarian-esp-idf-network` `WiFiManager` never reconnected after a link loss ([wifi-reconnect-and-suspend-v1](docs/features/archive/wifi-reconnect-and-suspend-v1.md)).
- esp-hal station joined the first AP found instead of the strongest, and both tiers now honour `ApSelection`.
- `juggler::mqtt::PendingAcks` grew with every fire-and-forget QoS 1 publish, and it is now capped at `EARLY_ACK_CAPACITY` (8).

## [0.6.0] - 2026-10-09

### Added

- OTA consumer runtime and record store (`juggler::ota::{runtime, persist}`, IDF tier `ota`): `OtaRuntime`, `OtaSubmitter` and `OtaHandle` run command intake, an update/rollback/repair worker and a `rolled_back` reporter, and the library never restarts on its own ([ota-consumer-runtime-v1](docs/features/archive/ota-consumer-runtime-v1.md)).
- OTA decision core in `juggler::ota`: `decide_offer`, `reconcile` and `OtaError::code()` ([ota-decision-core-v1](docs/features/archive/ota-decision-core-v1.md)).
- OTA wire contract behind the `juggler` `ota-wire` feature, with `OtaCommand`, `Manifest`, `OtaStatus`, `FailReason` and `RollbackReason`.

### Changed

- **Breaking:** `juggler::provisioning::resolve_wait` takes only the `ProvisioningState`, the `committed` argument is gone, and `juggler::ota::OtaError` now implements `Copy`.
- **Breaking:** OTA error codes changed, so an IDF per-read timeout is now `download_timeout` and a HAL socket read error is now `server_unreachable`.
- MQTT callback contract (ADR 017): `on_connect` runs on a per-connect helper thread where `client.enqueue()` and `client.subscribe()` are safe, and `MqttHandle` methods called from any callback return `PublishAckError::WrongThread`.

### Fixed

- MQTT clients (`MqttBuilder`, `MqttManager`) never reconnected after a mid-session disconnect unless `with_reconnect_timeout()` was set, and the default now retries every 10 s (since 0.4.0).
- MQTT deadlock when callbacks called the client while esp-mqtt held its `api_lock`, which left `is_connected()` false and fired the LWT.
- Provisioning `wait_committed` stack overflow from a config clone is fixed, secrets are scrubbed via `zeroize`, and both portals answer stale `/save` or `/factory-reset` with `409` without writing flash.

## [0.5.0] - 2026-09-26

### Added

- `MqttHandle::publish_acked` on `rustyfarian-esp-idf-network` is a QoS 1 publish that blocks until PUBACK or timeout, returning a typed `PublishAckError` ([mqtt-publish-acked-v1](docs/features/archive/mqtt-publish-acked-v1.md)).
- `PortalConfig.ssid_override` (Experimental) sets a verbatim SoftAP SSID that bypasses the `{prefix}-{MAC}` derivation ([ssid-override-v1](docs/features/archive/ssid-override-v1.md)).
- `PortalConfig.defaults` (Experimental) carries `.env`-seeded, non-secret pre-fill for the portal form on a fresh device ([portal-prefill-defaults-v1](docs/features/archive/portal-prefill-defaults-v1.md)).

### Changed

- **Breaking:** the bare-metal stack moves to `esp-hal 1.2.2`, `esp-rtos 0.4.0` and `esp-radio =1.0.0-beta.1` (pre-release), and `with_peripherals` / `with_ap_peripherals` take `FROM_CPU_INTR0` instead of `SW_INTERRUPT` ([esp-hal-stack-upgrade-september-2026-v1](docs/features/archive/esp-hal-stack-upgrade-september-2026-v1.md)).
- **Breaking:** the IDF stack requires `esp-idf-svc 0.53`, `esp-idf-hal 0.47` and `pennant 0.7`, so a driver implementing `pennant 0.6` no longer satisfies `StatusLed`.
- **Breaking:** on both tiers, existing `PortalConfig { .. }` literals must add `ssid_override: None` and `defaults: PortalDefaults::default()` to keep today's behaviour.

### Fixed

- ESP-IDF OTA no longer reports a truncated download as success and fails with `DownloadFailed { status: 0 }`, matching the esp-hal tier.
- The SoftAP captive portal advertises a DNS server via DHCP Option 6, so the OS sign-in sheet actually appears.
- A rejected or failed `POST /save` re-renders with the stored or default non-secret values instead of blanks, and secrets are still never pre-filled.

## [0.4.0] - 2026-06-20

### Changed

- **Breaking:** 16 workspace crates are merged into `juggler`, `rustyfarian-esp-idf-network` and `rustyfarian-esp-hal-network` ([crate-consolidation-3-crates-v1](docs/features/archive/crate-consolidation-3-crates-v1.md)), so every import path changes and consumers must switch dependency names and imports manually.

### Fixed

- Provisioning store (`ProvisioningStore::open`) rejected valid stores at non-zero flash offsets, panicking `OffsetOutOfBounds` at boot.
- HAL provisioning examples (`hal_c3_provision_mqtt` / `hal_c6_provision_mqtt`) panicked with `time_driver NoneError` on the already-provisioned boot path, and now halt without awaiting.
- HAL async Wi-Fi examples failed to compile and now have the missing `embassy-executor` and `embassy-time` dev-dependencies.

## [0.3.0] - 2026-06-16

### Added

- `rustyfarian-esp-hal-provisioning` v0.1.0 provides bare-metal SoftAP captive-portal provisioning for the `WifiMqttDevice` profile on ESP32-C3 and ESP32-C6 ([softap-provisioning-v1](docs/features/archive/softap-provisioning-v1.md)).
- Wi-Fi + MQTT provisioning profile (`WifiMqttDevice`) adds Wi-Fi credentials, an MQTT broker, an OTA URL and a device name, without LoRaWAN, per ADR 014 ([wifi-mqtt-provisioning-profile-v1](docs/features/archive/wifi-mqtt-provisioning-profile-v1.md)).
- `MqttBuilder::subscribe(topic, qos)` registers topics for automatic (re)subscription without blocking the event loop.

### Changed

- **Breaking:** `init_with_radio` on `rustyfarian-esp-idf-network` starts the radio in SoftAP mode instead of unassociated STA mode, so `default_interface()` returns `WifiInterface::Ap`; use `init_with_radio_sta` to keep the prior behaviour.
- All documentation examples use `.subscribe()` on the builder, and `on_connect` is for `client.enqueue()` only.

### Fixed

- `MqttBuilder::on_connect` deadlocked when `client.subscribe()` was called inside it on `esp-idf-svc 0.52+`, so subscriptions belong on the builder via `.subscribe(topic, qos)`.
- ESP-NOW unassociated-STA channel drift: `init_with_radio` now starts a hidden SoftAP on channel 1, so beacon scheduling holds the channel.
- ESP-NOW `scan_for_peer` failure cascade: a failed re-scan left the radio on the last-probed channel with the peer removed, and the `Err` branch now restores both from the last successful scan.

## [0.2.1] - 2026-05-06

### Changed

- Adopt the `rustyfarian-ws2812 v0.5.0` retag, renaming `led-effects` to `pennant` and `ws2812-pure` to `bunting` upstream, and the `rustyfarian-esp-hal-ws2812` feature `led-effects` becomes `pennant`.

## [0.2.0] - 2026-05-06

### Added

- OTA MVP — three new experimental crates (`ota-pure`, `rustyfarian-esp-idf-ota`, `rustyfarian-esp-hal-ota`) for end-to-end firmware update ([ota-mvp-v1](docs/features/archive/ota-mvp-v1.md)).
- Bare-metal async Wi-Fi via the new `embassy` Cargo feature on `rustyfarian-esp-hal-wifi` ([embassy-feature-flag-v1](docs/features/archive/embassy-feature-flag-v1.md)).
- ESP-NOW peer discovery, reliable delivery, and the Peripheral Command Framework ([espnow-peripheral-command-framework-v1](docs/features/archive/espnow-peripheral-command-framework-v1.md)).

### Changed

- **Breaking:** bare-metal Wi-Fi is now async-only, so the synchronous `WiFiManager` surface and the `hal_*_connect` examples are gone.
- **Breaking:** `esp-radio 0.18` API renames cascade through `rustyfarian-esp-hal-wifi`.
- The April 2026 `esp-hal` stack wave moves to `esp-hal 1.1.0`, `esp-rtos 0.3.0` and `esp-radio 0.18.0` with matching embassy pins ([esp-hal-stack-upgrade-april-2026-v1](docs/features/archive/esp-hal-stack-upgrade-april-2026-v1.md)).

### Fixed

- ESP-NOW channel-scan and `send_and_wait` race conditions.

## [0.1.0] - 2026-03-16

### Added

- `rustyfarian-esp-idf-mqtt`: `MqttBuilder` API with `MqttHandle` and lifecycle callbacks (`on_connect`, `on_disconnect`, `on_message`), plus `LwtConfig`, `with_auth()` and `publish_with()`.
- `wifi-pure` crate with `WiFiConfig`, `ConnectMode` and SSID/password validation (ADR 006).
- `rustyfarian-esp-idf-lora`: `LoraRadioAdapter` bridging to `lorawan-device 0.12`, with the `idf_esp32s3_join` and `hal_esp32s3_join` examples for Heltec WiFi LoRa 32 V3.

[Unreleased]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.8.0...HEAD
[0.8.0]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/datenkollektiv/rustyfarian-network/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/datenkollektiv/rustyfarian-network/releases/tag/v0.1.0
