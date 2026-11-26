//! Link probe of the esp-hal TLS stack on the ESP32-S3 (ADR 028): the image links Mbed TLS (`mbedtls-rs`) next to `esp-radio`, and no TLS session is opened.
//!
//! The build is the check: it fails at link time when a C library function Mbed TLS calls is missing or defined twice.
//! On a board it lets Mbed TLS draw random bytes with the radio on, drops the Wi-Fi controller, draws again and logs `[app] TLS-LINK ... PASS` every 5 s.
//! PASS means the second draw set the entropy latch and the gate in front of the socket refused I/O; it does not cover a controller dropped while a draw is running.
//! It needs no Wi-Fi network and no environment variables.
//!
//! The body is shared with the other `hal_*_tls_link` examples (`examples/common/tls_link_app.rs`).
//! The example goes away after the hardware acceptance of the TLS session; the `hal_*_ddi` examples link Mbed TLS themselves since the session code exists.
//!
//! # Build
//!
//! ```sh
//! just build-example hal_esp32s3_tls_link
//! ```

#![no_std]
#![no_main]

extern crate alloc;

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;

#[path = "common/tls_link_app.rs"]
mod tls_link_app;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(_spawner: Spawner) {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());

    esp_alloc::heap_allocator!(size: 72 * 1024);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    tls_link_app::run(peripherals.WIFI).await
}
