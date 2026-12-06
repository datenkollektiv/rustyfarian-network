//! One application for both tiers (ADR 022, ADR 029): the cross-tier check of the NVS stores.
//!
//! The `*_nvs_store` and `*_nvs_store_enc` examples of both crates include this file with
//! `#[path = "../../../examples-shared/nvs_store_app.rs"] mod nvs_store_app;`.
//! It is bench-only: both crates exclude these examples from the published package.
//!
//! A check is three jobs on one board, the tier alternating (ESP-IDF, esp-hal, ESP-IDF); each job is one boot of this app:
//!
//! 1. no bookkeeping found: the app saves the prior values of the keys it touches (the refused version `rej_ver` of the namespace `ota`, the portal-fallback counters of the namespace `rf_prov`) into its own namespace `nvs_store`, then writes random test values through the tier's real stores (step 1);
//! 2. step 1 found: it reads the test values through its own tier's stores, compares, and writes new random ones (step 2);
//! 3. step 2 found: it reads and compares, restores the prior values exactly, checks them, and removes the bookkeeping (step 3).
//!
//! It also hashes the provisioning record (its non-secret fields) at step 1 and checks the hash at steps 2 and 3, so an existing record reads the same on both tiers.
//! A provisioned board keeps its record: only the counters are written, and restored.
//! A check cut short leaves the test values and the bookkeeping on the board; the next job of the check resumes from the step it finds.
//!
//! Values are logged only as short hashes; no secret is ever hashed.
//! Every line of interest starts with `NVSSTORE`.
//! The file compiles under the esp-hal example's `#![no_std]`: `core` and `log` only.
//!
//! Besides the three steps, an image built with `NVS_STORE_EXPECT` runs one read-only job instead ([`Expect`]): the clean check after step 3, or one of the refusal jobs, which open the partition through the tier's real `NvsPartition::open` and expect one exact refusal.

use core::fmt::Write as _;

use juggler::nvs::{NvsClass, NvsOpenRefusal, Unreadable, Unsupported};
use juggler::ota::persist::{OtaKv, OtaStore};
use juggler::ota::Version;
use juggler::provisioning::{FailureCounts, ProvisioningConfig};

/// The bench detects the board by resetting it; a boot it cuts short must not have written anything yet.
pub const SETTLE_SECS: u32 = 20;
/// The namespace of the bookkeeping, apart from `ota` and `rf_prov`.
pub const BOOK_NAMESPACE: &str = "nvs_store";

/// The provisioning store of a tier; both tiers' `ProvisioningStore` have these methods (ADR 022).
pub trait ProvStore {
    /// `ProvisioningStore::load`.
    fn load(&self) -> anyhow::Result<Option<ProvisioningConfig>>;
    /// `ProvisioningStore::load_failure_counts`.
    fn load_failure_counts(&self) -> anyhow::Result<FailureCounts>;
    /// `ProvisioningStore::save_failure_counts`.
    fn save_failure_counts(&mut self, counts: FailureCounts) -> anyhow::Result<()>;
}

/// What a job did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Step 1: the prior values are saved and the first test values written.
    Wrote,
    /// Step 2: the other tier's test values read back; new ones written.
    Checked,
    /// Step 3: the test values read back and the prior values restored.
    Restored,
    /// The clean check: no bookkeeping is left, the board's values are logged for comparison with step 1's `prior` line.
    Clean,
}

impl Verdict {
    /// The word the bench check waits for.
    pub fn word(self) -> &'static str {
        match self {
            Self::Wrote => "WROTE",
            Self::Checked => "PASS",
            Self::Restored => "PASS RESTORED",
            Self::Clean => "PASS CLEAN",
        }
    }
}

/// What an image expects of its job: `NVS_STORE_EXPECT` at build time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    /// Empty: the steps of the check.
    Open,
    /// `clean`: read-only, after step 3; no bookkeeping may be left.
    Clean,
    /// `refused`: the open must be refused by the probe with [`Unreadable::Mismatch`]: a second bench key, or a plaintext open of encrypted data.
    Refused,
    /// `refused-plaintext` (ESP-IDF only): the read-only probe alone must refuse the plaintext reading of `nvs_enc`; nothing is mounted.
    RefusedPlaintext,
    /// `refused-plaintext-data`: a keyed open of plaintext data must be refused by the probe with [`NvsClass::Plaintext`].
    RefusedPlaintextData,
    /// `refused-unsupported`: an `HmacKey` open on the classic ESP32 must be refused with [`Unsupported::NoHmacPeripheral`].
    RefusedUnsupported,
}

impl Expect {
    /// Reads `NVS_STORE_EXPECT` of the build.
    ///
    /// # Errors
    ///
    /// An unknown value.
    pub fn of_build() -> Result<Self, &'static str> {
        match option_env!("NVS_STORE_EXPECT").unwrap_or_default() {
            "" => Ok(Self::Open),
            "clean" => Ok(Self::Clean),
            "refused" => Ok(Self::Refused),
            "refused-plaintext" => Ok(Self::RefusedPlaintext),
            "refused-plaintext-data" => Ok(Self::RefusedPlaintextData),
            "refused-unsupported" => Ok(Self::RefusedUnsupported),
            _ => Err("NVS_STORE_EXPECT is none of: empty, clean, refused, refused-plaintext, refused-plaintext-data, refused-unsupported"),
        }
    }

    /// Whether `why` is exactly the refusal this job expects; a refusal for another reason fails the job.
    pub fn matches(self, why: &NvsOpenRefusal) -> bool {
        match self {
            Self::Refused => matches!(
                why,
                NvsOpenRefusal::Probe(NvsClass::Unreadable(Unreadable::Mismatch))
            ),
            Self::RefusedPlaintextData => matches!(why, NvsOpenRefusal::Probe(NvsClass::Plaintext)),
            Self::RefusedUnsupported => matches!(
                why,
                NvsOpenRefusal::Unsupported(Unsupported::NoHmacPeripheral)
            ),
            Self::Open | Self::Clean | Self::RefusedPlaintext => false,
        }
    }
}

/// FNV-1a over everything written into it; a short, non-reversible tag for the log.
struct Fnv(u32);

impl Fnv {
    fn new() -> Self {
        Self(0x811C_9DC5)
    }
}

impl core::fmt::Write for Fnv {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            self.0 = (self.0 ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        Ok(())
    }
}

fn tag(value: impl core::fmt::Display) -> u32 {
    let mut h = Fnv::new();
    let _ = write!(h, "{value}");
    h.0
}

/// The hash of the provisioning record's non-secret fields; 0 when the board is not provisioned.
fn record_hash(record: Option<&ProvisioningConfig>) -> u32 {
    let Some(cfg) = record else {
        return 0;
    };
    let mut h = Fnv::new();
    let _ = write!(
        h,
        "{}|{}|{:?}",
        cfg.wifi_ssid(),
        cfg.device_name(),
        cfg.profile()
    );
    if let Some(mqtt) = cfg.mqtt() {
        let _ = write!(h, "|{}|{}", mqtt.host(), mqtt.port());
    }
    // 0 means "not provisioned".
    h.0.max(1)
}

mod key {
    pub const STEP: &str = "step";
    pub const WRITER: &str = "writer";
    pub const REJ_HAD: &str = "rej_had";
    pub const REJ_PRIOR: &str = "rej_prior";
    pub const FC_CRED: &str = "fc_cred";
    pub const FC_NET: &str = "fc_net";
    pub const WANT_REJ: &str = "want_rej";
    pub const WANT_CRED: &str = "want_cred";
    pub const WANT_NET: &str = "want_net";
    pub const PROV_HASH: &str = "prov_hash";
    pub const ALL: [&str; 10] = [
        STEP, WRITER, REJ_HAD, REJ_PRIOR, FC_CRED, FC_NET, WANT_REJ, WANT_CRED, WANT_NET, PROV_HASH,
    ];
}

/// Logs `what` and returns the failure.
fn fail<E: core::fmt::Display>(what: &'static str) -> impl FnOnce(E) -> &'static str {
    move |e| {
        log::error!("NVSSTORE {what}: {e}");
        what
    }
}

/// Random test values: a refused version no real image carries (major 0) and small counters.
fn test_values(random: fn() -> u32) -> (Version, FailureCounts) {
    let r = random();
    let version = Version::new(0, (r >> 16) as u16 % 10_000, r as u16 % 10_000);
    let s = random();
    let counts = FailureCounts {
        credentials: 1 + (s % 7) as u8,
        network_absent: 1 + ((s >> 8) % 7) as u8,
    };
    (version, counts)
}

/// Writes the test values through the stores and records them in the bookkeeping.
fn write_test_values<K: OtaKv, B: OtaKv, P: ProvStore>(
    tier: &'static str,
    random: fn() -> u32,
    ota: &mut OtaStore<K>,
    book: &mut B,
    prov: &mut P,
    step: u8,
) -> Result<(), &'static str> {
    let (version, counts) = test_values(random);
    let mut text = heapless::String::<32>::new();
    let _ = write!(text, "{version}");
    book.set_str(key::WANT_REJ, &text)
        .map_err(fail("bookkeeping want_rej"))?;
    book.set_u8(key::WANT_CRED, counts.credentials)
        .map_err(fail("bookkeeping want_cred"))?;
    book.set_u8(key::WANT_NET, counts.network_absent)
        .map_err(fail("bookkeeping want_net"))?;
    ota.refuse_version(version)
        .map_err(fail("OTA store refuse_version"))?;
    prov.save_failure_counts(counts)
        .map_err(fail("provisioning store save_failure_counts"))?;
    book.set_str(key::WRITER, tier)
        .map_err(fail("bookkeeping writer"))?;
    book.set_u8(key::STEP, step)
        .map_err(fail("bookkeeping step"))?;
    log::info!(
        "NVSSTORE {tier} wrote step {step}: rej_ver #{:08x}, counters #{:08x}",
        tag(version),
        tag(format_args!(
            "{}/{}",
            counts.credentials, counts.network_absent
        )),
    );
    Ok(())
}

/// Reads the test values through the stores and compares them with the bookkeeping.
fn check_test_values<K: OtaKv, B: OtaKv, P: ProvStore>(
    tier: &'static str,
    ota: &OtaStore<K>,
    book: &B,
    prov: &P,
) -> Result<(), &'static str> {
    let want_rej = book
        .get_str(key::WANT_REJ)
        .map_err(fail("bookkeeping want_rej"))?
        .ok_or("bookkeeping without want_rej")?;
    let want_cred = book
        .get_u8(key::WANT_CRED)
        .map_err(fail("bookkeeping want_cred"))?;
    let want_net = book
        .get_u8(key::WANT_NET)
        .map_err(fail("bookkeeping want_net"))?;
    let writer = book
        .get_str(key::WRITER)
        .map_err(fail("bookkeeping writer"))?
        .unwrap_or_default();
    let refused = ota.refused().map_err(fail("OTA store refused"))?;
    let counts = prov
        .load_failure_counts()
        .map_err(fail("provisioning store load_failure_counts"))?;
    let mut seen_rej = heapless::String::<32>::new();
    if let Some(v) = refused {
        let _ = write!(seen_rej, "{v}");
    }
    log::info!(
        "NVSSTORE {tier} reads what {} wrote: rej_ver #{:08x} (want #{:08x}), counters #{:08x} (want #{:08x})",
        writer.as_str(),
        tag(&seen_rej),
        tag(&want_rej),
        tag(format_args!("{}/{}", counts.credentials, counts.network_absent)),
        tag(format_args!(
            "{}/{}",
            want_cred.unwrap_or(0),
            want_net.unwrap_or(0)
        )),
    );
    if seen_rej.as_str() != want_rej.as_str() {
        log::error!("NVSSTORE {tier}: rej_ver differs");
        return Err("rej_ver differs");
    }
    if Some(counts.credentials) != want_cred || Some(counts.network_absent) != want_net {
        log::error!("NVSSTORE {tier}: the portal-fallback counters differ");
        return Err("counters differ");
    }
    Ok(())
}

/// The provisioning record must read the same as at step 1.
fn check_record<B: OtaKv, P: ProvStore>(
    tier: &'static str,
    book: &B,
    prov: &P,
) -> Result<(), &'static str> {
    let record = prov.load().map_err(fail("provisioning store load"))?;
    let seen = record_hash(record.as_ref());
    let want = book
        .get_u32(key::PROV_HASH)
        .map_err(fail("bookkeeping prov_hash"))?
        .unwrap_or(0);
    log::info!("NVSSTORE {tier} provisioning record #{seen:08x} (want #{want:08x})");
    if seen != want {
        log::error!("NVSSTORE {tier}: the provisioning record differs");
        return Err("record differs");
    }
    Ok(())
}

/// One job of the check (module docs); call it after the settle wait, with the tier's open stores.
///
/// `book` is an `OtaKv` over [`BOOK_NAMESPACE`] of the same partition.
///
/// # Errors
///
/// A short reason; the details are logged.
pub fn run<K: OtaKv, B: OtaKv, P: ProvStore>(
    tier: &'static str,
    random: fn() -> u32,
    ota: &mut OtaStore<K>,
    book: &mut B,
    prov: &mut P,
) -> Result<Verdict, &'static str> {
    let step = book
        .get_u8(key::STEP)
        .map_err(fail("bookkeeping step"))?
        .unwrap_or(0);
    log::info!("NVSSTORE {tier} found step {step}");
    match step {
        0 => {
            let prior = ota.refused().map_err(fail("OTA store refused"))?;
            let counts = prov
                .load_failure_counts()
                .map_err(fail("provisioning store load_failure_counts"))?;
            let record = prov.load().map_err(fail("provisioning store load"))?;
            let hash = record_hash(record.as_ref());
            log::info!(
                "NVSSTORE {tier} prior: rej_ver {} #{:08x}, counters #{:08x}, provisioning record #{hash:08x}",
                if prior.is_some() { "set" } else { "absent" },
                prior.map(tag).unwrap_or(0),
                tag(format_args!("{}/{}", counts.credentials, counts.network_absent)),
            );
            book.set_u8(key::REJ_HAD, u8::from(prior.is_some()))
                .map_err(fail("bookkeeping rej_had"))?;
            if let Some(v) = prior {
                let mut text = heapless::String::<32>::new();
                let _ = write!(text, "{v}");
                book.set_str(key::REJ_PRIOR, &text)
                    .map_err(fail("bookkeeping rej_prior"))?;
            }
            book.set_u8(key::FC_CRED, counts.credentials)
                .map_err(fail("bookkeeping fc_cred"))?;
            book.set_u8(key::FC_NET, counts.network_absent)
                .map_err(fail("bookkeeping fc_net"))?;
            book.set_u32(key::PROV_HASH, hash)
                .map_err(fail("bookkeeping prov_hash"))?;
            write_test_values(tier, random, ota, book, prov, 1)?;
            Ok(Verdict::Wrote)
        }
        1 => {
            check_test_values(tier, ota, book, prov)?;
            check_record(tier, book, prov)?;
            write_test_values(tier, random, ota, book, prov, 2)?;
            Ok(Verdict::Checked)
        }
        _ => {
            check_test_values(tier, ota, book, prov)?;
            check_record(tier, book, prov)?;
            restore(tier, ota, book, prov)?;
            Ok(Verdict::Restored)
        }
    }
}

/// The clean check after step 3, read-only: no bookkeeping may be left, and the board's values are logged in the format of step 1's `prior` line, for comparison.
///
/// # Errors
///
/// A short reason; the details are logged.
pub fn check_clean<K: OtaKv, B: OtaKv, P: ProvStore>(
    tier: &'static str,
    ota: &OtaStore<K>,
    book: &B,
    prov: &P,
) -> Result<Verdict, &'static str> {
    let step = book.get_u8(key::STEP).map_err(fail("bookkeeping step"))?;
    let want_rej = book
        .get_str(key::WANT_REJ)
        .map_err(fail("bookkeeping want_rej"))?;
    let prior = ota.refused().map_err(fail("OTA store refused"))?;
    let counts = prov
        .load_failure_counts()
        .map_err(fail("provisioning store load_failure_counts"))?;
    let record = prov.load().map_err(fail("provisioning store load"))?;
    log::info!(
        "NVSSTORE {tier} clean: rej_ver {} #{:08x}, counters #{:08x}, provisioning record #{:08x}",
        if prior.is_some() { "set" } else { "absent" },
        prior.map(tag).unwrap_or(0),
        tag(format_args!(
            "{}/{}",
            counts.credentials, counts.network_absent
        )),
        record_hash(record.as_ref()),
    );
    if step.is_some() || want_rej.is_some() {
        log::error!("NVSSTORE {tier}: bookkeeping left (step {step:?}); step 3 did not finish");
        return Err("bookkeeping left");
    }
    Ok(Verdict::Clean)
}

/// Puts the prior values back exactly, checks them, and removes the bookkeeping.
fn restore<K: OtaKv, B: OtaKv, P: ProvStore>(
    tier: &'static str,
    ota: &mut OtaStore<K>,
    book: &mut B,
    prov: &mut P,
) -> Result<(), &'static str> {
    let had = book
        .get_u8(key::REJ_HAD)
        .map_err(fail("bookkeeping rej_had"))?
        == Some(1);
    let prior = if had {
        let text = book
            .get_str(key::REJ_PRIOR)
            .map_err(fail("bookkeeping rej_prior"))?
            .ok_or("bookkeeping without rej_prior")?;
        Some(Version::parse(&text).map_err(|_| "bookkeeping rej_prior unreadable")?)
    } else {
        None
    };
    let counts = FailureCounts {
        credentials: book
            .get_u8(key::FC_CRED)
            .map_err(fail("bookkeeping fc_cred"))?
            .unwrap_or(0),
        network_absent: book
            .get_u8(key::FC_NET)
            .map_err(fail("bookkeeping fc_net"))?
            .unwrap_or(0),
    };
    ota.restore_refusal(prior)
        .map_err(fail("OTA store restore_refusal"))?;
    prov.save_failure_counts(counts)
        .map_err(fail("provisioning store save_failure_counts"))?;
    if ota.refused().map_err(fail("OTA store refused"))? != prior {
        log::error!("NVSSTORE {tier}: rej_ver not restored");
        return Err("rej_ver not restored");
    }
    if prov
        .load_failure_counts()
        .map_err(fail("provisioning store load_failure_counts"))?
        != counts
    {
        log::error!("NVSSTORE {tier}: the counters were not restored");
        return Err("counters not restored");
    }
    for k in key::ALL {
        book.remove(k).map_err(fail("bookkeeping remove"))?;
    }
    log::info!(
        "NVSSTORE {tier} restored: rej_ver {} #{:08x}, counters #{:08x}; bookkeeping removed",
        if prior.is_some() { "set" } else { "absent" },
        prior.map(tag).unwrap_or(0),
        tag(format_args!(
            "{}/{}",
            counts.credentials, counts.network_absent
        )),
    );
    Ok(())
}
