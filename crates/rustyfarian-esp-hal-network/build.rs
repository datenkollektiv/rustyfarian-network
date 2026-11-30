// Build script for `rustyfarian-esp-hal-network`.
//
// This crate is bare-metal (`no_std`); the script emits ONLY rerun triggers
// and no link arguments, so it runs on the host and never affects the
// cross-target link. It forces a rebuild when a `.env` value consumed by an
// example via `option_env!` changes — without this, editing `.env` leaves a
// stale example binary (a documented footgun; see `docs/project-lore.md`) —
// and it stages the DDI trust anchor the TLS examples compile in.
use std::path::PathBuf;
use std::{env, fs};

/// Copies the one trust anchor of the DDI examples into `OUT_DIR/ddi_ca.pem`, so they can `include_str!` it, as the ESP-IDF tier's build script does.
///
/// `DDI_CA_CERT` names the PEM file of the CA certificate (an absolute path, or one relative to the workspace root, where `.env` lives).
/// Unset, the file is written empty: the lab examples then run without an anchor, and the TLS examples refuse to start.
fn stage_ddi_trust_anchor() {
    println!("cargo:rerun-if-env-changed=DDI_CA_CERT");
    let pem = match env::var_os("DDI_CA_CERT") {
        Some(path) if !path.is_empty() => {
            let path = workspace_root().join(path);
            println!("cargo:rerun-if-changed={}", path.display());
            fs::read(&path)
                .unwrap_or_else(|e| panic!("DDI_CA_CERT: cannot read {}: {e}", path.display()))
        }
        _ => Vec::new(),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    fs::write(out.join("ddi_ca.pem"), pem).expect("OUT_DIR is writable");
}

/// The workspace root: `CARGO_WORKSPACE_DIR` from `.cargo/config.toml` `[env]`, else two levels above this crate.
fn workspace_root() -> PathBuf {
    env::var_os("CARGO_WORKSPACE_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
                .join("../..")
        })
}

fn main() {
    stage_ddi_trust_anchor();
    // The wall clock and the extra lab-proxy leaves of the TLS acceptance images
    // (`hal_*_tls_acceptance`, ADR 028).
    println!("cargo:rerun-if-env-changed=DDI_WALL_CLOCK_SECS");
    println!("cargo:rerun-if-env-changed=DDI_TLS_PROBE_LEAVES");
    // The TLS port and the refusal mode of the mqtts:// acceptance images
    // (`hal_*_mqtts_acceptance`, ADR 028).
    println!("cargo:rerun-if-env-changed=MQTTS_PORT");
    println!("cargo:rerun-if-env-changed=MQTTS_ACCEPT_REFUSAL");
    // The publish period of the TLS heap and stack measurement images (`hal_*_ddi_tls_measure`, `examples/common/measure.rs`).
    println!("cargo:rerun-if-env-changed=MEASURE_PUBLISH_MS");
    // The NTP server of the `hal_*_sntp` examples (`examples/common/sntp.rs`).
    println!("cargo:rerun-if-env-changed=NTP_SERVER");
    // Wi-Fi credentials used by the connectivity examples.
    println!("cargo:rerun-if-env-changed=WIFI_SSID");
    println!("cargo:rerun-if-env-changed=WIFI_PASS");
    // Wi-Fi country (regulatory domain) read by the ESP-NOW examples.
    println!("cargo:rerun-if-env-changed=WIFI_COUNTRY");
    // Portal identity overrides used by the provisioning examples.
    println!("cargo:rerun-if-env-changed=PORTAL_SSID_PREFIX");
    println!("cargo:rerun-if-env-changed=PORTAL_SSID_OVERRIDE");
    println!("cargo:rerun-if-env-changed=PROVISION_AP_PSK");
    println!("cargo:rerun-if-env-changed=DEVICE_NAME");
    // Non-secret portal pre-fill defaults read via `option_env!` in the
    // provisioning examples (see `.env.example`).
    println!("cargo:rerun-if-env-changed=MQTT_HOST");
    println!("cargo:rerun-if-env-changed=MQTT_PORT");
    println!("cargo:rerun-if-env-changed=MQTT_USER");
    println!("cargo:rerun-if-env-changed=MQTT_CLIENT_ID");
    // Enables the suspend/resume demo in the S3 LWT examples; without a trigger
    // the example keeps the value it was last compiled with.
    println!("cargo:rerun-if-env-changed=MQTT_SUSPEND_DEMO");
    println!("cargo:rerun-if-env-changed=OTA_URL");
    // Remaining non-secret keys in the shared `PortalDefaults` vocabulary
    // (`juggler::provisioning::PortalDefaults`). The bare-metal tier serves
    // only the `WifiMqttDevice` profile today, so no current example reads
    // these — they are declared for symmetry, so the trigger set stays
    // exhaustive over the shared surface and does not drift if a LoRaWAN
    // provisioning example lands here later.
    println!("cargo:rerun-if-env-changed=LORAWAN_DEV_EUI");
    println!("cargo:rerun-if-env-changed=LORAWAN_APP_EUI");
}
