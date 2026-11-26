//! The checks of the esp-hal TLS hardware acceptance (ADR 028, slice S1c), shared by `hal_c3_tls_acceptance`, `hal_c6_tls_acceptance` and `hal_esp32s3_tls_acceptance`.
//!
//! Each image includes this file next to `common/ddi_app.rs` and runs [`Acceptance::run`] as the `before_runtime` step of the shared DDI body: once Wi-Fi is up, before MQTT and the DDI runtime start.
//! The checks log one `[accept] <check>: PASS|FAIL|SKIP` line each and end with one summary line, `[accept] TLS acceptance: PASS|FAIL|INCOMPLETE ...`.
//! A failed check does not stop the boot: the DDI runtime then starts over `https://` as in a release image, so the same boot also shows the production download through verification and activation.
//! Only a missing or invalid acceptance setting refuses the start.
//! The boot into a downloaded image (its slot still awaits the health check) skips the checks and logs `[accept] TLS acceptance: SKIPPED`: they ran on the boot that downloaded it, and with several leaves they would outlast the health policy's failure deadline (120 s from boot), so the bootloader would roll the image back.
//!
//! # Checks, in order
//!
//! The base leaf is the certificate the lab proxy behind `DDI_BASE_URL` serves; it must be one the device accepts (`valid-dns` for a DNS name, `valid-ip` for an IPv4 address).
//!
//! | Check | Clock | What must happen |
//! |---|---|---|
//! | `http-refused` | unset | `DdiTransport::new` refuses the `http://` twin of the base URL (`InsecureHttp`): the image has no plain-HTTP opt-in |
//! | `clock-unset-poll` | unset | the production poll is refused by the TLS clock gate (`ClockNotSet`) before any connect |
//! | `clock-unset-x509` | unset | the probe reaches X.509 verification and Mbed TLS aborts it with `MBEDTLS_ERR_X509_FATAL_ERROR` and no verdict, its fail-closed answer without a clock |
//! | `not-before-probe`, `not-before-poll` | the gate floor plus one day | refused with `NOT_YET_VALID` (not `EXPIRED`); the poll ends `ServerUnreachable` |
//! | `not-after-probe`, `not-after-poll` | `DDI_WALL_CLOCK_SECS` plus ten years | refused with `EXPIRED` (not `NOT_YET_VALID`); the poll ends `ServerUnreachable` |
//! | `in-window-probe` | `DDI_WALL_CLOCK_SECS` | accepted with verify result 0 |
//! | `leaf <port>:<leaf>` probe and poll | `DDI_WALL_CLOCK_SECS` | the verdict of that leaf (table below), for each entry of `DDI_TLS_PROBE_LEAVES` |
//! | `poll` | `DDI_WALL_CLOCK_SECS` | the production poll answers 200 with a poll body that parses |
//! | `deployment` | `DDI_WALL_CLOCK_SECS` | the `deploymentBase` link of the poll answers 200 with a deployment that parses; SKIP without an open action |
//! | `feedback-over-2k` | `DDI_WALL_CLOCK_SECS` | a `proceeding` feedback with a body over the 2 KiB outgoing TLS record answers 200; SKIP without an open action |
//!
//! The wall clock stays at `DDI_WALL_CLOCK_SECS` (plus the time since boot) for the DDI runtime afterwards.
//!
//! Leaves of `just ddi-lab-ca` and their verdicts, for the host kind of `DDI_BASE_URL`:
//!
//! | Leaf | DNS-name host | IPv4 host |
//! |---|---|---|
//! | `valid-dns`, `cn-only` | accepted | refused, `NAME_MISMATCH` |
//! | `valid-ip`, `cn-only-ip` | refused, `NAME_MISMATCH` | accepted |
//! | `wrong-ca` | refused, `NOT_TRUSTED` | refused, `NOT_TRUSTED` |
//! | `wrong-host` | refused, `NAME_MISMATCH` | refused, `NAME_MISMATCH` |
//! | `expired` | refused, `EXPIRED` | refused, `EXPIRED` |
//! | `not-yet-valid` | refused, `NOT_YET_VALID` | refused, `NOT_YET_VALID` |
//!
//! An accepted leaf's poll must answer 200, a refused leaf's poll must end `ServerUnreachable`.
//!
//! Not covered here: that `TimerHook` keeps its own monotonic reading when `set_wall_clock` moves the anchor (no observable output), the foreign-origin link (the lab proxy rewrites no link) and the heap and stack peaks (the heap after each check and the runtime's stack marks are logged for the S1c measurement).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::net::Ipv4Addr;
use core::time::Duration;

use embassy_net::Stack;
use juggler::ota::ddi::wire::{DeploymentBase, PollResponse, MAX_DETAILS, MAX_DETAIL_BYTES};
use juggler::ota::ddi::VerifyResult;
use juggler::ota::UrlForLog;
use rustyfarian_esp_hal_network::ota::ddi::{
    set_wall_clock, tls_acceptance_probe, DdiEndpoint, DdiResponse, DdiToken, DdiTransport,
    DdiTransportConfig, DdiTransportError, Execution, Feedback, Finished, TlsAcceptanceOutcome,
    TlsAcceptanceReport, TrustAnchor, WALL_CLOCK_FLOOR_SECS,
};
use rustyfarian_esp_hal_network::ota::{read_hardware_facts, BusyRetry, SlotState};

/// How long one probe waits for the name lookup, and then for the TCP connect with the handshake.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// One day in seconds.
const DAY_SECS: u64 = 86_400;

/// The clock of the `notBefore` case: at or above the gate floor, and years before any lab leaf.
const BEFORE_NOT_BEFORE_SECS: u64 = WALL_CLOCK_FLOOR_SECS + DAY_SECS;

/// How far after `DDI_WALL_CLOCK_SECS` the `notAfter` case sets the clock: past every lab leaf (90 days) and the lab CA (365 days).
const AFTER_NOT_AFTER_OFFSET_SECS: u64 = 10 * 365 * DAY_SECS;

/// `MBEDTLS_ERR_X509_FATAL_ERROR`: `x509_crt_verify_chain` returns it before any verify flag when the wall clock hook yields no time (Mbed TLS 3.6, `library/x509_crt.c`).
const X509_FATAL_ERROR: i32 = -0x3000;

/// The outgoing TLS record of this tier's Mbed TLS build (`ssl-out-content-len-2048`); the large feedback body must exceed it.
const OUTGOING_RECORD_BYTES: usize = 2048;

/// The most extra leaves `DDI_TLS_PROBE_LEAVES` may name, one per leaf of `just ddi-lab-ca`.
const MAX_EXTRA_LEAVES: usize = 8;

/// A leaf of `just ddi-lab-ca` (`scripts/ddi-lab-ca.sh`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaf {
    ValidDns,
    ValidIp,
    CnOnly,
    CnOnlyIp,
    WrongCa,
    WrongHost,
    Expired,
    NotYetValid,
}

impl Leaf {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "valid-dns" => Leaf::ValidDns,
            "valid-ip" => Leaf::ValidIp,
            "cn-only" => Leaf::CnOnly,
            "cn-only-ip" => Leaf::CnOnlyIp,
            "wrong-ca" => Leaf::WrongCa,
            "wrong-host" => Leaf::WrongHost,
            "expired" => Leaf::Expired,
            "not-yet-valid" => Leaf::NotYetValid,
            _ => return None,
        })
    }

    /// The verdict this leaf must get with the clock inside the lab set's windows, for a host that is (`host_is_ip`) or is not an IPv4 address.
    fn expect(self, host_is_ip: bool) -> Expect {
        let names_host = match self {
            Leaf::ValidDns | Leaf::CnOnly => !host_is_ip,
            Leaf::ValidIp | Leaf::CnOnlyIp => host_is_ip,
            Leaf::WrongCa => return Expect::refused(VerifyResult::NOT_TRUSTED, 0),
            Leaf::WrongHost => return Expect::refused(VerifyResult::NAME_MISMATCH, 0),
            Leaf::Expired => return Expect::refused(VerifyResult::EXPIRED, 0),
            Leaf::NotYetValid => return Expect::refused(VerifyResult::NOT_YET_VALID, 0),
        };
        if names_host {
            Expect::Accepted
        } else {
            Expect::refused(VerifyResult::NAME_MISMATCH, 0)
        }
    }
}

/// What a probe must report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// The handshake succeeds with verify result 0.
    Accepted,
    /// The handshake fails with every flag of `set` and none of `clear` in the verify result.
    Refused { set: u32, clear: u32 },
    /// The handshake fails with the Mbed TLS error `code` before any verify result.
    Aborted { code: i32 },
}

impl Expect {
    const fn refused(set: u32, clear: u32) -> Self {
        Expect::Refused { set, clear }
    }
}

/// One extra lab proxy: the port it listens on and the leaf it serves.
#[derive(Debug, Clone, Copy)]
struct ExtraLeaf {
    port: u16,
    leaf: Leaf,
    name: &'static str,
}

/// Reads `DDI_TLS_PROBE_LEAVES`: `<port>:<leaf>` entries separated by commas, at most [`MAX_EXTRA_LEAVES`]; unset or empty is none.
fn parse_leaves(text: &'static str) -> Result<Vec<ExtraLeaf>, String> {
    let mut leaves = Vec::new();
    for entry in text.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let (port, name) = entry
            .split_once(':')
            .ok_or_else(|| format!("DDI_TLS_PROBE_LEAVES entry '{entry}' is not <port>:<leaf>"))?;
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| format!("DDI_TLS_PROBE_LEAVES entry '{entry}' has no valid port"))?;
        let leaf = Leaf::parse(name).ok_or_else(|| {
            format!("DDI_TLS_PROBE_LEAVES entry '{entry}' names no leaf of just ddi-lab-ca")
        })?;
        leaves.push(ExtraLeaf { port, leaf, name });
    }
    if leaves.len() > MAX_EXTRA_LEAVES {
        return Err(format!(
            "DDI_TLS_PROBE_LEAVES names {} leaves, at most {MAX_EXTRA_LEAVES}",
            leaves.len()
        ));
    }
    Ok(leaves)
}

/// The `https://` base URL split into the parts the checks rebuild other URLs from.
struct Origin {
    host: String,
    port: u16,
    /// Everything after the authority, the tenant path.
    path: String,
}

impl Origin {
    /// Checks `base_url` like the transport does and splits the rebuilt form, whose port is always explicit.
    fn parse(base_url: &str) -> Result<Self, String> {
        let checked = DdiEndpoint::check_base_url(base_url)
            .map_err(|e| format!("DDI_BASE_URL refused: {e}"))?;
        let rest = checked
            .as_str()
            .strip_prefix("https://")
            .ok_or("DDI_BASE_URL must be https:// in a TLS acceptance image")?;
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or("DDI_BASE_URL has no port after the check")?;
        let port = port
            .parse::<u16>()
            .map_err(|_| String::from("DDI_BASE_URL has an invalid port"))?;
        Ok(Self {
            host: String::from(host),
            port,
            path: String::from(path),
        })
    }

    fn host_is_ip(&self) -> bool {
        self.host.parse::<Ipv4Addr>().is_ok()
    }

    /// The base URL with `scheme` and `port` replaced.
    fn url(&self, scheme: &str, port: u16) -> String {
        format!("{scheme}://{}:{port}{}", self.host, self.path)
    }
}

/// How one check ended.
enum Verdict {
    Pass,
    Fail(String),
    Skip(&'static str),
}

/// The tally behind the summary line.
#[derive(Default)]
struct Tally {
    passed: usize,
    failed: Vec<String>,
    skipped: Vec<String>,
}

impl Tally {
    /// Logs one check line, with the free heap after it, and counts it.
    fn record(&mut self, check: &str, verdict: Verdict) {
        let heap = esp_alloc::HEAP.free();
        match verdict {
            Verdict::Pass => {
                log::info!("[accept] {check}: PASS (heap free {heap} B)");
                self.passed += 1;
            }
            Verdict::Fail(reason) => {
                log::error!("[accept] {check}: FAIL: {reason} (heap free {heap} B)");
                self.failed.push(String::from(check));
            }
            Verdict::Skip(reason) => {
                log::warn!("[accept] {check}: SKIP: {reason} (heap free {heap} B)");
                self.skipped.push(String::from(check));
            }
        }
    }

    fn summary(&self) {
        if !self.failed.is_empty() {
            log::error!(
                "[accept] TLS acceptance: FAIL ({} failed: {}; {} passed, {} skipped)",
                self.failed.len(),
                self.failed.join(", "),
                self.passed,
                self.skipped.len()
            );
        } else if !self.skipped.is_empty() {
            log::warn!(
                "[accept] TLS acceptance: INCOMPLETE ({} passed, skipped: {})",
                self.passed,
                self.skipped.join(", ")
            );
        } else {
            log::info!("[accept] TLS acceptance: PASS ({} checks)", self.passed);
        }
    }
}

/// Judges a probe report against `expect`; `clock_set` is whether the check set the wall clock before it.
fn judge_probe(report: &TlsAcceptanceReport, expect: Expect, clock_set: bool) -> Verdict {
    if report.entropy_lost {
        return Verdict::Fail(String::from(
            "the entropy latch is set, the radio's entropy source stopped",
        ));
    }
    if report.wall_clock_secs.is_some() != clock_set || report.clock_gate_open != clock_set {
        return Verdict::Fail(format!(
            "wall clock {:?} with the gate {}, expected the clock {}",
            report.wall_clock_secs,
            if report.clock_gate_open {
                "open"
            } else {
                "closed"
            },
            if clock_set { "set" } else { "unset" }
        ));
    }
    let verify = report.verify_result;
    let ok = match expect {
        Expect::Accepted => report.outcome == TlsAcceptanceOutcome::Accepted && verify == 0,
        Expect::Refused { set, clear } => {
            report.outcome == TlsAcceptanceOutcome::Refused
                && verify != VerifyResult::NO_VERDICT
                && verify & set == set
                && verify & clear == 0
        }
        Expect::Aborted { code } => {
            report.outcome == TlsAcceptanceOutcome::Refused
                && report.error_code == Some(code)
                && verify == VerifyResult::NO_VERDICT
        }
    };
    if ok {
        Verdict::Pass
    } else {
        Verdict::Fail(format!(
            "expected {expect:?}, got {:?} with verify result {verify:#x} and error code {:?}",
            report.outcome, report.error_code
        ))
    }
}

/// Judges a poll answer: 200 when the leaf is accepted, `ServerUnreachable` (the failed handshake) when it is refused.
fn judge_poll(result: &Result<DdiResponse, DdiTransportError>, accepted: bool) -> Verdict {
    match (result, accepted) {
        (Ok(response), true) if response.status == 200 => Verdict::Pass,
        (Err(DdiTransportError::ServerUnreachable), false) => Verdict::Pass,
        (Ok(response), _) => Verdict::Fail(format!("answered HTTP {}", response.status)),
        (Err(e), _) => Verdict::Fail(format!("failed: {e}")),
    }
}

/// The settings of the acceptance checks, read and checked before any of them runs.
pub struct Acceptance {
    base_url: &'static str,
    controller_id: &'static str,
    origin: Origin,
    anchor: TrustAnchor,
    wall_clock_secs: u64,
    leaves: Vec<ExtraLeaf>,
}

impl Acceptance {
    /// Reads the acceptance settings: `DDI_BASE_URL` (`https://`), `DDI_CONTROLLER_ID`, the compiled-in `DDI_CA_CERT`, `DDI_WALL_CLOCK_SECS` and the optional `DDI_TLS_PROBE_LEAVES`.
    pub fn from_build() -> Result<Self, String> {
        let base_url = option_env!("DDI_BASE_URL")
            .filter(|v| !v.is_empty())
            .ok_or("DDI_BASE_URL is not set")?;
        let controller_id = option_env!("DDI_CONTROLLER_ID")
            .filter(|v| !v.is_empty())
            .ok_or("DDI_CONTROLLER_ID is not set")?;
        let origin = Origin::parse(base_url)?;
        let anchor = crate::ddi_app::trust_anchor()?
            .ok_or("DDI_CA_CERT is not set; a TLS acceptance image compiles the lab CA in")?;
        let wall_clock_secs = option_env!("DDI_WALL_CLOCK_SECS")
            .filter(|v| !v.is_empty())
            .ok_or("DDI_WALL_CLOCK_SECS is not set; build with DDI_WALL_CLOCK_SECS=$(date +%s)")?
            .parse::<u64>()
            .ok()
            .filter(|secs| *secs >= WALL_CLOCK_FLOOR_SECS)
            .ok_or(
                "DDI_WALL_CLOCK_SECS must be the Unix time in seconds, at or after 2024-01-01",
            )?;
        let leaves = parse_leaves(option_env!("DDI_TLS_PROBE_LEAVES").unwrap_or_default())?;
        Ok(Self {
            base_url,
            controller_id,
            origin,
            anchor,
            wall_clock_secs,
            leaves,
        })
    }

    /// Runs every check in the order of the module docs and logs the summary; leaves the wall clock at `DDI_WALL_CLOCK_SECS`.
    ///
    /// Only a token the transport refuses is an error; a failed check is logged and counted.
    pub async fn run(self, stack: Stack<'static>) -> Result<(), String> {
        log::info!(
            "[accept] TLS acceptance on {} ({} extra leaves), build clock {}",
            UrlForLog(self.base_url),
            self.leaves.len(),
            self.wall_clock_secs
        );
        match read_hardware_facts(BusyRetry::default()) {
            Ok(facts) if facts.running_state == SlotState::PendingVerify => {
                set_wall_clock(self.wall_clock_secs);
                log::warn!(
                    "[accept] TLS acceptance: SKIPPED (this image awaits its health check; the checks ran on the boot that downloaded it)"
                );
                return Ok(());
            }
            Ok(_) => {}
            Err(e) => log::warn!("[accept] slot state unreadable ({e:?}); running the checks"),
        }
        let mut tally = Tally::default();
        let base = self.origin.url("https", self.origin.port);

        tally.record("http-refused", self.http_refused(stack)?);
        self.date_checks(&base, stack, &mut tally).await?;
        self.leaf_checks(stack, &mut tally).await?;
        let transport = self.transport(&base, stack)?;
        self.production(&transport, &mut tally).await;
        drop(transport);
        tally.summary();
        Ok(())
    }

    /// The clock-unset, `notBefore`, `notAfter` and in-window checks on the base URL, each on the probe and the cases without a handshake on the production poll too; ends with the clock at `DDI_WALL_CLOCK_SECS`.
    async fn date_checks(
        &self,
        base: &str,
        stack: Stack<'static>,
        tally: &mut Tally,
    ) -> Result<(), String> {
        let transport = self.transport(base, stack)?;
        let poll = transport.poll().await;
        tally.record(
            "clock-unset-poll",
            match poll {
                Err(DdiTransportError::ClockNotSet) => Verdict::Pass,
                Ok(response) => Verdict::Fail(format!("answered HTTP {}", response.status)),
                Err(e) => Verdict::Fail(format!("failed with {e}, expected ClockNotSet")),
            },
        );
        let report = self.probe(stack, self.origin.port).await;
        tally.record(
            "clock-unset-x509",
            judge_probe(
                &report,
                Expect::Aborted {
                    code: X509_FATAL_ERROR,
                },
                false,
            ),
        );

        set_wall_clock(BEFORE_NOT_BEFORE_SECS);
        let report = self.probe(stack, self.origin.port).await;
        tally.record(
            "not-before-probe",
            judge_probe(
                &report,
                Expect::refused(VerifyResult::NOT_YET_VALID, VerifyResult::EXPIRED),
                true,
            ),
        );
        tally.record(
            "not-before-poll",
            judge_poll(&transport.poll().await, false),
        );

        set_wall_clock(self.wall_clock_secs + AFTER_NOT_AFTER_OFFSET_SECS);
        let report = self.probe(stack, self.origin.port).await;
        tally.record(
            "not-after-probe",
            judge_probe(
                &report,
                Expect::refused(VerifyResult::EXPIRED, VerifyResult::NOT_YET_VALID),
                true,
            ),
        );
        tally.record("not-after-poll", judge_poll(&transport.poll().await, false));

        set_wall_clock(self.wall_clock_secs);
        let report = self.probe(stack, self.origin.port).await;
        tally.record(
            "in-window-probe",
            judge_probe(&report, Expect::Accepted, true),
        );
        Ok(())
    }

    /// The probe and the production poll against each extra lab proxy of `DDI_TLS_PROBE_LEAVES`, with the clock in the window.
    async fn leaf_checks(&self, stack: Stack<'static>, tally: &mut Tally) -> Result<(), String> {
        for extra in &self.leaves {
            let expect = extra.leaf.expect(self.origin.host_is_ip());
            let check = format!("leaf {}:{}", extra.port, extra.name);
            let report = self.probe(stack, extra.port).await;
            tally.record(
                &format!("{check} probe"),
                judge_probe(&report, expect, true),
            );
            let leaf_transport = self.transport(&self.origin.url("https", extra.port), stack)?;
            let poll = leaf_transport.poll().await;
            drop(leaf_transport);
            tally.record(
                &format!("{check} poll"),
                judge_poll(&poll, expect == Expect::Accepted),
            );
        }
        Ok(())
    }

    /// The `http://` twin of the base URL must be refused: this image has no plain-HTTP opt-in.
    fn http_refused(&self, stack: Stack<'static>) -> Result<Verdict, String> {
        let url = self.origin.url("http", self.origin.port);
        let config = DdiTransportConfig::new(&url, self.controller_id, self.token()?)
            .with_trust_anchor(self.anchor);
        Ok(match DdiTransport::new(config, stack) {
            Err(DdiTransportError::InsecureHttp) => Verdict::Pass,
            Ok(_) => Verdict::Fail(String::from("the http:// base URL was accepted")),
            Err(e) => Verdict::Fail(format!("refused with {e}, expected InsecureHttp")),
        })
    }

    /// The JSON exchange and the request body over one outgoing TLS record, on the base URL.
    async fn production(&self, transport: &DdiTransport, tally: &mut Tally) {
        let poll = match transport.poll().await {
            Ok(response) if response.status == 200 => match PollResponse::parse(&response.body) {
                Ok(poll) => {
                    tally.record("poll", Verdict::Pass);
                    poll
                }
                Err(e) => {
                    tally.record("poll", Verdict::Fail(format!("body refused: {e}")));
                    return;
                }
            },
            other => {
                tally.record("poll", judge_poll(&other, true));
                return;
            }
        };
        let Some(link) = poll.deployment_base else {
            let reason = "no open action; assign a set with just ddi-assign before the boot";
            tally.record("deployment", Verdict::Skip(reason));
            tally.record("feedback-over-2k", Verdict::Skip(reason));
            return;
        };
        let action = match transport.deployment(&link).await {
            Ok(response) if response.status == 200 => match DeploymentBase::parse(&response.body) {
                Ok(deployment) => {
                    tally.record("deployment", Verdict::Pass);
                    deployment.id
                }
                Err(e) => {
                    tally.record("deployment", Verdict::Fail(format!("body refused: {e}")));
                    return;
                }
            },
            other => {
                tally.record("deployment", judge_poll(&other, true));
                return;
            }
        };

        let details: Vec<String> = (0..MAX_DETAILS)
            .map(|i| {
                let mut detail = format!("tls acceptance detail {i:02} ");
                while detail.len() < MAX_DETAIL_BYTES - 16 {
                    detail.push('.');
                }
                detail
            })
            .collect();
        let details: Vec<&str> = details.iter().map(String::as_str).collect();
        let feedback = Feedback {
            execution: Execution::Proceeding,
            finished: Finished::None,
            code: None,
            details: &details,
            timestamp: None,
        };
        let body_len = match feedback.encode() {
            Ok(body) => body.len(),
            Err(e) => {
                tally.record(
                    "feedback-over-2k",
                    Verdict::Fail(format!("not encoded: {e}")),
                );
                return;
            }
        };
        if body_len <= OUTGOING_RECORD_BYTES {
            tally.record(
                "feedback-over-2k",
                Verdict::Fail(format!(
                    "the body is {body_len} B, not over {OUTGOING_RECORD_BYTES} B"
                )),
            );
            return;
        }
        log::info!("[accept] feedback-over-2k: sending {body_len} B on action {action:?}");
        let sent = transport.deployment_feedback(action, &feedback).await;
        tally.record("feedback-over-2k", judge_poll(&sent, true));
    }

    async fn probe(&self, stack: Stack<'static>, port: u16) -> TlsAcceptanceReport {
        tls_acceptance_probe(stack, &self.origin.host, port, self.anchor, PROBE_TIMEOUT).await
    }

    /// A transport for `url` with the image's token and anchor.
    fn transport(&self, url: &str, stack: Stack<'static>) -> Result<DdiTransport, String> {
        let config = DdiTransportConfig::new(url, self.controller_id, self.token()?)
            .with_trust_anchor(self.anchor);
        DdiTransport::new(config, stack).map_err(|e| format!("DDI transport refused: {e}"))
    }

    fn token(&self) -> Result<DdiToken, String> {
        DdiToken::parse(crate::ddi_app::ddi_token())
            .map_err(|e| format!("DDI_TOKEN refused: {e} (32 to 64 lowercase hex characters)"))
    }
}
