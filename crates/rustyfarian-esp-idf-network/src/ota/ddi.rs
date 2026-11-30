//! The credential-bound DDI transport (ADR 027): one blocking method per DDI endpoint, and no way to send the token anywhere else.
//!
//! [`DdiTransport`] takes the base URL, the controller id and the [`DdiToken`] once and builds every request itself.
//! No public method takes a URL string, a header or an HTTP method.
//! A server link ([`Href`]) is requested only after [`DdiEndpoint::check_href`] found it on the configured origin (fleet DDI profile §2), and only at the [`CheckedUrl`] it rebuilt from the checked parts, never at the link text; a refused link fails before any request, logged by its case and never by its text.
//! The base URL passes the same check at every boot ([`DdiTransport::new`]).
//! Redirects are never followed: every request sets `FollowRedirectsPolicy::FollowNone`, and a 3xx other than 304 is an error, because esp-idf-svc keeps every header set on the handle when it follows one.
//! Each request uses its own HTTP client, so the copies of the token esp-idf-svc makes (a `CString` and the `esp_http_client` header list) are freed when it returns; they are not zeroed.
//!
//! The transport only performs I/O: it hands back the status, the raw `Retry-After` and the body ([`DdiResponse`]), and the DDI machine in `juggler::ota::ddi` decides what they mean.
//! A body that fails after the status arrived still hands back the status and the `Retry-After` ([`DdiTransportError::Body`]).
//!
//! # Time limits
//!
//! Each request has a deadline ([`DEFAULT_DEADLINE`]) on top of the wait of one network operation ([`DEFAULT_TIMEOUT`]).
//! Every wait is clipped to the time left, and every body read fits it, so a server that trickles the body cannot hold the caller past the deadline.
//! The connect, the request body send and the header fetch each make one or more transport waits of at most the time left when they start; a server that trickles its headers can still overrun the deadline, as on the firmware download.
//!
//! # TLS and plain HTTP
//!
//! HTTPS is the default: an `https://` base URL needs the one trust anchor of the image ([`DdiTransportConfig::with_trust_anchor`], a [`TrustAnchor`] from `include_str!`), else [`DdiTransportError::NoTrustAnchor`].
//! The anchor is the only certificate the connection trusts: every request hands it to `esp_http_client` as its CA, and neither the global CA store nor the certificate bundle is attached.
//! `esp_http_client` (esp-tls over mbedTLS) verifies the server's chain against it and the certificate against the host of the base URL; this transport never sets `skip_cert_common_name_check`, and esp-idf-svc offers no way to.
//! The mbedTLS of ESP-IDF v5 and later has no protocol below TLS 1.2, so TLS 1.2 is the minimum by construction; TLS 1.3 needs `CONFIG_MBEDTLS_SSL_PROTO_TLS1_3`.
//! A handshake that fails (an untrusted CA, a wrong name, an expired certificate) ends the request with [`DdiTransportError::ServerUnreachable`] (`OtaError::ServerUnreachable` on a download) before the request head, so the token is not sent, and nothing is ever retried over plain HTTP.
//!
//! The image must be built with `CONFIG_MBEDTLS_HAVE_TIME_DATE=y`, or mbedTLS ignores the validity dates of every certificate.
//! ESP-IDF leaves that option off by default, so a build without it has no usable TLS here: an `https://` base URL is refused with [`DdiTransportError::TlsUnavailable`], and so is a build with `CONFIG_ESP_TLS_SKIP_SERVER_CERT_VERIFY`.
//! `sdkconfig.ota.defaults` at the workspace root sets the option for the OTA examples.
//!
//! Before every TLS connect, reconnects and download retries included, the wall clock must be set and at or after [`WALL_CLOCK_FLOOR_SECS`] ([`tls_clock_gate`]).
//! A refused connect is [`DdiTransportError::ClockNotSet`] (`OtaError::ClockNotSet` on a download) with no network I/O; the poll loop treats it as an unreachable server and polls again, a download retries it until its deadline, and one WARN per boot names the case.
//! The app starts SNTP.
//!
//! An `http://` base URL is refused unless the `ota-ddi-insecure-http` feature is enabled; that build logs a WARN once per boot, and release images leave the feature out.
//! An `https://` base URL never falls back to plain HTTP, with or without that feature.
//! ESP-IDF's `esp_http_client` prints the whole request header block, `Authorization` included, at DEBUG: keep `CONFIG_LOG_MAXIMUM_LEVEL` at INFO or below, and leave `CONFIG_MBEDTLS_DEBUG` off.
//!
//! # Runtime
//!
//! [`DdiRuntime`] drives the transport with the sans-IO machines of `juggler::ota::ddi` on two kinds of thread, and needs neither the `mqtt` nor the `wifi` feature.
//! The hook points, in the order the app calls them:
//!
//! 1. [`open_records`], early in `main` before Wi-Fi: opens the record store and records the boot slot, so the note survives a crash later in that boot.
//! 2. [`DdiRuntime::new`]: validates the [`DdiSettings`] and builds the transport; it takes the token and touches neither the store nor the hardware.
//! 3. [`DdiRuntime::start`], once Wi-Fi is up: reconciles the boot records on the calling thread, repairs unreadable records, reads the update partition size and starts the worker.
//! 4. [`DdiHandle::run_health_policy`] on the app's main thread, instead of parking.
//!
//! Capture `let boot = Instant::now();` as the first statement of `main` for hook 4.
//!
//! # Threads
//!
//! - `ota-worker` owns the poll machine, the cancel machine, the verdict sender and every feedback: it polls, retrieves and admits a deployment, answers a cancel and delivers the persisted verdict.
//! - `ota-download` is spawned per admitted attempt with its own OTA session and its own cancel switch; the worker keeps polling meanwhile, and the offer gate stays closed while the attempt exists.
//!
//! Both threads run the mbedTLS handshake of an `https://` base URL on their own stack, but the transport holds one DDI TLS session at a time: one mbedTLS session costs about 24 KB of heap, and esp-mqtt over `mqtts://` already holds one.
//! Every request of the worker (and the pre-reboot `proceeding` of the download thread) takes the one slot, and so does the download for as long as it runs; a request that finds the download holding it is turned away at once with [`DdiTransportError::ServerUnreachable`], logged as deferred, and the download thread then asks for an early poll after a failed attempt (`juggler::ota::ddi::nudge_after_attempt`).
//! A download that finds a request holding the slot waits for it, and that wait counts against the download's deadline.
//! Two HTTPS requests (the worker's and the reporter's) take turns before the slot, so the slot turns a request away only for the download; a request waits for its turn for at most what is left of its own deadline (not the per-operation timeout) and connects only with time left ([`juggler::ota::ddi::open_in_turn`]), else it fails with [`DdiTransportError::Timeout`] and reaches no server; the clock gate runs again right before that connect.
//! Plain HTTP requests take neither the turn nor the slot.
//! The worker's cancel GET is turned away like any request while the download runs, so a cancel is acknowledged to the server only after the download ended, as on the esp-hal tier.
//! The thread stacks ([`DdiStacks`], 16 KiB each) were measured under TLS on the C3 and C6 on 2026-12-01 (about 6.6 KB of the download stack and 10 KB of the worker stack left free, `bench/runbook/ddi-tls-measure.md`); [`DdiHandle::stack_high_water`] reports what each thread has used.
//!
//! # Health policy
//!
//! The health policy persists the success verdict and signals `ota-worker`, which sends it; nothing is published.
//! [`DdiHandle::run_health_policy`] marks the running image valid and records the completed attempt, which writes the success verdict of the bound action into the store before it clears the attempt.
//! The worker is then asked for an early poll, and the next poll delivers the verdict.
//! If the attempt record cannot be cleared the worker keeps retrying with backoff, and the verdict goes out once it can.
//! Before the health check the booted image reports `proceeding` once, best effort.
//!
//! # Nudge
//!
//! The library does not subscribe to MQTT itself.
//! [`DdiHandle::nudge_topic`] (also [`DdiRuntime::nudge_topic`], before the start) is the exact topic `rustyfarian/ota/<controller-id>/nudge`; the app registers it with `MqttBuilder::subscribe`, which re-sends it on every connect, and calls [`DdiNudge::on_message`] from its `MqttBuilder::on_message` closure.
//! The handle only compares the topic, sets a flag and wakes the worker, so it is safe inside the esp-mqtt callback and needs neither the `mqtt` feature nor an `MqttHandle`.
//! The worker applies the request on its own thread: one early poll, no sooner than 10 s after the last poll started and never while a poll is in flight.
//! Over `https://` a poll that the running download turned away (the one TLS session) makes the download thread ring the same bell once the attempt has failed.
//!
//! # Reboots
//!
//! The runtime never restarts the device itself.
//! After a successful download the download thread waits `restart_grace`, then calls the app's [`RestartFn`].
//! The only other reboot is `OtaSession::rollback`, used for a rollback demanded at boot and at the health deadline.
//!
//! # Store lock
//!
//! The record store sits behind one mutex that is only taken through short closures that contain store calls and nothing else; never across HTTP, `OtaSession`, hardware reads, sleeps, joins or channel operations.
//!
//! # Wall clock
//!
//! ESP-IDF boots at 1970, so a clock below [`WALL_CLOCK_FLOOR_SECS`] counts as unset: a `Retry-After` date is then ignored, a feedback carries no timestamp and every TLS connect is refused, until SNTP sets the clock.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use embedded_svc::http::Headers;
use esp_idf_svc::http::client::{Configuration, EspHttpConnection, FollowRedirectsPolicy};
use esp_idf_svc::http::Method;
use esp_idf_svc::sys::EspError;
use esp_idf_svc::tls::X509;

use juggler::ota::ddi::{
    is_redirect, open_in_turn, select_security, ControllerId, EndpointError, ResponseBody,
    TurnError,
};
use juggler::ota::{classify_read_error, read_bounded, UrlForLog};

pub use juggler::ota::ddi::wire::{
    ActionId, Board, Chip, ConfigData, Execution, Feedback, FeedbackError, Finished, Href,
    ProfileCode, MAX_RESPONSE_BYTES,
};
pub use juggler::ota::ddi::{
    tls_clock_gate, DdiTransportConfig, DdiTransportError, TransportSecurity, TrustAnchor,
    TrustAnchorError, DEFAULT_DEADLINE, DEFAULT_TIMEOUT, MAX_TRUST_ANCHOR_BYTES,
};
pub use juggler::ota::ddi::{
    BodyFailure, CheckedUrl, DdiEndpoint, DdiResponse, DdiToken, DdiTokenError, RequestOutcome,
    RetryAfter, UrlRefusal, MAX_REQUEST_BYTES,
};

use super::downloader::{is_read_timeout, set_wait, FirmwareResponse, HTTP_RX_BUFFER_SIZE};
use super::{wait_for, OtaCancel, OtaError, OtaSession};
use slot::{SlotGuard, TlsSlot};

mod clock;
mod download;
mod handle;
mod nudge;
mod slot;
mod worker;

pub use handle::{DdiHandle, DdiRuntime, DdiRuntimeError, DdiStackMarks};
pub use juggler::ota::ddi::{
    clock_is_set, nudge_topic, DdiSettings, DdiSettingsError, DdiStacks, DdiTimings,
    DDI_MIN_STACK_BYTES, WALL_CLOCK_FLOOR_SECS,
};
pub use juggler::ota::health::HealthConfig;
pub use juggler::ota::{DeadlineAction, HealthVerdict};
pub use nudge::DdiNudge;

pub use crate::ota::flags::OtaFlags;
pub use crate::ota::records::{open_records, Records, RestartFn};

/// Transmit buffer of the HTTP client, in bytes.
///
/// `esp_http_client` writes the request line into it whole, so it must hold `GET`, a link of up to 512 bytes (the codec's `MAX_HREF_BYTES`) and `HTTP/1.1`.
const HTTP_TX_BUFFER_SIZE: usize = 1024;

/// Bytes asked for per body read of a JSON response; the read buffer lives on the stack.
const READ_CHUNK: usize = 512;

/// Bytes per request-body write, below lwIP's `TCP_SNDLOWAT` (at least `2 * TCP_MSS + 1`), so one write is one wait (see `DdiTransport::write_body`).
const WRITE_CHUNK: usize = 1024;

/// Set once the plain-HTTP WARN has been logged; statics reset on every boot.
static INSECURE_HTTP_WARNED: AtomicBool = AtomicBool::new(false);

/// Set once the clock-gate WARN has been logged; statics reset on every boot.
static CLOCK_NOT_SET_WARNED: AtomicBool = AtomicBool::new(false);

/// Whether this image can verify a server certificate in full; without it an `https://` base URL is refused ([`DdiTransportError::TlsUnavailable`]).
use crate::tls::TLS_AVAILABLE;

/// Experimental: API may change before 1.0.
///
/// The blocking ESP-IDF DDI transport: one method per DDI endpoint, each one request with no decisions.
///
/// Run it on the thread that owns OTA work (the library's `ota-worker` in the runtime); every method blocks until its request ends.
/// `Debug` prints the token redacted.
///
/// ```rust,no_run
/// use rustyfarian_esp_idf_network::ota::ddi::{DdiToken, DdiTransport, DdiTransportConfig};
///
/// use rustyfarian_esp_idf_network::ota::ddi::TrustAnchor;
///
/// // The one CA certificate of the fleet, compiled into the image.
/// // In firmware: `concat!(include_str!("ca.pem"), "\0").as_bytes()`.
/// const CA_PEM: &[u8] = b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n\0";
/// let anchor = TrustAnchor::from_pem(CA_PEM).unwrap();
/// let token = DdiToken::parse("0123456789abcdef0123456789abcdef").unwrap();
/// let transport = DdiTransport::new(
///     DdiTransportConfig::new("https://ddi.example/DEFAULT", "dev-1", token)
///         .with_trust_anchor(anchor),
/// )
/// .unwrap();
/// let response = transport.poll().unwrap();
/// log::info!("poll answered {}", response.status);
/// ```
#[derive(Debug)]
pub struct DdiTransport {
    endpoint: DdiEndpoint,
    token: DdiToken,
    security: TransportSecurity,
    timeout: Duration,
    deadline: Duration,
    /// One HTTPS request at a time (the worker's and the reporter's), so the TLS slot turns a request away only for the download.
    request_turn: TlsSlot,
    tls_slot: TlsSlot,
}

impl DdiTransport {
    /// Experimental: API may change before 1.0.
    ///
    /// Validates the base URL and the controller id and takes the token.
    ///
    /// An `https://` base URL needs the trust anchor of the configuration, else [`DdiTransportError::NoTrustAnchor`], and an image built with `CONFIG_MBEDTLS_HAVE_TIME_DATE=y`, else [`DdiTransportError::TlsUnavailable`] (see the module docs).
    /// An `http://` base URL is refused with [`DdiTransportError::InsecureHttp`] unless the `ota-ddi-insecure-http` feature is enabled, which logs a WARN on the first such transport of the boot.
    /// Nothing is sent, and the wall clock is not read here: the clock gate runs before each connect.
    pub fn new(config: DdiTransportConfig) -> Result<Self, DdiTransportError> {
        let controller_id = ControllerId::parse(&config.controller_id)?;
        let endpoint = DdiEndpoint::new(&config.base_url, &controller_id).inspect_err(|e| {
            if let EndpointError::InvalidBaseUrl(case) = e {
                log::warn!("DDI base URL refused: {case}");
            }
        })?;
        let security = select_security(
            endpoint.scheme(),
            cfg!(feature = "ota-ddi-insecure-http"),
            TLS_AVAILABLE,
            config.trust_anchor,
        )
        .inspect_err(|e| {
            if *e == DdiTransportError::TlsUnavailable {
                log::error!(
                    "DDI over HTTPS refused: this image cannot check certificate dates (build it with CONFIG_MBEDTLS_HAVE_TIME_DATE=y and without CONFIG_ESP_TLS_SKIP_SERVER_CERT_VERIFY)"
                );
            }
        })?;
        if security == TransportSecurity::PlainHttp
            && !INSECURE_HTTP_WARNED.swap(true, Ordering::Relaxed)
        {
            log::warn!(
                "DDI transport uses insecure HTTP: {} (ota-ddi-insecure-http lab build; logged once per boot)",
                UrlForLog(&config.base_url)
            );
        }
        Ok(Self {
            endpoint,
            token: config.token,
            security,
            timeout: config.timeout,
            deadline: config.deadline,
            request_turn: TlsSlot::new(),
            tls_slot: TlsSlot::new(),
        })
    }

    /// Experimental: API may change before 1.0.
    ///
    /// GET of the controller base resource, the URL built from the configured base and controller id.
    pub fn poll(&self) -> Result<DdiResponse, DdiTransportError> {
        self.request(Method::Get, self.endpoint.poll_url(), None)
    }

    /// Experimental: API may change before 1.0.
    ///
    /// GET of a `deploymentBase` link, after the origin check, at the URL rebuilt from the checked parts.
    pub fn deployment(&self, href: &Href) -> Result<DdiResponse, DdiTransportError> {
        let url = self.link(href)?;
        self.request(Method::Get, url.as_str(), None)
    }

    /// Experimental: API may change before 1.0.
    ///
    /// GET of a `cancelAction` link, after the origin check, at the URL rebuilt from the checked parts.
    pub fn cancel_action(&self, href: &Href) -> Result<DdiResponse, DdiTransportError> {
        let url = self.link(href)?;
        self.request(Method::Get, url.as_str(), None)
    }

    /// Experimental: API may change before 1.0.
    ///
    /// POST of a deployment feedback to `<controller>/deploymentBase/<action>/feedback`, built from the configured base and `action`, never from a link.
    pub fn deployment_feedback(
        &self,
        action: ActionId,
        feedback: &Feedback,
    ) -> Result<DdiResponse, DdiTransportError> {
        let body = feedback.encode().map_err(DdiTransportError::Feedback)?;
        let url = self.endpoint.deployment_feedback_url(&action);
        self.request(Method::Post, &url, Some(body.as_bytes()))
    }

    /// Experimental: API may change before 1.0.
    ///
    /// POST of a cancel feedback to `<controller>/cancelAction/<action>/feedback`, built from the configured base and `action`, never from a link.
    pub fn cancel_feedback(
        &self,
        action: ActionId,
        feedback: &Feedback,
    ) -> Result<DdiResponse, DdiTransportError> {
        let body = feedback.encode().map_err(DdiTransportError::Feedback)?;
        let url = self.endpoint.cancel_feedback_url(&action);
        self.request(Method::Post, &url, Some(body.as_bytes()))
    }

    /// Experimental: API may change before 1.0.
    ///
    /// PUT of the configData body to `<controller>/configData`, built from the configured base.
    pub fn config_data(&self, data: &ConfigData) -> Result<DdiResponse, DdiTransportError> {
        let body = data.encode();
        let url = self.endpoint.config_data_url();
        self.request(Method::Put, &url, Some(body.as_bytes()))
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Fetches the artifact at `href` into `session`, a streaming download, SHA-256 verification and slot swap, with the token sent and redirects refused.
    ///
    /// A link that fails the origin check ([`DdiEndpoint::check_href`]) fails with [`OtaError::ForeignOrigin`] before any request, and an accepted one is fetched at the rebuilt [`CheckedUrl`], never at the link text; a 3xx fails with [`OtaError::Redirect`].
    /// The declared `Content-Length` must equal `size`, or the download fails with [`OtaError::SizeMismatch`] before any flash is touched; the bytes written then equal it as well.
    /// The session's timeout, deadline and expected chip ([`OtaSession::with_expected_chip`]) apply.
    pub fn download(
        &self,
        session: &mut OtaSession,
        href: &Href,
        sha256: &[u8; 32],
        size: u64,
        cancel: &OtaCancel,
    ) -> Result<(), OtaError> {
        self.download_capturing(session, href, sha256, size, cancel, &mut None)
    }

    /// [`download`](Self::download) that also hands back the `Retry-After` of a non-200 answer in `retry_after` (left unchanged otherwise), for the retry policy.
    pub(crate) fn download_capturing(
        &self,
        session: &mut OtaSession,
        href: &Href,
        sha256: &[u8; 32],
        size: u64,
        cancel: &OtaCancel,
        retry_after: &mut Option<RetryAfter>,
    ) -> Result<(), OtaError> {
        let url = self.endpoint.check_href(href).map_err(|case| {
            log::warn!("DDI download link refused: {case}");
            OtaError::ForeignOrigin
        })?;
        log::info!("DDI download from {}", UrlForLog(url.as_str()));
        // The wait for the TLS session of a request counts against the download's deadline: it is handed to the session as time already spent.
        let entered = Instant::now();
        let total = session.deadline_total();
        let (_slot, spent) = match self.security {
            TransportSecurity::Tls(_) => match self.tls_slot.try_claim() {
                Some(guard) => (Some(guard), Duration::ZERO),
                None => {
                    log::info!("DDI download waits for the TLS session of a request");
                    match self.tls_slot.claim_within(total) {
                        Some(guard) => (Some(guard), entered.elapsed()),
                        None => (None, total.unwrap_or_default()),
                    }
                }
            },
            TransportSecurity::PlainHttp => (None, Duration::ZERO),
        };
        let authorization = self.token.authorization();
        session.fetch_and_apply_with(sha256, Some(size), cancel, spent, |timeout| {
            self.connect_gate().map_err(|_| OtaError::ClockNotSet)?;
            open_download(
                url.as_str(),
                authorization.expose(),
                self.security,
                timeout,
                retry_after,
            )
        })
    }

    /// Returns whether a request was turned away since the last call because the download held the TLS session, and clears the flag.
    pub(crate) fn take_deferred(&self) -> bool {
        self.tls_slot.take_deferred()
    }

    /// The endpoint every request URL is built from, for the machines that classify server links.
    pub(crate) fn endpoint(&self) -> &DdiEndpoint {
        &self.endpoint
    }

    /// The URL to request for `href` when it is on the configured origin, rebuilt from the checked parts; a refusal is logged by its case, never by the link.
    fn link(&self, href: &Href) -> Result<CheckedUrl, DdiTransportError> {
        self.endpoint.check_href(href).map_err(|case| {
            log::warn!("DDI link refused: {case}");
            DdiTransportError::ForeignOrigin
        })
    }

    /// The wall-clock gate before a connect ([`TransportSecurity::connect_gate`]): a TLS connect is refused until the clock is set, with one WARN per boot; plain HTTP always passes.
    fn connect_gate(&self) -> Result<(), DdiTransportError> {
        self.security
            .connect_gate(crate::tls::wall_clock_secs())
            .inspect_err(|_| {
                if !CLOCK_NOT_SET_WARNED.swap(true, Ordering::Relaxed) {
                    log::warn!(
                        "DDI TLS connect refused: the wall clock is not set (waiting for SNTP; logged once per boot)"
                    );
                }
            })
    }

    /// The time left of the deadline of a request that began at `start`.
    fn deadline_left(&self, start: Instant) -> Duration {
        self.deadline.saturating_sub(start.elapsed())
    }

    /// The wait of the next network operation of a request that began at `start`: the per-operation timeout clipped to the time left of the deadline.
    fn budget(&self, start: Instant) -> Duration {
        self.timeout.min(self.deadline_left(start))
    }

    /// Writes a request body in [`WRITE_CHUNK`] pieces, each with the wait clipped to what is left of the deadline of a request that began at `start`.
    ///
    /// `esp_http_client_write` polls the socket for writability with the client's wait, then sends; lwIP reports a socket writable only with more than `TCP_SNDLOWAT` bytes free (at least `2 * TCP_MSS + 1`), so a piece of at most [`WRITE_CHUNK`] bytes is queued whole without blocking.
    /// Every piece is therefore one wait inside the deadline, and the body cannot outlast it.
    fn write_body(
        &self,
        conn: &mut EspHttpConnection,
        url: &str,
        body: &[u8],
        start: Instant,
    ) -> Result<(), DdiTransportError> {
        for piece in body.chunks(WRITE_CHUNK) {
            let wait = self.budget(start);
            if wait.is_zero() {
                log::error!("DDI request to {} passed its deadline", UrlForLog(url));
                return Err(DdiTransportError::Timeout);
            }
            set_wait(conn, wait_for(wait))
                .and_then(|()| conn.write_all(piece))
                .map_err(|e| {
                    log::error!("DDI request body to {} failed: {:?}", UrlForLog(url), e);
                    head_error(&e)
                })?;
        }
        Ok(())
    }

    /// Takes the TLS slot for a request, or turns the request away while the download holds it (logged, and noted for the nudge after the attempt).
    fn claim_tls_slot(&self, url: &str) -> Result<SlotGuard<'_>, DdiTransportError> {
        self.tls_slot.try_claim().ok_or_else(|| {
            self.tls_slot.note_deferred();
            log::info!(
                "[ota] DDI request to {} deferred: the download holds the TLS session",
                UrlForLog(url)
            );
            DdiTransportError::ServerUnreachable
        })
    }

    /// One request on its own client: pass the clock gate, send, read the status and headers, refuse a redirect, then read the capped body inside the deadline.
    fn request(
        &self,
        method: Method,
        url: &str,
        body: Option<&[u8]>,
    ) -> Result<DdiResponse, DdiTransportError> {
        if body.is_some_and(|b| b.len() > MAX_REQUEST_BYTES) {
            return Err(DdiTransportError::RequestTooLarge);
        }
        // Checked before the turn too, so a request without a set clock never queues.
        self.connect_gate()?;
        let start = Instant::now();
        let authorization = self.token.authorization();
        let length = body.map(|b| b.len().to_string());
        let mut headers = vec![
            ("Authorization", authorization.expose()),
            ("Accept", "application/json"),
        ];
        if let Some(length) = &length {
            headers.push(("Content-Type", "application/json"));
            headers.push(("Content-Length", length));
        }

        // The clock gate runs again right before the connect: SNTP may have moved the clock below the floor while the request waited for its turn.
        // The connect's wait is the per-operation timeout clipped to the deadline; the turn itself may take all that is left of the deadline.
        let connect = |left: Duration| {
            self.connect_gate()?;
            open(
                method,
                url,
                &headers,
                self.security,
                wait_for(self.timeout.min(left)),
            )
            .map_err(|e| {
                log::error!("DDI request to {} failed: {:?}", UrlForLog(url), e);
                head_error(&e)
            })
        };
        let left = || self.deadline_left(start);
        // An HTTPS request waits for its turn within its deadline, then takes the TLS slot; the turn and the slot are bound before the connection, so both are freed after it is closed.
        // A plain HTTP request needs neither and runs concurrently with the others.
        let opened = match self.security {
            TransportSecurity::Tls(_) => open_in_turn(
                left,
                |within| self.request_turn.claim_within(Some(within)),
                |wait| {
                    let slot = self.claim_tls_slot(url)?;
                    connect(wait).map(|conn| (Some(slot), conn))
                },
            )
            .map(|(turn, (slot, conn))| (Some(turn), slot, conn)),
            TransportSecurity::PlainHttp => open_in_turn(
                left,
                |_| Some(()),
                |wait| connect(wait).map(|conn| (None, conn)),
            )
            .map(|((), (slot, conn))| (None, slot, conn)),
        };
        let (_turn, _slot, mut conn) = opened.map_err(|e| match e {
            TurnError::Expired => {
                log::error!(
                    "DDI request to {} passed its deadline before it connected",
                    UrlForLog(url)
                );
                DdiTransportError::Timeout
            }
            TurnError::Open(e) => e,
        })?;
        drop(headers);
        drop(authorization);
        if let Some(body) = body {
            self.write_body(&mut conn, url, body, start)?;
        }
        let wait = self.budget(start);
        if wait.is_zero() {
            log::error!("DDI request to {} passed its deadline", UrlForLog(url));
            return Err(DdiTransportError::Timeout);
        }
        set_wait(&mut conn, wait_for(wait))
            .and_then(|()| conn.initiate_response())
            .map_err(|e| {
                log::error!("DDI response from {} failed: {:?}", UrlForLog(url), e);
                head_error(&e)
            })?;

        let status = conn.status();
        if is_redirect(status) {
            log::warn!(
                "DDI {} answered {}: redirect refused",
                UrlForLog(url),
                status
            );
            return Err(DdiTransportError::Redirect { status });
        }
        let retry_after = conn.header("Retry-After").and_then(RetryAfter::capture);
        match read_body(&mut conn, || self.budget(start)) {
            Ok(body) => Ok(DdiResponse {
                status,
                retry_after,
                body,
            }),
            Err(failure) => {
                log::error!(
                    "DDI response body from {} ({}) failed: {}",
                    UrlForLog(url),
                    status,
                    failure
                );
                Err(DdiTransportError::Body {
                    status,
                    retry_after,
                    failure,
                })
            }
        }
    }
}

/// Reads the whole capped body; `budget` is the time a read may take, zero once the request deadline has passed.
///
/// `per_op` is `Duration::MAX`, so `read_bounded` always takes its near-deadline split: every call ends inside its budget, even against a server that trickles bytes, and the deadline bounds the whole body.
fn read_body(
    conn: &mut EspHttpConnection,
    budget: impl Fn() -> Duration,
) -> Result<Vec<u8>, BodyFailure> {
    let mut collected = ResponseBody::new(conn.content_len())?;
    let mut chunk = [0u8; READ_CHUNK];
    loop {
        let budget = budget();
        if budget.is_zero() {
            return Err(BodyFailure::Timeout);
        }
        let began = Instant::now();
        let n = read_bounded(
            &mut chunk,
            u32::MAX,
            HTTP_RX_BUFFER_SIZE,
            budget,
            Duration::MAX,
            || began.elapsed(),
            |buf, wait| {
                set_wait(conn, wait_for(wait)).map_err(|_| OtaError::ServerUnreachable)?;
                conn.read(buf)
                    .map_err(|e| classify_read_error(is_read_timeout(e.code())))
            },
        )
        .map_err(|e| match e {
            OtaError::DownloadTimeout => BodyFailure::Timeout,
            _ => BodyFailure::ServerUnreachable,
        })?;
        if n == 0 {
            return Ok(collected.finish()?);
        }
        collected.push(&chunk[..n])?;
    }
}

/// A failure before the status arrived: a wait that elapsed is [`DdiTransportError::Timeout`], anything else [`DdiTransportError::ServerUnreachable`].
fn head_error(e: &EspError) -> DdiTransportError {
    if is_read_timeout(e.code()) {
        DdiTransportError::Timeout
    } else {
        DdiTransportError::ServerUnreachable
    }
}

/// A new client that never follows a redirect, with the request sent.
///
/// For [`TransportSecurity::Tls`] the anchor is the client's only CA (`cert_pem`): the global CA store and the certificate bundle stay detached, and the host name check of `esp_http_client` stays on.
/// A plain-HTTP client gets no certificate.
/// The scheme of `url` always matches `security`: every URL is built from the base URL that selected it, or passed the origin check against it.
fn open(
    method: Method,
    url: &str,
    headers: &[(&str, &str)],
    security: TransportSecurity,
    timeout: Duration,
) -> Result<EspHttpConnection, EspError> {
    // esp-idf-svc casts the milliseconds to the C `int` unchecked, so clamp them first.
    let timeout = timeout.min(Duration::from_millis(i32::MAX as u64));
    let config = Configuration {
        timeout: Some(timeout),
        buffer_size: Some(HTTP_RX_BUFFER_SIZE),
        buffer_size_tx: Some(HTTP_TX_BUFFER_SIZE),
        follow_redirects_policy: FollowRedirectsPolicy::FollowNone,
        server_certificate: security
            .trust_anchor()
            .map(|anchor| X509::pem(anchor.as_cstr())),
        use_global_ca_store: false,
        crt_bundle_attach: None,
        ..Default::default()
    };
    let mut conn = EspHttpConnection::new(&config)?;
    conn.initiate_request(method, url, headers)?;
    Ok(conn)
}

/// Opens the artifact GET for [`OtaSession::fetch_and_apply_with`]: a `200` response, a redirect as [`OtaError::Redirect`], a timed-out wait as `DownloadTimeout`, any other status as `DownloadFailed`.
///
/// Opening the request and fetching the headers are classified alike, as in the poll path's `head_error`: `ESP_ERR_HTTP_EAGAIN` and `ESP_ERR_HTTP_CONNECTING`, the code the ESP-IDF v6.1 API documents for a connect that timed out, are `DownloadTimeout`.
/// The v6.1 source returns `ESP_ERR_HTTP_CONNECTING` only to a non-blocking client, though, and a blocking one like this gets `ESP_ERR_HTTP_CONNECT` for a refused and a timed-out connect alike, which stays `ServerUnreachable`.
fn open_download(
    url: &str,
    authorization: &str,
    security: TransportSecurity,
    timeout: Duration,
    retry_after: &mut Option<RetryAfter>,
) -> Result<FirmwareResponse, OtaError> {
    let headers = [
        ("Authorization", authorization),
        ("Accept", "application/octet-stream"),
    ];
    let mut conn = open(Method::Get, url, &headers, security, timeout).map_err(|e| {
        log::error!("DDI download request to {} failed: {:?}", UrlForLog(url), e);
        classify_read_error(is_read_timeout(e.code()))
    })?;
    conn.initiate_response().map_err(|e| {
        log::error!(
            "DDI download response from {} failed: {:?}",
            UrlForLog(url),
            e
        );
        classify_read_error(is_read_timeout(e.code()))
    })?;
    let status = conn.status();
    if is_redirect(status) {
        log::error!(
            "DDI download {} answered {}: redirect refused",
            UrlForLog(url),
            status
        );
        return Err(OtaError::Redirect { status });
    }
    if status != 200 {
        log::error!("DDI download {} answered {}", UrlForLog(url), status);
        *retry_after = conn.header("Retry-After").and_then(RetryAfter::capture);
        return Err(OtaError::DownloadFailed { status });
    }
    Ok(FirmwareResponse::from_connection(conn))
}
