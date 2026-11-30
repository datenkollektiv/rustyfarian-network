//! TLS heap and stack measurement image of the DDI client over HTTPS on the ESP32-S3 DevKit: the body of `hal_esp32s3_ddi_tls` (`examples/common/ddi_app.rs`) with the same heap layout, plus the heap and main-stack watermarks, a numbered publish stream and a 5 s sampler (`examples/common/measure.rs`, which has the log formats).
//!
//! Bench only, built with the extra feature `bench-heap-stats` (esp-alloc's peak usage); a release bundle is `hal_esp32s3_ddi_tls`, never this image.
//! The handshake durations are logged by the library in every image, not only here.
//! The environment variables are those of `hal_c3_ddi_tls` plus `MEASURE_PUBLISH_MS` (period of the publish stream in ms, default 250, `0` is off).
//!
//! # Build and flash
//!
//! ```sh
//! just build-example hal_esp32s3_ddi_tls_measure
//! just flash hal_esp32s3_ddi_tls_measure
//! ```

#![no_std]
#![no_main]

extern crate alloc;

use embassy_executor::Spawner;
use embassy_time::Instant;
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;
use rustyfarian_esp_hal_network::ota::ddi::Board;

#[path = "common/ddi_app.rs"]
mod ddi_app;
#[path = "common/env.rs"]
mod env;
#[path = "common/measure.rs"]
mod measure;
#[path = "common/sntp.rs"]
mod sntp;

esp_bootloader_esp_idf::esp_app_desc!();

/// The board name the configData reports: fixed when the image is built, never provisioned.
const BOARD: &str = "s3-devkit";

const _: () = assert!(Board::is_valid(BOARD));

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    measure::init_logger();
    measure::paint_stack();
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());

    // The heap layout of `hal_esp32s3_ddi_tls` to the byte, so the measurement applies to the release image:
    // 136 KiB, 64 KiB in the RAM the bootloader leaves behind and 72 KiB in DRAM.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 72 * 1024);

    measure::log_boot();

    // The firmware owns the scheduler (ADR 021): started first, so the boot instant of the
    // health policy is taken before Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    let boot = Instant::now();

    ddi_app::run_with(
        spawner,
        boot,
        BOARD,
        ddi_app::Nudge::Tls,
        peripherals.WIFI,
        peripherals.FLASH,
        async |stack| {
            sntp::set_clock_and_keep_syncing(spawner, stack)
                .await
                .map_err(|e| alloc::format!("{e}"))
        },
        measure::restart,
        measure::after_start,
    )
    .await
}
