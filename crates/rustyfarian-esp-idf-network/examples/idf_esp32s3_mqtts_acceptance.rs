//! Bench image of the ESP-IDF `mqtts://` hardware acceptance on the ESP32-S3 DevKit (ADR 028, D8): the session verified against one compiled-in CA, gated on the wall clock.
//!
//! The Xtensa twin of `idf_c3_mqtts_acceptance`, whose module docs hold the lab setup and the environment table; this file only names the board.
//! The checks are `examples/common/mqtts_acceptance.rs`; the `[accept]` lines are the same as those of its esp-hal twin `hal_esp32s3_mqtts_acceptance`.
//! It is a bench image only, never a release image.
//!
//! # Build
//!
//! ```sh
//! DDI_WALL_CLOCK_SECS=$(date +%s) just build-example idf_esp32s3_mqtts_acceptance
//! DDI_WALL_CLOCK_SECS=$(date +%s) MQTTS_ACCEPT_REFUSAL=1 MQTTS_PORT=8449 just build-example idf_esp32s3_mqtts_acceptance
//! ```

#[path = "common/env.rs"]
mod env;
#[path = "common/mqtts_acceptance.rs"]
mod mqtts_acceptance;

fn main() -> anyhow::Result<()> {
    mqtts_acceptance::run()
}
