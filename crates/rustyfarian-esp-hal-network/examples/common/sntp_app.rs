//! The body of the `hal_*_sntp` examples: Wi-Fi up, one SNTP query through `examples/common/sntp.rs`, then a heartbeat.
//!
//! Each image includes this file next to `common/env.rs` and `common/sntp.rs`, sets up the heap and the scheduler and calls [`run`].
//! A missing or invalid build-time value logs one `[app] refusing to start` line, and the device stays idle.
//! The result is one line: `[sntp] wall clock set to <secs> (<civil time>) from <server>`, or `[sntp] wall clock not set from <server>: <reason>` after the helper's own warnings.

use alloc::format;
use alloc::string::String;

use embassy_executor::Spawner;
use embassy_time::{with_timeout, Duration, Instant, Timer};
use esp_radio::wifi::Interface;
use juggler::tls::civil_time;
use rustyfarian_esp_hal_network::wifi::{
    link_task, AsyncWifiHandle, WiFiConfig, WiFiConfigExt, WiFiManager,
};

use crate::sntp;

/// One wait for the link (associated with an IP).
const WIFI_WAIT: Duration = Duration::from_secs(10);

/// How long the start waits for Wi-Fi before it gives up.
const WIFI_DEADLINE: Duration = Duration::from_secs(60);

/// Period of the heartbeat line.
const HEARTBEAT: Duration = Duration::from_secs(30);

/// The station link the supervisor task keeps up.
static LINK: WiFiManager = WiFiManager::new();

/// Runs the start and idles with a heartbeat; never returns.
pub async fn run(spawner: Spawner, wifi: esp_hal::peripherals::WIFI<'static>) -> ! {
    if let Err(error) = app(spawner, wifi).await {
        log::error!("[app] refusing to start: {error}");
    }
    loop {
        Timer::after(HEARTBEAT).await;
        log::info!("[app] idle, heartbeat");
    }
}

/// The start and the one query; returns with the error that stopped the start, or `Ok` once the clock is set or the helper gave up.
async fn app(spawner: Spawner, wifi: esp_hal::peripherals::WIFI<'static>) -> Result<(), String> {
    let ntp = sntp::server().map_err(|e| format!("{e}"))?;
    let ssid = crate::env::WIFI_SSID;
    if ssid.is_empty() {
        return Err(String::from(
            "WIFI_SSID is not set; put it in .env (just loads it at build time) and rebuild",
        ));
    }
    log::info!("[app] SNTP wall clock: ssid={ssid} server={ntp}");

    let wifi_config =
        WiFiConfig::new(ssid, crate::env::wifi_pass()).with_wifi_scheduler_running(wifi);
    let AsyncWifiHandle {
        controller,
        stack,
        runner,
    } = WiFiManager::init_async(wifi_config).map_err(|e| format!("Wi-Fi init failed: {e}"))?;
    spawner.spawn(link_task(&LINK, controller, stack).unwrap());
    spawner.spawn(net_task(runner).unwrap());

    let started = Instant::now();
    loop {
        match with_timeout(WIFI_WAIT, LINK.wait_connected()).await {
            Ok(()) => break,
            Err(_) if started.elapsed() < WIFI_DEADLINE => {
                log::warn!(
                    "[app] Wi-Fi not up {} s after the start; still waiting",
                    started.elapsed().as_secs()
                );
            }
            Err(_) => {
                return Err(format!(
                    "Wi-Fi did not come up within {} s",
                    WIFI_DEADLINE.as_secs()
                ))
            }
        }
    }

    if let Ok(secs) = sntp::sync_wall_clock(stack, ntp).await {
        match civil_time(Some(secs)) {
            Some(t) => log::info!(
                "[sntp] wall clock set to {secs} ({:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z) from {ntp}",
                t.year + 1900,
                u32::from(t.mon) + 1,
                t.mday,
                t.hour,
                t.min,
                t.sec
            ),
            None => log::info!("[sntp] wall clock set to {secs} from {ntp}"),
        }
    }
    Ok(())
}

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static, Interface>) -> ! {
    runner.run().await
}
