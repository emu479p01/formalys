//! The CONNECT proxy of a run: it opens only the provider's hosts on port 443, and only to public addresses.
//! The TLS session stays end to end between the CLI and the provider; this side only forwards bytes.
use super::{
    http::{self, Head},
    listener::{Gate, ResolverSlot, constant_eq},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{BufReader, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

/// The hosts a CLI run may reach. Sign-in refreshes a subscription through the same two.
pub(crate) const PROVIDER_HOSTS: [&str; 3] =
    ["api.anthropic.com", "claude.ai", "platform.claude.com"];
const TLS_PORT: u16 = 443;
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(500);
/// The longest a resolver wait or one dial attempt blocks before the gate and the deadline are checked again.
const STEP: Duration = Duration::from_secs(1);

/// Handles one CONNECT request. Any host or port outside the list ends the run as a boundary violation.
/// Resolving and dialling share the request's one deadline.
pub(crate) fn connect(
    gate: &Arc<Gate>,
    head: &Head,
    reader: BufReader<TcpStream>,
    mut writer: TcpStream,
    until: Instant,
) {
    if !authorized(gate, head) {
        return refuse(&mut writer, 407);
    }
    let Some((host, port)) = split_target(&head.target) else {
        return refuse(&mut writer, 400);
    };
    if port != TLS_PORT || !PROVIDER_HOSTS.contains(&host.as_str()) {
        // Answer first: ending the run closes this socket.
        refuse(&mut writer, 403);
        return gate.end_as_boundary();
    }
    let Some(slot) = gate.acquire_resolver() else {
        return refuse(&mut writer, 503);
    };
    let Some(addresses) = resolve(gate, slot, host.clone(), port, until) else {
        return refuse(&mut writer, 502);
    };
    if addresses.is_empty() {
        return refuse(&mut writer, 502);
    }
    if addresses.iter().any(|address| !is_public(address.ip())) {
        refuse(&mut writer, 403);
        return gate.end_as_boundary();
    }
    let Some(upstream) = dial(gate, &addresses, until) else {
        return refuse(&mut writer, 502);
    };
    let Some(tracked) = gate.track(&upstream) else {
        return;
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
    gate.untrack(tracked);
}

/// Name lookup on its own thread, holding a resolver slot until the lookup itself returns. The request
/// stops waiting when its deadline passes or the gate closes; the thread then finishes on its own.
/// The addresses returned are the ones that are dialled: there is no second lookup.
fn resolve(
    gate: &Gate,
    slot: ResolverSlot,
    host: String,
    port: u16,
    until: Instant,
) -> Option<Vec<SocketAddr>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _slot = slot;
        let found = (host.as_str(), port)
            .to_socket_addrs()
            .map(Iterator::collect::<Vec<SocketAddr>>);
        let _ = sender.send(found);
    });
    loop {
        match receiver.recv_timeout(STEP) {
            Ok(found) => return found.ok(),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if gate.stopped() || Instant::now() >= until {
                    return None;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// Dials the addresses in turn. Each attempt waits at most `STEP` and what remains of the deadline,
/// and no attempt starts once the gate is closed.
fn dial(gate: &Gate, addresses: &[SocketAddr], until: Instant) -> Option<TcpStream> {
    for address in addresses {
        if gate.stopped() {
            return None;
        }
        let remaining = until.checked_duration_since(Instant::now())?;
        if let Ok(stream) = TcpStream::connect_timeout(address, remaining.min(STEP)) {
            return Some(stream);
        }
    }
    None
}

fn refuse(writer: &mut impl Write, status: u16) {
    let _ = http::respond(writer, status, "text/plain", b"");
}

fn authorized(gate: &Gate, head: &Head) -> bool {
    let expected = format!(
        "Basic {}",
        STANDARD.encode(format!("formalys:{}", gate.secret()))
    );
    head.header("proxy-authorization")
        .is_some_and(|given| constant_eq(given, &expected))
}

fn split_target(target: &str) -> Option<(String, u16)> {
    let (host, port) = target.rsplit_once(':')?;
    let port = port.parse().ok()?;
    Some((host.to_ascii_lowercase(), port))
}

/// Global unicast only. Everything else is never dialled: loopback, private, link-local, shared (CGN),
/// documentation, benchmarking, 6to4, Teredo, multicast, reserved and unspecified addresses.
pub(crate) fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(a == 0
                || a == 10
                || a == 127
                || a >= 224
                || (a == 100 && (b & 0xc0) == 64)
                || (a == 169 && b == 254)
                || (a == 172 && (b & 0xf0) == 16)
                || (a == 192 && b == 0 && (c == 0 || c == 2))
                || (a == 192 && b == 88 && c == 99)
                || (a == 192 && b == 168)
                || (a == 198 && (b & 0xfe) == 18)
                || (a == 198 && b == 51 && c == 100)
                || (a == 203 && b == 0 && c == 113))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let segments = v6.segments();
            // 2000::/3 is the global unicast space. Inside it: 2001::/23 (protocol assignments, Teredo
            // and documentation) and 2002::/16 (6to4) are excluded.
            (segments[0] & 0xe000) == 0x2000
                && !(segments[0] == 0x2001 && segments[1] < 0x0200)
                && segments[0] != 0x2002
                && !(segments[0] == 0x2001 && segments[1] == 0x0db8)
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
