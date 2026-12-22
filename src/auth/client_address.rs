//! The address every limit counts a request under.
//!
//! Behind a reverse proxy or Cloudflare Tunnel the TCP peer is the proxy, so
//! the real client is read from one configured header, and only when the peer
//! is a trusted proxy. Every other request is counted by its TCP peer.
use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{HeaderMap, request::Parts},
};
use std::{
    convert::Infallible,
    net::{IpAddr, SocketAddr},
};

pub const CF_CONNECTING_IP: &str = "cf-connecting-ip";
pub const X_FORWARDED_FOR: &str = "x-forwarded-for";

/// The only headers a deployment may name as the client address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientHeader {
    CfConnectingIp,
    XForwardedFor,
}

impl ClientHeader {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            CF_CONNECTING_IP => Some(Self::CfConnectingIp),
            X_FORWARDED_FOR => Some(Self::XForwardedFor),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::CfConnectingIp => CF_CONNECTING_IP,
            Self::XForwardedFor => X_FORWARDED_FOR,
        }
    }
}

/// A network of trusted proxy addresses, as an address and a prefix length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustedRange {
    network: u128,
    width: u8,
    prefix: u8,
}

impl TrustedRange {
    /// Accepts `ADDR` or `ADDR/PREFIX`. A range covering every address (`/0`) is refused.
    pub fn parse(text: &str) -> Result<Self, String> {
        let invalid = || format!("invalid trusted proxy address: {text}");
        let (address_text, prefix_text) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let address: IpAddr = address_text.parse().map_err(|_| invalid())?;
        if prefix_text.is_some() && matches!(address, IpAddr::V6(a) if a.to_ipv4_mapped().is_some())
        {
            return Err(invalid());
        }
        let address = normalize(address);
        let (bits, width) = bits(address);
        let prefix = match prefix_text {
            None => width,
            Some(prefix) => prefix
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= width)
                .ok_or_else(invalid)?,
        };
        if prefix == 0 {
            return Err(format!(
                "trusted proxy {text} covers every address; name the proxy address instead"
            ));
        }
        Ok(Self {
            network: bits & mask(width, prefix),
            width,
            prefix,
        })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let (bits, width) = bits(normalize(ip));
        width == self.width && (bits ^ self.network) & mask(width, self.prefix) == 0
    }
}

/// The mask keeping the top `prefix` bits of a `width`-bit address. `prefix` is at least 1.
fn mask(width: u8, prefix: u8) -> u128 {
    let all = if width == 32 {
        u128::from(u32::MAX)
    } else {
        u128::MAX
    };
    let host = width - prefix;
    if host == 0 {
        all
    } else {
        all & !((1u128 << host) - 1)
    }
}

fn bits(ip: IpAddr) -> (u128, u8) {
    match ip {
        IpAddr::V4(address) => (u128::from(u32::from(address)), 32),
        IpAddr::V6(address) => (u128::from(address), 128),
    }
}

/// IPv4-mapped IPv6 addresses count as the IPv4 address they carry.
pub fn normalize(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(address) => address
            .to_ipv4_mapped()
            .map_or(IpAddr::V6(address), IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

/// The key a limit stores: IPv4 as written, IPv6 by its /64, as Emu counts them.
pub fn limit_key(ip: IpAddr) -> String {
    match normalize(ip) {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => {
            let s = address.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

/// The trusted proxies and the header they set. Empty means no header is read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyTrust {
    pub ranges: Vec<TrustedRange>,
    pub header: Option<ClientHeader>,
}

impl ProxyTrust {
    fn trusts(&self, ip: IpAddr) -> bool {
        self.header.is_some() && self.ranges.iter().any(|range| range.contains(ip))
    }
}

fn parse_ip(text: &str) -> Option<IpAddr> {
    text.parse::<IpAddr>().ok().map(normalize)
}

/// One `X-Forwarded-For` entry. Some proxies append the port as well.
fn parse_hop(text: &str) -> Option<IpAddr> {
    let text = text.trim();
    let bracketed = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    parse_ip(bracketed.unwrap_or(text)).or_else(|| {
        text.parse::<SocketAddr>()
            .ok()
            .map(|address| normalize(address.ip()))
    })
}

/// The client named by the header, or `None` when it is missing, repeated, or invalid.
fn forwarded(header: ClientHeader, headers: &HeaderMap, trust: &ProxyTrust) -> Option<IpAddr> {
    match header {
        ClientHeader::CfConnectingIp => {
            let mut values = headers.get_all(CF_CONNECTING_IP).iter();
            let value = values.next()?;
            if values.next().is_some() {
                return None;
            }
            parse_ip(value.to_str().ok()?)
        }
        ClientHeader::XForwardedFor => {
            // Every hop appends its peer, so read from the right and stop at
            // the first address that is not our proxy. Whatever is left of it
            // came from the visitor and is never read.
            for value in headers.get_all(X_FORWARDED_FOR).iter().rev() {
                for part in value.to_str().ok()?.rsplit(',') {
                    let ip = parse_hop(part)?;
                    if !trust.trusts(ip) {
                        return Some(ip);
                    }
                }
            }
            None
        }
    }
}

/// The key for one request. Falls back to the TCP peer whenever the header
/// cannot be used, and never to an unlimited source.
pub fn client_key(trust: &ProxyTrust, peer: Option<IpAddr>, headers: &HeaderMap) -> String {
    let Some(peer) = peer else {
        return "unknown".into();
    };
    let peer = normalize(peer);
    let client = match trust.header {
        Some(header) if trust.trusts(peer) => forwarded(header, headers, trust).unwrap_or(peer),
        _ => peer,
    };
    limit_key(client)
}

/// The limit key of a request, from its extensions and headers.
pub fn key_from_request(extensions: &axum::http::Extensions, headers: &HeaderMap) -> String {
    let trust = extensions.get::<ProxyTrust>().cloned().unwrap_or_default();
    let peer = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip());
    client_key(&trust, peer, headers)
}

/// The client address for a request. Sign-in, setup, invites, password change,
/// linking and audit all use this one value.
pub struct ClientAddress(pub String);

impl<S: Send + Sync> FromRequestParts<S> for ClientAddress {
    type Rejection = Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(key_from_request(&parts.extensions, &parts.headers)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn trust(ranges: &[&str], header: ClientHeader) -> ProxyTrust {
        ProxyTrust {
            ranges: ranges
                .iter()
                .map(|r| TrustedRange::parse(r).unwrap())
                .collect(),
            header: Some(header),
        }
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn ranges_match_and_zero_prefix_is_refused() {
        let range = TrustedRange::parse("10.0.0.0/8").unwrap();
        assert!(range.contains(ip("10.200.1.1")));
        assert!(!range.contains(ip("11.0.0.1")));
        assert!(
            TrustedRange::parse("127.0.0.1")
                .unwrap()
                .contains(ip("127.0.0.1"))
        );
        assert!(
            !TrustedRange::parse("127.0.0.1")
                .unwrap()
                .contains(ip("127.0.0.2"))
        );
        assert!(TrustedRange::parse("0.0.0.0/0").is_err());
        assert!(TrustedRange::parse("::/0").is_err());
        assert!(TrustedRange::parse("10.0.0.0/33").is_err());
        assert!(TrustedRange::parse("::ffff:10.0.0.1/120").is_err());
        assert!(TrustedRange::parse("not-an-address").is_err());
        let v6 = TrustedRange::parse("2001:db8::/32").unwrap();
        assert!(v6.contains(ip("2001:db8:1::5")));
        assert!(!v6.contains(ip("10.0.0.1")));
    }

    #[test]
    fn keys_count_ipv4_mapped_as_ipv4_and_ipv6_by_slash_64() {
        assert_eq!(limit_key(ip("::ffff:203.0.113.9")), "203.0.113.9");
        assert_eq!(limit_key(ip("203.0.113.9")), "203.0.113.9");
        assert_eq!(limit_key(ip("2001:db8:1:2:aaaa::1")), "2001:db8:1:2::/64");
        assert_eq!(limit_key(ip("2001:db8:1:2:bbbb::9")), "2001:db8:1:2::/64");
        assert_ne!(limit_key(ip("2001:db8:1:3::1")), "2001:db8:1:2::/64");
    }

    #[test]
    fn header_rules_for_cloudflare() {
        let t = trust(&["127.0.0.1"], ClientHeader::CfConnectingIp);
        let peer = Some(ip("127.0.0.1"));
        let cases: Vec<(&str, HeaderMap, &str)> = vec![
            (
                "one valid address",
                headers(&[("cf-connecting-ip", "203.0.113.7")]),
                "203.0.113.7",
            ),
            (
                "mapped address",
                headers(&[("cf-connecting-ip", "::ffff:203.0.113.7")]),
                "203.0.113.7",
            ),
            ("missing", HeaderMap::new(), "127.0.0.1"),
            (
                "repeated",
                headers(&[
                    ("cf-connecting-ip", "203.0.113.7"),
                    ("cf-connecting-ip", "203.0.113.8"),
                ]),
                "127.0.0.1",
            ),
            (
                "invalid",
                headers(&[("cf-connecting-ip", "203.0.113.999")]),
                "127.0.0.1",
            ),
            ("empty", headers(&[("cf-connecting-ip", "")]), "127.0.0.1"),
        ];
        for (label, map, expected) in cases {
            assert_eq!(client_key(&t, peer, &map), expected, "{label}");
        }
    }

    #[test]
    fn header_rules_for_forwarded_for() {
        let t = trust(&["127.0.0.1", "::1"], ClientHeader::XForwardedFor);
        let peer = Some(ip("127.0.0.1"));
        let cases: Vec<(&str, HeaderMap, &str)> = vec![
            (
                "single client",
                headers(&[("x-forwarded-for", "203.0.113.7")]),
                "203.0.113.7",
            ),
            (
                "walks from the right past trusted hops",
                headers(&[("x-forwarded-for", "198.51.100.1, 203.0.113.7, 127.0.0.1")]),
                "203.0.113.7",
            ),
            (
                "joins repeated headers in order",
                headers(&[
                    ("x-forwarded-for", "198.51.100.1"),
                    ("x-forwarded-for", "203.0.113.7"),
                ]),
                "203.0.113.7",
            ),
            (
                "client spoofed prefix is ignored because the proxy appended the real peer",
                headers(&[("x-forwarded-for", "10.9.9.9, 203.0.113.7")]),
                "203.0.113.7",
            ),
            ("missing", HeaderMap::new(), "127.0.0.1"),
            (
                "invalid entry",
                headers(&[("x-forwarded-for", "203.0.113.7, nope")]),
                "127.0.0.1",
            ),
            (
                "empty entry",
                headers(&[("x-forwarded-for", "203.0.113.7,,")]),
                "127.0.0.1",
            ),
            (
                "only trusted hops",
                headers(&[("x-forwarded-for", "127.0.0.1, ::1")]),
                "127.0.0.1",
            ),
        ];
        for (label, map, expected) in cases {
            assert_eq!(client_key(&t, peer, &map), expected, "{label}");
        }
    }

    #[test]
    fn spoofed_header_from_untrusted_peer_is_ignored() {
        let t = trust(&["127.0.0.1"], ClientHeader::CfConnectingIp);
        let map = headers(&[("cf-connecting-ip", "203.0.113.7")]);
        assert_eq!(
            client_key(&t, Some(ip("198.51.100.4")), &map),
            "198.51.100.4"
        );
        let none = ProxyTrust::default();
        assert_eq!(client_key(&none, Some(ip("127.0.0.1")), &map), "127.0.0.1");
        assert_eq!(client_key(&t, None, &map), "unknown");
    }
}
