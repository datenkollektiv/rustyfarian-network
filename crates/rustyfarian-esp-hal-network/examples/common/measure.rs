//! The TLS heap and stack measurement half of the images `hal_c3_ddi_tls_measure`, `hal_c6_ddi_tls_measure` and `hal_esp32s3_ddi_tls_measure` (ADR 028, "Heap for `mqtts://`").
//!
//! Each image runs the body of the release image `hal_*_ddi_tls` (`examples/common/ddi_app.rs`, through `run_with`) with the same heap layout, and adds what a release image must not carry: the heap watermark (`bench-heap-stats`), the main-stack watermark, a sampler and a numbered publish stream.
//! The handshake durations are not here: the library logs them on its own success lines (`[mqtt] TLS handshake with ... in N ms`, `[ota] DDI TLS: handshake with ... in N ms`), in every image.
//!
//! # Log lines
//!
//! - `[measure] phase=boot heap_free=B heap_min=B heap_size=B stack_min=B stack_size=B` once, before Wi-Fi.
//! - `[measure] phase={idle|mqtts-up|download} t=S heap_free=B heap_min=B stack_min=B mqtt={true|false}` every 5 s.
//! - `[measure] summary heap_min=B heap_size=B stack_min=B stack_size=B published=N publish_failed=N` right before the restart that applies an update.
//! - `[measure] published seq=N` every 40th accepted publish, `[measure] publish seq=N failed: E` at most once per 10 s.
//!
//! `heap_min` is the smallest free heap since boot (`size - max_usage` of esp-alloc's `internal-heap-stats`, an estimate that is taken after each allocation).
//! `stack_min` is the smallest free part of the main stack since boot, see [`paint_stack`]; `stack_size` is the whole `.stack` section.
//! The phase is `idle` until MQTT first connected, then `mqtts-up`, and `download` from the library's `[ota] attempt N begun` line until its first following end line; the library has no download flag, so the measurement logger reads those lines (a best-effort label; `heap_min` is the authoritative peak).
//! The console printer of `esp-println` flushes after every write, which only hands the bytes to the console FIFO; a reset drops what the host has not read yet, so [`restart`] waits [`RESTART_DRAIN_MS`] after the summary (the S3 lost its summary and the end of the line before it on 2026-12-01).
//!
//! # Publish stream
//!
//! While MQTT is connected the image publishes with QoS 0 (so a lost packet is a visible gap, never a resend) on `bench-measure/<client-id>/seq` every `MEASURE_PUBLISH_MS` ms (build-time value, default 250, `0` is off).
//! The payload is `measure boot=<8 hex> seq=<n> len=160 <filler>`: `boot` is a random number drawn once per boot, the filler is 160 bytes where byte `i` is `a + ((n + i) % 26)`, so a broker-side check can verify every payload from `seq` alone and count gaps and repeats.
//! `seq` advances only when the client accepted the publish; a refused one (`WouldBlock`, the send path is full) skips that tick, is counted in `publish_failed` and is sent again with the same number.
//! The publish call never waits, so a full send path never blocks the sampler or the app; the failure line is rate-limited and carries the count since the previous line.
//! The `[measure] published seq=N` line comes every 40th accepted publish, every 1000th when the period is below 100 ms.

use alloc::format;
use alloc::string::String;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer};
use rustyfarian_esp_hal_network::mqtt::{MqttHandle, QoS};

/// Period of the sampler task's `[measure] phase=...` line.
const SAMPLE_PERIOD: Duration = Duration::from_secs(5);

/// Default of `MEASURE_PUBLISH_MS`.
const DEFAULT_PUBLISH_MS: u64 = 250;

/// Length of the payload's filler; the whole payload stays far below the 256 B cap.
const FILLER_LEN: usize = 160;

/// Largest payload, with room for the longest header.
const PAYLOAD_CAP: usize = 256;

/// Every this many accepted publishes the task logs one `[measure] published` line, at a period of [`FAST_PERIOD_MS`] or more.
const PUBLISHED_LOG_EVERY: u32 = 40;

/// The same, below [`FAST_PERIOD_MS`], so a fast stream does not flood the serial log.
const PUBLISHED_LOG_EVERY_FAST: u32 = 1000;

/// Periods below this many milliseconds count as a fast stream.
const FAST_PERIOD_MS: u64 = 100;

/// Least pause between two `publish failed` lines.
const FAILURE_LOG_PERIOD: Duration = Duration::from_secs(10);

/// The word the unused part of the main stack is painted with.
const STACK_PATTERN: u32 = 0xA55A_5AA5;

/// Bytes between the stack pointer at painting time and the painted range, for the frames of the painting loop itself.
const STACK_MARGIN: usize = 1024;

unsafe extern "C" {
    static _stack_start_cpu0: u32;
    static _stack_end_cpu0: u32;
    static __stack_chk_guard: u32;
}

/// First painted word (the one behind esp-hal's guard word), `0` while nothing is painted.
static PAINT_FROM: AtomicUsize = AtomicUsize::new(0);

/// End of the painted range (exclusive).
static PAINT_TO: AtomicUsize = AtomicUsize::new(0);

/// Whether a download attempt is running, as the measurement logger saw the library's lines.
static DOWNLOADING: AtomicBool = AtomicBool::new(false);

/// Whether MQTT was ever connected in this boot.
static EVER_CONNECTED: AtomicBool = AtomicBool::new(false);

/// Accepted publishes; the publisher task is the only writer (load and store only: the ESP32-C3 has no atomic read-modify-write).
static PUBLISHED: AtomicU32 = AtomicU32::new(0);

/// Refused publishes, written by the publisher task only.
static PUBLISH_FAILED: AtomicU32 = AtomicU32::new(0);

/// Paints the unused main stack with [`STACK_PATTERN`], so [`stack_min_free`] can later find how deep the stack went.
///
/// Call it as early as possible in `main`, before `esp_hal::init`, so the deepest start-up frames are measured too.
/// The range is `[__stack_chk_guard + 4, here - STACK_MARGIN)`, word aligned.
/// The lower bound is the first word after esp-hal's guard word, which a hardware watchpoint watches (4 bytes, so its neighbour is writable) and which is never written here; everything below it is unreachable for the stack anyway.
/// The upper bound is the address of a local in this frame minus a margin, so the frames in use (this one and its callers) are never touched; the stack grows down and nothing below the stack pointer is live.
/// Interrupts are masked while painting, so no trap frame can land in the range between the check and the writes.
/// The PMP entry esp-hal installs for `.stack` allows read and write.
#[inline(never)]
pub fn paint_stack() {
    let marker = 0u8;
    let here = core::hint::black_box(&marker) as *const u8 as usize;
    let from = core::ptr::addr_of!(__stack_chk_guard) as usize + 4;
    let to = here.saturating_sub(STACK_MARGIN) & !3;
    if to <= from {
        return;
    }
    critical_section::with(|_| {
        let mut address = from;
        while address < to {
            // SAFETY: `address` is word aligned and lies in `[__stack_chk_guard + 4, here - STACK_MARGIN)`,
            // inside the `.stack` section (`_stack_end_cpu0 .. _stack_start_cpu0`) below the live frames;
            // interrupts are masked, so nothing else uses that range during the loop.
            unsafe { (address as *mut u32).write_volatile(STACK_PATTERN) };
            address += 4;
        }
    });
    PAINT_FROM.store(from, Ordering::Relaxed);
    PAINT_TO.store(to, Ordering::Relaxed);
}

/// The size of the main stack, the whole `.stack` section.
fn stack_size() -> usize {
    core::ptr::addr_of!(_stack_start_cpu0) as usize - core::ptr::addr_of!(_stack_end_cpu0) as usize
}

/// The least free bytes of the main stack since [`paint_stack`]: the clean painted words from the low end up to the first word the stack has overwritten.
///
/// When the stack never reached the painted range this is the range's whole size, a lower bound.
/// `0` when nothing was painted.
fn stack_min_free() -> usize {
    let from = PAINT_FROM.load(Ordering::Relaxed);
    let to = PAINT_TO.load(Ordering::Relaxed);
    let mut address = from;
    while address < to {
        // SAFETY: the same word-aligned range `paint_stack` wrote, inside `.stack`; a plain read of
        // memory that is either pattern or live stack data, and a torn value is only a wrong sample.
        if unsafe { (address as *const u32).read_volatile() } != STACK_PATTERN {
            break;
        }
        address += 4;
    }
    address - from
}

/// Free heap now, smallest free heap since boot, heap size.
fn heap_marks() -> (usize, usize, usize) {
    let stats = esp_alloc::HEAP.stats();
    (
        stats.size.saturating_sub(stats.current_usage),
        stats.size.saturating_sub(stats.max_usage),
        stats.size,
    )
}

/// Logs the `phase=boot` line; call it once the heap is set up and before Wi-Fi.
pub fn log_boot() {
    let (free, min, size) = heap_marks();
    log::info!(
        "[measure] phase=boot heap_free={free} heap_min={min} heap_size={size} stack_min={} stack_size={}",
        stack_min_free(),
        stack_size()
    );
}

/// How long [`restart`] lets the console drain after the summary: a 150-byte line takes about 13 ms at 115200 baud, and the USB Serial/JTAG FIFO goes out 64 bytes per 1 ms USB frame.
const RESTART_DRAIN_MS: u32 = 100;

/// The restart callback of the measurement images: prints the summary line, lets the console drain, then resets like the release images do.
pub fn restart() {
    let (_, min, size) = heap_marks();
    log::info!(
        "[measure] summary heap_min={min} heap_size={size} stack_min={} stack_size={} published={} publish_failed={}",
        stack_min_free(),
        stack_size(),
        PUBLISHED.load(Ordering::Relaxed),
        PUBLISH_FAILED.load(Ordering::Relaxed)
    );
    esp_hal::delay::Delay::new().delay_millis(RESTART_DRAIN_MS);
    esp_hal::system::software_reset();
}

/// The `after_start` step of `ddi_app::run_with`: spawns the sampler and, unless `MEASURE_PUBLISH_MS` is `0`, the publisher.
pub fn after_start(spawner: Spawner, mqtt: MqttHandle, client_id: &'static str) {
    spawner.spawn(sampler_task(mqtt).unwrap());
    let period = match option_env!("MEASURE_PUBLISH_MS") {
        None | Some("") => DEFAULT_PUBLISH_MS,
        Some(text) => text.parse().unwrap_or_else(|_| {
            log::warn!(
                "[measure] MEASURE_PUBLISH_MS '{text}' is not a number; using {DEFAULT_PUBLISH_MS}"
            );
            DEFAULT_PUBLISH_MS
        }),
    };
    if period == 0 {
        log::info!("[measure] publish stream off (MEASURE_PUBLISH_MS=0)");
        return;
    }
    let boot_id: u32 = esp_hal::rng::Rng::new().random();
    log::info!(
        "[measure] publish stream on bench-measure/{client_id}/seq every {period} ms, boot={boot_id:08x}"
    );
    spawner.spawn(publisher_task(mqtt, client_id, period, boot_id).unwrap());
}

/// Logs the `phase=...` line every [`SAMPLE_PERIOD`].
#[embassy_executor::task]
async fn sampler_task(mqtt: MqttHandle) -> ! {
    loop {
        Timer::after(SAMPLE_PERIOD).await;
        let connected = mqtt.is_connected();
        if connected {
            EVER_CONNECTED.store(true, Ordering::Relaxed);
        }
        let phase = if DOWNLOADING.load(Ordering::Relaxed) {
            "download"
        } else if EVER_CONNECTED.load(Ordering::Relaxed) {
            "mqtts-up"
        } else {
            "idle"
        };
        let (free, min, _) = heap_marks();
        log::info!(
            "[measure] phase={phase} t={} heap_free={free} heap_min={min} stack_min={} mqtt={connected}",
            Instant::now().as_secs(),
            stack_min_free()
        );
    }
}

/// A fixed buffer that takes what fits and drops the rest, for payloads and for the head of a log line.
struct Head<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Head<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or_default()
    }
}

impl<const N: usize> Write for Head<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let room = N - self.len;
        let mut take = text.len().min(room);
        while !text.is_char_boundary(take) {
            take -= 1;
        }
        self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

/// Writes the payload of publish `seq` into `buffer` and returns its length.
fn build_payload(buffer: &mut Head<PAYLOAD_CAP>, boot_id: u32, seq: u32) -> usize {
    buffer.len = 0;
    let _ = write!(
        buffer,
        "measure boot={boot_id:08x} seq={seq} len={FILLER_LEN} "
    );
    for i in 0..FILLER_LEN {
        buffer.bytes[buffer.len] = b'a' + ((seq as usize + i) % 26) as u8;
        buffer.len += 1;
    }
    buffer.len
}

/// Publishes the numbered stream while MQTT is connected.
#[embassy_executor::task]
async fn publisher_task(
    mqtt: MqttHandle,
    client_id: &'static str,
    period_ms: u64,
    boot_id: u32,
) -> ! {
    let topic: String = format!("bench-measure/{client_id}/seq");
    let mut payload = Head::<PAYLOAD_CAP>::new();
    let mut seq: u32 = 0;
    let mut last_failure_log: Option<Instant> = None;
    let mut failures_since_log: u32 = 0;
    let log_every = if period_ms < FAST_PERIOD_MS {
        PUBLISHED_LOG_EVERY_FAST
    } else {
        PUBLISHED_LOG_EVERY
    };
    loop {
        Timer::after(Duration::from_millis(period_ms)).await;
        if !mqtt.is_connected() {
            continue;
        }
        build_payload(&mut payload, boot_id, seq);
        match mqtt.try_publish_with(&topic, payload.as_bytes(), QoS::AtMostOnce, false) {
            Ok(()) => {
                let accepted = seq;
                seq = seq.wrapping_add(1);
                PUBLISHED.store(seq, Ordering::Relaxed);
                if seq.is_multiple_of(log_every) {
                    log::info!("[measure] published seq={accepted}");
                }
            }
            Err(error) => {
                PUBLISH_FAILED.store(
                    PUBLISH_FAILED.load(Ordering::Relaxed).wrapping_add(1),
                    Ordering::Relaxed,
                );
                failures_since_log = failures_since_log.saturating_add(1);
                if last_failure_log.is_none_or(|at| at.elapsed() >= FAILURE_LOG_PERIOD) {
                    log::warn!(
                        "[measure] publish seq={seq} failed: {error:?} ({failures_since_log} since last line)"
                    );
                    last_failure_log = Some(Instant::now());
                    failures_since_log = 0;
                }
            }
        }
    }
}

/// The logger of the measurement images: prints like `esp_println::logger::init_logger`, and watches the library's download lines to label the sampler's phase.
struct MeasureLogger;

static LOGGER: MeasureLogger = MeasureLogger;

/// Installs [`MeasureLogger`] at `Info`, in place of `esp_println::logger::init_logger`.
pub fn init_logger() {
    // SAFETY: called once at the start of `main`, before any other task or interrupt logs, as
    // `esp_println::logger::init_logger` does.
    unsafe {
        let _ = log::set_logger_racy(&LOGGER);
        log::set_max_level_racy(log::LevelFilter::Info);
    }
}

impl log::Log for MeasureLogger {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        if record
            .target()
            .starts_with("rustyfarian_esp_hal_network::ota")
        {
            let mut head = Head::<64>::new();
            let _ = write!(head, "{}", record.args());
            watch_download(head.as_str());
        }
        esp_println::println!("{} - {}", record.level(), record.args());
    }

    fn flush(&self) {}
}

/// Sets or clears [`DOWNLOADING`] from the head of a library log line.
fn watch_download(head: &str) {
    if head.starts_with("[ota] attempt ") && head.contains(" begun for action") {
        DOWNLOADING.store(true, Ordering::Relaxed);
    } else if head.starts_with("OTA: partition swap complete")
        || head.starts_with("OTA: download stopped")
        || head.starts_with("OTA: download failed")
        || head.starts_with("[ota] verdict for action")
        || head.starts_with("[ota] the download of action")
    {
        DOWNLOADING.store(false, Ordering::Relaxed);
    }
}
