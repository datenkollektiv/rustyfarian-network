//! The rules of an SNTP wall clock that both the esp-hal examples and any other time source share: the NTP server spec and the plausibility of an answer.
//!
//! The esp-hal tier has no wall clock of its own; an app asks an NTP server and hands the Unix time to the TLS stack (ADR 028).
//! The UDP exchange stays in the firmware (the examples use `sntpc`); this module holds only the parts that need no socket, so the host tests pin them.
//! The era and fraction arithmetic of the NTP wire format belongs to `sntpc`, which hands over Unix seconds.
//! An answer counts only inside [`WALL_CLOCK_FLOOR_SECS`, [`WALL_CLOCK_CEILING_SECS`]): the ceiling is the end of NTP era 0 (2036-02-07), so a broken answer that `sntpc` decodes into era 1 never sets the clock.
//! Every SNTP client built on this module must be revisited before 2036.

use core::fmt;
use core::net::Ipv4Addr;

use crate::tls::{clock_is_set, WALL_CLOCK_FLOOR_SECS};

/// Experimental: API may change before 1.0.
///
/// The NTP server of a build that names none: the pool the ESP-IDF SNTP client uses by default.
pub const DEFAULT_NTP_SERVER: &str = "pool.ntp.org";

/// Experimental: API may change before 1.0.
///
/// The UDP port of NTP, used when a server spec names none.
pub const DEFAULT_NTP_PORT: u16 = 123;

/// Experimental: API may change before 1.0.
///
/// The first Unix second an NTP answer is refused at: 2036-02-07T06:28:16Z, where NTP era 0 ends (2^32 seconds after 1900-01-01).
///
/// Before that date every answer in era 1 is a broken one, for example a transmit timestamp before 1970 that `sntpc` moves into the next era; it would set the clock decades ahead and make every valid certificate look expired.
/// The bound turns into a limit in 2036, when the clients built on this module must move it.
pub const WALL_CLOCK_CEILING_SECS: u64 = 2_085_978_496;

/// The longest DNS name, in bytes without a trailing dot (RFC 1035).
const MAX_HOST_BYTES: usize = 253;

/// The longest DNS label, in bytes.
const MAX_LABEL_BYTES: usize = 63;

/// Experimental: API may change before 1.0.
///
/// The host part of an [`NtpServer`]: an IPv4 literal, used as it is, or a DNS name to resolve for A records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NtpHost<'a> {
    /// An IPv4 literal.
    Ip(Ipv4Addr),
    /// A DNS name, validated as host name labels.
    Name(&'a str),
}

/// Experimental: API may change before 1.0.
///
/// Why an NTP server spec was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NtpServerError {
    /// The spec or its host part is empty.
    Empty,
    /// An IPv6 literal (`[` or more than one `:`); only IPv4 and names are supported.
    Ipv6Unsupported,
    /// The port after the colon is not a number from 1 to 65535.
    InvalidPort,
    /// The host is neither an IPv4 literal nor a valid DNS name.
    InvalidHost,
}

impl fmt::Display for NtpServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "the NTP server is empty",
            Self::Ipv6Unsupported => "IPv6 NTP servers are not supported",
            Self::InvalidPort => "the NTP port is not a number from 1 to 65535",
            Self::InvalidHost => "the NTP host is neither an IPv4 literal nor a DNS name",
        })
    }
}

/// Experimental: API may change before 1.0.
///
/// An NTP server as `host` or `host:port`, parsed and validated; the port defaults to [`DEFAULT_NTP_PORT`].
///
/// ```
/// use juggler::sntp::{NtpHost, NtpServer};
///
/// let server = NtpServer::parse("pool.ntp.org").unwrap();
/// assert_eq!(server.host, NtpHost::Name("pool.ntp.org"));
/// assert_eq!(server.port, 123);
///
/// let server = NtpServer::parse("192.0.2.7:1123").unwrap();
/// assert_eq!(server.port, 1123);
/// assert!(NtpServer::parse("").is_err());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtpServer<'a> {
    /// The host to query.
    pub host: NtpHost<'a>,
    /// The UDP port.
    pub port: u16,
}

impl<'a> NtpServer<'a> {
    /// Experimental: API may change before 1.0.
    ///
    /// Parses `host` or `host:port`; surrounding whitespace, a trailing dot, an IPv6 literal and a port of 0 are refused.
    pub fn parse(spec: &'a str) -> Result<Self, NtpServerError> {
        if spec.is_empty() {
            return Err(NtpServerError::Empty);
        }
        if spec.starts_with('[') || spec.bytes().filter(|b| *b == b':').count() > 1 {
            return Err(NtpServerError::Ipv6Unsupported);
        }
        let (host, port) = match spec.split_once(':') {
            Some((host, port)) => (host, parse_port(port)?),
            None => (spec, DEFAULT_NTP_PORT),
        };
        Ok(Self {
            host: parse_host(host)?,
            port,
        })
    }
}

impl fmt::Display for NtpServer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.host {
            NtpHost::Ip(ip) => write!(f, "{ip}:{}", self.port),
            NtpHost::Name(name) => write!(f, "{name}:{}", self.port),
        }
    }
}

fn parse_port(text: &str) -> Result<u16, NtpServerError> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(NtpServerError::InvalidPort);
    }
    text.parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(NtpServerError::InvalidPort)
}

fn parse_host(host: &str) -> Result<NtpHost<'_>, NtpServerError> {
    if host.is_empty() {
        return Err(NtpServerError::Empty);
    }
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        // Digits and dots only: it must be a whole dotted quad, never a name.
        return host
            .parse::<Ipv4Addr>()
            .map(NtpHost::Ip)
            .map_err(|_| NtpServerError::InvalidHost);
    }
    if host.len() > MAX_HOST_BYTES {
        return Err(NtpServerError::InvalidHost);
    }
    let labels_ok = host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= MAX_LABEL_BYTES
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    if labels_ok {
        Ok(NtpHost::Name(host))
    } else {
        Err(NtpServerError::InvalidHost)
    }
}

/// Experimental: API may change before 1.0.
///
/// An NTP answer that cannot be a date: it lies before [`WALL_CLOCK_FLOOR_SECS`] or at or after [`WALL_CLOCK_CEILING_SECS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImplausibleTime {
    /// The refused Unix time in seconds.
    pub unix_secs: u64,
}

impl fmt::Display for ImplausibleTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the server answered {} s since the epoch, outside [{WALL_CLOCK_FLOOR_SECS}, {WALL_CLOCK_CEILING_SECS}) s",
            self.unix_secs
        )
    }
}

/// Experimental: API may change before 1.0.
///
/// Accepts an NTP answer as a wall clock reading when it is at or after [`WALL_CLOCK_FLOOR_SECS`] ([`clock_is_set`]) and before [`WALL_CLOCK_CEILING_SECS`].
///
/// ```
/// use juggler::sntp::{check_ntp_time, WALL_CLOCK_CEILING_SECS};
/// use juggler::tls::WALL_CLOCK_FLOOR_SECS;
///
/// assert_eq!(check_ntp_time(WALL_CLOCK_FLOOR_SECS), Ok(WALL_CLOCK_FLOOR_SECS));
/// assert!(check_ntp_time(0).is_err());
/// assert!(check_ntp_time(WALL_CLOCK_CEILING_SECS).is_err());
/// ```
pub fn check_ntp_time(unix_secs: u64) -> Result<u64, ImplausibleTime> {
    if clock_is_set(unix_secs) && unix_secs < WALL_CLOCK_CEILING_SECS {
        Ok(unix_secs)
    } else {
        Err(ImplausibleTime { unix_secs })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn ok(spec: &str) -> NtpServer<'_> {
        NtpServer::parse(spec).unwrap()
    }

    #[test]
    fn name_defaults_to_port_123() {
        let s = ok("pool.ntp.org");
        assert_eq!(s.host, NtpHost::Name("pool.ntp.org"));
        assert_eq!(s.port, 123);
    }

    #[test]
    fn default_server_parses() {
        assert_eq!(ok(DEFAULT_NTP_SERVER).host, NtpHost::Name("pool.ntp.org"));
    }

    #[test]
    fn name_with_port() {
        let s = ok("time.example:1123");
        assert_eq!(s.host, NtpHost::Name("time.example"));
        assert_eq!(s.port, 1123);
    }

    #[test]
    fn ipv4_literal_is_used_as_is() {
        let s = ok("192.0.2.7");
        assert_eq!(s.host, NtpHost::Ip(Ipv4Addr::new(192, 0, 2, 7)));
        assert_eq!(s.port, 123);
        assert_eq!(ok("192.0.2.7:4000").port, 4000);
    }

    #[test]
    fn single_label_and_digit_leading_names_are_names() {
        assert_eq!(ok("ntp").host, NtpHost::Name("ntp"));
        assert_eq!(ok("0.pool.ntp.org").host, NtpHost::Name("0.pool.ntp.org"));
        assert_eq!(ok("a-b.c1").host, NtpHost::Name("a-b.c1"));
    }

    #[test]
    fn port_bounds() {
        assert_eq!(ok("h:1").port, 1);
        assert_eq!(ok("h:65535").port, 65535);
        for bad in ["h:0", "h:65536", "h:", "h:-1", "h:+1", "h:12a", "h: 1"] {
            assert_eq!(
                NtpServer::parse(bad),
                Err(NtpServerError::InvalidPort),
                "{bad}"
            );
        }
    }

    #[test]
    fn empty_inputs() {
        assert_eq!(NtpServer::parse(""), Err(NtpServerError::Empty));
        assert_eq!(NtpServer::parse(":123"), Err(NtpServerError::Empty));
    }

    #[test]
    fn ipv6_is_refused() {
        for bad in ["[::1]:123", "[::1]", "::1", "2001:db8::1", "a:1:2"] {
            assert_eq!(
                NtpServer::parse(bad),
                Err(NtpServerError::Ipv6Unsupported),
                "{bad}"
            );
        }
    }

    #[test]
    fn malformed_hosts_are_refused() {
        for bad in [
            "1.2.3",
            "999.1.1.1",
            "1.2.3.4.5",
            "1.2.3.4.",
            "pool.ntp.org.",
            ".pool",
            "a..b",
            "-a.b",
            "a-.b",
            "a b",
            " pool.ntp.org",
            "pool.ntp.org ",
            "poöl.org",
            "pool_ntp.org",
            "pool/ntp.org",
            "http://pool.ntp.org",
        ] {
            assert!(NtpServer::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn label_and_name_length_limits() {
        let label63 = "a".repeat(63);
        let label64 = "a".repeat(64);
        assert!(NtpServer::parse(&label63).is_ok());
        assert_eq!(NtpServer::parse(&label64), Err(NtpServerError::InvalidHost));
        let name253 = [label63.as_str(), &label63, &label63, &"a".repeat(61)].join(".");
        assert_eq!(name253.len(), 253);
        assert!(NtpServer::parse(&name253).is_ok());
        let name254 = [label63.as_str(), &label63, &label63, &"a".repeat(62)].join(".");
        assert_eq!(NtpServer::parse(&name254), Err(NtpServerError::InvalidHost));
    }

    #[test]
    fn display_shows_host_and_port() {
        assert_eq!(ok("pool.ntp.org").to_string(), "pool.ntp.org:123");
        assert_eq!(ok("192.0.2.7:99").to_string(), "192.0.2.7:99");
    }

    #[test]
    fn floor_decides_plausibility() {
        assert_eq!(
            check_ntp_time(WALL_CLOCK_FLOOR_SECS),
            Ok(WALL_CLOCK_FLOOR_SECS)
        );
        assert_eq!(
            check_ntp_time(WALL_CLOCK_FLOOR_SECS - 1),
            Err(ImplausibleTime {
                unix_secs: WALL_CLOCK_FLOOR_SECS - 1
            })
        );
        assert!(check_ntp_time(0).is_err());
    }

    #[test]
    fn ceiling_is_the_end_of_ntp_era_0() {
        assert_eq!(WALL_CLOCK_CEILING_SECS, (1u64 << 32) - 2_208_988_800);
        assert_eq!(WALL_CLOCK_CEILING_SECS, 2_085_978_496);
    }

    #[test]
    fn ceiling_refuses_an_era_1_answer() {
        assert_eq!(
            check_ntp_time(WALL_CLOCK_CEILING_SECS - 1),
            Ok(WALL_CLOCK_CEILING_SECS - 1)
        );
        assert_eq!(
            check_ntp_time(WALL_CLOCK_CEILING_SECS),
            Err(ImplausibleTime {
                unix_secs: WALL_CLOCK_CEILING_SECS
            })
        );
        assert!(check_ntp_time(WALL_CLOCK_CEILING_SECS + 1_000).is_err());
        assert!(check_ntp_time(u64::MAX).is_err());
    }

    #[test]
    fn errors_display() {
        assert!(!NtpServerError::InvalidPort.to_string().is_empty());
        assert!(ImplausibleTime { unix_secs: 5 }.to_string().contains('5'));
    }
}
