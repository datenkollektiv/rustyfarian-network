//! The HMAC upstream of this tier: HMAC-SHA256 under an HMAC_UP eFuse key, computed by the HMAC peripheral (ESP32-C3, C6 and S3).
//!
//! **Unverified on hardware.** No board in this workspace carries an HMAC_UP key, and burning one is irreversible; the proof is a separate roadmap item (ADR 029).
//! Until then this path is checked only by compiling it, and the known-answer recipe (`just nvs-kat`) checks the derivation it feeds.
//!
//! The sequence is ESP-IDF's `esp_hmac_calculate` for a one-block message (32 bytes), written over the HMAC registers here (ADR 029, E1).
//! esp-hal 1.2's `hmac::Hmac` busy-waits without a bound inside `finalize`, so its message path is not used; every wait here is bounded.
//! The clocks are ESP-IDF's: HMAC and SHA through esp-hal's drivers (which count their users), DS through the clock register, restored afterwards.
//!
//! The key-slot facts come from eFuse (`KEY_PURPOSE_n`, `RD_DIS`), read only.

use esp_hal::efuse::{self, EfuseField};
use esp_hal::hmac::Hmac;
use esp_hal::peripherals::{HMAC, SHA};
use esp_hal::sha::Sha;
use esp_hal::time::{Duration, Instant};
use juggler::nvs::{check_key_slot, HmacKeyId, HmacUpstream, KeySlotRefusal};

/// Longest wait for the HMAC peripheral to go idle; one 32-byte HMAC takes microseconds.
const IDLE_WAIT: Duration = Duration::from_millis(10);

/// `HMAC_SET_PARA_PURPOSE`: upstream, the result goes to software (`HMAC_PURPOSE_UP`).
const PURPOSE_UPSTREAM: u8 = 8;

/// The message length in bits the padding carries: the 512-bit key block plus the 32-byte message (ESP-IDF `hmac.c`).
const PADDED_BITS: u64 = 512 + 32 * 8;

/// The HMAC and SHA peripherals, borrowed from the firmware for the key derivation of one open.
pub(crate) struct HmacPeripherals<'d> {
    pub(crate) hmac: HMAC<'d>,
    pub(crate) sha: SHA<'d>,
}

/// The `KEY_PURPOSE_n` field of key block `key_id`.
fn purpose_field(key_id: HmacKeyId) -> EfuseField {
    match key_id.index() {
        0 => efuse::KEY_PURPOSE_0,
        1 => efuse::KEY_PURPOSE_1,
        2 => efuse::KEY_PURPOSE_2,
        3 => efuse::KEY_PURPOSE_3,
        4 => efuse::KEY_PURPOSE_4,
        _ => efuse::KEY_PURPOSE_5,
    }
}

/// Checks the eFuse facts of key block `key_id`: purpose HMAC_UP and read-protected (`RD_DIS` bit `key_id`, as ESP-IDF's `esp_efuse_get_key_dis_read`).
///
/// # Errors
///
/// The refusal of [`check_key_slot`].
pub(crate) fn check_slot(key_id: HmacKeyId) -> Result<(), KeySlotRefusal> {
    let purpose: u8 = efuse::read_field_le(purpose_field(key_id));
    let rd_dis: u8 = efuse::read_field_le(efuse::RD_DIS);
    check_key_slot(purpose, rd_dis & (1 << key_id.index()) != 0)
}

/// The DS clock enabled and its reset released for as long as the guard lives; the previous clock state comes back on drop.
struct DsClock {
    was_enabled: bool,
}

impl DsClock {
    fn enable() -> Self {
        critical_section::with(|_| {
            #[cfg(any(feature = "esp32c3", feature = "esp32s3"))]
            {
                let system = esp_hal::peripherals::SYSTEM::regs();
                let was_enabled = system
                    .perip_clk_en1()
                    .read()
                    .crypto_ds_clk_en()
                    .bit_is_set();
                system
                    .perip_clk_en1()
                    .modify(|_, w| w.crypto_ds_clk_en().set_bit());
                system
                    .perip_rst_en1()
                    .modify(|_, w| w.crypto_ds_rst().clear_bit());
                Self { was_enabled }
            }
            #[cfg(feature = "esp32c6")]
            {
                let pcr = esp_hal::peripherals::PCR::regs();
                let was_enabled = pcr.ds_conf().read().ds_clk_en().bit_is_set();
                pcr.ds_conf()
                    .modify(|_, w| w.ds_clk_en().set_bit().ds_rst_en().clear_bit());
                Self { was_enabled }
            }
        })
    }
}

impl Drop for DsClock {
    fn drop(&mut self) {
        if self.was_enabled {
            return;
        }
        critical_section::with(|_| {
            #[cfg(any(feature = "esp32c3", feature = "esp32s3"))]
            esp_hal::peripherals::SYSTEM::regs()
                .perip_clk_en1()
                .modify(|_, w| w.crypto_ds_clk_en().clear_bit());
            #[cfg(feature = "esp32c6")]
            esp_hal::peripherals::PCR::regs()
                .ds_conf()
                .modify(|_, w| w.ds_clk_en().clear_bit());
        });
    }
}

/// Waits, bounded, until the HMAC peripheral is idle.
fn wait_idle() -> Result<(), KeySlotRefusal> {
    let regs = HMAC::regs();
    let start = Instant::now();
    while regs.query_busy().read().busy_state().bit_is_set() {
        if start.elapsed() > IDLE_WAIT {
            return Err(KeySlotRefusal::DerivationTimeout);
        }
    }
    Ok(())
}

/// The one padded SHA-256 block of a 32-byte message: message, `0x80`, zeros, the bit length big-endian.
fn padded_block(message: &[u8; 32]) -> [u8; 64] {
    let mut block = [0u8; 64];
    block[..32].copy_from_slice(message);
    block[32] = 0x80;
    block[56..].copy_from_slice(&PADDED_BITS.to_be_bytes());
    block
}

/// ESP-IDF's upstream sequence for one block: start, configure, write the block, read the result, finish.
fn upstream_one_block(
    key_id: HmacKeyId,
    message: &[u8; 32],
    out: &mut [u8; 32],
) -> Result<(), KeySlotRefusal> {
    let regs = HMAC::regs();
    wait_idle()?;
    regs.set_start().write(|w| w.set_start().set_bit());
    wait_idle()?;
    // SAFETY: the purpose and key fields take any value the TRM lists; 8 (upstream) and 0 to 5 are among them.
    regs.set_para_purpose()
        .write(|w| unsafe { w.purpose_set().bits(PURPOSE_UPSTREAM) });
    // SAFETY: as above; `HmacKeyId` is at most 5.
    regs.set_para_key()
        .write(|w| unsafe { w.key_set().bits(key_id.index()) });
    regs.set_para_finish().write(|w| w.set_para_end().set_bit());
    wait_idle()?;
    if regs.query_error().read().query_check().bit_is_set() {
        regs.set_result_finish()
            .write(|w| w.set_result_end().set_bit());
        return Err(KeySlotRefusal::DerivationFailed);
    }
    let block = padded_block(message);
    wait_idle()?;
    for (i, word) in block.chunks_exact(4).enumerate() {
        let value = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        // SAFETY: the message memory takes any 32-bit word.
        regs.wr_message_mem(i).write(|w| unsafe { w.bits(value) });
    }
    wait_idle()?;
    regs.one_block().write(|w| w.set_one_block().set_bit());
    wait_idle()?;
    for (i, chunk) in out.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&regs.rd_result_mem(i).read().bits().to_le_bytes());
    }
    regs.set_result_finish()
        .write(|w| w.set_result_end().set_bit());
    Ok(())
}

impl HmacUpstream for HmacPeripherals<'_> {
    type Error = KeySlotRefusal;

    fn hmac_sha256(
        &mut self,
        key_id: HmacKeyId,
        message: &[u8; 32],
        out: &mut [u8; 32],
    ) -> Result<(), Self::Error> {
        // The drivers hold the HMAC and SHA clocks while they live; their own methods are not used.
        let _hmac = Hmac::new(self.hmac.reborrow());
        let _sha = Sha::new(self.sha.reborrow());
        let _ds = DsClock::enable();
        upstream_one_block(key_id, message, out)
    }
}
