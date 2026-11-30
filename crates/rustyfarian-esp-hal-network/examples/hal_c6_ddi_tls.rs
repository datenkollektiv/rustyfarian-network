//! Bare-metal hardware example of the DDI OTA client over HTTPS on the ESP32-C6 DevKitC-1: the release path (`docs/features/ddi-client-v1.md`), the esp-hal twin of `idf_c6_ddi_tls`.
//!
//! The twin of `hal_c3_ddi_tls`, whose module docs hold the TLS rules, the fleet-side prerequisites and the environment table; this file only names the board and sizes the heap.
//! The body is `examples/common/ddi_app.rs` with the `mqtts://` nudge, and the wall clock comes from the SNTP helper (`examples/common/sntp.rs`).
//! Built without `ota-ddi-insecure-http`: the image holds no plain-HTTP path, and an `http://` base URL refuses the start.
//! The software module needs the metadata `chip` = `esp32c6`.
//! Passed the bench check `c6/ddi-tls-hal` on 2026-12-01; the stack and heap measurements (ADR 028) are open.
//!
//! # Build, bundle and flash
//!
//! ```sh
//! just build-example hal_c6_ddi_tls
//! just ddi-bundle hal_c6_ddi_tls 1.0.0
//! just flash hal_c6_ddi_tls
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
#[path = "common/sntp.rs"]
mod sntp;

esp_bootloader_esp_idf::esp_app_desc!();

/// The board name the configData reports: fixed when the image is built, never provisioned.
const BOARD: &str = "c6-devkitc1";

const _: () = assert!(Board::is_valid(BOARD));

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());

    // 136 KiB like `hal_c3_ddi_tls`, the ADR 028 estimate for the `mqtts://` session next to a
    // DDI TLS session until the TLS heap and stack measurement (ADR 028) is done: the two regions of `hal_c6_tls_acceptance` (reclaimed
    // IRAM for the Wi-Fi DMA buffers, DRAM for the rest) with 4 KiB more DRAM.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 72 * 1024);

    // The firmware owns the scheduler (ADR 021): started first, so the boot instant of the
    // health policy is taken before Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    let boot = Instant::now();

    ddi_app::run(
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
    )
    .await
}
