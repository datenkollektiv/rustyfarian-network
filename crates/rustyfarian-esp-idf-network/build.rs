use std::path::PathBuf;
use std::{env, fs};

/// Copies the one trust anchor of the DDI examples into `OUT_DIR/ddi_ca.pem`, so they can `include_str!` it.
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
    // Rerun triggers for Wi-Fi credentials used by wifi examples.
    println!("cargo:rerun-if-env-changed=WIFI_SSID");
    println!("cargo:rerun-if-env-changed=WIFI_PASS");
    // The Wi-Fi country the ESP-NOW examples apply (unset = world-safe "01").
    println!("cargo:rerun-if-env-changed=WIFI_COUNTRY");
    // Rerun triggers for LoRaWAN credentials used by lora examples.
    println!("cargo:rerun-if-env-changed=LORAWAN_DEV_EUI");
    println!("cargo:rerun-if-env-changed=LORAWAN_APP_EUI");
    println!("cargo:rerun-if-env-changed=LORAWAN_APP_KEY");
    // Rerun triggers for the non-secret portal pre-fill defaults read via
    // `option_env!` in the provisioning examples (see `.env.example`).
    println!("cargo:rerun-if-env-changed=MQTT_HOST");
    println!("cargo:rerun-if-env-changed=MQTT_PORT");
    println!("cargo:rerun-if-env-changed=MQTT_USER");
    println!("cargo:rerun-if-env-changed=MQTT_CLIENT_ID");
    // Enables the suspend/resume demo in the S3 LWT examples; without a trigger
    // the example keeps the value it was last compiled with.
    println!("cargo:rerun-if-env-changed=MQTT_SUSPEND_DEMO");
    // Enables the measurement `on_connect` in `idf_esp32s3_mqtt_lwt`.
    println!("cargo:rerun-if-env-changed=MQTT_ON_CONNECT_DEMO");
    println!("cargo:rerun-if-env-changed=OTA_URL");
    // Rerun trigger for the firmware version the DDI OTA examples report.
    println!("cargo:rerun-if-env-changed=FIRMWARE_VERSION");
    // Rerun triggers for the DDI OTA examples (`idf_c3_ddi`, `idf_c6_ddi`): the server, the
    // device identity, its token and the broker password are compiled in via `option_env!`.
    println!("cargo:rerun-if-env-changed=DDI_BASE_URL");
    println!("cargo:rerun-if-env-changed=DDI_CONTROLLER_ID");
    println!("cargo:rerun-if-env-changed=DDI_TOKEN");
    println!("cargo:rerun-if-env-changed=DDI_DEMO_UNHEALTHY");
    println!("cargo:rerun-if-env-changed=MQTT_PASS");
    // The broker port of the `mqtts://` nudge in the DDI TLS examples (`idf_c3_ddi_tls`, `idf_c6_ddi_tls`).
    println!("cargo:rerun-if-env-changed=MQTTS_PORT");
    // The build-time clock seed and the refusal mode of the mqtts:// acceptance images (`idf_*_mqtts_acceptance`).
    println!("cargo:rerun-if-env-changed=DDI_WALL_CLOCK_SECS");
    println!("cargo:rerun-if-env-changed=MQTTS_ACCEPT_REFUSAL");
    // Rerun trigger for sdkconfig (ESP-IDF config changes require a rebuild).
    // `sdkconfig.defaults` lives at the workspace root, not this crate's root;
    // `rerun-if-changed` paths are relative to the crate dir, so reach up two
    // levels (crates/rustyfarian-esp-idf-network/ -> workspace root).
    println!("cargo:rerun-if-changed=../../sdkconfig.defaults");
    println!("cargo:rerun-if-changed=../../sdkconfig.sta-only.defaults");
    println!("cargo:rerun-if-changed=../../sdkconfig.ota.defaults");
    println!("cargo:rerun-if-changed=../../sdkconfig.tls.defaults");
    println!("cargo:rerun-if-changed=../../partitions.ota.csv");
    // Required for ESP-IDF ldproxy linker argument injection.
    embuild::espidf::sysenv::output();
}
