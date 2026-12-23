//! The CONNECT proxy of a run: it opens only the provider's hosts on port 443, and only to public addresses.
//! The TLS session stays end to end between the CLI and the provider; this side only forwards bytes.
use super::{
    http::{self, Head},
    listener::Gate,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{BufReader, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs},
    sync::Arc,
    thread,
    time::Duration,
};

/// The hosts a CLI run may reach. Sign-in refreshes a subscription through the same two.
pub(crate) const PROVIDER_HOSTS: [&str; 3] =
    ["api.anthropic.com", "claude.ai", "platform.claude.com"];
const TLS_PORT: u16 = 443;
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(500);

/// Handles one CONNECT request. Any host or port outside the list ends the run as a boundary violation.
pub(crate) fn connect(
    gate: &Arc<Gate>,
    head: &Head,
    reader: BufReader<TcpStream>,
    mut writer: TcpStream,
) {
    if !authorized(gate, head) {
        return refuse(&mut writer, 407);
    }
    let Some((host, port)) = split_target(&head.target) else {
        return refuse(&mut writer, 400);
    };
    if port != TLS_PORT || !PROVIDER_HOSTS.contains(&host.as_str()) {
        gate.end_as_boundary();
        return refuse(&mut writer, 403);
    }
    let Ok(addresses) = (host.as_str(), port)
        .to_socket_addrs()
        .map(Iterator::collect::<Vec<SocketAddr>>)
    else {
        return refuse(&mut writer, 502);
    };
    if addresses.is_empty() {
        return refuse(&mut writer, 502);
    }
    if addresses.iter().any(|address| !is_public(address.ip())) {
        gate.end_as_boundary();
        return refuse(&mut writer, 403);
    }
    let Some(upstream) = addresses
        .iter()
        .find_map(|address| TcpStream::connect_timeout(address, DIAL_TIMEOUT).ok())
    else {
        return refuse(&mut writer, 502);
    };
    let pending = reader.buffer().to_vec();
    let Ok(client_in) = reader.into_inner().try_clone() else {
        return;
    };
    if writer
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .is_err()
    {
        return;
    }
    let mut upstream = upstream;
    if !pending.is_empty() && upstream.write_all(&pending).is_err() {
        return;
    }
    tunnel(gate, client_in, writer, upstream);
}

fn refuse(writer: &mut impl Write, status: u16) {
    let _ = http::respond(writer, status, "text/plain", b"");
}

fn authorized(gate: &Gate, head: &Head) -> bool {
    let expected = format!(
        "Basic {}",
        STANDARD.encode(format!("formalys:{}", gate.secret()))
    );
    head.header("proxy-authorization") == Some(expected.as_str())
}

fn split_target(target: &str) -> Option<(String, u16)> {
    let (host, port) = target.rsplit_once(':')?;
    let port = port.parse().ok()?;
    Some((host.to_ascii_lowercase(), port))
}

/// Loopback, private, link-local, shared, multicast and unspecified addresses are never dialled.
pub(crate) fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || a == 0
                || (a == 100 && (b & 0xc0) == 64))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80)
        }
    }
}

fn tunnel(gate: &Arc<Gate>, client_in: TcpStream, client_out: TcpStream, upstream: TcpStream) {
    let Ok(upstream_out) = upstream.try_clone() else {
        return;
    };
    for stream in [&client_in, &client_out, &upstream, &upstream_out] {
        let _ = stream.set_read_timeout(Some(POLL));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    }
    let outgoing = Arc::clone(gate);
    let sender = thread::spawn(move || pump(&outgoing, client_in, upstream_out));
    pump(gate, upstream, client_out);
    let _ = sender.join();
}

/// Copies bytes one way until either side ends, the run stops, or a write fails.
fn pump(gate: &Gate, mut from: TcpStream, mut to: TcpStream) {
    let mut buffer = [0u8; 16 * 1024];
    while !gate.stopped() {
        match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(size) => {
                if to.write_all(&buffer[..size]).is_err() {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) => break,
        }
    }
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn refuses_private_and_loopback_addresses() {
        assert!(!is_public(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!is_public(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3))));
        assert!(!is_public(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 9))));
        assert!(!is_public(IpAddr::V4(Ipv4Addr::new(169, 254, 1, 1))));
        assert!(!is_public(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
        assert!(!is_public(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!is_public(IpAddr::V6(Ipv6Addr::new(
            0xfd00, 0, 0, 0, 0, 0, 0, 1
        ))));
        assert!(!is_public("::ffff:127.0.0.1".parse().unwrap()));
        assert!(is_public(IpAddr::V4(Ipv4Addr::new(160, 79, 104, 10))));
    }

    #[test]
    fn splits_host_and_port() {
        assert_eq!(
            split_target("API.anthropic.com:443"),
            Some(("api.anthropic.com".into(), 443))
        );
        assert_eq!(split_target("no-port"), None);
    }
}
