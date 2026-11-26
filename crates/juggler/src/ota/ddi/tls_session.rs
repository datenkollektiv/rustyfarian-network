//! The pure part of a tier's DDI TLS session (ADR 028): the mapping of a failed TLS connect onto the transport errors.
//!
//! Nothing here performs TLS and nothing here names an Mbed TLS type; a tier's session code maps a [`TlsFailure`] with the two functions here.
//! The server name and the reading of the verify result are shared with the `mqtts://` session, so they live in `crate::tls` (`ServerName`, `VerifyResult`), re-exported from `ota::ddi`.
//! The rules are flat (ADR 023, below rung 1) so the host tests pin them.

use core::fmt;

use super::transport::DdiTransportError;
use crate::ota::OtaError;

/// Experimental: API may change before 1.0.
///
/// Why a TLS connect did not reach the request: every case a tier's session code can report before the first request byte.
///
/// None of them has an error variant of its own: the DDI machine sees an unreachable server and tries again ([`transport_error`](Self::transport_error), [`download_error`](Self::download_error)), and the tier logs the case by [`name`](Self::name).
/// A connect or handshake that timed out is not listed; it stays the transport's timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsFailure {
    /// The TLS stack has no entropy source, for example because the radio is off.
    NoEntropy,
    /// The application holds the one TLS stack instance.
    InstanceTaken,
    /// The configured host is no [`ServerName`].
    ServerName,
    /// The trust anchor or the session configuration was refused before any network I/O.
    Setup,
    /// The handshake failed: the certificate, the protocol or the connection.
    Handshake,
    /// The entropy source went away during the session.
    EntropyLost,
}

impl TlsFailure {
    /// Every case, in declaration order.
    pub const ALL: [TlsFailure; 6] = [
        TlsFailure::NoEntropy,
        TlsFailure::InstanceTaken,
        TlsFailure::ServerName,
        TlsFailure::Setup,
        TlsFailure::Handshake,
        TlsFailure::EntropyLost,
    ];

    /// The case's name in lower snake case, for the log.
    pub const fn name(self) -> &'static str {
        match self {
            TlsFailure::NoEntropy => "no_entropy",
            TlsFailure::InstanceTaken => "instance_taken",
            TlsFailure::ServerName => "server_name",
            TlsFailure::Setup => "setup",
            TlsFailure::Handshake => "handshake",
            TlsFailure::EntropyLost => "entropy_lost",
        }
    }

    /// The error of a DDI request whose TLS connect failed this way: [`DdiTransportError::ServerUnreachable`] for every case (fleet DDI profile: a failed handshake is an unreachable server).
    pub const fn transport_error(self) -> DdiTransportError {
        match self {
            TlsFailure::NoEntropy
            | TlsFailure::InstanceTaken
            | TlsFailure::ServerName
            | TlsFailure::Setup
            | TlsFailure::Handshake
            | TlsFailure::EntropyLost => DdiTransportError::ServerUnreachable,
        }
    }

    /// The error of an artifact download whose TLS connect failed this way: [`OtaError::ServerUnreachable`] for every case, which the download retry policy treats as transient.
    pub const fn download_error(self) -> OtaError {
        match self {
            TlsFailure::NoEntropy
            | TlsFailure::InstanceTaken
            | TlsFailure::ServerName
            | TlsFailure::Setup
            | TlsFailure::Handshake
            | TlsFailure::EntropyLost => OtaError::ServerUnreachable,
        }
    }
}

impl fmt::Display for TlsFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ota::ddi::{
        is_transient_download_error, ControllerId, DdiEndpoint, DdiTransportError, RequestOutcome,
    };
    use crate::ota::OtaError;
    use crate::tls::{ServerName, ServerNameError};
    use alloc::format;

    #[test]
    fn the_host_of_an_endpoint_is_a_server_name_unless_ipv6() {
        let id = ControllerId::parse("dev-1").unwrap();
        for (base, host) in [
            ("https://DDI.Example:8443/DEFAULT", "ddi.example"),
            ("https://192.168.1.10/DEFAULT", "192.168.1.10"),
        ] {
            let endpoint = DdiEndpoint::new(base, &id).unwrap();
            assert_eq!(
                ServerName::new(endpoint.host()).unwrap().as_str(),
                host,
                "{base}"
            );
        }
        let v6 = DdiEndpoint::new("https://[fd00::1]/t", &id).unwrap();
        assert_eq!(
            ServerName::new(v6.host()),
            Err(ServerNameError::Ipv6Literal)
        );
    }

    #[test]
    fn every_tls_failure_is_an_unreachable_server() {
        for failure in TlsFailure::ALL {
            assert_eq!(
                failure.transport_error(),
                DdiTransportError::ServerUnreachable,
                "{failure}"
            );
            assert_eq!(
                failure.transport_error().into_outcome(),
                Some(RequestOutcome::Unreachable),
                "{failure}"
            );
            assert_eq!(
                failure.download_error(),
                OtaError::ServerUnreachable,
                "{failure}"
            );
            assert!(
                is_transient_download_error(&failure.download_error()),
                "{failure}"
            );
        }
    }

    #[test]
    fn tls_failure_names_are_unique_lower_snake_case() {
        let names = TlsFailure::ALL.map(TlsFailure::name);
        assert_eq!(
            names,
            [
                "no_entropy",
                "instance_taken",
                "server_name",
                "setup",
                "handshake",
                "entropy_lost"
            ]
        );
        for (i, name) in names.iter().enumerate() {
            assert!(
                name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{name}"
            );
            assert!(!names[..i].contains(name), "{name}");
            assert_eq!(format!("{}", TlsFailure::ALL[i]), *name);
        }
    }

    #[test]
    fn all_lists_every_tls_failure_once() {
        for (i, failure) in TlsFailure::ALL.iter().enumerate() {
            let index = match failure {
                TlsFailure::NoEntropy => 0,
                TlsFailure::InstanceTaken => 1,
                TlsFailure::ServerName => 2,
                TlsFailure::Setup => 3,
                TlsFailure::Handshake => 4,
                TlsFailure::EntropyLost => 5,
            };
            assert_eq!(index, i);
        }
    }
}
