//! The flashes `esp-nvs` mounts on this tier: the plain NOR view of the [`SharedFlash`], or juggler's encrypting layer over it.
//!
//! Both supply the software CRC `esp-nvs` needs (its chip features need esp-storage below 0.10) and call `NorFlash::write` / `ReadNorFlash::read` explicitly: the inherent `FlashStorage` methods rewrite whole sectors.
//! Plaintext mode does not go through the layer: with identity encryption it failed more nested torn-recovery cases than plain `esp-nvs` in the host spike (ADR 029).

use embedded_storage::nor_flash::{ErrorType, NorFlash, ReadNorFlash};
use esp_nvs::platform::{software_crc32, Crc};
use esp_nvs::Nvs;
use esp_storage::{FlashStorage, FlashStorageError};

use crate::flash::SharedFlash;

/// The plain NOR view of the shared flash, as `esp-nvs` mounts it in plaintext mode (and the probe and the old-log sweep read and erase it in both modes).
#[derive(Clone, Copy)]
pub(crate) struct PlainFlash(pub(crate) &'static SharedFlash);

impl ErrorType for PlainFlash {
    type Error = FlashStorageError;
}

impl ReadNorFlash for PlainFlash {
    const READ_SIZE: usize = <FlashStorage<'static> as ReadNorFlash>::READ_SIZE;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        let mut shared = self.0;
        ReadNorFlash::read(&mut shared, offset, bytes)
    }

    fn capacity(&self) -> usize {
        ReadNorFlash::capacity(&self.0)
    }
}

impl NorFlash for PlainFlash {
    const WRITE_SIZE: usize = <FlashStorage<'static> as NorFlash>::WRITE_SIZE;
    const ERASE_SIZE: usize = <FlashStorage<'static> as NorFlash>::ERASE_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        let mut shared = self.0;
        NorFlash::erase(&mut shared, from, to)
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        let mut shared = self.0;
        NorFlash::write(&mut shared, offset, bytes)
    }
}

impl Crc for PlainFlash {
    fn crc32(init: u32, data: &[u8]) -> u32 {
        software_crc32(init, data)
    }
}

/// Juggler's encrypting layer over the plain view, with the software CRC (`READ_SIZE = WRITE_SIZE = 1`, so `esp-nvs` hands over every write whole).
#[cfg(feature = "nvs-encryption")]
pub(crate) struct LayerFlash(pub(crate) juggler::nvs::EncryptedNvsFlash<PlainFlash>);

#[cfg(feature = "nvs-encryption")]
mod layer {
    use embedded_storage::nor_flash::{ErrorType, NorFlash, ReadNorFlash};
    use esp_nvs::platform::{software_crc32, Crc};
    use esp_storage::FlashStorageError;
    use juggler::nvs::{EncryptedFlashError, EncryptedNvsFlash};

    use super::{LayerFlash, PlainFlash};

    type Inner = EncryptedNvsFlash<PlainFlash>;

    impl ErrorType for LayerFlash {
        type Error = EncryptedFlashError<FlashStorageError>;
    }

    impl ReadNorFlash for LayerFlash {
        const READ_SIZE: usize = <Inner as ReadNorFlash>::READ_SIZE;

        fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
            ReadNorFlash::read(&mut self.0, offset, bytes)
        }

        fn capacity(&self) -> usize {
            ReadNorFlash::capacity(&self.0)
        }
    }

    impl NorFlash for LayerFlash {
        const WRITE_SIZE: usize = <Inner as NorFlash>::WRITE_SIZE;
        const ERASE_SIZE: usize = <Inner as NorFlash>::ERASE_SIZE;

        fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
            NorFlash::erase(&mut self.0, from, to)
        }

        fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
            NorFlash::write(&mut self.0, offset, bytes)
        }
    }

    impl Crc for LayerFlash {
        fn crc32(init: u32, data: &[u8]) -> u32 {
            software_crc32(init, data)
        }
    }
}

/// The mounted `esp-nvs`, plaintext or encrypted.
pub(crate) enum Mounted {
    /// Plaintext mode, purge off.
    Plain(Nvs<PlainFlash>),
    /// Encrypted mode, purge on (ADR 029, E7); boxed, the cipher's key schedules make it about 1 KiB.
    #[cfg(feature = "nvs-encryption")]
    Encrypted(alloc::boxed::Box<Nvs<LayerFlash>>),
}

/// Runs `$body` with `$nvs` bound to the `&mut Nvs<_>` of either mode.
#[cfg_attr(
    not(any(feature = "ota", feature = "provisioning")),
    allow(unused_macros, reason = "no store in this build")
)]
macro_rules! with_mounted {
    ($mounted:expr, |$nvs:ident| $body:expr) => {
        match $mounted {
            $crate::nvs::flash::Mounted::Plain($nvs) => $body,
            #[cfg(feature = "nvs-encryption")]
            $crate::nvs::flash::Mounted::Encrypted($nvs) => $body,
        }
    };
}
#[cfg(any(feature = "ota", feature = "provisioning"))]
pub(crate) use with_mounted;
