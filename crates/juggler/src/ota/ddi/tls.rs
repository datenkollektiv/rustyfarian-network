//! The TLS policy of a DDI transport (ADR 027, ADR 028): the one trust anchor, the security a base URL selects and the wall-clock gate before every TLS connect.
//!
//! Nothing here performs TLS; a tier's `DdiTransport` hands the [`TrustAnchor`] to its TLS stack and asks [`TransportSecurity::connect_gate`] before each connect.
//! The rules are flat functions (ADR 023, below rung 1) so the host tests pin them for both tiers.

use super::endpoint::Scheme;
use super::transport::DdiTransportError;
use crate::tls::{clock_is_set, TrustAnchor};

/// Experimental: API may change before 1.0.
///
/// How a DDI transport talks to its server, decided once from the base URL when the transport is built ([`select_security`]).
///
/// There is no way from [`Tls`](Self::Tls) to [`PlainHttp`](Self::PlainHttp): a failed TLS connect is an error, never a plain connect (ADR 027).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportSecurity {
    /// Plain `http://`, only in a build with the tier's `ota-ddi-insecure-http` lab feature.
    PlainHttp,
    /// `https://`: TLS 1.2 or later, the server certificate chain verified against this one anchor and the certificate matched against the host of the base URL.
    Tls(TrustAnchor),
}

impl TransportSecurity {
    /// Experimental: API may change before 1.0.
    ///
    /// The wall-clock gate a transport asks before every connect, reconnects included: plain HTTP always passes, TLS only with a set clock ([`tls_clock_gate`]).
    ///
    /// `wall_clock_secs` is the seconds since the Unix epoch, `None` when the tier has no clock source or it was never set.
    ///
    /// ```
    /// use juggler::ota::ddi::{DdiTransportError, TransportSecurity, WALL_CLOCK_FLOOR_SECS};
    ///
    /// assert_eq!(TransportSecurity::PlainHttp.connect_gate(None), Ok(()));
    /// # let anchor = juggler::ota::ddi::TrustAnchor::from_pem(
    /// #     b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n\0").unwrap();
    /// let tls = TransportSecurity::Tls(anchor);
    /// assert_eq!(tls.connect_gate(None), Err(DdiTransportError::ClockNotSet));
    /// assert_eq!(tls.connect_gate(Some(WALL_CLOCK_FLOOR_SECS)), Ok(()));
    /// ```
    pub const fn connect_gate(
        &self,
        wall_clock_secs: Option<u64>,
    ) -> Result<(), DdiTransportError> {
        match self {
            TransportSecurity::PlainHttp => Ok(()),
            TransportSecurity::Tls(_) => tls_clock_gate(wall_clock_secs),
        }
    }

    /// Experimental: API may change before 1.0.
    ///
    /// The trust anchor of a TLS transport, `None` for plain HTTP.
    pub const fn trust_anchor(&self) -> Option<TrustAnchor> {
        match self {
            TransportSecurity::PlainHttp => None,
            TransportSecurity::Tls(anchor) => Some(*anchor),
        }
    }
}

/// Experimental: API may change before 1.0.
///
/// The security rule of a DDI transport, applied to the scheme of the base URL when the transport is built.
///
/// - `https` needs a TLS stack in this build (`tls_available`), else [`DdiTransportError::TlsUnavailable`], and a trust anchor, else [`DdiTransportError::NoTrustAnchor`].
/// - `http` is accepted only when `plain_http_allowed` (the tier's `ota-ddi-insecure-http` lab feature), else [`DdiTransportError::InsecureHttp`]; a configured anchor is not used.
///
/// No input turns an `https` base URL into [`TransportSecurity::PlainHttp`], so a build with the lab feature still never falls back.
///
/// ```
/// use juggler::ota::ddi::{select_security, DdiTransportError, Scheme, TransportSecurity};
///
/// assert_eq!(select_security(Scheme::Http, false, true, None), Err(DdiTransportError::InsecureHttp));
/// assert_eq!(select_security(Scheme::Http, true, true, None), Ok(TransportSecurity::PlainHttp));
/// assert_eq!(select_security(Scheme::Https, true, true, None), Err(DdiTransportError::NoTrustAnchor));
/// assert_eq!(select_security(Scheme::Https, true, false, None), Err(DdiTransportError::TlsUnavailable));
/// ```
pub const fn select_security(
    scheme: Scheme,
    plain_http_allowed: bool,
    tls_available: bool,
    trust_anchor: Option<TrustAnchor>,
) -> Result<TransportSecurity, DdiTransportError> {
    match (scheme, trust_anchor) {
        (Scheme::Https, _) if !tls_available => Err(DdiTransportError::TlsUnavailable),
        (Scheme::Https, None) => Err(DdiTransportError::NoTrustAnchor),
        (Scheme::Https, Some(anchor)) => Ok(TransportSecurity::Tls(anchor)),
        (Scheme::Http, _) if plain_http_allowed => Ok(TransportSecurity::PlainHttp),
        (Scheme::Http, _) => Err(DdiTransportError::InsecureHttp),
    }
}

/// Experimental: API may change before 1.0.
///
/// The wall-clock gate of a TLS connect (S2): certificate validity needs a date, so a connect is refused with [`DdiTransportError::ClockNotSet`] until the clock is set and at or after [`WALL_CLOCK_FLOOR_SECS`](super::WALL_CLOCK_FLOOR_SECS).
///
/// The gate fails closed: `None` (no clock source, or never set) is refused like a reading below the floor.
/// The floor only rejects a clock that was never set; a wrong clock above it is the TLS stack's validity check to catch (ADR 027 residual risk).
///
/// ```
/// use juggler::ota::ddi::{tls_clock_gate, DdiTransportError, WALL_CLOCK_FLOOR_SECS};
///
/// assert_eq!(tls_clock_gate(None), Err(DdiTransportError::ClockNotSet));
/// assert_eq!(tls_clock_gate(Some(0)), Err(DdiTransportError::ClockNotSet));
/// assert_eq!(tls_clock_gate(Some(WALL_CLOCK_FLOOR_SECS)), Ok(()));
/// ```
pub const fn tls_clock_gate(wall_clock_secs: Option<u64>) -> Result<(), DdiTransportError> {
    match wall_clock_secs {
        Some(secs) if clock_is_set(secs) => Ok(()),
        _ => Err(DdiTransportError::ClockNotSet),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ota::ddi::WALL_CLOCK_FLOOR_SECS;
    use crate::tls::test_anchor as anchor;

    /// Every input of the security rule: 2 schemes x lab feature x TLS stack x anchor.
    #[test]
    fn security_rule_table() {
        let a = Some(anchor());
        for plain in [false, true] {
            for tls in [false, true] {
                for anchor in [None, a] {
                    let https = select_security(Scheme::Https, plain, tls, anchor);
                    let expected = match (tls, anchor) {
                        (false, _) => Err(DdiTransportError::TlsUnavailable),
                        (true, None) => Err(DdiTransportError::NoTrustAnchor),
                        (true, Some(anchor)) => Ok(TransportSecurity::Tls(anchor)),
                    };
                    assert_eq!(https, expected, "https {plain} {tls} {anchor:?}");

                    let http = select_security(Scheme::Http, plain, tls, anchor);
                    let expected = if plain {
                        Ok(TransportSecurity::PlainHttp)
                    } else {
                        Err(DdiTransportError::InsecureHttp)
                    };
                    assert_eq!(http, expected, "http {plain} {tls} {anchor:?}");
                }
            }
        }
    }

    /// The no-fallback rule: whatever the build allows, an `https` base URL never selects plain HTTP.
    #[test]
    fn https_never_selects_plain_http() {
        for plain in [false, true] {
            for tls in [false, true] {
                for anchor in [None, Some(anchor())] {
                    assert_ne!(
                        select_security(Scheme::Https, plain, tls, anchor),
                        Ok(TransportSecurity::PlainHttp)
                    );
                }
            }
        }
    }

    #[test]
    fn clock_gate_fails_closed() {
        for unset in [None, Some(0), Some(1), Some(WALL_CLOCK_FLOOR_SECS - 1)] {
            assert_eq!(
                tls_clock_gate(unset),
                Err(DdiTransportError::ClockNotSet),
                "{unset:?}"
            );
        }
        for set in [WALL_CLOCK_FLOOR_SECS, WALL_CLOCK_FLOOR_SECS + 1, u64::MAX] {
            assert_eq!(tls_clock_gate(Some(set)), Ok(()));
        }
    }

    #[test]
    fn connect_gate_applies_the_clock_to_tls_only() {
        let tls = TransportSecurity::Tls(anchor());
        assert_eq!(tls.connect_gate(None), Err(DdiTransportError::ClockNotSet));
        assert_eq!(
            tls.connect_gate(Some(0)),
            Err(DdiTransportError::ClockNotSet)
        );
        assert_eq!(tls.connect_gate(Some(WALL_CLOCK_FLOOR_SECS)), Ok(()));
        assert_eq!(TransportSecurity::PlainHttp.connect_gate(None), Ok(()));
        assert_eq!(TransportSecurity::PlainHttp.connect_gate(Some(0)), Ok(()));
        assert_eq!(tls.trust_anchor(), Some(anchor()));
        assert_eq!(TransportSecurity::PlainHttp.trust_anchor(), None);
    }
}
