use formalys_js::ScriptError;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Read,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use ureq::{
    Agent, Body,
    config::Config,
    http::{self, HeaderMap, HeaderName, HeaderValue, Method, Request, Response, header},
    unversioned::{
        resolver::{ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use url::Url;

const DEFAULT_TIMEOUT: u64 = 15_000;
const MAX_TIMEOUT: u64 = 60_000;
const MAX_RESPONSE: u64 = 5 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
static DNS_THREADS: AtomicUsize = AtomicUsize::new(0);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    url: String,
    method: Option<String>,
    #[serde(default)]
    headers: std::collections::HashMap<String, String>,
    #[serde(default, deserialize_with = "present_json")]
    json: Option<Value>,
    text: Option<String>,
    timeout_ms: Option<f64>,
}

fn present_json<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Debug)]
enum Failure {
    Input,
    Address,
    Dns,
    Timeout,
    Redirect,
    Transport,
    Response,
    TooLarge,
}

pub(super) fn request(input: Value, budget: Duration) -> Result<Value, ScriptError> {
    let result = serde_json::from_value(input)
        .map_err(|_| Failure::Input)
        .and_then(|input| perform(input, budget, resolve, send));
    result.map_err(|failure| {
        // Error categories only. URL, DNS names, headers and payloads may carry secrets.
        eprintln!("script HTTP request failed ({failure:?})");
        ScriptError::new("IntegrationError", "HTTP request failed")
    })
}

fn perform(
    input: Input,
    budget: Duration,
    mut lookup: impl FnMut(&Url, Duration) -> Result<Vec<SocketAddr>, Failure>,
    mut transport: impl FnMut(
        Request<Vec<u8>>,
        Duration,
        Vec<SocketAddr>,
    ) -> Result<Response<Body>, Failure>,
) -> Result<Value, Failure> {
    let mut url = Url::parse(&input.url).map_err(|_| Failure::Input)?;
    let timeout = input
        .timeout_ms
        .unwrap_or(DEFAULT_TIMEOUT as f64)
        .clamp(1.0, MAX_TIMEOUT as f64) as u64;
    let deadline = Instant::now() + budget.min(Duration::from_millis(timeout));
    let mut headers = HeaderMap::new();
    for (name, value) in input.headers {
        let name = HeaderName::try_from(name).map_err(|_| Failure::Input)?;
        if matches!(
            name.as_str(),
            "host"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "upgrade"
                | "proxy-authorization"
                | "proxy-connection"
        ) {
            return Err(Failure::Input);
        }
        headers.append(
            name,
            HeaderValue::try_from(value).map_err(|_| Failure::Input)?,
        );
    }
    let mut body = match (input.json, input.text) {
        (Some(_), Some(_)) => return Err(Failure::Input),
        (Some(value), None) => {
            headers
                .entry(header::CONTENT_TYPE)
                .or_insert(HeaderValue::from_static("application/json"));
            Some(serde_json::to_vec(&value).map_err(|_| Failure::Input)?)
        }
        (None, text) => text.map(String::into_bytes),
    };
    let mut method = match input.method {
        Some(method) => Method::from_bytes(method.to_ascii_uppercase().as_bytes())
            .map_err(|_| Failure::Input)?,
        None if body.is_some() => Method::POST,
        None => Method::GET,
    };
    if matches!(method, Method::CONNECT | Method::TRACE) {
        return Err(Failure::Input);
    }
    for hop in 0..=MAX_REDIRECTS {
        check_url(&url)?;
        let addresses = lookup(&url, remaining(deadline)?)?;
        if addresses.is_empty() || addresses.iter().any(|entry| !allowed(entry)) {
            return Err(Failure::Address);
        }
        let mut builder = Request::builder().method(method.clone()).uri(url.as_str());
        *builder.headers_mut().ok_or(Failure::Input)? = headers.clone();
        let req = builder
            .body(body.clone().unwrap_or_default())
            .map_err(|_| Failure::Input)?;
        let response = transport(req, remaining(deadline)?, addresses)?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(location) = response.headers().get(header::LOCATION)
        {
            if hop == MAX_REDIRECTS {
                return Err(Failure::Redirect);
            }
            let location = location.to_str().map_err(|_| Failure::Redirect)?;
            let next = url.join(location).map_err(|_| Failure::Redirect)?;
            if next.origin() != url.origin() {
                headers.remove(header::AUTHORIZATION);
                headers.remove(header::COOKIE);
            }
            if (status == 303 && method != Method::HEAD)
                || (matches!(status, 301 | 302) && method == Method::POST)
            {
                method = Method::GET;
                body = None;
                headers.remove(header::CONTENT_TYPE);
            }
            url = next;
        } else {
            return read_response(response, deadline);
        }
    }
    Err(Failure::Redirect)
}

fn check_url(url: &Url) -> Result<(), Failure> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host().is_none()
    {
        return Err(Failure::Input);
    }
    Ok(())
}

fn remaining(deadline: Instant) -> Result<Duration, Failure> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .ok_or(Failure::Timeout)
}

fn resolve(url: &Url, timeout: Duration) -> Result<Vec<SocketAddr>, Failure> {
    let port = url.port_or_known_default().ok_or(Failure::Input)?;
    let domain = match url.host().ok_or(Failure::Input)? {
        url::Host::Ipv4(ip) => return Ok(vec![SocketAddr::from((ip, port))]),
        url::Host::Ipv6(ip) => return Ok(vec![SocketAddr::from((ip, port))]),
        url::Host::Domain(name) => name.to_owned(),
    };
    #[cfg(feature = "js-test-seam")]
    if let Some(addresses) = super::test_seam::lookup(&domain) {
        return Ok(addresses);
    }
    // libc resolution can outlive this request. Bound the number of DNS
    // threads even when the system resolver stops answering.
    DNS_THREADS
        .try_update(Ordering::AcqRel, Ordering::Acquire, |in_flight| {
            (in_flight < 4).then_some(in_flight + 1)
        })
        .map_err(|_| Failure::Dns)?;
    let (tx, rx) = mpsc::sync_channel(1);
    let started = std::thread::Builder::new()
        .name("script-dns".into())
        .spawn(move || {
            let result = (domain.as_str(), port)
                .to_socket_addrs()
                .map(|addresses| addresses.collect());
            DNS_THREADS.fetch_sub(1, Ordering::AcqRel);
            let _ = tx.send(result);
        });
    if started.is_err() {
        DNS_THREADS.fetch_sub(1, Ordering::AcqRel);
        return Err(Failure::Dns);
    }
    rx.recv_timeout(timeout)
        .map_err(|_| Failure::Timeout)?
        .map_err(|_| Failure::Dns)
}

#[derive(Debug)]
struct Pinned(Vec<SocketAddr>);

impl Resolver for Pinned {
    fn resolve(
        &self,
        _: &http::Uri,
        _: &Config,
        _: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut addresses = self.empty();
        for address in self.0.iter().take(16) {
            addresses.push(*address);
        }
        Ok(addresses)
    }
}

fn send(
    req: Request<Vec<u8>>,
    timeout: Duration,
    addresses: Vec<SocketAddr>,
) -> Result<Response<Body>, Failure> {
    let config = Config::builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .accept_encoding("gzip, br, deflate")
        .max_idle_connections(0)
        .build();
    Agent::with_parts(config, DefaultConnector::default(), Pinned(addresses))
        .run(req)
        .map_err(|_| Failure::Transport)
}

fn read_response(mut response: Response<Body>, deadline: Instant) -> Result<Value, Failure> {
    let status = response.status();
    let mut headers = std::collections::BTreeMap::<String, String>::new();
    for (name, value) in response.headers() {
        let value = String::from_utf8_lossy(value.as_bytes());
        headers
            .entry(name.to_string())
            .and_modify(|current| {
                current.push_str(", ");
                current.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    let mut bytes = Vec::new();
    if !matches!(status.as_u16(), 204 | 205 | 304) {
        if headers
            .get("content-length")
            .and_then(|value| value.parse::<u64>().ok())
            .is_some_and(|size| size > MAX_RESPONSE)
        {
            return Err(Failure::TooLarge);
        }
        let reader = response.body_mut().as_reader();
        let mut source: Box<dyn Read> = match headers
            .get("content-encoding")
            .map(|encoding| encoding.to_ascii_lowercase())
            .as_deref()
        {
            Some("deflate") => Box::new(flate2::read::ZlibDecoder::new(reader)),
            None | Some("identity" | "gzip" | "br") => Box::new(reader),
            _ => return Err(Failure::Response),
        };
        source
            .by_ref()
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::Response)?;
        if bytes.len() as u64 > MAX_RESPONSE {
            return Err(Failure::TooLarge);
        }
    }
    remaining(deadline)?;
    let text = String::from_utf8_lossy(&bytes);
    let body_json = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
    Ok(
        json!({"status": status.as_u16(), "ok": status.is_success(), "headers": headers, "text": text, "json": body_json}),
    )
}

/// A resolved address is used only when it is public. The test seam may allow
/// one exact local address, and only in builds that carry the seam.
fn allowed(address: &SocketAddr) -> bool {
    if public(address.ip()) {
        return true;
    }
    #[cfg(feature = "js-test-seam")]
    return super::test_seam::allows(address);
    #[cfg(not(feature = "js-test-seam"))]
    false
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return public(IpAddr::V4(mapped));
            }
            let [first, second, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&first)
                && first != 0x2002
                && first != 0x3fff
                && !(first == 0x2001 && (second <= 0x1ff || second == 0xdb8))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::TcpListener};

    const PUBLIC_IP: &str = "93.184.216.34:80";

    fn input() -> Input {
        serde_json::from_value(json!({"url": "http://first.example/path",
            "headers": {"authorization": "synthetic", "cookie": "synthetic"}}))
        .unwrap()
    }

    fn fake_server(response: Vec<u8>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            socket.write_all(&response).unwrap();
        });
        address
    }

    #[test]
    fn checks_every_dns_answer_and_pins_the_validated_result() {
        let mut lookups = 0;
        let address = fake_server(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_vec());
        let result = perform(
            input(),
            Duration::from_secs(5),
            |_, _| {
                lookups += 1;
                assert_eq!(lookups, 1);
                Ok(vec![PUBLIC_IP.parse().unwrap()])
            },
            |request, time, ips| {
                assert_eq!(ips, [PUBLIC_IP.parse::<SocketAddr>().unwrap()]);
                send(request, time, vec![address])
            },
        )
        .unwrap();
        assert_eq!(result["json"], json!({}));
        let result = perform(
            input(),
            Duration::from_secs(5),
            |_, _| {
                Ok(vec![
                    PUBLIC_IP.parse().unwrap(),
                    "127.0.0.1:80".parse().unwrap(),
                ])
            },
            |_, _, _| panic!("mixed DNS response must be rejected"),
        );
        assert!(matches!(result, Err(Failure::Address)));
    }

    #[test]
    fn redirects_are_rechecked_and_drop_cross_origin_credentials() {
        let address = fake_server(
            b"HTTP/1.1 302 Found\r\nLocation: http://second.example/\r\nContent-Length: 0\r\n\r\n"
                .to_vec(),
        );
        let success = fake_server(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec());
        let mut redirected = false;
        let result = perform(
            input(),
            Duration::from_secs(5),
            |_, _| Ok(vec![PUBLIC_IP.parse().unwrap()]),
            |request, time, _| {
                let destination = if request.uri().host() == Some("second.example") {
                    redirected = true;
                    assert!(!request.headers().contains_key(header::AUTHORIZATION));
                    assert!(!request.headers().contains_key(header::COOKIE));
                    success
                } else {
                    assert!(request.headers().contains_key(header::AUTHORIZATION));
                    address
                };
                send(request, time, vec![destination])
            },
        )
        .unwrap();
        assert!(redirected);
        assert_eq!(result["status"], 200);

        let address = fake_server(
            b"HTTP/1.1 302 Found\r\nLocation: http://second.example/\r\nContent-Length: 0\r\n\r\n"
                .to_vec(),
        );
        let result = perform(
            input(),
            Duration::from_secs(5),
            |url, _| {
                let address = if url.host_str() == Some("second.example") {
                    "10.0.0.1:80"
                } else {
                    PUBLIC_IP
                };
                Ok(vec![address.parse().unwrap()])
            },
            |request, time, _| {
                assert_eq!(request.uri().host(), Some("first.example"));
                send(request, time, vec![address])
            },
        );
        assert!(matches!(result, Err(Failure::Address)));
    }

    #[test]
    fn checks_size_after_decompression() {
        let mut compressed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        compressed
            .write_all(&vec![b'a'; MAX_RESPONSE as usize + 1])
            .unwrap();
        let compressed = compressed.finish().unwrap();
        let mut reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
            compressed.len()
        )
        .into_bytes();
        reply.extend(compressed);
        let address = fake_server(reply);
        let result = perform(
            input(),
            Duration::from_secs(5),
            |_, _| Ok(vec![PUBLIC_IP.parse().unwrap()]),
            |request, time, _| send(request, time, vec![address]),
        );
        assert!(matches!(result, Err(Failure::TooLarge)));
    }

    #[test]
    fn public_address_filter_denies_special_ranges() {
        for ip in [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.1.2",
            "127.0.0.1",
            "169.254.1.1",
            "172.16.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.0.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "::",
            "::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "64:ff9b:1::a00:1",
            "2001:db8::1",
            "2002:a00:1::",
            "fc00::1",
            "fe80::1",
            "ff00::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "::ffff:8.8.8.8",
            "2606:4700:4700::1111",
            "93.184.216.34",
            "172.32.0.1",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }
}
