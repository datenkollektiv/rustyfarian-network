//! [`NvsPartition`]: the open sequence, the one mounted `esp-nvs` of the boot, and the two backends over it.

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use esp_bootloader_esp_idf::partitions::{
    read_partition_table, DataPartitionSubType, PartitionType, PARTITION_TABLE_MAX_LEN,
};
use esp_hal::time::Instant;
use esp_nvs::Nvs;
use juggler::nvs::{pre_mount, PreMountError, ProbeMode, Sweep};

use super::flash::{Mounted, PlainFlash};
use super::kv::NvsKvError;
use super::slot::{fill_once, FillError};
use super::{NvsOpenRefusal, NvsProtection, ProbeReport, Unsupported};
use crate::flash::SharedFlash;

/// The cipher of an encrypted open; uninhabited without `nvs-encryption`.
#[cfg(feature = "nvs-encryption")]
type Cipher = juggler::nvs::NvsCipher;
#[cfg(not(feature = "nvs-encryption"))]
type Cipher = core::convert::Infallible;

/// The HMAC peripherals of an encrypted open.
#[cfg(all(
    feature = "nvs-encryption",
    any(feature = "esp32c3", feature = "esp32c6", feature = "esp32s3")
))]
type HmacParts<'d> = super::hmac::HmacPeripherals<'d>;
#[cfg(not(all(
    feature = "nvs-encryption",
    any(feature = "esp32c3", feature = "esp32c6", feature = "esp32s3")
)))]
type HmacParts<'d> = core::marker::PhantomData<&'d ()>;

/// Experimental: API may change before 1.0.
///
/// What [`NvsPartition::open`] needs of this tier's hardware: the [`SharedFlash`], and for [`NvsProtection::HmacKey`] the HMAC and SHA peripherals.
///
/// The ESP-IDF tier's `NvsHardware::new()` takes nothing (its flash driver and HMAC are global); this argument is the only tier difference of the open (ADR 022).
pub struct NvsHardware<'d> {
    flash: &'static SharedFlash,
    hmac: Option<HmacParts<'d>>,
}

impl core::fmt::Debug for NvsHardware<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NvsHardware")
            .field("hmac", &self.hmac.is_some())
            .finish_non_exhaustive()
    }
}

impl<'d> NvsHardware<'d> {
    /// Experimental: API may change before 1.0.
    ///
    /// The hardware of a plaintext open: the shared flash only.
    pub fn new(flash: &'static SharedFlash) -> Self {
        Self { flash, hmac: None }
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Adds the HMAC and SHA peripherals an [`NvsProtection::HmacKey`] open derives its keys with (ESP32-C3, C6 and S3, feature `nvs-encryption`).
    ///
    /// Pass reborrows (`peripherals.HMAC.reborrow()`), so the firmware keeps both after the open; the open holds them only while it derives the keys.
    /// **Unverified on hardware** (module docs).
    #[cfg(all(
        feature = "nvs-encryption",
        any(feature = "esp32c3", feature = "esp32c6", feature = "esp32s3")
    ))]
    pub fn with_hmac(
        mut self,
        hmac: esp_hal::peripherals::HMAC<'d>,
        sha: esp_hal::peripherals::SHA<'d>,
    ) -> Self {
        self.hmac = Some(super::hmac::HmacPeripherals { hmac, sha });
        self
    }
}

/// Experimental: API may change before 1.0.
///
/// Why [`NvsPartition::open`] failed.
///
/// [`NvsOpenError::Refused`] carries the shared refusal (the same value as on the ESP-IDF tier); nothing was written then.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvsOpenError {
    /// The protection, the key slot or the probe refused; nothing was written.
    Refused(NvsOpenRefusal),
    /// The partition was opened before in this boot.
    AlreadyOpen,
    /// The partition table has no partition with this label and subtype `nvs`.
    NoNvsPartition {
        /// The label looked for: `nvs`, or `nvs_enc` for the bench key.
        label: &'static str,
    },
    /// The partition table could not be read.
    PartitionTable,
    /// The partition-table row with this label has an offset or size that is not a positive multiple of 4096, or the flash reads in units that do not fit the probe; nothing was read.
    Geometry {
        /// The label of the row: `nvs`, or `nvs_enc` for the bench key.
        label: &'static str,
    },
    /// A flash read, write or erase failed during the probe or the old-log sweep (sectors erased before it stay erased).
    Flash,
    /// `esp-nvs` did not mount the accepted partition.
    Mount(NvsKvError),
}

impl core::fmt::Display for NvsOpenError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "{why}"),
            Self::AlreadyOpen => f.write_str("the NVS partition was already opened in this boot"),
            Self::NoNvsPartition { label } => {
                write!(f, "the partition table has no NVS partition {label:?}")
            }
            Self::PartitionTable => f.write_str("the partition table could not be read"),
            Self::Geometry { label } => {
                write!(
                    f,
                    "the NVS partition {label:?} has an unusable offset or size"
                )
            }
            Self::Flash => {
                f.write_str("a flash operation failed while the NVS partition was probed")
            }
            Self::Mount(e) => write!(f, "the NVS partition could not be mounted: {e}"),
        }
    }
}

impl core::error::Error for NvsOpenError {}

impl From<NvsOpenRefusal> for NvsOpenError {
    fn from(why: NvsOpenRefusal) -> Self {
        Self::Refused(why)
    }
}

/// The one mounted `esp-nvs` of this boot, shared by every store.
///
/// The async mutex is only ever taken with `try_lock`: it masks interrupts while it is taken or released, never while a store call runs, because one `esp-nvs` call may program and erase several sectors.
/// Each flash operation still masks interrupts on its own, inside [`SharedFlash`].
type NvsCell = Mutex<CriticalSectionRawMutex, Option<Mounted>>;

/// Empty until [`NvsPartition::open`] succeeds.
static NVS: NvsCell = Mutex::new(None);

/// Experimental: API may change before 1.0.
///
/// The NVS partition of this boot, opened once with [`NvsPartition::open`] and passed by reference to every store (`open_records`, `ProvisioningStore::open`).
///
/// A clone is another handle to the same mounted partition.
#[derive(Clone)]
pub struct NvsPartition {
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

impl NvsPartition {
    /// Experimental: API may change before 1.0.
    ///
    /// Opens the NVS partition with `protection`: checks, probes, sweeps the old record log, mounts (see the [module docs](super)).
    /// Call it once, early in `main`, after the heap is set up (`esp-nvs` keeps its page index on the heap) and before any store.
    ///
    /// # Errors
    ///
    /// [`NvsOpenError::Refused`] when the protection is not supported, the key slot is unusable or the probe refuses (nothing was written); [`NvsOpenError::AlreadyOpen`] on a second call, or while another call is opening it (that call touched no flash); [`NvsOpenError::Geometry`] for an unusable partition-table row; the other variants when the partition cannot be found, read or mounted.
    pub fn open(
        hardware: NvsHardware<'_>,
        protection: NvsProtection,
    ) -> Result<NvsPartition, NvsOpenError> {
        let started = Instant::now();
        let label = protection.partition_label();
        // The slot stays locked from the empty-slot check until the mount is stored, so a second caller never probes, sweeps or mounts (it gets `AlreadyOpen` before touching flash).
        let opened = fill_once(&NVS, || {
            let cipher = cipher_for(protection, hardware.hmac)?;
            let (offset, size) = find_partition(hardware.flash, label)?;
            let mut raw = PlainFlash(hardware.flash);
            let mode = match &cipher {
                None => ProbeMode::Plaintext,
                #[cfg(feature = "nvs-encryption")]
                Some(cipher) => ProbeMode::Keyed(cipher),
                #[cfg(not(feature = "nvs-encryption"))]
                Some(never) => match *never {},
            };
            let pre = match pre_mount(&mut raw, offset, size, mode) {
                Ok(pre) => pre,
                Err(PreMountError::Refused(report)) => {
                    log::error!("[nvs] {label}: open refused: {report}");
                    return Err(NvsOpenRefusal::Probe(report.class).into());
                }
                Err(PreMountError::Flash(e)) => {
                    log::error!("[nvs] {label}: flash error while probing: {e:?}");
                    return Err(NvsOpenError::Flash);
                }
                Err(PreMountError::Geometry) => {
                    log::error!("[nvs] {label}: unusable geometry {offset:#x}+{size:#x}");
                    return Err(NvsOpenError::Geometry { label });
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
            #[cfg(feature = "wifi")]
            let heap_before = esp_alloc::HEAP.free();
            #[cfg(not(feature = "wifi"))]
            let heap_before = 0usize;
            let mounted = mount(raw, label, offset, size, cipher)?;
            Ok((mounted, (pre, offset, size, probed_ms, heap_before)))
        });
        let (pre, offset, size, probed_ms, heap_before) = match opened {
            Ok(rest) => rest,
            Err(FillError::Taken) => return Err(NvsOpenError::AlreadyOpen),
            Err(FillError::Work(e)) => return Err(e),
        };
        #[cfg(not(feature = "wifi"))]
        let _ = heap_before;
        let partition = NvsPartition {
            protection,
            report: pre.report,
        };
        log::info!(
            "[nvs] {label} at {offset:#x} ({} sectors) open: {}, {} ({}), probe {probed_ms} ms, total {} ms",
            size / 4096,
            protection_name(protection),
            pre.report.class,
            decision_name(pre.decision),
            started.elapsed().as_millis(),
        );
        log::debug!("[nvs] probe: {}", pre.report);
        #[cfg(feature = "wifi")]
        log::info!(
            "[nvs] heap kept by the mount: {} B, free {} B",
            heap_before.saturating_sub(esp_alloc::HEAP.free()),
            esp_alloc::HEAP.free()
        );
        Ok(partition)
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
}

/// Runs `f` on the mounted `esp-nvs`; [`NvsKvError::Busy`] when another task holds it.
///
/// The backends hold no [`NvsPartition`] (they are built from one, which proves the open): kept small, `OtaStore<NvsOtaKv>` does not grow the frames of the DDI client's large futures,
/// which made the Xtensa LLVM backend fail with "Cannot scavenge register without an emergency spill slot" in `DownloadFlow::poll` on the S3 (the CLAUDE.md spill row).
fn with_mounted_nvs<R, E: From<NvsKvError>>(
    f: impl FnOnce(&mut Mounted) -> Result<R, E>,
) -> Result<R, E> {
    let mut slot = NVS.try_lock().map_err(|_| NvsKvError::Busy)?;
    // A backend exists only after a successful open, so the slot is filled.
    let mounted = slot.as_mut().ok_or(NvsKvError::Other)?;
    f(mounted)
}

fn protection_name(protection: NvsProtection) -> &'static str {
    match protection {
        NvsProtection::Plaintext => "plaintext",
        NvsProtection::HmacKey(_) => "HMAC key",
        _ => "bench key",
    }
}

fn decision_name(decision: juggler::nvs::ProbeDecision) -> &'static str {
    match decision {
        juggler::nvs::ProbeDecision::Accept => "accepted",
        juggler::nvs::ProbeDecision::AcceptNoEvidence => "accepted without evidence",
        juggler::nvs::ProbeDecision::Refuse => "refused",
    }
}

/// Offset and size of the partition labelled `label` with subtype `nvs`.
fn find_partition(flash: &SharedFlash, label: &'static str) -> Result<(u32, u32), NvsOpenError> {
    flash
        .with(|storage| {
            let mut buf = [0u8; PARTITION_TABLE_MAX_LEN];
            let table = match read_partition_table(storage, &mut buf) {
                Ok(table) => table,
                Err(e) => {
                    log::error!("[nvs] could not read the partition table: {e:?}");
                    // The partition-table reader reports every flash failure as a bare `StorageError`; read again to name it.
                    let mut probe = [0u8; 32];
                    log::error!(
                        "[nvs] partition table probe: flash capacity {} B, direct read at 0x8000: {:?}",
                        storage.capacity(),
                        storage.read(0x8000, &mut probe)
                    );
                    return Err(NvsOpenError::PartitionTable);
                }
            };
            let found = table
                .iter()
                .find(|entry| {
                    entry.label_as_str() == label
                        && entry.partition_type() == PartitionType::Data(DataPartitionSubType::Nvs)
                })
                .map(|entry| (entry.offset(), entry.len()));
            found.ok_or_else(|| {
                log::error!("[nvs] the partition table has no NVS partition {label:?}");
                NvsOpenError::NoNvsPartition { label }
            })
        })
        .unwrap_or(Err(NvsOpenError::Flash))
}

/// The cipher `protection` asks for: `None` for plaintext; the refusal when this image or chip cannot provide it.
#[allow(
    clippy::needless_pass_by_value,
    reason = "the HMAC peripherals are dropped here once the keys are derived"
)]
fn cipher_for(
    protection: NvsProtection,
    hmac: Option<HmacParts<'_>>,
) -> Result<Option<Cipher>, NvsOpenError> {
    let refuse = |why: Unsupported| Err(NvsOpenRefusal::Unsupported(why).into());
    match protection {
        NvsProtection::Plaintext => Ok(None),
        NvsProtection::HmacKey(key_id) => {
            #[cfg(not(feature = "nvs-encryption"))]
            {
                let _ = (key_id, hmac);
                refuse(Unsupported::EncryptionNotBuilt)
            }
            #[cfg(all(feature = "nvs-encryption", feature = "esp32"))]
            {
                let _ = (key_id, hmac);
                refuse(Unsupported::NoHmacPeripheral)
            }
            #[cfg(all(
                feature = "nvs-encryption",
                any(feature = "esp32c3", feature = "esp32c6", feature = "esp32s3")
            ))]
            {
                let Some(mut parts) = hmac else {
                    log::error!("[nvs] HmacKey needs NvsHardware::with_hmac");
                    return refuse(Unsupported::HmacPeripheralNotProvided);
                };
                super::hmac::check_slot(key_id).map_err(NvsOpenRefusal::KeySlot)?;
                let keys = juggler::nvs::NvsKeys::derive(&mut parts, key_id).map_err(|e| {
                    NvsOpenRefusal::KeySlot(match e {
                        juggler::nvs::DeriveError::Upstream(why) => why,
                        juggler::nvs::DeriveError::Degenerate => {
                            super::KeySlotRefusal::DerivationFailed
                        }
                    })
                })?;
                Ok(Some(juggler::nvs::NvsCipher::new(&keys)))
            }
        }
        #[cfg(feature = "nvs-encryption-bench-key")]
        NvsProtection::BenchKey => {
            let _ = hmac;
            match juggler::nvs::NvsKeys::from_bench_env() {
                Ok(keys) => Ok(Some(juggler::nvs::NvsCipher::new(&keys))),
                Err(_) => refuse(Unsupported::BenchKeyMissing),
            }
        }
        _ => {
            let _ = hmac;
            refuse(Unsupported::EncryptionNotBuilt)
        }
    }
}

/// Mounts `esp-nvs` on the accepted partition: plain, or through the encrypting layer with purge on.
fn mount(
    raw: PlainFlash,
    label: &'static str,
    offset: u32,
    size: u32,
    cipher: Option<Cipher>,
) -> Result<Mounted, NvsOpenError> {
    let _ = label;
    let mount_err = |e: esp_nvs::error::Error| {
        log::error!("[nvs] esp-nvs did not mount: {e:?}");
        NvsOpenError::Mount(e.into())
    };
    match cipher {
        None => Nvs::new(offset as usize, size as usize, raw)
            .map(Mounted::Plain)
            .map_err(mount_err),
        #[cfg(feature = "nvs-encryption")]
        Some(cipher) => {
            let layer = juggler::nvs::EncryptedNvsFlash::new(raw, offset, cipher)
                .map_err(|_| NvsOpenError::Geometry { label })?;
            let mut nvs = Nvs::new(
                offset as usize,
                size as usize,
                super::flash::LayerFlash(layer),
            )
            .map_err(mount_err)?;
            nvs.set_purge_mode(true);
            Ok(Mounted::Encrypted(alloc::boxed::Box::new(nvs)))
        }
        #[cfg(not(feature = "nvs-encryption"))]
        Some(never) => match never {},
    }
}

/// Experimental: API may change before 1.0.
///
/// The [`OtaKv`](juggler::ota::persist::OtaKv) backend of this tier: the namespace `ota` of the [`NvsPartition`], the namespace and keys the ESP-IDF tier's `EspNvsKv` uses.
///
/// Every `set_*` and `remove` is one `esp-nvs` commit; `set_*` of a key of another type replaces it; `set_str` writes the new entry before it erases the old one.
/// Reads go by key only.
#[cfg(feature = "ota")]
#[derive(Clone)]
pub struct NvsOtaKv {
    ns: super::kv::Namespace,
}

#[cfg(feature = "ota")]
impl core::fmt::Debug for NvsOtaKv {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NvsOtaKv").finish_non_exhaustive()
    }
}

#[cfg(feature = "ota")]
mod ota_kv {
    use juggler::ota::persist::{KvError, KvStr, OtaKv};

    use super::super::flash::with_mounted;
    use super::super::kv::{ota, Namespace};
    use super::{with_mounted_nvs, NvsOtaKv, NvsPartition};

    impl NvsOtaKv {
        /// Experimental: API may change before 1.0.
        ///
        /// The backend over the namespace `ota` of `nvs`; reads and writes nothing.
        /// The DDI runtime's `open_records` uses it; a firmware without the DDI client wraps it in `OtaStore::open` itself.
        pub fn open(nvs: &NvsPartition) -> Self {
            let _ = nvs;
            Self { ns: ota::NS }
        }

        /// Experimental: API may change before 1.0.
        ///
        /// The backend over `namespace` of `nvs` (the ESP-IDF tier's `open_store_in` takes the same name); reads and writes nothing.
        /// Two backends in different namespaces of one partition are independent.
        ///
        /// # Errors
        ///
        /// [`KvError::CODE_INVALID_VALUE`] unless `namespace` is 1 to 15 bytes without a NUL byte.
        pub fn open_in(nvs: &NvsPartition, namespace: &str) -> Result<Self, KvError> {
            let _ = nvs;
            Ok(Self {
                ns: Namespace::new(namespace)?,
            })
        }
    }

    impl OtaKv for NvsOtaKv {
        fn get_u8(&self, key: &str) -> Result<Option<u8>, KvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| ota::get_u8(&self.ns, n, key)))
        }

        fn get_u32(&self, key: &str) -> Result<Option<u32>, KvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| ota::get_u32(&self.ns, n, key)))
        }

        fn get_str(&self, key: &str) -> Result<Option<KvStr>, KvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| ota::get_str(&self.ns, n, key)))
        }

        fn set_u8(&mut self, key: &str, value: u8) -> Result<(), KvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| ota::set_u8(&self.ns, n, key, value)))
        }

        fn set_u32(&mut self, key: &str, value: u32) -> Result<(), KvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| ota::set_u32(&self.ns, n, key, value)))
        }

        fn set_str(&mut self, key: &str, value: &str) -> Result<(), KvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| ota::set_str(&self.ns, n, key, value)))
        }

        fn remove(&mut self, key: &str) -> Result<(), KvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| ota::remove(&self.ns, n, key)))
        }
    }
}

/// Experimental: API may change before 1.0.
///
/// The [`ProvisioningKv`](juggler::provisioning::ProvisioningKv) backend of this tier: the namespace `rf_prov` of the [`NvsPartition`], the namespace and keys of the ESP-IDF tier.
///
/// `provisioning::ProvisioningStore` wraps it; reads go by key only.
#[cfg(feature = "provisioning")]
#[derive(Clone)]
pub struct NvsProvisioningKv {
    _opened: (),
}

#[cfg(feature = "provisioning")]
impl core::fmt::Debug for NvsProvisioningKv {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NvsProvisioningKv").finish_non_exhaustive()
    }
}

#[cfg(feature = "provisioning")]
mod provisioning_kv {
    use alloc::string::String;

    use juggler::provisioning::ProvisioningKv;

    use super::super::flash::with_mounted;
    use super::super::kv::{NvsKvError, PROVISIONING as NS};
    use super::{with_mounted_nvs, NvsPartition, NvsProvisioningKv};

    impl NvsProvisioningKv {
        /// Experimental: API may change before 1.0.
        ///
        /// The backend over the namespace `rf_prov` of `nvs`; reads and writes nothing.
        pub fn open(nvs: &NvsPartition) -> Self {
            let _ = nvs;
            Self { _opened: () }
        }
    }

    impl ProvisioningKv for NvsProvisioningKv {
        type Error = NvsKvError;

        fn get_u8(&self, key: &str) -> Result<Option<u8>, NvsKvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| NS.get_u8(n, key)))
        }

        fn set_u8(&mut self, key: &str, value: u8) -> Result<(), NvsKvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| NS.set_u8(n, key, value)))
        }

        fn get_str(&self, key: &str) -> Result<Option<String>, NvsKvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| NS.get_str(n, key)))
        }

        fn set_str(&mut self, key: &str, value: &str) -> Result<(), NvsKvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| NS.set_str(n, key, value)))
        }

        fn remove(&mut self, key: &str) -> Result<(), NvsKvError> {
            with_mounted_nvs(|m| with_mounted!(m, |n| NS.remove(n, key)))
        }
    }
}
