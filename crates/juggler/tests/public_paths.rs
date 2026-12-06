#![allow(deprecated)] // the public surface includes the deprecated MQTT helpers

// public_paths.rs — downstream-style public-path smoke tests for `juggler`.
//
// Each `#[test]` fn imports and references the principal public items via the
// EXTERNAL `juggler::<domain>::` paths exactly as a downstream crates.io
// consumer would write them.  The goal is to lock the re-export surface so
// that a future refactor that accidentally breaks a public path shows up here
// as a compile error, not a surprise for a downstream user.
//
// These tests are lightweight path checks, not behaviour re-tests.  For
// behavioural coverage see the `#[cfg(test)]` modules inline in each source
// file.
//
// Feature-gate alignment with the existing `just` recipes (all run on the host
// target, no ESP toolchain needed):
//
//   just test-wifi         → -p juggler --features mock
//   just test-lora         → -p juggler --features lora,mock
//   just test-espnow       → -p juggler --features mock           (mock implies espnow)
//   just test-mqtt         → -p juggler --features std mqtt        (std implies mqtt)
//   just test-ota          → -p juggler --features ota
//   just test-provisioning → -p juggler --features provisioning

/// This process's Wi-Fi test key, generated once on first use.
///
/// Derived from OS entropy rather than written as a literal, so no fixed key
/// material exists in the source — the same pattern as `test_psk()` in
/// `juggler::wifi`'s unit tests and `test_nonce()` in the esp-hal portal tests.
/// These are public-path smoke tests, so any value within
/// `AP_PASSWORD_MIN_LEN..=PASSWORD_MAX_LEN` works; the result is 16 lowercase
/// hex digits, so length and character class are identical on every run.
#[allow(dead_code)] // not every feature combination compiles a test that uses it
fn test_psk() -> &'static str {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::OnceLock;

    static PSK: OnceLock<String> = OnceLock::new();
    PSK.get_or_init(|| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u8(0);
        let mut psk = String::new();
        for byte in hasher.finish().to_le_bytes() {
            for nibble in [byte >> 4, byte & 0x0f] {
                psk.push(char::from_digit(u32::from(nibble), 16).expect("nibble is < 16"));
            }
        }
        psk
    })
    .as_str()
}

// ── wifi ─────────────────────────────────────────────────────────────────────

#[cfg(feature = "wifi")]
#[test]
fn wifi_public_paths() {
    const TEST_WIFI_SSID: &str = "TestNet";

    use juggler::wifi::{
        validate_ap_config, validate_password, validate_ssid, ApConfig, ConnectMode,
        DisconnectReason, TxPowerLevel, WiFiConfig, WifiPowerSave, AP_CHANNEL_MAX, AP_CHANNEL_MIN,
        AP_MAX_CONNECTIONS_DEFAULT, AP_PASSWORD_MIN_LEN, DEFAULT_TIMEOUT_SECS, PASSWORD_MAX_LEN,
        POLL_INTERVAL_MS, SSID_MAX_LEN,
    };

    // Constants are reachable.
    let _: usize = SSID_MAX_LEN;
    let _: usize = PASSWORD_MAX_LEN;
    let _: usize = AP_PASSWORD_MIN_LEN;
    let _: u8 = AP_CHANNEL_MIN;
    let _: u8 = AP_CHANNEL_MAX;
    let _: u8 = AP_MAX_CONNECTIONS_DEFAULT;
    let _: u64 = DEFAULT_TIMEOUT_SECS;
    let _: u64 = POLL_INTERVAL_MS;

    // Validator functions are callable.
    assert!(validate_ssid(TEST_WIFI_SSID).is_ok());
    assert!(validate_password(test_psk()).is_ok());
    assert_eq!(DisconnectReason::from_code(201).name(), "NO_AP_FOUND");
    assert_eq!(DisconnectReason::from_code(201).code(), Some(201));
    assert!(DisconnectReason::from_code(201).suggests_credentials());
    assert_eq!(
        DisconnectReason::from_code(0),
        DisconnectReason::Unmapped(0)
    );

    // Join-failure classification for the portal fallback.
    use juggler::wifi::{JoinAttempts, JoinFailure, AUTH_EXPIRE_REPEAT};
    assert_eq!(
        JoinFailure::of(DisconnectReason::from_code(15)),
        JoinFailure::Credentials
    );
    let mut boot = JoinAttempts::new();
    for _ in 0..AUTH_EXPIRE_REPEAT {
        boot.record(DisconnectReason::AuthExpire);
    }
    assert_eq!(boot.class(), JoinFailure::Credentials);

    // WiFiConfig builder chain.
    let cfg = WiFiConfig::new(TEST_WIFI_SSID, test_psk())
        .with_timeout(60)
        .with_power_save(WifiPowerSave::MinModem)
        .with_tx_power(TxPowerLevel::Low);
    assert_eq!(cfg.ssid, TEST_WIFI_SSID);
    assert!(matches!(
        cfg.connect_mode,
        ConnectMode::Blocking { timeout_secs: 60 }
    ));

    let cfg_nb = WiFiConfig::new("Net", test_psk()).connect_nonblocking();
    assert!(matches!(cfg_nb.connect_mode, ConnectMode::NonBlocking));

    // TxPowerLevel::to_quarter_dbm is reachable.
    assert_eq!(TxPowerLevel::Medium.to_quarter_dbm(), 52i8);

    // ApConfig builder chain.
    let ap = ApConfig::wpa2("RustyNet", test_psk())
        .with_channel(6)
        .with_max_connections(2)
        .with_tx_power(TxPowerLevel::Low);
    assert!(validate_ap_config(&ap).is_ok());

    let ap_open = ApConfig::open("OpenNet");
    assert!(validate_ap_config(&ap_open).is_ok());
}

// ── mqtt ──────────────────────────────────────────────────────────────────────

#[cfg(any(feature = "mqtt", feature = "std"))]
#[test]
fn mqtt_public_paths() {
    use juggler::mqtt::{
        connection_wait_iterations, next_state, resolve_client_id, topic_matches_filter,
        validate_broker_host, validate_broker_port, validate_client_id, validate_publish_topic,
        validate_subscribe_filter, validate_topic, MqttConnectionState, MqttEvent,
        CLIENT_ID_MAX_LEN, TOPIC_MAX_LEN,
    };

    // Constants.
    let _: usize = CLIENT_ID_MAX_LEN;
    let _: usize = TOPIC_MAX_LEN;

    // Validation functions.
    assert!(validate_topic("sensors/temperature").is_ok());
    assert!(validate_topic("").is_err());
    assert!(validate_publish_topic("sensors/temp").is_ok());
    assert!(validate_publish_topic("sensors/+/temp").is_err());
    assert!(validate_subscribe_filter("sensors/#").is_ok());
    assert!(validate_subscribe_filter("sport+").is_err());
    assert!(validate_client_id("my-device-01").is_ok());
    assert!(validate_client_id("").is_err());
    assert!(validate_broker_host("192.168.1.1").is_ok());
    assert!(validate_broker_host("").is_err());
    assert!(validate_broker_port(1883).is_ok());
    assert!(validate_broker_port(0).is_err());

    // Topic matching.
    assert!(topic_matches_filter("sensors/temp", "sensors/+"));
    assert!(!topic_matches_filter("$SYS/monitor", "#"));

    // Poll-iterations helper.
    assert_eq!(connection_wait_iterations(5050), 51);

    // State machine.
    assert_eq!(
        next_state(MqttConnectionState::Connecting, MqttEvent::Connected),
        Some(MqttConnectionState::Connected)
    );
    assert_eq!(
        next_state(MqttConnectionState::Connected, MqttEvent::Connected),
        None
    );

    // resolve_client_id: operator passthrough, derived truncation, fallback.
    assert_eq!(
        resolve_client_id(Some("my-device-01"), "name", "fallback"),
        Ok("my-device-01")
    );
    assert!(resolve_client_id(Some("x".repeat(CLIENT_ID_MAX_LEN + 1).as_str()), "n", "f").is_err());
    assert_eq!(
        resolve_client_id(None, "device", "rustyfarian"),
        Ok("device")
    );
    assert_eq!(
        resolve_client_id(None, "", "rustyfarian"),
        Ok("rustyfarian")
    );
}

// ── mqtt std helpers ──────────────────────────────────────────────────────────

#[cfg(feature = "std")]
#[test]
fn mqtt_std_public_paths() {
    use juggler::mqtt::{
        format_broker_url, in_callback, spawn_connect_thread, spawn_subscriber_thread, AckOutcome,
        CallbackScope, ConnectionEpoch, EpochToken, MessageId, PendingAcks, QoS, SubscribeClient,
    };
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    // Acknowledged-publish correlation surface is reachable and usable.
    let _: MessageId = 1;
    let acks = PendingAcks::new();
    let waiter = acks.register(1);
    acks.resolve(1, AckOutcome::Acked);
    assert_eq!(
        waiter.wait(Duration::from_millis(50)),
        Some(AckOutcome::Acked)
    );

    // QoS enum is reachable.
    let _: QoS = QoS::AtLeastOnce;
    let _: QoS = QoS::AtMostOnce;
    let _: QoS = QoS::ExactlyOnce;

    // format_broker_url produces a usable URL.
    let url = format_broker_url("broker.local", 1883);
    assert_eq!(url, "mqtt://broker.local:1883");

    // SubscribeClient trait in scope: verify with a minimal impl.
    struct NoopClient;
    impl SubscribeClient for NoopClient {
        fn subscribe_topic(&mut self, _topic: &str, _qos: QoS) -> anyhow::Result<()> {
            Ok(())
        }
    }

    // spawn_subscriber_thread is callable (returns immediately; the thread may
    // still be running when the assertion below executes, but that is fine for
    // a path-smoke test).
    let client = Arc::new(Mutex::new(NoopClient));
    spawn_subscriber_thread(
        client.clone(),
        vec![("sensors/#".to_string(), QoS::AtLeastOnce)],
        0,
    );

    // spawn_connect_thread is callable and returns a bool.
    let spawned: bool = spawn_connect_thread(
        client,
        Some(|_client: &mut NoopClient| {}),
        vec![("commands/#".to_string(), QoS::AtLeastOnce)],
        0,
    );
    assert!(spawned);

    // ConnectionEpoch / EpochToken: connect-time callback safety surface.
    let epoch = ConnectionEpoch::new();
    assert!(!epoch.is_connected());
    let token: EpochToken = epoch.advance();
    assert!(epoch.is_current(token));
    assert!(epoch.confirm(token));
    assert!(epoch.is_connected());

    // CallbackScope / in_callback: reachable and usable.
    assert!(!in_callback());
    let scope = CallbackScope::enter();
    assert!(in_callback());
    drop(scope);
    assert!(!in_callback());
}

// ── lora ──────────────────────────────────────────────────────────────────────

#[cfg(feature = "lora")]
#[test]
#[allow(deprecated)]
fn lora_public_paths() {
    use juggler::lora::{
        Bandwidth, CodingRate, Downlink, HeltecV3Pins, LoraConfig, LoraRadio, LorawanDevice,
        LorawanError, LorawanResponse, LorawanSessionData, LorawanState, Region, RxConfig,
        RxQuality, RxWindow, SpreadingFactor, TxConfig, RX_WINDOW_DURATION_MS, RX_WINDOW_OFFSET_MS,
    };

    // Constants.
    let _: i32 = RX_WINDOW_OFFSET_MS;
    let _: u32 = RX_WINDOW_DURATION_MS;

    // Region and LoraConfig.
    let _: Region = Region::EU868;
    let _: Region = Region::US915;
    let cfg = LoraConfig::default();
    assert_eq!(cfg.region, Region::EU868);

    let parsed = LoraConfig::from_hex_strings(
        Region::EU868,
        "0000000000000001",
        "0000000000000002",
        "00000000000000000000000000000003",
    );
    assert!(parsed.is_some());

    // HeltecV3Pins.
    let pins = HeltecV3Pins::default_pins();
    assert_eq!(pins.nss, 8);

    // SpreadingFactor, Bandwidth, CodingRate.
    let _: SpreadingFactor = SpreadingFactor::SF7;
    let _: Bandwidth = Bandwidth::BW125;
    let _: CodingRate = CodingRate::Cr45;

    // TxConfig / RxConfig / RxWindow / RxQuality.
    let _tx = TxConfig {
        freq_hz: 868_100_000,
        sf: SpreadingFactor::SF7,
        bw: Bandwidth::BW125,
        cr: CodingRate::Cr45,
        power_dbm: 14,
    };
    let _rx = RxConfig {
        freq_hz: 869_525_000,
        sf: SpreadingFactor::SF12,
        bw: Bandwidth::BW125,
        cr: CodingRate::Cr45,
    };
    let _: RxWindow = RxWindow::Rx1;
    let _: RxWindow = RxWindow::Rx2;
    let q = RxQuality::default();
    assert_eq!(q.rssi, 0);

    // LorawanState.
    let _: LorawanState = LorawanState::Idle;
    let _: LorawanState = LorawanState::Joined;

    // LorawanSessionData.
    let sess = LorawanSessionData::empty();
    assert_eq!(sess.valid, 0);

    // LorawanResponse variants.
    let _: LorawanResponse = LorawanResponse::NoUpdate;
    let _: LorawanResponse = LorawanResponse::JoinSuccess;
    let _: LorawanResponse = LorawanResponse::JoinFailed;
    let _: LorawanResponse = LorawanResponse::TimeoutRequest(100);

    // LoraRadio trait in scope.
    fn _accepts_radio<R: LoraRadio>(_: &R) {}

    // LorawanError<_> is constructible.
    fn _makes_error<E: core::fmt::Debug>() -> LorawanError<E> {
        LorawanError::JoinFailed
    }

    // Downlink struct is constructible (fields are pub).
    let _dl = Downlink {
        port: 10,
        data: heapless::Vec::new(),
        rssi: -80,
    };

    // LorawanDevice can be named and constructed (requires mock or a real radio).
    // We name the type in a phantom way to confirm the import compiles.
    fn _accepts_device<R: LoraRadio>(_: &LorawanDevice<R>) {}

    // Shared-logic ladder (ADR 023): flat rules, rung-1 bring-up, PHY bridge, event-loop rules.
    use juggler::lora::sx1262::{
        init, irq_flags, InitError, InitStep, BRING_UP_ORDER, DEFAULT_BUSY_POLL_BOUND,
    };
    use juggler::lora::{
        classify_irq, ldro_required, map_rf_config, IrqOutcome, LorawanPhy, LorawanTimeline,
        Outcome, RadioErrorKind, TickEvent, DOWNLINK_CRC_ON, DOWNLINK_IQ_INVERTED,
        LORAWAN_PREAMBLE_LEN, LORAWAN_PUBLIC_SYNC_WORD, RX_PAYLOAD_MAX, UPLINK_CRC_ON,
        UPLINK_IQ_INVERTED,
    };
    let _: u32 = Region::EU868.default_rf_hz();
    let _: u32 = Region::EU868.image_calibration_hz();
    let _: IrqOutcome = classify_irq(0);
    let _: bool = ldro_required(SpreadingFactor::SF12, Bandwidth::BW125);
    let _ = (
        LORAWAN_PUBLIC_SYNC_WORD,
        LORAWAN_PREAMBLE_LEN,
        UPLINK_IQ_INVERTED,
        DOWNLINK_IQ_INVERTED,
        UPLINK_CRC_ON,
        DOWNLINK_CRC_ON,
        RX_PAYLOAD_MAX,
        DEFAULT_BUSY_POLL_BOUND,
        BRING_UP_ORDER,
    );
    let _ = (
        init::<NoSpi, NoPin, NoPin, NoPin, NoPin, core::convert::Infallible, NoDelay>,
        irq_flags,
        map_rf_config,
    );
    let _: Option<InitError> = None;
    let _: Option<InitStep> = None;
    let timeline = LorawanTimeline::new(1_000, 0);
    let _: Option<TickEvent> = timeline.next_event(false, 0, None);
    let _ = (
        juggler::lora::requested_deadline,
        juggler::lora::classify_response,
    );
    let _: Outcome = Outcome::Continue;
    fn _accepts_phy<R: LoraRadio>(_: &LorawanPhy<R>)
    where
        R::Error: RadioErrorKind,
    {
    }

    struct NoSpi;
    impl embedded_hal::spi::ErrorType for NoSpi {
        type Error = core::convert::Infallible;
    }
    impl embedded_hal::spi::SpiDevice for NoSpi {
        fn transaction(
            &mut self,
            _: &mut [embedded_hal::spi::Operation<'_, u8>],
        ) -> Result<(), Self::Error> {
            Ok(())
        }
    }
    struct NoPin;
    impl embedded_hal::digital::ErrorType for NoPin {
        type Error = core::convert::Infallible;
    }
    impl embedded_hal::digital::OutputPin for NoPin {
        fn set_low(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
        fn set_high(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }
    impl embedded_hal::digital::InputPin for NoPin {
        fn is_high(&mut self) -> Result<bool, Self::Error> {
            Ok(false)
        }
        fn is_low(&mut self) -> Result<bool, Self::Error> {
            Ok(true)
        }
    }
    struct NoDelay;
    impl embedded_hal::delay::DelayNs for NoDelay {
        fn delay_ns(&mut self, _: u32) {}
    }
}

// ── lora::mock ────────────────────────────────────────────────────────────────

#[cfg(all(feature = "lora", feature = "mock"))]
#[test]
#[allow(deprecated)]
fn lora_mock_public_paths() {
    use juggler::lora::mock::{MockLoraRadio, RecordedTx, RxResponse};
    use juggler::lora::{LoraConfig, LorawanDevice, RxQuality};

    let radio = MockLoraRadio::new();

    // RecordedTx and RxResponse names are reachable (used by callers inspecting
    // the mock after driving it in tests).
    fn _uses_recorded(_: &RecordedTx) {}
    fn _uses_rx_response(_: &RxResponse) {}

    // LorawanDevice<MockLoraRadio> — the primary use case for the mock.
    let cfg = LoraConfig::default();
    let _device: LorawanDevice<MockLoraRadio> = LorawanDevice::new(radio, cfg);

    // RxQuality::default is reachable via the lora path (it lives in lora::mod).
    let _: RxQuality = RxQuality::default();
}

// ── espnow ────────────────────────────────────────────────────────────────────

#[cfg(feature = "espnow")]
#[test]
fn espnow_public_paths() {
    use juggler::espnow::{
        parse_frame, parse_system_command, validate_payload, CommandFrame, EspNowDriver,
        EspNowEvent, MacAddress, PeerConfig, ScanConfig, ScanResult, SystemCommand, WifiInterface,
        BROADCAST_MAC, DEFAULT_BURST_TIMEOUT, DEFAULT_CONFIRMATION_GAP,
        DEFAULT_PROBE_CONFIRMATIONS, DEFAULT_PROBE_TIMEOUT, DEFAULT_RX_CHANNEL_CAPACITY,
        DEFAULT_SCAN_CHANNELS, MAX_DATA_LEN, TAG_IDENTIFY, TAG_PING, TAG_SELF_TEST,
    };

    // Constants.
    let _: usize = MAX_DATA_LEN;
    let _: usize = DEFAULT_RX_CHANNEL_CAPACITY;
    let _: [u8; 13] = DEFAULT_SCAN_CHANNELS;
    let _: core::time::Duration = DEFAULT_PROBE_TIMEOUT;
    let _: core::time::Duration = DEFAULT_BURST_TIMEOUT;
    let _: u8 = DEFAULT_PROBE_CONFIRMATIONS;
    let _: core::time::Duration = DEFAULT_CONFIRMATION_GAP;
    let _: u8 = TAG_PING;
    let _: u8 = TAG_IDENTIFY;
    let _: u8 = TAG_SELF_TEST;

    // MacAddress / BROADCAST_MAC.
    let _: MacAddress = BROADCAST_MAC;
    assert_eq!(BROADCAST_MAC, [0xFF; 6]);

    // WifiInterface.
    let _: WifiInterface = WifiInterface::Sta;
    let _: WifiInterface = WifiInterface::Ap;
    assert_eq!(WifiInterface::default(), WifiInterface::Sta);

    // validate_payload.
    assert!(validate_payload(b"hello").is_ok());
    assert!(validate_payload(&[0u8; 251]).is_err());

    // EspNowEvent.
    let mac: MacAddress = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
    let ev = EspNowEvent::new(mac, b"ping");
    assert_eq!(ev.payload(), b"ping");
    assert_eq!(ev.mac, mac);

    // PeerConfig builder.
    let peer = PeerConfig::new(mac).with_ap_interface();
    assert_eq!(peer.interface, WifiInterface::Ap);

    // ScanConfig builder.
    let scan = ScanConfig::for_peer()
        .with_channels(&[1, 6, 11])
        .with_probe_confirmations(2)
        .with_confirmation_gap(core::time::Duration::from_millis(200))
        .with_probe_timeout(core::time::Duration::from_millis(50))
        .with_burst_timeout(core::time::Duration::from_secs(5))
        .with_reply_timeout(core::time::Duration::from_millis(20));
    assert_eq!(scan.channels, &[1, 6, 11]);
    assert_eq!(scan.probe_confirmations, 2);
    assert_eq!(scan.reply_timeout, core::time::Duration::from_millis(20));
    assert_eq!(
        juggler::espnow::DEFAULT_REPLY_TIMEOUT,
        core::time::Duration::from_millis(50)
    );

    // ScanResult.
    let _: ScanResult = ScanResult { channel: 6 };

    // EspNowDriver trait is in scope.
    fn _accepts_driver<D: EspNowDriver>(_: &D) {}

    // parse_frame / parse_system_command / CommandFrame / SystemCommand.
    // Call the functions directly to confirm the paths resolve.
    let raw = &[TAG_PING, 0x00u8][..];
    let frame: CommandFrame<'_> =
        parse_frame(raw).expect("parse_frame should succeed on non-empty input");
    assert_eq!(frame.tag, TAG_PING);
    let cmd = parse_system_command(&frame).expect("TAG_PING should parse as a system command");
    assert_eq!(cmd, SystemCommand::Ping);
}

// ── espnow::mock ──────────────────────────────────────────────────────────────

#[cfg(all(feature = "espnow", feature = "mock"))]
#[test]
fn espnow_mock_public_paths() {
    use juggler::espnow::mock::{MockEspNowDriver, MockEspNowError};
    use juggler::espnow::{EspNowDriver, EspNowEvent, MacAddress, PeerConfig};

    let drv = MockEspNowDriver::new();
    let mac: MacAddress = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];
    drv.add_peer(&PeerConfig::new(mac)).unwrap();
    drv.send(&mac, b"hello").unwrap();
    assert_eq!(drv.sent_count(), 1);

    let ev = EspNowEvent::new(mac, b"incoming");
    drv.queue_rx_event(ev);
    assert!(drv.try_recv().is_some());

    // MockEspNowError variant reachable.
    let _: MockEspNowError = MockEspNowError::SendFailed;
}

// ── ota ───────────────────────────────────────────────────────────────────────

#[cfg(feature = "ota-ddi")]
#[test]
fn ota_persist_public_paths() {
    use juggler::ota::{
        note_boot_slot, reconcile_boot, slot_for_partition, slot_from_label, slot_label, Admission,
        BootDisposition, BootFault, BootOutcome, BootWarnings, BusyTally, CorruptRecord, Delivery,
        HardwareFacts, HardwareReadError, KvError, KvStr, NoteBoot, NoteBootError, OtaKv, OtaStore,
        PendingReport, PendingReportView, ReasonNote, RefusalNote, RepairedRecord, ReportRecord,
        RollbackNoted, RollbackRequest, SettleOutcome, SlotId, SlotState, StoreError,
        StoredAttempt, UpdateSlot, FACTORY_SLOT, NVS_NAMESPACE,
    };

    struct EmptyKv;
    impl OtaKv for EmptyKv {
        fn get_u8(&self, _: &str) -> Result<Option<u8>, KvError> {
            Ok(None)
        }
        fn get_u32(&self, _: &str) -> Result<Option<u32>, KvError> {
            Ok(None)
        }
        fn get_str(&self, _: &str) -> Result<Option<KvStr>, KvError> {
            Ok(None)
        }
        fn set_u8(&mut self, _: &str, _: u8) -> Result<(), KvError> {
            Ok(())
        }
        fn set_u32(&mut self, _: &str, _: u32) -> Result<(), KvError> {
            Ok(())
        }
        fn set_str(&mut self, _: &str, _: &str) -> Result<(), KvError> {
            Ok(())
        }
        fn remove(&mut self, _: &str) -> Result<(), KvError> {
            Ok(())
        }
    }

    fn assert_exported<T>() {}
    assert_exported::<BootFault>();
    assert_exported::<BootWarnings>();
    assert_exported::<CorruptRecord>();
    assert_exported::<Delivery>();
    assert_exported::<RollbackNoted>();
    assert_exported::<NoteBootError>();
    assert_exported::<PendingReport>();
    assert_exported::<ReasonNote>();
    assert_exported::<RefusalNote>();
    assert_exported::<RepairedRecord>();
    assert_exported::<ReportRecord>();
    assert_exported::<RollbackRequest>();
    assert_exported::<StoreError>();
    assert_exported::<StoredAttempt>();
    assert_exported::<SettleOutcome>();
    assert_exported::<UpdateSlot>();

    assert_eq!(NVS_NAMESPACE, "ota");
    assert_eq!(slot_for_partition("factory"), FACTORY_SLOT);
    assert_eq!(slot_from_label("ota_1"), Some(SlotId(1)));
    assert_eq!(slot_label(SlotId(0)), Some("ota_0"));

    let mut store = OtaStore::open(EmptyKv, || 1);
    assert_eq!(store.admission(), Admission::Open);
    assert_eq!(store.pending_report(), Ok(PendingReportView::None));
    assert_eq!(
        note_boot_slot(&mut store, || Ok(SlotId(0))),
        Ok(NoteBoot::NoAttempt)
    );
    let hw = HardwareFacts {
        running_slot: SlotId(0),
        running_state: SlotState::Valid,
        update_slot: UpdateSlot::Absent,
    };
    let outcome: BootOutcome = reconcile_boot(&mut store, Ok(hw), None);
    assert_eq!(
        outcome.disposition,
        BootDisposition::Settled(SettleOutcome::NoRequest)
    );
    assert!(outcome.admission_open_at_boot && outcome.slot_released);
    let failed = reconcile_boot(&mut store, Err(HardwareReadError::Busy), None);
    assert!(failed.refuse_mark_valid && !failed.slot_released);
    assert_eq!(BusyTally::new().into_error(), HardwareReadError::Busy);
}

#[cfg(feature = "ota-ddi")]
#[test]
fn ota_ddi_persist_public_paths() {
    use juggler::ota::ddi::wire::ActionId;
    use juggler::ota::ddi::OfferGate;
    use juggler::ota::persist::{
        DdiVerdict, KvError, KvStr, OtaKv, OtaStore, VerdictDelivery, VerdictNote, VerdictResult,
    };

    struct EmptyKv;
    impl OtaKv for EmptyKv {
        fn get_u8(&self, _: &str) -> Result<Option<u8>, KvError> {
            Ok(None)
        }
        fn get_u32(&self, _: &str) -> Result<Option<u32>, KvError> {
            Ok(None)
        }
        fn get_str(&self, _: &str) -> Result<Option<KvStr>, KvError> {
            Ok(None)
        }
        fn set_u8(&mut self, _: &str, _: u8) -> Result<(), KvError> {
            Ok(())
        }
        fn set_u32(&mut self, _: &str, _: u32) -> Result<(), KvError> {
            Ok(())
        }
        fn set_str(&mut self, _: &str, _: &str) -> Result<(), KvError> {
            Ok(())
        }
        fn remove(&mut self, _: &str) -> Result<(), KvError> {
            Ok(())
        }
    }

    let action = ActionId::parse("42").unwrap();
    let verdict = DdiVerdict::records_unreadable(action.clone());
    assert!(matches!(verdict.result, VerdictResult::Failure(_)));
    let mut store = OtaStore::open(EmptyKv, || 1);
    assert_eq!(store.offer_gate(), OfferGate::Open);
    assert_eq!(store.is_action_closed(&action), Ok(false));
    assert_eq!(store.pending_verdict(), Ok(None));
    assert_eq!(store.persist_verdict(&verdict), Ok(VerdictNote::Written));
    assert_eq!(
        store.mark_verdict_delivered(&action),
        Ok(VerdictDelivery::NotPending)
    );
}

#[cfg(feature = "ota")]
#[test]
fn ota_public_paths() {
    use juggler::ota::{
        bytes_to_hex, hex_to_bytes, ImageMetadata, OtaError, OtaState, StreamingVerifier, Version,
    };

    // Version::new / parse / comparison.
    let v = Version::new(1, 2, 3);
    assert_eq!(Version::parse("1.2.3").unwrap(), v);
    assert!(Version::parse("1.2.3.4").is_err());
    assert_eq!(Version::parse("1.2.3"), Ok(Version::new(1, 2, 3)));
    assert!(Version::new(1, 0, 0) > Version::new(0, 9, 9));

    // OtaError variants.
    let _: OtaError = OtaError::ServerUnreachable;
    let _: OtaError = OtaError::DownloadFailed { status: 404 };
    let _: OtaError = OtaError::DownloadTimeout;
    let _: OtaError = OtaError::ChecksumMismatch;
    let _: OtaError = OtaError::VersionInvalid;
    let _: OtaError = OtaError::FlashWriteFailed;
    let _: OtaError = OtaError::PartitionNotFound;
    let _: OtaError = OtaError::InsufficientSpace;
    let _: OtaError = OtaError::Cancelled;
    let _: OtaError = OtaError::ForeignOrigin;
    let _: OtaError = OtaError::Redirect { status: 302 };
    let _: OtaError = OtaError::SizeMismatch;
    let _: OtaError = OtaError::TargetMismatch;
    let _: OtaError = OtaError::FlashBusy;
    let _: OtaError = OtaError::ClockNotSet;

    // OtaState linear progression.
    let s = OtaState::Idle;
    assert_eq!(s.next_state(), Some(OtaState::Downloading));
    assert_eq!(OtaState::Booted.next_state(), None);

    // StreamingVerifier.
    let mut sv = StreamingVerifier::new();
    sv.update(b"hello");
    let digest = sv.finalize();
    assert_eq!(digest.len(), 32);

    // bytes_to_hex / hex_to_bytes round-trip.
    let hex = bytes_to_hex(&digest);
    assert_eq!(hex.len(), 64);
    let back = hex_to_bytes(&hex).unwrap();
    assert_eq!(back, digest);

    // ImageMetadata is reachable (construction requires heapless types; just
    // confirm the import resolves — the name alone is the path test).
    fn _uses_metadata(_: &ImageMetadata) {}

    // The health policy is part of the base feature.
    use core::time::Duration;
    use juggler::ota::health::{
        initial_admission, poll_decision, HealthConfig, PollStep, RuntimeFlags,
    };
    use juggler::ota::{BootDisposition, BootOutcome, BootWarnings, DeadlineAction, HealthVerdict};

    assert_eq!(
        HealthConfig::default().deadline_action,
        DeadlineAction::Rollback
    );
    assert_eq!(
        poll_decision(&HealthConfig::default(), Duration::ZERO, false),
        PollStep::Wait(Duration::from_secs(1))
    );
    assert!(HealthVerdict::Applied.opens_admission());
    let outcome = BootOutcome {
        disposition: BootDisposition::Deferred,
        action: None,
        slot_released: true,
        admission_open_at_boot: false,
        refuse_mark_valid: false,
        roll_back_now: false,
        report_pending: false,
        warnings: BootWarnings::default(),
    };
    assert!(initial_admission(&outcome));
    assert!(RuntimeFlags::from_boot(&outcome).admission_open);
}

// ── provisioning ─────────────────────────────────────────────────────────────

#[cfg(feature = "provisioning")]
#[test]
fn provisioning_public_paths() {
    use juggler::provisioning::{
        derive_softap_ssid, parse_form, ExtraField, Field, FieldError, FieldErrors,
        InvalidTransition, LoraFields, MqttFields, ProvisioningConfig, ProvisioningInput,
        ProvisioningState, SchemaProfile, ValidationError, DEVICE_NAME_MAX_LEN, EXTRA_FIELDS_MAX,
        EXTRA_KEY_MAX_LEN, EXTRA_VALUE_MAX_LEN, MAX_FIELD_ERRORS, MQTT_HOST_MAX_LEN,
        MQTT_PASS_MAX_LEN, MQTT_USER_MAX_LEN, OTA_URL_MAX_LEN,
    };

    // Constants.
    let _: usize = DEVICE_NAME_MAX_LEN;
    let _: usize = OTA_URL_MAX_LEN;
    let _: usize = EXTRA_FIELDS_MAX;
    let _: usize = EXTRA_KEY_MAX_LEN;
    let _: usize = EXTRA_VALUE_MAX_LEN;
    let _: usize = MAX_FIELD_ERRORS;
    let _: usize = MQTT_HOST_MAX_LEN;
    let _: usize = MQTT_PASS_MAX_LEN;
    let _: usize = MQTT_USER_MAX_LEN;

    // Portal-fallback counter policy.
    use juggler::provisioning::{
        FailureCounts, FallbackDecision, FallbackPolicy, FallbackReason, FallbackStep,
        CREDENTIAL_THRESHOLD_DEFAULT, NETWORK_ABSENT_THRESHOLD_DEFAULT,
    };
    let policy = FallbackPolicy::new()
        .with_credential_threshold(CREDENTIAL_THRESHOLD_DEFAULT)
        .with_network_absent_threshold(NETWORK_ABSENT_THRESHOLD_DEFAULT);
    let step: FallbackStep =
        policy.record_failed_boot(FailureCounts::ZERO, juggler::wifi::JoinFailure::Transient);
    assert_eq!(step.decision, FallbackDecision::CarryOn);
    let _: FallbackReason = FallbackReason::NetworkAbsent;

    // Restart-before-portal bookkeeping and the Wi-Fi-only fallback form.
    use juggler::provisioning::templates::WIFI_FALLBACK_PORTAL_HTML;
    use juggler::provisioning::{parse_wifi_form, JoinRecorder, FALLBACK_PORTAL_WINDOW_DEFAULT};
    let mut recorder = JoinRecorder::new(policy, FailureCounts::ZERO);
    assert_eq!(recorder.joined(), None);
    let _: core::time::Duration = FALLBACK_PORTAL_WINDOW_DEFAULT;
    assert!(WIFI_FALLBACK_PORTAL_HTML.contains("{{WIFI_SSID}}"));
    let _ = parse_wifi_form;

    // SchemaProfile.
    let _: SchemaProfile = SchemaProfile::LorawanFieldDevice;
    let _: SchemaProfile = SchemaProfile::WifiMqttDevice;
    assert_eq!(SchemaProfile::LorawanFieldDevice.as_str(), "lorawan");
    assert_eq!(SchemaProfile::WifiMqttDevice.as_str(), "wifi_mqtt");
    assert_eq!(
        SchemaProfile::from_nvs_str("lorawan"),
        Some(SchemaProfile::LorawanFieldDevice)
    );
    assert!(SchemaProfile::from_nvs_str("unknown").is_none());

    // ProvisioningState machine.
    let s0 = ProvisioningState::AwaitingSubmission;
    let s1 = s0.apply(ProvisioningInput::ValidSubmission).unwrap();
    assert_eq!(s1, ProvisioningState::Persisting);
    let s2 = s1.apply(ProvisioningInput::PersistOk).unwrap();
    assert_eq!(s2, ProvisioningState::Committed);
    assert_eq!(s2.as_str(), "committed");

    // InvalidTransition is reachable.
    let bad = ProvisioningState::Committed.apply(ProvisioningInput::ValidSubmission);
    assert!(bad.is_err());
    let _: InvalidTransition = bad.unwrap_err();

    // ProvisioningInput variants are reachable.
    let _: ProvisioningInput = ProvisioningInput::ValidSubmission;
    let _: ProvisioningInput = ProvisioningInput::PersistFailed;
    let _: ProvisioningInput = ProvisioningInput::FactoryReset;

    // derive_softap_ssid.
    let mac = [0xDE, 0xAD, 0xBE, 0xEF, 0xAB, 0x12];
    let ssid = derive_softap_ssid("RustyFarian", &mac);
    assert!(ssid.as_str().starts_with("RustyFarian-"));
    assert!(ssid.as_str().ends_with("AB12"));

    // parse_form returns a typed result; field-error types are reachable from it.
    const TEST_WIFI_SSID: &str = "MyNet";
    let test_wifi_psk = test_psk();
    const TEST_DEV_EUI: &str = "0000000000000001";
    const TEST_JOIN_EUI: &str = "0000000000000002";
    const TEST_APP_KEY_HEX: &str = "00000000000000000000000000000003";
    const TEST_OTA_URL_ENCODED: &str = "http%3A%2F%2Fota.local%2Ffirmware.bin";
    const TEST_DEVICE_NAME: &str = "node01";

    let body = format!(
        "wifi_ssid={TEST_WIFI_SSID}&wifi_password={test_wifi_psk}&\
         dev_eui={TEST_DEV_EUI}&join_eui={TEST_JOIN_EUI}&\
         app_key={TEST_APP_KEY_HEX}&\
         ota_url={TEST_OTA_URL_ENCODED}&device_name={TEST_DEVICE_NAME}"
    );
    let result = parse_form(&body, SchemaProfile::LorawanFieldDevice);
    // Either Ok(ProvisioningConfig) or Err(FieldErrors) — both types must be reachable.
    fn _uses_config(_: &ProvisioningConfig) {}
    fn _uses_field_errors(_: &FieldErrors) {}
    match &result {
        Ok(cfg) => _uses_config(cfg),
        Err(errs) => _uses_field_errors(errs),
    }

    // Field variants are reachable.
    let _: Field = Field::WifiSsid;
    let _: Field = Field::OtaUrl;
    assert_eq!(Field::WifiSsid.form_name(), "wifi_ssid");

    // ValidationError variants are reachable.
    let _: ValidationError = ValidationError::Missing;
    let _: ValidationError = ValidationError::TooLong { max: 32 };

    // FieldError is a struct (field + error), not an enum.
    let _fe = FieldError {
        field: Field::WifiSsid,
        error: ValidationError::Missing,
    };

    // ExtraField struct is reachable (name-import check).
    fn _uses_extra_field(_: &ExtraField) {}

    // LoraFields and MqttFields are exported (path-import check).
    fn _uses_lora_fields(_: &LoraFields) {}
    fn _uses_mqtt_fields(_: &MqttFields) {}
}

// ── espnow::scan ──────────────────────────────────────────────────────────────

#[cfg(feature = "espnow")]
#[test]
fn espnow_scan_public_paths() {
    use core::time::Duration;
    use juggler::espnow::{
        ProbeFrame, ProbeReply, ScanAction, ScanConfig, ScanError, ScanInput, ScanMachine,
        ScanResult, SendOutcome, TAG_PROBE,
    };

    let mac = [0x02, 0x00, 0x00, 0x00, 0x00, 0x01];
    let mut machine = ScanMachine::new(mac, ScanConfig::for_peer().with_channels(&[6]), None);
    assert_eq!(machine.mac(), &mac);
    assert_eq!(machine.probe_frame(6), [TAG_PROBE, 0, 6]);
    assert_eq!(
        ProbeFrame::parse(&machine.probe_frame(6)),
        Some(ProbeFrame {
            seq: 0,
            tx_channel: 6
        })
    );
    let _ = ScanAction::AwaitReply {
        until: Duration::ZERO,
    };
    let _ = ScanInput::Reply(ProbeReply {
        seq: 1,
        tx_channel: 6,
        home_channel: 6,
    });

    let t = Duration::ZERO;
    assert_eq!(machine.poll(t, ScanInput::Start), ScanAction::RemovePeer);
    machine.poll(t, ScanInput::Completed);
    assert_eq!(
        machine.poll(t, ScanInput::Completed),
        ScanAction::BoostTxPower
    );
    assert_eq!(
        machine.poll(t, ScanInput::Completed),
        ScanAction::SetChannel { channel: 6 }
    );
    assert!(matches!(
        machine.poll(t, ScanInput::Completed),
        ScanAction::SendProbe { .. }
    ));
    let _: ScanError = ScanError::UnexpectedInput;
    let _: Option<ScanResult> = None;
    assert!(matches!(
        machine.poll(t, ScanInput::Sent(SendOutcome::NoAck)),
        ScanAction::RestoreTxPower
    ));
}

#[cfg(feature = "nvs")]
#[test]
fn nvs_public_paths() {
    use juggler::nvs::{
        check_key_slot, guard_decision, Evidence, HmacKeyId, IdfNvsConfig, ImageFacts,
        KeySlotRefusal, NvsClass, NvsOpenRefusal, NvsProtection, PreMount, PreMountError,
        ProbeDecision, ProbeError, ProbeMode, ProbeReport, RequestedReading, Sweep, Unreadable,
        Unsupported, ACCEPT_BITS, BENCH_PARTITION_LABEL, DEFAULT_PARTITION_LABEL, ENTRIES_PER_PAGE,
        ENTRY_SIZE, FIRST_ENTRY_OFFSET, KEY_PURPOSE_HMAC_UP, PAGE_SIZE,
    };

    let _: usize = PAGE_SIZE + ENTRY_SIZE + FIRST_ENTRY_OFFSET + ENTRIES_PER_PAGE;
    let _: &str = DEFAULT_PARTITION_LABEL;
    let _: &str = BENCH_PARTITION_LABEL;
    let _: u32 = ACCEPT_BITS;

    let key_id = HmacKeyId::new(HmacKeyId::MAX).expect("the highest key block is valid");
    assert_eq!(key_id.index(), HmacKeyId::MAX);
    assert!(HmacKeyId::new(HmacKeyId::MAX + 1).is_none());
    assert!(check_key_slot(KEY_PURPOSE_HMAC_UP, true).is_ok());
    assert!(matches!(
        check_key_slot(KEY_PURPOSE_HMAC_UP, false),
        Err(KeySlotRefusal::SoftwareReadable)
    ));

    let facts = ImageFacts {
        encryption_built: false,
        hmac_peripheral: false,
        idf: Some(IdfNvsConfig::default()),
    };
    assert!(guard_decision(NvsProtection::default(), &facts).is_ok());
    let refused: Result<(), Unsupported> = guard_decision(NvsProtection::HmacKey(key_id), &facts);
    assert!(refused.is_err());
    let _: NvsOpenRefusal = NvsOpenRefusal::Unsupported(refused.unwrap_err());

    let _ = ProbeMode::Plaintext;
    let _: fn(&ProbeReport) -> ProbeDecision = ProbeReport::decision;
    let _ = (
        core::mem::size_of::<Evidence>(),
        core::mem::size_of::<NvsClass>(),
        core::mem::size_of::<Unreadable>(),
        core::mem::size_of::<RequestedReading>(),
        core::mem::size_of::<PreMount>(),
        core::mem::size_of::<Sweep>(),
        core::mem::size_of::<ProbeError<()>>(),
        core::mem::size_of::<PreMountError<()>>(),
    );
}

#[cfg(all(feature = "nvs", feature = "mock"))]
#[test]
fn nvs_mock_public_paths() {
    use juggler::nvs::mock::TestFlash;
    use juggler::nvs::{probe, NvsClass, ProbeMode, PAGE_SIZE};

    let pages = 3;
    let mut flash = TestFlash::new(pages);
    let report = probe(
        &mut flash,
        0,
        (pages * PAGE_SIZE) as u32,
        ProbeMode::Plaintext,
    )
    .expect("a blank test flash probes");
    assert_eq!(report.class, NvsClass::Blank);
    let _ = juggler::nvs::pre_mount::<TestFlash>;
}

#[cfg(feature = "nvs-encryption")]
#[test]
fn nvs_encryption_public_paths() {
    use juggler::nvs::{
        DeriveError, EncryptedFlashError, EncryptedNvsFlash, HmacUpstream, InvalidPartitionOffset,
        LayerCounters, LayerRefusal, NvsCipher, NvsKeys, HMAC_MESSAGE_EKY, HMAC_MESSAGE_TKY,
        KEY_SIZE,
    };

    let _: usize = KEY_SIZE;
    assert_ne!(HMAC_MESSAGE_EKY, HMAC_MESSAGE_TKY);
    let _: fn(&NvsKeys) -> NvsCipher = NvsCipher::new;
    let _ = (
        core::mem::size_of::<NvsKeys>(),
        core::mem::size_of::<LayerCounters>(),
        core::mem::size_of::<LayerRefusal>(),
        core::mem::size_of::<InvalidPartitionOffset>(),
        core::mem::size_of::<DeriveError<()>>(),
        core::mem::size_of::<EncryptedFlashError<()>>(),
        core::mem::size_of::<EncryptedNvsFlash<()>>(),
    );
    fn takes_upstream<H: HmacUpstream>() {}
    let _ = takes_upstream::<NoHmac>;

    struct NoHmac;
    impl HmacUpstream for NoHmac {
        type Error = ();
        fn hmac_sha256(
            &mut self,
            _key_id: juggler::nvs::HmacKeyId,
            _message: &[u8; 32],
            _out: &mut [u8; 32],
        ) -> Result<(), Self::Error> {
            Err(())
        }
    }
}

#[cfg(feature = "provisioning-kv")]
#[test]
fn provisioning_kv_public_paths() {
    use juggler::provisioning::{KvProvisioningStore, ProvisioningKv};
    use std::collections::BTreeMap;

    #[derive(Debug)]
    struct Never;
    impl core::fmt::Display for Never {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("never")
        }
    }
    impl core::error::Error for Never {}

    #[derive(Default)]
    struct Map(BTreeMap<String, String>);
    impl ProvisioningKv for Map {
        type Error = Never;
        fn get_u8(&self, key: &str) -> Result<Option<u8>, Never> {
            Ok(self.0.get(key).and_then(|v| v.parse().ok()))
        }
        fn set_u8(&mut self, key: &str, value: u8) -> Result<(), Never> {
            self.0.insert(key.into(), value.to_string());
            Ok(())
        }
        fn get_str(&self, key: &str) -> Result<Option<String>, Never> {
            Ok(self.0.get(key).cloned())
        }
        fn set_str(&mut self, key: &str, value: &str) -> Result<(), Never> {
            self.0.insert(key.into(), value.into());
            Ok(())
        }
        fn remove(&mut self, key: &str) -> Result<(), Never> {
            self.0.remove(key);
            Ok(())
        }
    }

    let mut store = KvProvisioningStore::new(Map::default());
    assert!(!store.is_provisioned().unwrap());
    store.erase_all().unwrap();
    assert!(store.load().unwrap().is_none());
}
