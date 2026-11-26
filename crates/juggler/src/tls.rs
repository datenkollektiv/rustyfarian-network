//! The TLS rules both tiers share, independent of the protocol on top (ADR 028, D8): the one compiled-in trust anchor, the server name a certificate is verified against and the wall-clock floor below which no TLS connect may start.
//!
//! The module is always compiled, so a firmware without OTA can still open `mqtts://` with [`TrustAnchor`]; the DDI client re-exports every item from `juggler::ota::ddi`.
//! The clock of a tier without one ([`WallClockAnchor`]), the calendar time certificate verification gets ([`certificate_time`]) and the reading of the Mbed TLS verify result ([`VerifyResult`]) are here too, so a TLS session needs no OTA feature; [`ServerName`] needs `alloc` (the `tls` feature).
//! Nothing here performs TLS: a tier hands [`TrustAnchor::pem_with_nul`] and [`ServerName::as_cstr`] to its TLS stack and asks [`clock_is_set`] before each connect.
//! The rules are flat functions (ADR 023, below rung 1) so the host tests pin them for both tiers.

#[cfg(any(test, feature = "ota-ddi", feature = "tls", feature = "std"))]
use alloc::ffi::CString;
use core::ffi::CStr;
use core::fmt;
use core::time::Duration;

/// First line of the one PEM block a [`TrustAnchor`] holds.
const PEM_BEGIN_CERTIFICATE: &[u8] = b"-----BEGIN CERTIFICATE-----";
/// Last line of the one PEM block a [`TrustAnchor`] holds.
const PEM_END_CERTIFICATE: &[u8] = b"-----END CERTIFICATE-----";
/// What every PEM block starts with; a second one of any kind is refused.
const PEM_BEGIN: &[u8] = b"-----BEGIN ";

/// Experimental: API may change before 1.0.
///
/// The largest accepted trust anchor in bytes, the trailing NUL included.
///
/// An RSA-4096 CA certificate is about 2 KiB of PEM; the cap keeps a wrong `include_str!` (a bundle, a log file) out of the image.
pub const MAX_TRUST_ANCHOR_BYTES: usize = 4096;

/// Experimental: API may change before 1.0.
///
/// Why a [`TrustAnchor`] was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrustAnchorError {
    /// The bytes do not end with the one NUL both TLS stacks need after a PEM text, or a NUL sits inside the text.
    Nul,
    /// The text is longer than [`MAX_TRUST_ANCHOR_BYTES`].
    TooLarge,
    /// The text is not ASCII.
    NotAscii,
    /// The text does not hold exactly one `CERTIFICATE` block: none, two (a bundle or a chain), an unfinished one, or a block of another kind such as a private key.
    NotOneCertificate,
    /// The certificate block is empty or holds a character outside base64.
    Body,
}

impl fmt::Display for TrustAnchorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TrustAnchorError::Nul => "trust anchor must end with exactly one NUL",
            TrustAnchorError::TooLarge => "trust anchor too large",
            TrustAnchorError::NotAscii => "trust anchor is not ASCII",
            TrustAnchorError::NotOneCertificate => {
                "trust anchor must hold exactly one PEM certificate"
            }
            TrustAnchorError::Body => "trust anchor certificate body is not base64",
        })
    }
}

impl core::error::Error for TrustAnchorError {}

/// Experimental: API may change before 1.0.
///
/// The one trust anchor of a TLS session (the DDI transport, the `mqtts://` session): one CA certificate as PEM, fixed when the image is built (ADR 027, fleet DDI profile §1).
///
/// The text is `'static`, so it comes from the image (`include_str!`), never from NVS, the portal or any other runtime input; no provisioning key for it exists.
/// [`from_pem`](Self::from_pem) refuses anything but exactly one `CERTIFICATE` block, so a CA bundle, a chain or a private key cannot become the anchor.
/// The shape check does not parse the certificate; the TLS stack does that at the first connect and fails closed.
///
/// `Debug` prints only the length.
///
/// ```
/// use juggler::tls::{TrustAnchor, TrustAnchorError};
///
/// const CA_PEM: &str = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n\0";
/// let anchor = TrustAnchor::from_pem(CA_PEM.as_bytes()).unwrap();
/// assert_eq!(anchor.pem_with_nul().len(), CA_PEM.len());
/// // In firmware: `TrustAnchor::from_pem(concat!(include_str!("ca.pem"), "\0").as_bytes())`.
/// assert_eq!(TrustAnchor::from_pem(b"no pem\0"), Err(TrustAnchorError::NotOneCertificate));
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TrustAnchor {
    pem: &'static CStr,
}

impl TrustAnchor {
    /// Experimental: API may change before 1.0.
    ///
    /// Takes one PEM CA certificate with one trailing NUL, as `concat!(include_str!("ca.pem"), "\0").as_bytes()` gives it.
    pub fn from_pem(pem_with_nul: &'static [u8]) -> Result<Self, TrustAnchorError> {
        if pem_with_nul.len() > MAX_TRUST_ANCHOR_BYTES {
            return Err(TrustAnchorError::TooLarge);
        }
        let pem = CStr::from_bytes_with_nul(pem_with_nul).map_err(|_| TrustAnchorError::Nul)?;
        let text = pem.to_bytes();
        if !text.is_ascii() {
            return Err(TrustAnchorError::NotAscii);
        }
        if count(text, PEM_BEGIN) != 1 {
            return Err(TrustAnchorError::NotOneCertificate);
        }
        let begin = find(text, PEM_BEGIN_CERTIFICATE).ok_or(TrustAnchorError::NotOneCertificate)?;
        let body_start = begin + PEM_BEGIN_CERTIFICATE.len();
        let body_len = find(&text[body_start..], PEM_END_CERTIFICATE)
            .ok_or(TrustAnchorError::NotOneCertificate)?;
        let body = &text[body_start..body_start + body_len];
        let tail = &text[body_start + body_len + PEM_END_CERTIFICATE.len()..];
        if !text[..begin].iter().all(u8::is_ascii_whitespace)
            || !tail.iter().all(u8::is_ascii_whitespace)
        {
            return Err(TrustAnchorError::NotOneCertificate);
        }
        let base64 = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
        if !body.iter().any(base64) || !body.iter().all(|b| base64(b) || b.is_ascii_whitespace()) {
            return Err(TrustAnchorError::Body);
        }
        Ok(Self { pem })
    }

    /// Experimental: API may change before 1.0.
    ///
    /// The PEM text with its trailing NUL, the form both mbedTLS front ends take.
    pub const fn pem_with_nul(&self) -> &'static [u8] {
        self.pem.to_bytes_with_nul()
    }

    /// Experimental: API may change before 1.0.
    ///
    /// The PEM text as a C string.
    pub const fn as_cstr(&self) -> &'static CStr {
        self.pem
    }
}

impl fmt::Debug for TrustAnchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TrustAnchor({} bytes)", self.pem_with_nul().len())
    }
}

/// The offset of the first `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// How often `needle` occurs in `haystack`.
fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

/// Experimental: API may change before 1.0.
///
/// Longest accepted server name in bytes, the length of the longest DNS name in text form.
///
/// Mbed TLS itself takes up to 255 (`MBEDTLS_SSL_MAX_HOST_NAME_LEN`).
pub const MAX_SERVER_NAME_BYTES: usize = 253;

/// Experimental: API may change before 1.0.
///
/// Why a [`ServerName`] was refused.
/// Carries no host text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ServerNameError {
    /// The host is empty.
    Empty,
    /// The host is a bracketed IPv6 literal; a certificate is verified against a DNS name or an IPv4 literal only.
    Ipv6Literal,
    /// The host is longer than [`MAX_SERVER_NAME_BYTES`].
    TooLong,
    /// A byte outside `[A-Za-z0-9.-]`: an interior NUL, whitespace, `:`, `/`, `@`, `_` or a non-ASCII character.
    ForbiddenChar,
}

impl fmt::Display for ServerNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ServerNameError::Empty => "TLS server name is empty",
            ServerNameError::Ipv6Literal => "TLS server name is an IPv6 literal",
            ServerNameError::TooLong => "TLS server name is too long",
            ServerNameError::ForbiddenChar => "TLS server name has a forbidden character",
        })
    }
}

impl core::error::Error for ServerNameError {}

/// Experimental: API may change before 1.0.
///
/// The name a TLS session verifies the server certificate against and sends as SNI: a NUL-terminated copy of the configured host (the host of the DDI base URL, or the MQTT broker host).
///
/// A DNS name or a dotted-decimal IPv4 literal passes unchanged, with no case change; whether a certificate verifies for an IPv4 literal is the TLS stack's decision (ADR 028, "Server address").
/// Not a secret: [`as_str`](Self::as_str) may be logged.
/// It holds a heap copy, so it exists only where `juggler` links `alloc` (the `tls`, the `ota-ddi` or the `std` feature).
///
/// # Examples
///
/// ```
/// use juggler::tls::{ServerName, ServerNameError};
///
/// let name = ServerName::new("ddi.example").unwrap();
/// assert_eq!(name.as_cstr().to_bytes_with_nul(), b"ddi.example\0");
/// assert_eq!(ServerName::new("[::1]"), Err(ServerNameError::Ipv6Literal));
/// assert_eq!(ServerName::new("ddi.example:443"), Err(ServerNameError::ForbiddenChar));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(any(test, feature = "ota-ddi", feature = "tls", feature = "std"))]
pub struct ServerName(CString);

#[cfg(any(test, feature = "ota-ddi", feature = "tls", feature = "std"))]
impl ServerName {
    /// Copies `host` when it is 1 to [`MAX_SERVER_NAME_BYTES`] bytes of `[A-Za-z0-9.-]`; anything else is refused, never trimmed.
    ///
    /// The checks run in the order of [`ServerNameError`]: empty, a leading `[`, the length, the characters.
    pub fn new(host: &str) -> Result<Self, ServerNameError> {
        if host.is_empty() {
            return Err(ServerNameError::Empty);
        }
        if host.starts_with('[') {
            return Err(ServerNameError::Ipv6Literal);
        }
        if host.len() > MAX_SERVER_NAME_BYTES {
            return Err(ServerNameError::TooLong);
        }
        if !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            return Err(ServerNameError::ForbiddenChar);
        }
        // The character check leaves no interior NUL, so this cannot fail.
        CString::new(host)
            .map(ServerName)
            .map_err(|_| ServerNameError::ForbiddenChar)
    }

    /// The name with its trailing NUL, the form a C TLS stack takes.
    pub fn as_cstr(&self) -> &CStr {
        &self.0
    }

    /// The name text, without the NUL.
    pub fn as_str(&self) -> &str {
        // `new` accepts ASCII only, so this is always the whole name.
        core::str::from_utf8(self.0.as_bytes()).unwrap_or_default()
    }
}

/// Experimental: API may change before 1.0.
///
/// Seconds since the Unix epoch of 2024-01-01T00:00:00Z; a wall clock at or after it counts as set.
///
/// ESP-IDF boots at 1970 until SNTP sets the clock, so any reading below this floor is not a date.
/// Every TLS connect applies the same floor first: the DDI transport through `juggler::ota::ddi::tls_clock_gate` (S2), the `mqtts://` session before each connect attempt.
pub const WALL_CLOCK_FLOOR_SECS: u64 = 1_704_067_200;

/// Experimental: API may change before 1.0.
///
/// Whether a wall clock reading counts as set: at or after [`WALL_CLOCK_FLOOR_SECS`].
///
/// ```
/// use juggler::tls::{clock_is_set, WALL_CLOCK_FLOOR_SECS};
///
/// assert!(!clock_is_set(0));
/// assert!(clock_is_set(WALL_CLOCK_FLOOR_SECS));
/// ```
pub const fn clock_is_set(secs_since_epoch: u64) -> bool {
    secs_since_epoch >= WALL_CLOCK_FLOOR_SECS
}

/// Experimental: API may change before 1.0.
///
/// A wall clock for a tier that has none of its own (esp-hal): one Unix time, handed in by the app when its time source answered, and the monotonic uptime at that moment.
///
/// [`now`](Self::now) adds the uptime that passed since; the tier stores the anchor and feeds its reading to the clock gate of every TLS connect ([`clock_is_set`]).
/// The anchor is only as good as its source: the gate rejects a clock that was never set, not a wrong one.
///
/// ```
/// use core::time::Duration;
/// use juggler::tls::WallClockAnchor;
///
/// let anchor = WallClockAnchor::new(1_800_000_000, Duration::from_secs(12));
/// assert_eq!(anchor.now(Duration::from_secs(12)), 1_800_000_000);
/// assert_eq!(anchor.now(Duration::from_secs(72)), 1_800_000_060);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallClockAnchor {
    unix_secs: u64,
    uptime: Duration,
}

impl WallClockAnchor {
    /// Experimental: API may change before 1.0.
    ///
    /// `unix_secs` is the seconds since the Unix epoch at the monotonic `uptime`.
    pub const fn new(unix_secs: u64, uptime: Duration) -> Self {
        Self { unix_secs, uptime }
    }

    /// Experimental: API may change before 1.0.
    ///
    /// The seconds since the Unix epoch at the monotonic `uptime`; an uptime before the anchor's reads as the anchor's own time, and the sum saturates.
    pub const fn now(&self, uptime: Duration) -> u64 {
        self.unix_secs
            .saturating_add(uptime.saturating_sub(self.uptime).as_secs())
    }
}

/// Experimental: API may change before 1.0.
///
/// The calendar time a tier hands to certificate verification: [`civil_time`] of a reading that counts as set ([`clock_is_set`]), `None` otherwise.
///
/// A tier's TLS stack reads the clock on its own during the handshake, after the gate of the connect; with this it sees no date for a clock that is unset or below the floor, so the certificate check fails closed.
///
/// ```
/// use juggler::tls::{certificate_time, civil_time, WALL_CLOCK_FLOOR_SECS};
///
/// assert_eq!(certificate_time(None), None);
/// assert_eq!(certificate_time(Some(WALL_CLOCK_FLOOR_SECS - 1)), None);
/// assert_eq!(
///     certificate_time(Some(WALL_CLOCK_FLOOR_SECS)),
///     civil_time(Some(WALL_CLOCK_FLOOR_SECS))
/// );
/// ```
pub fn certificate_time(unix_secs: Option<u64>) -> Option<CivilTime> {
    if !unix_secs.is_some_and(clock_is_set) {
        return None;
    }
    civil_time(unix_secs)
}

/// Experimental: API may change before 1.0.
///
/// A UTC calendar time in the field conventions of the C `struct tm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CivilTime {
    /// Seconds, 0 to 59.
    pub sec: u8,
    /// Minutes, 0 to 59.
    pub min: u8,
    /// Hours, 0 to 23.
    pub hour: u8,
    /// Day of the month, 1 to 31.
    pub mday: u8,
    /// Month, 0 (January) to 11.
    pub mon: u8,
    /// Years since 1900.
    pub year: i32,
    /// Day of the week, 0 (Sunday) to 6.
    pub wday: u8,
    /// Day of the year, 0 to 365.
    pub yday: u16,
}

/// Experimental: API may change before 1.0.
///
/// The last year [`civil_time`] accepts, the largest an X.509 GeneralizedTime can hold.
///
/// A larger year makes every certificate expired anyway, and it keeps `tm_year + 1900` in C `int` arithmetic far from signed overflow.
pub const MAX_CIVIL_YEAR: i64 = 9999;

/// Experimental: API may change before 1.0.
///
/// Maps a wall clock reading to a UTC calendar time, `None` for no reading or a year past [`MAX_CIVIL_YEAR`].
///
/// A TLS stack that reads the time as `None` can treat it as "expired and not yet valid", so an unset clock fails every certificate check.
///
/// ```
/// use juggler::tls::civil_time;
///
/// let time = civil_time(Some(0)).unwrap();
/// assert_eq!((time.year, time.mon, time.mday, time.wday), (70, 0, 1, 4));
/// assert_eq!(civil_time(None), None);
/// ```
pub fn civil_time(unix_secs: Option<u64>) -> Option<CivilTime> {
    const DAYS_BEFORE_MONTH: [u16; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

    let secs = unix_secs?;
    let days = i64::try_from(secs / 86_400).ok()?;
    let second_of_day = secs % 86_400;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let mday = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);

    if year > MAX_CIVIL_YEAR {
        return None;
    }

    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let mon = u8::try_from(month - 1).ok()?;
    let mday = u8::try_from(mday).ok()?;
    let yday =
        DAYS_BEFORE_MONTH[usize::from(mon)] + u16::from(mday - 1) + u16::from(leap && mon >= 2);

    Some(CivilTime {
        sec: u8::try_from(second_of_day % 60).ok()?,
        min: u8::try_from(second_of_day / 60 % 60).ok()?,
        hour: u8::try_from(second_of_day / 3_600).ok()?,
        mday,
        mon,
        year: i32::try_from(year - 1900).ok()?,
        wday: u8::try_from((days + 4) % 7).ok()?,
        yday,
    })
}

/// The CRL flags of `mbedtls/x509.h`, printed as one `crl`; the fleet uses no CRL.
const CRL_FLAGS: u32 = 0x10 | 0x20 | 0x400 | 0x2_0000 | 0x4_0000 | 0x8_0000;

/// Experimental: API may change before 1.0.
///
/// The certificate verify result of an Mbed TLS session (`mbedtls_ssl_get_verify_result`), the `MBEDTLS_X509_BADCERT_*` flags of `mbedtls/x509.h`.
///
/// `Display` (and `Debug`) write the flags in hex and by name, the text a tier logs after a failed handshake: `0x00000001 (expired)` for a passed notAfter, `0x00000200 (not_yet_valid)` for a notBefore still ahead, and `0xffffffff (no_verdict)` when verification ended without a verdict, which is what an unset wall clock gives.
/// Several flags are joined by `+` in ascending bit order; the CRL flags print as one `crl` and any bit `x509.h` does not define as one `unknown`.
///
/// # Examples
///
/// ```
/// use juggler::tls::VerifyResult;
///
/// let result = VerifyResult::new(VerifyResult::EXPIRED | VerifyResult::NAME_MISMATCH);
/// assert!(result.expired() && result.name_mismatch());
/// assert_eq!(result.to_string(), "0x00000005 (expired+name_mismatch)");
/// assert!(!VerifyResult::new(VerifyResult::NO_VERDICT).expired());
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct VerifyResult(u32);

impl VerifyResult {
    /// `MBEDTLS_X509_BADCERT_EXPIRED`: notAfter has passed.
    pub const EXPIRED: u32 = 0x01;
    /// `MBEDTLS_X509_BADCERT_REVOKED`.
    pub const REVOKED: u32 = 0x02;
    /// `MBEDTLS_X509_BADCERT_CN_MISMATCH`: the certificate does not name the server.
    pub const NAME_MISMATCH: u32 = 0x04;
    /// `MBEDTLS_X509_BADCERT_NOT_TRUSTED`: not signed by the trust anchor.
    pub const NOT_TRUSTED: u32 = 0x08;
    /// `MBEDTLS_X509_BADCERT_FUTURE`: notBefore is still ahead.
    pub const NOT_YET_VALID: u32 = 0x0200;
    /// Every bit set: verification ended with a fatal error before a verdict, as with an unset wall clock or a chain that is too long.
    pub const NO_VERDICT: u32 = u32::MAX;

    /// Wraps the flags as read from the TLS stack.
    pub const fn new(flags: u32) -> Self {
        VerifyResult(flags)
    }

    /// The flags as given.
    pub const fn flags(self) -> u32 {
        self.0
    }

    /// No flag is set: the certificate verified, or no verification ran yet.
    pub const fn is_clear(self) -> bool {
        self.0 == 0
    }

    /// The result is [`NO_VERDICT`](Self::NO_VERDICT); no single flag means anything then.
    pub const fn no_verdict(self) -> bool {
        self.0 == Self::NO_VERDICT
    }

    /// [`EXPIRED`](Self::EXPIRED) is set; `false` without a verdict.
    pub const fn expired(self) -> bool {
        self.has(Self::EXPIRED)
    }

    /// [`NOT_YET_VALID`](Self::NOT_YET_VALID) is set; `false` without a verdict.
    pub const fn not_yet_valid(self) -> bool {
        self.has(Self::NOT_YET_VALID)
    }

    /// [`NAME_MISMATCH`](Self::NAME_MISMATCH) is set; `false` without a verdict.
    pub const fn name_mismatch(self) -> bool {
        self.has(Self::NAME_MISMATCH)
    }

    /// [`NOT_TRUSTED`](Self::NOT_TRUSTED) is set; `false` without a verdict.
    pub const fn not_trusted(self) -> bool {
        self.has(Self::NOT_TRUSTED)
    }

    const fn has(self, flag: u32) -> bool {
        !self.no_verdict() && self.0 & flag != 0
    }
}

/// The name of one verify flag (`mbedtls/include/mbedtls/x509.h`).
const fn flag_name(bit: u32) -> &'static str {
    match bit {
        0x01 => "expired",
        0x02 => "revoked",
        0x04 => "name_mismatch",
        0x08 => "not_trusted",
        0x40 => "missing",
        0x80 => "skipped",
        0x100 => "other",
        0x200 => "not_yet_valid",
        0x800 => "key_usage",
        0x1000 => "ext_key_usage",
        0x2000 => "ns_cert_type",
        0x4000 => "bad_md",
        0x8000 => "bad_pk",
        0x1_0000 => "bad_key",
        _ if bit & CRL_FLAGS != 0 => "crl",
        _ => "unknown",
    }
}

impl fmt::Display for VerifyResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x} (", self.0)?;
        if self.is_clear() {
            f.write_str("none")?;
        } else if self.no_verdict() {
            f.write_str("no_verdict")?;
        } else {
            let (mut first, mut crl, mut unknown) = (true, false, false);
            for bit in (0..u32::BITS).map(|n| 1u32 << n) {
                if self.0 & bit == 0 {
                    continue;
                }
                let name = flag_name(bit);
                let repeated = match name {
                    "crl" => core::mem::replace(&mut crl, true),
                    "unknown" => core::mem::replace(&mut unknown, true),
                    _ => false,
                };
                if repeated {
                    continue;
                }
                if !first {
                    f.write_str("+")?;
                }
                first = false;
                f.write_str(name)?;
            }
        }
        f.write_str(")")
    }
}

impl fmt::Debug for VerifyResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A trust anchor for the host tests of other modules, the one certificate the tests below accept.
#[cfg(all(test, feature = "ota-ddi"))]
pub(crate) fn test_anchor() -> TrustAnchor {
    tests::anchor()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    /// A leaked `'static` copy of `text` plus the trailing NUL, standing in for `concat!(include_str!(..), "\0")`.
    fn leak(text: &str) -> &'static [u8] {
        let mut bytes: Vec<u8> = text.as_bytes().to_vec();
        bytes.push(0);
        bytes.leak()
    }

    const ONE: &str =
        "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIU\nAb+/9w==\n-----END CERTIFICATE-----\n";

    pub(super) fn anchor() -> TrustAnchor {
        TrustAnchor::from_pem(leak(ONE)).unwrap()
    }

    #[test]
    fn one_certificate_is_accepted() {
        let a = anchor();
        assert_eq!(a.pem_with_nul().last(), Some(&0));
        assert_eq!(a.as_cstr().to_bytes(), ONE.as_bytes());
        // CRLF line ends and surrounding blank lines are still one certificate.
        let crlf = format!("\r\n{}\r\n", ONE.replace('\n', "\r\n"));
        assert!(TrustAnchor::from_pem(leak(&crlf)).is_ok());
    }

    #[test]
    fn the_nul_rule() {
        assert_eq!(
            TrustAnchor::from_pem(ONE.as_bytes()),
            Err(TrustAnchorError::Nul)
        );
        let interior = format!("{ONE}\0{ONE}");
        assert_eq!(
            TrustAnchor::from_pem(leak(&interior)),
            Err(TrustAnchorError::Nul)
        );
        assert_eq!(TrustAnchor::from_pem(b""), Err(TrustAnchorError::Nul));
    }

    #[test]
    fn anything_but_one_certificate_is_refused() {
        let two = format!("{ONE}{ONE}");
        let with_key =
            format!("{ONE}-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n");
        let key_only = "-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n";
        let unfinished = "-----BEGIN CERTIFICATE-----\nMIIB\n";
        let leading = format!("subject=CN=lab\n{ONE}");
        let trailing = format!("{ONE}trailing text\n");
        for text in [
            "",
            "\n",
            two.as_str(),
            with_key.as_str(),
            key_only,
            unfinished,
            leading.as_str(),
            trailing.as_str(),
        ] {
            assert_eq!(
                TrustAnchor::from_pem(leak(text)),
                Err(TrustAnchorError::NotOneCertificate),
                "{text:?}"
            );
        }
    }

    #[test]
    fn body_size_and_charset() {
        let empty = "-----BEGIN CERTIFICATE-----\n\n-----END CERTIFICATE-----\n";
        assert_eq!(
            TrustAnchor::from_pem(leak(empty)),
            Err(TrustAnchorError::Body)
        );
        let bad = "-----BEGIN CERTIFICATE-----\nMI*B\n-----END CERTIFICATE-----\n";
        assert_eq!(
            TrustAnchor::from_pem(leak(bad)),
            Err(TrustAnchorError::Body)
        );
        let non_ascii = "-----BEGIN CERTIFICATE-----\nMIIBé\n-----END CERTIFICATE-----\n";
        assert_eq!(
            TrustAnchor::from_pem(leak(non_ascii)),
            Err(TrustAnchorError::NotAscii)
        );
        let mut big = String::from("-----BEGIN CERTIFICATE-----\n");
        while big.len() < MAX_TRUST_ANCHOR_BYTES {
            big.push_str("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n");
        }
        big.push_str("-----END CERTIFICATE-----\n");
        assert_eq!(
            TrustAnchor::from_pem(leak(&big)),
            Err(TrustAnchorError::TooLarge)
        );
    }

    #[test]
    fn debug_prints_only_the_length() {
        let text = format!("{:?}", anchor());
        assert_eq!(text, format!("TrustAnchor({} bytes)", ONE.len() + 1));
        assert!(!text.contains("MIIB"));
    }

    #[test]
    fn errors_display() {
        for e in [
            TrustAnchorError::Nul,
            TrustAnchorError::TooLarge,
            TrustAnchorError::NotAscii,
            TrustAnchorError::NotOneCertificate,
            TrustAnchorError::Body,
        ] {
            assert!(!format!("{e}").is_empty());
        }
    }

    #[test]
    fn a_dns_name_becomes_a_nul_terminated_copy() {
        let name = ServerName::new("ddi.example").unwrap();
        assert_eq!(name.as_cstr().to_bytes_with_nul(), b"ddi.example\0");
        assert_eq!(name.as_str(), "ddi.example");
    }

    #[test]
    fn the_case_of_a_name_is_kept() {
        assert_eq!(
            ServerName::new("DDI.Example").unwrap().as_str(),
            "DDI.Example"
        );
    }

    #[test]
    fn an_ipv4_literal_is_kept_verbatim() {
        let name = ServerName::new("192.168.1.10").unwrap();
        assert_eq!(name.as_cstr().to_bytes_with_nul(), b"192.168.1.10\0");
    }

    #[test]
    fn server_name_refusals_name_the_case() {
        use ServerNameError::*;
        for (bad, case) in [
            ("", Empty),
            ("[::1]", Ipv6Literal),
            ("[", Ipv6Literal),
            ("a\0b", ForbiddenChar),
            ("a b", ForbiddenChar),
            ("ddi.example:8443", ForbiddenChar),
            ("ddi.example/x", ForbiddenChar),
            ("u@ddi.example", ForbiddenChar),
            ("dd\u{fc}.example", ForbiddenChar),
            ("ddi_example", ForbiddenChar),
            ("::1", ForbiddenChar),
        ] {
            assert_eq!(ServerName::new(bad), Err(case), "{bad:?}");
        }
    }

    #[test]
    fn the_length_cap_is_253_bytes() {
        let at_cap = "a".repeat(MAX_SERVER_NAME_BYTES);
        assert_eq!(MAX_SERVER_NAME_BYTES, 253);
        assert_eq!(
            ServerName::new(&at_cap).unwrap().as_str().len(),
            MAX_SERVER_NAME_BYTES
        );
        let over = "a".repeat(MAX_SERVER_NAME_BYTES + 1);
        assert_eq!(ServerName::new(&over), Err(ServerNameError::TooLong));
        // The length is judged before the characters, as documented.
        let over_bad = " ".repeat(MAX_SERVER_NAME_BYTES + 1);
        assert_eq!(ServerName::new(&over_bad), Err(ServerNameError::TooLong));
    }

    #[test]
    fn server_name_errors_carry_no_host_text() {
        use ServerNameError::*;
        let mut seen: alloc::vec::Vec<String> = alloc::vec::Vec::new();
        for case in [Empty, Ipv6Literal, TooLong, ForbiddenChar] {
            let text = format!("{case}");
            assert!(!text.is_empty());
            assert!(!seen.contains(&text), "{text}");
            seen.push(text);
        }
    }
    #[test]
    fn the_wall_clock_counts_as_set_from_2024() {
        assert!(!clock_is_set(0));
        assert!(!clock_is_set(1_704_067_199));
        assert!(clock_is_set(1_704_067_200));
        assert!(clock_is_set(u64::MAX));
    }

    #[test]
    fn certificate_verification_gets_no_date_below_the_floor() {
        for unset in [None, Some(0), Some(WALL_CLOCK_FLOOR_SECS - 1)] {
            assert_eq!(certificate_time(unset), None, "{unset:?}");
        }
        for set in [WALL_CLOCK_FLOOR_SECS, WALL_CLOCK_FLOOR_SECS + 86_400] {
            assert_eq!(certificate_time(Some(set)), civil_time(Some(set)));
            assert!(certificate_time(Some(set)).is_some());
        }
    }

    #[test]
    fn wall_clock_anchor_follows_the_uptime() {
        let anchor = WallClockAnchor::new(WALL_CLOCK_FLOOR_SECS, Duration::from_millis(5_500));
        assert_eq!(
            anchor.now(Duration::from_millis(5_500)),
            WALL_CLOCK_FLOOR_SECS
        );
        assert_eq!(
            anchor.now(Duration::from_millis(6_499)),
            WALL_CLOCK_FLOOR_SECS
        );
        assert_eq!(
            anchor.now(Duration::from_millis(6_500)),
            WALL_CLOCK_FLOOR_SECS + 1
        );
        assert_eq!(
            anchor.now(Duration::from_secs(3_605)),
            WALL_CLOCK_FLOOR_SECS + 3_599
        );
        // An uptime before the anchor's, and an overflowing sum, never go backwards or wrap.
        assert_eq!(anchor.now(Duration::ZERO), WALL_CLOCK_FLOOR_SECS);
        let late = WallClockAnchor::new(u64::MAX - 1, Duration::ZERO);
        assert_eq!(late.now(Duration::from_secs(10)), u64::MAX);
        // An anchor below the floor still fails the gate: the gate judges the reading, not the source.
        let unset = WallClockAnchor::new(0, Duration::ZERO);
        assert!(!clock_is_set(unset.now(Duration::from_secs(60))));
    }

    fn civil(secs: u64) -> CivilTime {
        civil_time(Some(secs)).expect("representable")
    }

    #[test]
    fn the_epoch_is_a_thursday() {
        assert_eq!(
            civil(0),
            CivilTime {
                sec: 0,
                min: 0,
                hour: 0,
                mday: 1,
                mon: 0,
                year: 70,
                wday: 4,
                yday: 0
            }
        );
    }

    #[test]
    fn the_floor_is_the_first_monday_of_2024() {
        assert_eq!(
            civil(WALL_CLOCK_FLOOR_SECS),
            CivilTime {
                sec: 0,
                min: 0,
                hour: 0,
                mday: 1,
                mon: 0,
                year: 124,
                wday: 1,
                yday: 0
            }
        );
    }

    #[test]
    fn the_leap_day_of_2024() {
        let time = civil(1_709_164_800 + 86_399);
        assert_eq!((time.mon, time.mday, time.yday), (1, 29, 59));
        assert_eq!((time.hour, time.min, time.sec), (23, 59, 59));
        assert_eq!(time.wday, 4);
        let next = civil(1_709_164_800 + 86_400);
        assert_eq!((next.mon, next.mday, next.yday), (2, 1, 60));
    }

    #[test]
    fn the_year_2100_is_not_a_leap_year() {
        let feb_28 = civil(4_107_456_000);
        assert_eq!((feb_28.year, feb_28.mon, feb_28.mday), (200, 1, 28));
        let next = civil(4_107_456_000 + 86_400);
        assert_eq!((next.mon, next.mday, next.yday), (2, 1, 59));
    }

    #[test]
    fn the_last_second_of_a_year() {
        let time = civil(1_735_689_599);
        assert_eq!(
            (time.year, time.mon, time.mday, time.yday),
            (124, 11, 31, 365)
        );
        assert_eq!((time.hour, time.min, time.sec), (23, 59, 59));
    }

    #[test]
    fn a_year_beyond_tm_year_maps_to_none() {
        assert_eq!(civil_time(Some(u64::MAX)), None);
        assert_eq!(civil_time(Some(u64::MAX / 2)), None);
    }

    #[test]
    fn the_year_cap_is_exact() {
        let last = civil(253_402_300_799);
        assert_eq!((last.year, last.mon, last.mday), (9999 - 1900, 11, 31));
        assert_eq!((last.hour, last.min, last.sec), (23, 59, 59));
        assert_eq!(civil_time(Some(253_402_300_800)), None);
        assert_eq!(civil_time(Some(67_800_000_000_000_000)), None);
    }

    #[test]
    fn each_verify_flag_prints_its_name() {
        for (flags, text) in [
            (0x01, "0x00000001 (expired)"),
            (0x02, "0x00000002 (revoked)"),
            (0x04, "0x00000004 (name_mismatch)"),
            (0x08, "0x00000008 (not_trusted)"),
            (0x10, "0x00000010 (crl)"),
            (0x20, "0x00000020 (crl)"),
            (0x40, "0x00000040 (missing)"),
            (0x80, "0x00000080 (skipped)"),
            (0x100, "0x00000100 (other)"),
            (0x200, "0x00000200 (not_yet_valid)"),
            (0x400, "0x00000400 (crl)"),
            (0x800, "0x00000800 (key_usage)"),
            (0x1000, "0x00001000 (ext_key_usage)"),
            (0x2000, "0x00002000 (ns_cert_type)"),
            (0x4000, "0x00004000 (bad_md)"),
            (0x8000, "0x00008000 (bad_pk)"),
            (0x1_0000, "0x00010000 (bad_key)"),
            (0x2_0000, "0x00020000 (crl)"),
            (0x4_0000, "0x00040000 (crl)"),
            (0x8_0000, "0x00080000 (crl)"),
        ] {
            assert_eq!(format!("{}", VerifyResult::new(flags)), text);
        }
    }

    #[test]
    fn verify_flags_join_in_ascending_bit_order() {
        let both = VerifyResult::new(VerifyResult::EXPIRED | VerifyResult::NOT_YET_VALID);
        assert_eq!(format!("{both}"), "0x00000201 (expired+not_yet_valid)");
        assert_eq!(
            format!(
                "{}",
                VerifyResult::new(VerifyResult::NOT_TRUSTED | VerifyResult::NAME_MISMATCH)
            ),
            "0x0000000c (name_mismatch+not_trusted)"
        );
    }

    #[test]
    fn crl_and_unknown_flags_print_once() {
        assert_eq!(
            format!("{}", VerifyResult::new(0x10 | 0x20 | 0x400 | 0x8_0000)),
            "0x00080430 (crl)"
        );
        assert_eq!(
            format!("{}", VerifyResult::new(0x10_0000)),
            "0x00100000 (unknown)"
        );
        assert_eq!(
            format!("{}", VerifyResult::new(0x8000_0000 | 0x10_0000 | 0x01)),
            "0x80100001 (expired+unknown)"
        );
        assert_eq!(
            format!("{}", VerifyResult::new(0x01 | 0x10 | 0x200 | 0x400)),
            "0x00000611 (expired+crl+not_yet_valid)"
        );
    }

    #[test]
    fn a_clear_result_prints_none() {
        let clear = VerifyResult::new(0);
        assert!(clear.is_clear());
        assert!(!clear.no_verdict());
        assert!(!clear.expired() && !clear.not_yet_valid());
        assert!(!clear.name_mismatch() && !clear.not_trusted());
        assert_eq!(format!("{clear}"), "0x00000000 (none)");
    }

    #[test]
    fn no_verdict_is_not_every_flag_at_once() {
        let none = VerifyResult::new(VerifyResult::NO_VERDICT);
        assert_eq!(VerifyResult::NO_VERDICT, u32::MAX);
        assert!(none.no_verdict());
        assert!(!none.is_clear());
        assert!(!none.expired());
        assert!(!none.not_yet_valid());
        assert!(!none.name_mismatch());
        assert!(!none.not_trusted());
        assert_eq!(none.flags(), u32::MAX);
        assert_eq!(format!("{none}"), "0xffffffff (no_verdict)");
    }

    #[test]
    fn the_flag_readers_follow_their_bits() {
        assert!(VerifyResult::new(0x01).expired());
        assert!(VerifyResult::new(0x200).not_yet_valid());
        assert!(VerifyResult::new(0x04).name_mismatch());
        assert!(VerifyResult::new(0x08).not_trusted());
        let expired = VerifyResult::new(VerifyResult::EXPIRED);
        assert!(!expired.not_yet_valid() && !expired.name_mismatch() && !expired.not_trusted());
        assert!(!expired.is_clear() && !expired.no_verdict());
        assert_eq!(VerifyResult::REVOKED, 0x02);
    }

    #[test]
    fn debug_prints_the_display_text() {
        let expired = VerifyResult::new(VerifyResult::EXPIRED);
        assert_eq!(format!("{expired:?}"), format!("{expired}"));
    }

    /// The bench rule of S1c: one log line tells a passed notAfter, a notBefore still ahead and an unset clock apart.
    #[test]
    fn the_bench_tells_not_after_not_before_and_an_unset_clock_apart() {
        let not_after = format!("{}", VerifyResult::new(VerifyResult::EXPIRED));
        let not_before = format!("{}", VerifyResult::new(VerifyResult::NOT_YET_VALID));
        let unset_clock = format!("{}", VerifyResult::new(VerifyResult::NO_VERDICT));
        assert_eq!(not_after, "0x00000001 (expired)");
        assert_eq!(not_before, "0x00000200 (not_yet_valid)");
        assert_eq!(unset_clock, "0xffffffff (no_verdict)");
        assert_ne!(not_after, not_before);
        assert_ne!(not_after, unset_clock);
        assert_ne!(not_before, unset_clock);
        for text in [&not_after, &not_before] {
            assert!(!unset_clock.contains(text.split_once(' ').unwrap().1));
        }
    }
}
