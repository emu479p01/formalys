//! Web-only origin and listen-address grammar. The CLI deployment simulator keeps its own `.test` rule in
//! `package::validate_url`; nothing here changes it.
use std::net::SocketAddr;

/// A parsed `https://HOST[:PORT]` origin. `port` is `None` when the origin has no port.
#[derive(Debug, PartialEq, Eq)]
pub struct Origin {
    pub port: Option<u16>,
}

fn label_ok(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Port text: 1-65535 digits only, no sign and no leading zero.
fn port_ok(text: &str) -> Option<u16> {
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u16>().ok()
}

/// `https://HOST` or `https://HOST:PORT`. HOST is a lowercase DNS name with at least two labels, never an IP
/// literal, with no trailing dot, userinfo, path, query or fragment. Port 443 is refused because browsers never
/// send it in `Host`, so it could never match the exact-authority guard.
pub fn parse_origin(origin: &str) -> Option<Origin> {
    let rest = origin.strip_prefix("https://")?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, Some(port_ok(port).filter(|n| *n != 443)?)),
        None => (rest, None),
    };
    let labels: Vec<&str> = host.split('.').collect();
    let ok = host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| label_ok(l))
        // an all-numeric last label would make this an IPv4-looking name
        && !labels
            .last()
            .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()));
    ok.then_some(Origin { port })
}

/// `ADDR:PORT` with an IPv4 or `[IPv6]` literal and a port of at least 1024.
pub fn parse_listen(text: &str) -> Option<SocketAddr> {
    let (_, port) = text.rsplit_once(':')?;
    port_ok(port).filter(|n| *n >= 1024)?;
    text.parse().ok()
}

pub fn is_loopback(addr: &SocketAddr) -> bool {
    addr.ip().is_loopback()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        for ok in [
            "https://formalys.test:18443",
            "https://forms.example.com",
            "https://forms.example.com:8443",
            "https://a.b",
            "https://my-host.example.co.th:65535",
            "https://x1.y2:1",
            "https://demo.test:80",
        ] {
            assert!(parse_origin(ok).is_some(), "{ok}");
        }
        assert_eq!(parse_origin("https://a.test").unwrap().port, None);
        assert_eq!(
            parse_origin("https://a.test:8443").unwrap().port,
            Some(8443)
        );
        for bad in [
            "",
            "http://a.test",
            "https://",
            "https://localhost",
            "https://a.test.",
            "https://A.test",
            "https://a..test",
            "https://-a.test",
            "https://a-.test",
            "https://a_b.test",
            "https://127.0.0.1",
            "https://127.0.0.1:8443",
            "https://[::1]:8443",
            "https://u@a.test",
            "https://a.test/",
            "https://a.test/x",
            "https://a.test?x",
            "https://a.test#x",
            "https://a.test ",
            "https://a.test:",
            "https://a.test:0",
            "https://a.test:08443",
            "https://a.test:+8443",
            "https://a.test:65536",
            "https://a.test:443",
            "https://a.test:8443:9",
            "a.test:8443",
        ] {
            assert!(parse_origin(bad).is_none(), "{bad}");
        }
        let long = format!("https://{}.test", "a".repeat(64));
        assert!(parse_origin(&long).is_none());
        let max = format!("https://{}.test", "a".repeat(63));
        assert!(parse_origin(&max).is_some());
        let wide = format!("https://{}", vec!["a".repeat(60); 5].join("."));
        assert!(parse_origin(&wide).is_none(), "254+ characters");
    }

    #[test]
    fn listen() {
        assert_eq!(
            parse_listen("127.0.0.1:18443"),
            Some("127.0.0.1:18443".parse().unwrap())
        );
        assert!(parse_listen("[::1]:8080").is_some());
        assert!(parse_listen("0.0.0.0:1024").is_some());
        for bad in [
            "",
            "8443",
            ":8443",
            "localhost:8443",
            "127.0.0.1",
            "127.0.0.1:",
            "127.0.0.1:1023",
            "127.0.0.1:0",
            "127.0.0.1:08443",
            "127.0.0.1:65536",
            "127.0.0.1:8443 ",
            "::1:8443",
            "[::1]",
        ] {
            assert!(parse_listen(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn loopback() {
        for ok in ["127.0.0.1:8080", "127.1.2.3:8080", "[::1]:8080"] {
            assert!(is_loopback(&parse_listen(ok).unwrap()), "{ok}");
        }
        for bad in [
            "0.0.0.0:8080",
            "192.168.1.5:8080",
            "[::]:8080",
            "[2001:db8::1]:8080",
        ] {
            assert!(!is_loopback(&parse_listen(bad).unwrap()), "{bad}");
        }
    }
}
