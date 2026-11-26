//! Bench image of the esp-hal TLS hardware acceptance on the ESP32-C6-DevKitC-1 (ADR 028, slice S1c): the TLS acceptance checks, then the DDI client over `https://`.
//!
//! The twin of `hal_c3_tls_acceptance`, whose module docs hold the lab setup and the environment table; this file only names the board and sizes the heap.
//! The checks are `examples/common/tls_acceptance.rs`; the DDI body is `examples/common/ddi_app.rs`, shared with `hal_c6_ddi`.
//! It is a bench image only, never a release image.
//!
//! # Build
//!
//! ```sh
//! DDI_WALL_CLOCK_SECS=$(date +%s) just build-example hal_c6_tls_acceptance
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
#[path = "common/tls_acceptance.rs"]
mod tls_acceptance;

esp_bootloader_esp_idf::esp_app_desc!();

/// The board name the configData reports: fixed when the image is built, never provisioned.
const BOARD: &str = "c6-devkitc1";

const _: () = assert!(Board::is_valid(BOARD));

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());

    // The two heap regions of `hal_c6_ddi` (reclaimed IRAM for the Wi-Fi DMA buffers, DRAM for
    // the rest), with 32 KiB more DRAM for one TLS session; the checks log the free heap after
    // each one for the measurement of the acceptance run.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 68 * 1024);

    // The firmware owns the scheduler (ADR 021): started first, so the boot instant of the
    // health policy is taken before Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    let boot = Instant::now();

    ddi_app::run(
        spawner,
        boot,
        BOARD,
        ddi_app::Nudge::Plain,
        peripherals.WIFI,
        peripherals.FLASH,
        async |stack| tls_acceptance::Acceptance::from_build()?.run(stack).await,
    )
    .await
}
