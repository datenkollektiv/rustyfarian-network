//! The NVS partition of this tier (ADR 029): one [`NvsPartition`] handle per boot, opened as `NvsPartition::open(hardware, protection)` like on the esp-hal tier (ADR 022; only the hardware argument differs).
//!
//! Both tiers keep the OTA records (namespace `ota`) and the provisioning record (namespace `rf_prov`) in the standard `nvs` partition, in ESP-IDF's NVS format.
//! This tier mounts it with ESP-IDF's own NVS; the esp-hal tier mounts it with `esp-nvs`.
//!
//! [`NvsPartition::open`] is a guard in front of ESP-IDF's NVS init.
//! It runs, in order, stops at the first refusal, and writes nothing before step 6:
//!
//! 1. the configuration check ([`juggler::nvs::guard_decision`]): [`NvsProtection::Plaintext`] needs an image without `CONFIG_NVS_ENCRYPTION`; [`NvsProtection::HmacKey`] needs the `nvs-encryption` feature, an ESP32-C3, C6 or S3, and an image built with `CONFIG_NVS_ENCRYPTION`, the HMAC key protection and this key block (`CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID`);
//! 2. the partition lookup (the partition labelled `nvs` with subtype `nvs`, as `nvs_flash_init` finds it) and the check that nothing mounted it before the guard ([`NvsOpenError::MountedOutsideGuard`]);
//! 3. for `HmacKey`: the eFuse key slot must have the purpose HMAC_UP and be read-protected, and the keys are derived from it with `esp_hmac_calculate`;
//! 4. the read-only probe over `esp_partition_read_raw` ([`juggler::nvs::pre_mount`]): a reading that does not match the data (wrong key, wrong mode, foreign data) is refused with [`NvsOpenRefusal::Probe`];
//! 5. on acceptance, the sweep of the old esp-hal record log (`FlashKv`, removed in 0.10.0): its sectors are recognised positively and erased, nothing else is (see [`Sweep`]);
//! 6. the mount: `EspDefaultNvsPartition::take_with(false)`, which never erases; for `HmacKey` a key scheme is registered first whose key generation always fails, so `nvs_flash_init` can never burn a key.
//!
//! Before step 1, on an image built with `CONFIG_NVS_ENCRYPTION`, the open removes the key scheme ESP-IDF registered at startup, whose key generation burns an eFuse key.
//! So a refused open has already disarmed it: a firmware that falls back to `EspDefaultNvsPartition::take()` or `nvs_flash_init` afterwards gets an error, never a burnt key.
//!
//! Call it once, first, before anything else touches NVS: before the Wi-Fi, SoftAP and ESP-NOW managers (pass them [`NvsPartition::esp_partition`]) and before any `EspDefaultNvsPartition::take()`, which bypasses the guard and erases the partition when it is full.
//!
//! The stores take the handle: `ota::open_records(&nvs)` (with `ota-ddi`), `ota::open_store(&nvs)` and `ota::open_store_in(&nvs, ..)` (with `ota`), and `provisioning::ProvisioningStore::open(&nvs)` (with `provisioning`).
//!
//! # The old record log
//!
//! A board that ran an esp-hal image before 0.10.0 holds the old record log in `nvs`; the first open on either tier erases those sectors once the probe accepted ([`Sweep`]).
//! A partition that stays deferred is cleared by erasing the `nvs` row once (`espflash erase-parts` with the image's partition table and the label `nvs`, or `just erase-flash`).
//!
//! # Encryption
//!
//! `nvs-encryption` adds [`NvsProtection::HmacKey`]: ESP-IDF's own NVS encryption with the HMAC key scheme, behind this guard.
//! The image must be built with the overlay `sdkconfig.nvs-enc-hmac.defaults` and the key block (`just check-idf-nvs-enc-overlay` shows the symbols); no such image is flashed in this repository.
//! The `HmacKey` path of this tier is **unverified on hardware** (no board here carries an HMAC_UP key; the proof is a roadmap item).
//! Nothing here generates or burns a key: a slot whose purpose is not HMAC_UP, or that software can read, is refused.
//!
//! # Tier gaps (ADR 022)
//!
//! - The classic ESP32 has no HMAC peripheral: `HmacKey` is refused there with [`Unsupported::NoHmacPeripheral`] on both tiers.
//! - [`NvsPartition::esp_partition`] exists on this tier only: the Wi-Fi, SoftAP and ESP-NOW managers take ESP-IDF's partition handle.
//! - `ota::open_store` and `ota::open_store_in` exist on this tier only; the esp-hal tier builds the store from `NvsOtaKv`.

use std::ffi::CStr;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use embedded_storage::nor_flash::{
    ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};
use esp_idf_svc::handle::RawHandle;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDataType, NvsDefault};
use esp_idf_svc::sys::{self, esp, EspError};
use juggler::nvs::{
    guard_decision, pre_mount, IdfNvsConfig, ImageFacts, PreMountError, ProbeDecision, ProbeMode,
};

pub use juggler::nvs::{
    HmacKeyId, KeySlotRefusal, NvsClass, NvsOpenRefusal, NvsProtection, ProbeReport, Sweep,
    Unreadable, Unsupported,
};

/// The cipher of a keyed probe; uninhabited without `nvs-encryption`.
#[cfg(feature = "nvs-encryption")]
type Cipher = juggler::nvs::NvsCipher;
#[cfg(not(feature = "nvs-encryption"))]
type Cipher = core::convert::Infallible;

/// Experimental: API may change before 1.0.
///
/// What [`NvsPartition::open`] needs of this tier's hardware: nothing, ESP-IDF owns the flash driver and the HMAC peripheral.
///
/// The esp-hal tier's `NvsHardware::new(flash)` takes the shared flash; this argument is the only tier difference of the open (ADR 022).
#[derive(Debug, Default)]
pub struct NvsHardware {
    _private: (),
}

impl NvsHardware {
    /// Experimental: API may change before 1.0.
    ///
    /// The hardware of an open on this tier.
    pub fn new() -> Self {
        Self { _private: () }
    }
}

/// Experimental: API may change before 1.0.
///
/// Why [`NvsPartition::open`] failed.
///
/// [`NvsOpenError::Refused`] carries the shared refusal (the same value as on the esp-hal tier); nothing was written then.
#[non_exhaustive]
#[derive(Debug)]
pub enum NvsOpenError {
    /// The protection, the key slot or the probe refused; nothing was written.
    Refused(NvsOpenRefusal),
    /// The partition was opened before in this boot.
    AlreadyOpen,
    /// ESP-IDF's NVS already holds this partition: something initialised it before the guard (a direct `EspDefaultNvsPartition::take()` or `nvs_flash_init`); nothing was read or written.
    MountedOutsideGuard {
        /// The label of the partition.
        label: &'static str,
    },
    /// The partition table has no partition with this label and subtype `nvs`.
    NoNvsPartition {
        /// The label looked for: `nvs`, or `nvs_enc` for the bench key.
        label: &'static str,
    },
    /// The partition-table row with this label has an offset or size that is not a positive multiple of 4096; nothing was read.
    Geometry {
        /// The label of the row: `nvs`, or `nvs_enc` for the bench key.
        label: &'static str,
    },
    /// A flash read, write or erase failed during the probe or the old-log sweep (sectors erased before it stay erased).
    Flash(EspError),
    /// ESP-IDF found no free page or a newer NVS version (`ESP_ERR_NVS_NO_FREE_PAGES`, `ESP_ERR_NVS_NEW_VERSION_FOUND`).
    ///
    /// `EspDefaultNvsPartition::take()` would erase the whole partition here; this tier never erases it, nothing was written.
    /// Erase the `nvs` row by hand once if its content may go.
    NeedsErase(EspError),
    /// ESP-IDF's NVS did not mount the accepted partition.
    Mount(EspError),
}

impl core::fmt::Display for NvsOpenError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "{why}"),
            Self::AlreadyOpen => f.write_str("the NVS partition was already opened in this boot"),
            Self::MountedOutsideGuard { label } => write!(
                f,
                "the NVS partition {label:?} was initialised before NvsPartition::open"
            ),
            Self::NoNvsPartition { label } => {
                write!(f, "the partition table has no NVS partition {label:?}")
            }
            Self::Geometry { label } => {
                write!(
                    f,
                    "the NVS partition {label:?} has an unusable offset or size"
                )
            }
            Self::Flash(e) => write!(
                f,
                "a flash operation failed while the NVS partition was probed: {e}"
            ),
            Self::NeedsErase(e) => write!(
                f,
                "the NVS partition needs an erase to mount ({e}); it was left as it is"
            ),
            Self::Mount(e) => write!(f, "the NVS partition could not be mounted: {e}"),
        }
    }
}

impl std::error::Error for NvsOpenError {}

impl From<NvsOpenRefusal> for NvsOpenError {
    fn from(why: NvsOpenRefusal) -> Self {
        Self::Refused(why)
    }
}

/// ESP-IDF's handle on the mounted partition.
#[derive(Clone)]
enum Mounted {
    Default(EspDefaultNvsPartition),
    #[cfg(feature = "nvs-encryption-bench-key")]
    Bench(esp_idf_svc::nvs::EspCustomNvsPartition),
}

/// Experimental: API may change before 1.0.
///
/// The NVS partition of this boot, opened once with [`NvsPartition::open`] and passed by reference to every store (`open_records`, `ProvisioningStore::open`).
///
/// A clone is another handle to the same mounted partition.
#[derive(Clone)]
pub struct NvsPartition {
    mounted: Mounted,
    protection: NvsProtection,
    report: ProbeReport,
}

impl core::fmt::Debug for NvsPartition {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NvsPartition")
            .field("protection", &self.protection)
            .field("class", &self.report.class)
            .finish_non_exhaustive()
    }
}

/// Set once an open succeeded; held for the whole open, so two opens never race.
static OPENED: Mutex<bool> = Mutex::new(false);

impl NvsPartition {
    /// Experimental: API may change before 1.0.
    ///
    /// Opens the NVS partition with `protection`: checks, probes, sweeps the old record log, mounts (see the [module docs](self)).
    /// Call it once, early in `main`, before anything else touches NVS.
    ///
    /// # Errors
    ///
    /// [`NvsOpenError::Refused`] when the protection is not supported, the key slot is unusable or the probe refuses (nothing was written);
    /// [`NvsOpenError::AlreadyOpen`] on a second call; [`NvsOpenError::MountedOutsideGuard`] when NVS was initialised before;
    /// [`NvsOpenError::NeedsErase`] when ESP-IDF would have to erase the partition; [`NvsOpenError::Geometry`] for an unusable partition-table row; the other variants when the partition cannot be found, read or mounted.
    pub fn open(
        hardware: NvsHardware,
        protection: NvsProtection,
    ) -> Result<NvsPartition, NvsOpenError> {
        let _ = hardware;
        let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
        if *opened {
            return Err(NvsOpenError::AlreadyOpen);
        }
        let started = Instant::now();
        if cfg!(esp_idf_nvs_encryption) {
            disarm_stock_key_scheme();
        }
        guard_decision(protection, &image_facts()).map_err(NvsOpenRefusal::Unsupported)?;
        let label = protection.partition_label();
        let c_label = c_label(protection);
        let mut raw = RawPartition::find(label, c_label)?;
        if mounted_by_esp_idf(c_label) {
            log::error!("[nvs] {label}: initialised before NvsPartition::open, not probing");
            return Err(NvsOpenError::MountedOutsideGuard { label });
        }
        let (offset, size) = (raw.address(), raw.size());
        // The keys live only for the probe.
        let pre = {
            let cipher = cipher_for(protection)?;
            let mode = match &cipher {
                None => ProbeMode::Plaintext,
                #[cfg(feature = "nvs-encryption")]
                Some(cipher) => ProbeMode::Keyed(cipher),
                #[cfg(not(feature = "nvs-encryption"))]
                Some(never) => match *never {},
            };
            match pre_mount(&mut raw, 0, size, mode) {
                Ok(pre) => pre,
                Err(PreMountError::Refused(report)) => {
                    log::error!("[nvs] {label}: open refused: {report}");
                    return Err(NvsOpenRefusal::Probe(report.class).into());
                }
                Err(PreMountError::Flash(RawError(e))) => {
                    log::error!("[nvs] {label}: flash error while probing: {e}");
                    return Err(NvsOpenError::Flash(e));
                }
                Err(PreMountError::Geometry) => {
                    log::error!("[nvs] {label}: unusable geometry {offset:#x}+{size:#x}");
                    return Err(NvsOpenError::Geometry { label });
                }
            }
        };
        let probed_ms = started.elapsed().as_millis();
        match pre.sweep {
            Sweep::Erased(n) => log::info!("[nvs] erased {n} sectors of the old esp-hal record log"),
            Sweep::Deferred => log::warn!(
                "[nvs] old esp-hal record log left in place beside an unrecognised sector; swept after the first NVS write (or erase nvs once)"
            ),
            _ => {}
        }
        let heap_before = free_heap();
        let mounted = mount(protection, label, c_label)?;
        *opened = true;
        log::info!(
            "[nvs] {label} at {offset:#x} ({} sectors) open: {}, {} ({}), probe {probed_ms} ms, total {} ms",
            size / 4096,
            protection_name(protection),
            pre.report.class,
            decision_name(pre.decision),
            started.elapsed().as_millis(),
        );
        log::debug!("[nvs] probe: {}", pre.report);
        log::info!(
            "[nvs] heap kept by the mount: {} B, free {} B",
            heap_before.saturating_sub(free_heap()),
            free_heap()
        );
        Ok(NvsPartition {
            mounted,
            protection,
            report: pre.report,
        })
    }

    /// Experimental: API may change before 1.0.
    ///
    /// The protection the partition was opened with.
    pub fn protection(&self) -> NvsProtection {
        self.protection
    }

    /// Experimental: API may change before 1.0.
    ///
    /// The report of the probe that ran before the mount (counters only, no value).
    pub fn probe_report(&self) -> ProbeReport {
        self.report
    }

    /// Experimental: API may change before 1.0.
    ///
    /// ESP-IDF's handle on the default partition, for the Wi-Fi, SoftAP and ESP-NOW managers (`Some(..)` as their `nvs` argument); a tier gap, the esp-hal tier has no such handle.
    ///
    /// `None` when the bench key opened the test partition instead of `nvs`.
    pub fn esp_partition(&self) -> Option<EspDefaultNvsPartition> {
        match &self.mounted {
            Mounted::Default(partition) => Some(partition.clone()),
            #[cfg(feature = "nvs-encryption-bench-key")]
            Mounted::Bench(_) => None,
        }
    }

    /// Opens `namespace` read-write (created when absent).
    #[cfg_attr(
        not(any(feature = "ota", feature = "provisioning")),
        allow(dead_code, reason = "no store in this build")
    )]
    pub(crate) fn namespace(&self, namespace: &str) -> Result<NvsNamespace, EspError> {
        Ok(match &self.mounted {
            Mounted::Default(partition) => {
                NvsNamespace::Default(EspNvs::new(partition.clone(), namespace, true)?)
            }
            #[cfg(feature = "nvs-encryption-bench-key")]
            Mounted::Bench(partition) => {
                NvsNamespace::Bench(EspNvs::new(partition.clone(), namespace, true)?)
            }
        })
    }
}

/// A read-write handle on one namespace of the [`NvsPartition`]; the stores' backend.
#[cfg_attr(
    not(any(feature = "ota", feature = "provisioning")),
    allow(dead_code, reason = "no store in this build")
)]
pub(crate) enum NvsNamespace {
    Default(EspNvs<NvsDefault>),
    #[cfg(feature = "nvs-encryption-bench-key")]
    Bench(EspNvs<esp_idf_svc::nvs::NvsCustom>),
}

macro_rules! on_namespace {
    ($ns:expr, $n:ident => $body:expr) => {
        match $ns {
            NvsNamespace::Default($n) => $body,
            #[cfg(feature = "nvs-encryption-bench-key")]
            NvsNamespace::Bench($n) => $body,
        }
    };
}

#[cfg_attr(
    not(all(feature = "ota", feature = "provisioning")),
    allow(
        dead_code,
        reason = "the OTA store uses the u32 values and key types, the provisioning store `set_str`"
    )
)]
impl NvsNamespace {
    pub(crate) fn get_u8(&self, key: &str) -> Result<Option<u8>, EspError> {
        on_namespace!(self, n => n.get_u8(key))
    }

    pub(crate) fn get_u32(&self, key: &str) -> Result<Option<u32>, EspError> {
        on_namespace!(self, n => n.get_u32(key))
    }

    pub(crate) fn get_str<'a>(
        &self,
        key: &str,
        buf: &'a mut [u8],
    ) -> Result<Option<&'a str>, EspError> {
        on_namespace!(self, n => n.get_str(key, buf))
    }

    pub(crate) fn set_u8(&self, key: &str, value: u8) -> Result<(), EspError> {
        on_namespace!(self, n => n.set_u8(key, value))
    }

    pub(crate) fn set_u32(&self, key: &str, value: u32) -> Result<(), EspError> {
        on_namespace!(self, n => n.set_u32(key, value))
    }

    pub(crate) fn remove(&self, key: &str) -> Result<bool, EspError> {
        on_namespace!(self, n => n.remove(key))
    }

    pub(crate) fn find_key(&self, key: &str) -> Result<Option<NvsDataType>, EspError> {
        on_namespace!(self, n => n.find_key(key))
    }

    pub(crate) fn handle(&self) -> sys::nvs_handle_t {
        on_namespace!(self, n => n.handle())
    }
}

/// Removes the key scheme ESP-IDF registers at startup on an image built with `CONFIG_NVS_ENCRYPTION`.
///
/// Its HMAC scheme (`nvs_sec_provider`) burns a random HMAC_UP key into a blank eFuse block whenever `nvs_flash_init` cannot read the keys.
/// With no scheme registered, `nvs_flash_init` fails with `ESP_ERR_INVALID_ARG` and generates nothing, so a firmware that falls back to `EspDefaultNvsPartition::take()` after a refused open burns no key.
/// The `HmacKey` mount registers its own scheme, whose key generation always fails, right before it mounts.
fn disarm_stock_key_scheme() {
    // SAFETY: clears ESP-IDF's static scheme config; it is read only by `nvs_flash_init`, which nothing may call before this open.
    unsafe { sys::nvs_flash_deregister_security_scheme() };
    log::info!(
        "[nvs] ESP-IDF's stock NVS key scheme removed: nvs_flash_init cannot generate a key"
    );
}

/// The ESP-IDF image configuration and the chip, for [`guard_decision`].
fn image_facts() -> ImageFacts {
    ImageFacts {
        encryption_built: cfg!(feature = "nvs-encryption"),
        hmac_peripheral: cfg!(esp_idf_soc_hmac_supported),
        idf: Some(IdfNvsConfig {
            encryption: cfg!(esp_idf_nvs_encryption),
            hmac_scheme: cfg!(esp_idf_nvs_sec_key_protect_using_hmac),
            hmac_key_id: configured_key_id(),
        }),
    }
}

#[cfg(esp_idf_nvs_sec_key_protect_using_hmac)]
fn configured_key_id() -> Option<u8> {
    u8::try_from(sys::CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID)
        .ok()
        .filter(|id| *id <= HmacKeyId::MAX)
}

#[cfg(not(esp_idf_nvs_sec_key_protect_using_hmac))]
fn configured_key_id() -> Option<u8> {
    None
}

fn c_label(protection: NvsProtection) -> &'static CStr {
    match protection {
        #[cfg(feature = "nvs-encryption-bench-key")]
        NvsProtection::BenchKey => c"nvs_enc",
        _ => c"nvs",
    }
}

/// Whether ESP-IDF's NVS already holds the partition `label`: an initialised partition answers a read-only open with a handle or "namespace not found".
fn mounted_by_esp_idf(label: &CStr) -> bool {
    let mut handle: sys::nvs_handle_t = 0;
    // SAFETY: both names are NUL-terminated; `handle` outlives the call.
    let err = unsafe {
        sys::nvs_open_from_partition(
            label.as_ptr(),
            c"ota".as_ptr(),
            sys::nvs_open_mode_t_NVS_READONLY,
            &mut handle,
        )
    };
    if err == sys::ESP_OK {
        // SAFETY: the handle was just opened and is closed once.
        unsafe { sys::nvs_close(handle) };
    }
    !matches!(
        err,
        sys::ESP_ERR_NVS_NOT_INITIALIZED | sys::ESP_ERR_NVS_PART_NOT_FOUND
    )
}

/// The keyed probe's cipher `protection` asks for: `None` for plaintext.
fn cipher_for(protection: NvsProtection) -> Result<Option<Cipher>, NvsOpenError> {
    match protection {
        NvsProtection::Plaintext => Ok(None),
        NvsProtection::HmacKey(key_id) => {
            #[cfg(all(feature = "nvs-encryption", esp_idf_soc_hmac_supported))]
            {
                hmac::check_slot(key_id).map_err(NvsOpenRefusal::KeySlot)?;
                let keys = hmac::derive(key_id).map_err(NvsOpenRefusal::KeySlot)?;
                Ok(Some(juggler::nvs::NvsCipher::new(&keys)))
            }
            #[cfg(not(all(feature = "nvs-encryption", esp_idf_soc_hmac_supported)))]
            {
                // `guard_decision` refused this before; kept as a second line.
                let _ = key_id;
                let why = if cfg!(feature = "nvs-encryption") {
                    Unsupported::NoHmacPeripheral
                } else {
                    Unsupported::EncryptionNotBuilt
                };
                Err(NvsOpenRefusal::Unsupported(why).into())
            }
        }
        #[cfg(feature = "nvs-encryption-bench-key")]
        NvsProtection::BenchKey => match juggler::nvs::NvsKeys::from_bench_env() {
            Ok(keys) => Ok(Some(juggler::nvs::NvsCipher::new(&keys))),
            Err(_) => Err(NvsOpenRefusal::Unsupported(Unsupported::BenchKeyMissing).into()),
        },
        _ => Err(NvsOpenRefusal::Unsupported(Unsupported::EncryptionNotBuilt).into()),
    }
}

/// Mounts the accepted partition with ESP-IDF's NVS; never erases.
fn mount(
    protection: NvsProtection,
    label: &'static str,
    c_label: &'static CStr,
) -> Result<Mounted, NvsOpenError> {
    let _ = (label, c_label);
    match protection {
        NvsProtection::Plaintext => take_default(),
        NvsProtection::HmacKey(key_id) => {
            #[cfg(all(feature = "nvs-encryption", esp_idf_soc_hmac_supported))]
            {
                hmac::register_scheme(key_id).map_err(NvsOpenError::Mount)?;
                take_default()
            }
            #[cfg(not(all(feature = "nvs-encryption", esp_idf_soc_hmac_supported)))]
            {
                let _ = key_id;
                Err(NvsOpenRefusal::Unsupported(Unsupported::EncryptionNotBuilt).into())
            }
        }
        #[cfg(feature = "nvs-encryption-bench-key")]
        NvsProtection::BenchKey => bench::mount(label, c_label),
        _ => Err(NvsOpenRefusal::Unsupported(Unsupported::EncryptionNotBuilt).into()),
    }
}

/// `EspDefaultNvsPartition::take_with(false)`: `nvs_flash_init`, without the erase `take()` does on a full or newer partition.
fn take_default() -> Result<Mounted, NvsOpenError> {
    EspDefaultNvsPartition::take_with(false)
        .map(Mounted::Default)
        .map_err(mount_error)
}

fn mount_error(e: EspError) -> NvsOpenError {
    match e.code() {
        sys::ESP_ERR_NVS_NO_FREE_PAGES | sys::ESP_ERR_NVS_NEW_VERSION_FOUND => {
            log::error!("[nvs] ESP-IDF would erase the partition to mount it ({e}); left as it is");
            NvsOpenError::NeedsErase(e)
        }
        sys::ESP_ERR_INVALID_STATE => NvsOpenError::AlreadyOpen,
        _ => {
            log::error!("[nvs] ESP-IDF did not mount the partition: {e}");
            NvsOpenError::Mount(e)
        }
    }
}

fn free_heap() -> u32 {
    // SAFETY: plain query.
    unsafe { sys::esp_get_free_heap_size() }
}

fn protection_name(protection: NvsProtection) -> &'static str {
    match protection {
        NvsProtection::Plaintext => "plaintext",
        NvsProtection::HmacKey(_) => "HMAC key",
        _ => "bench key",
    }
}

fn decision_name(decision: ProbeDecision) -> &'static str {
    match decision {
        ProbeDecision::Accept => "accepted",
        ProbeDecision::AcceptNoEvidence => "accepted without evidence",
        ProbeDecision::Refuse => "refused",
    }
}

/// One NVS partition read raw through `esp_partition_*_raw`, at partition-relative offsets (the probe's XTS tweak is partition-relative too).
struct RawPartition {
    part: *const sys::esp_partition_t,
}

/// A failed `esp_partition_*` call.
#[derive(Debug)]
struct RawError(EspError);

impl NorFlashError for RawError {
    fn kind(&self) -> NorFlashErrorKind {
        NorFlashErrorKind::Other
    }
}

impl RawPartition {
    fn find(label: &'static str, c_label: &CStr) -> Result<Self, NvsOpenError> {
        // SAFETY: the label is NUL-terminated; the returned pointer stays valid for the program.
        let part = unsafe {
            sys::esp_partition_find_first(
                sys::esp_partition_type_t_ESP_PARTITION_TYPE_DATA,
                sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_DATA_NVS,
                c_label.as_ptr(),
            )
        };
        if part.is_null() {
            log::error!("[nvs] the partition table has no NVS partition {label:?}");
            return Err(NvsOpenError::NoNvsPartition { label });
        }
        Ok(Self { part })
    }

    fn address(&self) -> u32 {
        // SAFETY: non-null, from `esp_partition_find_first`, valid for the program.
        unsafe { (*self.part).address }
    }

    fn size(&self) -> u32 {
        // SAFETY: as in `address`.
        unsafe { (*self.part).size }
    }
}

impl ErrorType for RawPartition {
    type Error = RawError;
}

impl ReadNorFlash for RawPartition {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), RawError> {
        // SAFETY: `bytes` holds `bytes.len()` bytes; ESP-IDF checks the range against the partition.
        esp!(unsafe {
            sys::esp_partition_read_raw(
                self.part,
                offset as usize,
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        })
        .map_err(RawError)
    }

    fn capacity(&self) -> usize {
        self.size() as usize
    }
}

impl NorFlash for RawPartition {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), RawError> {
        // SAFETY: the range is checked by ESP-IDF against the partition; only the old-log sweep erases, sector by sector.
        esp!(unsafe {
            sys::esp_partition_erase_range(self.part, from as usize, (to - from) as usize)
        })
        .map_err(RawError)
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), RawError> {
        // SAFETY: `bytes` holds `bytes.len()` bytes; ESP-IDF checks the range against the partition.
        esp!(unsafe {
            sys::esp_partition_write_raw(
                self.part,
                offset as usize,
                bytes.as_ptr().cast(),
                bytes.len(),
            )
        })
        .map_err(RawError)
    }
}

/// The HMAC key scheme: eFuse slot check, key derivation and the scheme `nvs_flash_init` reads the keys from.
#[cfg(all(feature = "nvs-encryption", esp_idf_soc_hmac_supported))]
mod hmac {
    use core::ffi::c_void;

    use esp_idf_svc::sys::{self, esp, EspError};
    use juggler::nvs::{
        check_key_slot, DeriveError, HmacKeyId, HmacUpstream, KeySlotRefusal, NvsKeys,
        HMAC_MESSAGE_EKY, HMAC_MESSAGE_TKY, KEY_PURPOSE_HMAC_UP,
    };

    const _: () = assert!(
        sys::esp_efuse_purpose_t_ESP_EFUSE_KEY_PURPOSE_HMAC_UP == KEY_PURPOSE_HMAC_UP as u32
    );

    /// ESP-IDF's `NVS_SEC_SCHEME_HMAC` (`nvs_sec_provider.h`, not in the bindings).
    const NVS_SEC_SCHEME_HMAC: i32 = 1;

    /// HMAC-SHA256 under an eFuse key block through `esp_hmac_calculate`.
    struct EspHmac;

    impl HmacUpstream for EspHmac {
        type Error = KeySlotRefusal;

        fn hmac_sha256(
            &mut self,
            key_id: HmacKeyId,
            message: &[u8; 32],
            out: &mut [u8; 32],
        ) -> Result<(), KeySlotRefusal> {
            calculate(key_id, message, out)
        }
    }

    fn calculate(
        key_id: HmacKeyId,
        message: &[u8; 32],
        out: &mut [u8; 32],
    ) -> Result<(), KeySlotRefusal> {
        let block = sys::hmac_key_id_t_HMAC_KEY0 + sys::hmac_key_id_t::from(key_id.index());
        // SAFETY: `message` holds 32 bytes, `out` is a writeable 32-byte buffer; both outlive the call.
        let err = unsafe {
            sys::esp_hmac_calculate(
                block,
                message.as_ptr().cast(),
                message.len(),
                out.as_mut_ptr(),
            )
        };
        match err {
            sys::ESP_OK => Ok(()),
            sys::ESP_ERR_TIMEOUT => Err(KeySlotRefusal::DerivationTimeout),
            _ => Err(KeySlotRefusal::DerivationFailed),
        }
    }

    /// The slot must have the purpose HMAC_UP and be read-protected; read from eFuse, nothing written.
    pub(super) fn check_slot(key_id: HmacKeyId) -> Result<(), KeySlotRefusal> {
        let block = sys::esp_efuse_block_t_EFUSE_BLK_KEY0 + u32::from(key_id.index());
        // SAFETY: plain eFuse reads of a key block (KEY0..KEY5).
        let (purpose, read_disabled) = unsafe {
            (
                sys::esp_efuse_get_key_purpose(block),
                sys::esp_efuse_get_key_dis_read(block),
            )
        };
        let result = check_key_slot(u8::try_from(purpose).unwrap_or(u8::MAX), read_disabled);
        if let Err(why) = result {
            log::error!("[nvs] key block {}: {why}", key_id.index());
        }
        result
    }

    /// The keys of the probe, derived by the HMAC peripheral.
    pub(super) fn derive(key_id: HmacKeyId) -> Result<NvsKeys, KeySlotRefusal> {
        NvsKeys::derive(&mut EspHmac, key_id).map_err(|e| match e {
            DeriveError::Upstream(why) => why,
            DeriveError::Degenerate => KeySlotRefusal::DerivationFailed,
        })
    }

    /// Never generates a key: the guard checked the slot, and a failed read must not end in `esp_efuse_write_key`.
    unsafe extern "C" fn refuse_key_generation(
        _scheme_data: *const c_void,
        _cfg: *mut sys::nvs_sec_cfg_t,
    ) -> sys::esp_err_t {
        log::error!("[nvs] key generation refused: this firmware never burns an NVS key");
        sys::ESP_ERR_NOT_SUPPORTED
    }

    /// Derives `eky` and `tky` into ESP-IDF's config; `scheme_data` carries the key block as its value.
    unsafe extern "C" fn read_cfg(
        scheme_data: *const c_void,
        cfg: *mut sys::nvs_sec_cfg_t,
    ) -> sys::esp_err_t {
        let Some(key_id) = u8::try_from(scheme_data as usize)
            .ok()
            .and_then(HmacKeyId::new)
        else {
            return sys::ESP_ERR_INVALID_ARG;
        };
        if cfg.is_null() {
            return sys::ESP_ERR_INVALID_ARG;
        }
        // SAFETY: `nvs_flash_init` passes its own config, valid and exclusively ours for this call.
        let cfg = unsafe { &mut *cfg };
        let derived = calculate(key_id, &HMAC_MESSAGE_EKY, &mut cfg.eky)
            .and_then(|()| calculate(key_id, &HMAC_MESSAGE_TKY, &mut cfg.tky));
        if derived.is_err() || cfg.eky == cfg.tky || cfg.eky.iter().all(|&b| b == 0) {
            zeroize::Zeroize::zeroize(&mut cfg.eky);
            zeroize::Zeroize::zeroize(&mut cfg.tky);
            return sys::ESP_FAIL;
        }
        sys::ESP_OK
    }

    /// Registers the scheme `nvs_flash_init` reads the keys from (it copies the struct).
    pub(super) fn register_scheme(key_id: HmacKeyId) -> Result<(), EspError> {
        let mut scheme = sys::nvs_sec_scheme_t {
            scheme_id: NVS_SEC_SCHEME_HMAC,
            scheme_data: usize::from(key_id.index()) as *mut c_void,
            nvs_flash_key_gen: Some(refuse_key_generation),
            nvs_flash_read_cfg: Some(read_cfg),
        };
        // SAFETY: ESP-IDF copies the struct; `scheme_data` is a value, not a pointer it dereferences (only our callbacks read it).
        esp!(unsafe { sys::nvs_flash_register_security_scheme(&mut scheme) })
    }
}

/// The bench key's mount of the test partition `nvs_enc` (never `nvs`).
#[cfg(feature = "nvs-encryption-bench-key")]
mod bench {
    use std::ffi::CStr;

    use esp_idf_svc::nvs::EspCustomNvsPartition;
    use esp_idf_svc::sys::{self, esp};
    use juggler::nvs::NvsKeys;
    use zeroize::Zeroize as _;

    use super::{mount_error, Mounted, NvsOpenError, NvsOpenRefusal, Unsupported};

    /// `nvs_flash_secure_init_partition` with the bench key, then ESP-IDF's handle (whose own init returns at once for an initialised partition, so it never erases).
    pub(super) fn mount(label: &'static str, c_label: &CStr) -> Result<Mounted, NvsOpenError> {
        let mut cfg = sys::nvs_sec_cfg_t::default();
        if NvsKeys::bench_key_into(&mut cfg.eky, &mut cfg.tky).is_err() {
            return Err(NvsOpenRefusal::Unsupported(Unsupported::BenchKeyMissing).into());
        }
        // SAFETY: the label is NUL-terminated and `cfg` outlives the call; ESP-IDF copies the keys.
        let initialised =
            esp!(unsafe { sys::nvs_flash_secure_init_partition(c_label.as_ptr(), &mut cfg) });
        cfg.eky.zeroize();
        cfg.tky.zeroize();
        initialised.map_err(mount_error)?;
        EspCustomNvsPartition::take(label)
            .map(Mounted::Bench)
            .map_err(mount_error)
    }
}
