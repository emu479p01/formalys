#[path = "common/auth.rs"]
mod auth;

use formalys::auth::{
    http::{HttpClient, HttpError, LoopbackClient, UreqClient, is_public_ip},
    jwks,
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use ureq::unversioned::{
    resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
    transport::NextTimeout,
};

#[test]
fn production_client_rejects_http_userinfo_and_loopback() {
    let client = UreqClient::new();
    assert!(client.get("http://127.0.0.1/jwks").is_err());
    assert!(client.get("https://127.0.0.1/jwks").is_err());
    assert!(client.get("http://127.0.0.1:80@evil.test/jwks").is_err());
    assert!(client.get("https://user:pass@example.test/jwks").is_err());
    assert!(client.get("https://[::1]/jwks").is_err());
}

#[test]
fn loopback_client_rejects_userinfo_and_non_loopback_hosts() {
    let client = LoopbackClient::new();
    assert!(client.get("http://127.0.0.1:80@evil.test/jwks").is_err());
    assert!(client.get("http://example.test/jwks").is_err());
}

#[test]
fn public_address_rules_match_the_table() {
    let cases: &[(&str, bool)] = &[
        ("1.1.1.1", true),
        ("8.8.8.8", true),
        ("127.0.0.1", false),
        ("10.0.0.1", false),
        ("192.168.1.1", false),
        ("172.16.0.1", false),
        ("169.254.169.254", false),
        ("100.64.0.1", false),
        ("192.0.2.1", false),
        ("198.51.100.1", false),
        ("203.0.113.1", false),
        ("0.0.0.0", false),
        ("255.255.255.255", false),
        ("224.0.0.1", false),
        ("2001:4860:4860::8888", true),
        ("::1", false),
        ("::", false),
        ("fc00::1", false),
        ("fe80::1", false),
        ("fec0::1", false),
        ("64:ff9b::1", false),
        ("64:ff9b:1::1", false),
        ("::ffff:0:127.0.0.1", false),
        ("::ffff:127.0.0.1", false),
        ("2001::1", false),
        ("2001:2::1", false),
        ("2001:db8::1", false),
        ("2002::1", false),
        ("100::1", false),
        ("3fff::1", false),
        ("ff02::1", false),
    ];
    for (text, public) in cases {
        let ip: IpAddr = text.parse().unwrap();
        assert_eq!(is_public_ip(ip), *public, "{text}");
    }
}

/// Stands for DNS that changed its answer after the URL was checked.
#[derive(Debug)]
struct Rebound {
    calls: Arc<AtomicUsize>,
    answer: Vec<SocketAddr>,
}

impl Resolver for Rebound {
    fn resolve(
        &self,
        _uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        _timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut addrs = DefaultResolver::default().empty();
        for addr in &self.answer {
            addrs.push(*addr);
        }
        Ok(addrs)
    }

    fn empty(&self) -> ResolvedSocketAddrs {
        DefaultResolver::default().empty()
    }
}

#[test]
fn rebinding_resolver_cannot_switch_to_loopback_after_the_check() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let loopback = SocketAddr::from(([127, 0, 0, 1], port));
    // Alone, or behind a public address: the loopback one is never used.
    for answer in [
        vec![loopback],
        vec!["1.1.1.1:443".parse().unwrap(), loopback],
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let client = UreqClient::with_resolver(Rebound {
            calls: calls.clone(),
            answer,
        });
        assert!(client.get("https://rebind.example.test/jwks").is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        std::thread::sleep(Duration::from_millis(100));
        assert!(listener.accept().is_err(), "loopback was connected to");
    }
}

#[test]
fn old_pending_claim_table_is_removed_by_design() {
    let dir = auth::Dir::new("no-claim");
    auth::init_local_password(dir.path());
    let db = dir.path().join("web.db");
    let out = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); names=[r[0] for r in c.execute(\"select name from sqlite_schema where type='table'\")]; print('FW_PendingClaim' in names); print('FW_PendingSetup' in names); print(any(r[1]=='oidc_secret' for r in c.execute('pragma table_info(FW_AuthConfig)')))",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, ["False", "True", "False"], "{text}");
}

/// Answers the first `good` requests, then fails; counts every request.
struct FlakyIssuer {
    good: usize,
    calls: std::sync::atomic::AtomicUsize,
}

impl FlakyIssuer {
    fn new(good: usize) -> Self {
        Self {
            good,
            calls: Default::default(),
        }
    }
    fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl HttpClient for FlakyIssuer {
    fn get(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= self.good {
            return Err(HttpError);
        }
        Ok(if url.ends_with("openid-configuration") {
            br#"{"jwks_uri":"https://idp.example.com/oidc-keys"}"#.to_vec()
        } else {
            br#"{"keys":[{"kty":"RSA","kid":"a","n":"sXchbm9kdWx1cw","e":"AQAB"}]}"#.to_vec()
        })
    }
    fn post_form(&self, _: &str, _: &str) -> Result<Vec<u8>, HttpError> {
        Err(HttpError)
    }
}

#[test]
fn unknown_key_ids_do_not_flood_a_failing_issuer() {
    let http = FlakyIssuer::new(1);
    let url = "https://flaky.example.com/keys";
    assert!(jwks::decoding_key(&http, url, "a").is_ok());
    assert!(jwks::decoding_key(&http, url, "x").is_err());
    assert!(jwks::decoding_key(&http, url, "y").is_err());
    assert_eq!(http.calls(), 2);
    assert!(jwks::decoding_key(&http, url, "a").is_ok());

    let down = FlakyIssuer::new(0);
    let url = "https://down.example.com/keys";
    assert!(jwks::decoding_key(&down, url, "x").is_err());
    assert!(jwks::decoding_key(&down, url, "y").is_err());
    assert_eq!(down.calls(), 1);
}

#[test]
fn discovery_is_cached_per_sign_in_mode() {
    let http = FlakyIssuer::new(9);
    let issuer = "https://modes.example.com";
    let access = jwks::resolve_jwks_url(&http, issuer, true, false).unwrap();
    let oidc = jwks::resolve_jwks_url(&http, issuer, false, false).unwrap();
    assert!(access.ends_with("/cdn-cgi/access/certs"), "{access}");
    assert_eq!(oidc, "https://idp.example.com/oidc-keys");
}

#[test]
fn redirects_and_private_discovery_targets_are_refused() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/start", listener.local_addr().unwrap());
    let followed = Arc::new(AtomicUsize::new(0));
    let followed_by_server = followed.clone();
    // Redirects /start to a target that would answer 200.
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0; 1024];
            let read = stream.read(&mut request).unwrap();
            let reply: &[u8] = if String::from_utf8_lossy(&request[..read]).contains(" /start ") {
                b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno"
            } else {
                followed_by_server.fetch_add(1, Ordering::SeqCst);
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            };
            let _ = stream.write_all(reply);
        }
    });
    let client = LoopbackClient::new();
    assert!(client.get(&url).is_err());
    assert!(client.post_form(&url, "a=1").is_err());
    assert!(client.post_form_any_status(&url, "a=1").is_err());
    assert_eq!(followed.load(Ordering::SeqCst), 0);

    struct Discovery(&'static str);
    impl HttpClient for Discovery {
        fn get(&self, _: &str) -> Result<Vec<u8>, HttpError> {
            Ok(format!(r#"{{"jwks_uri":"{}"}}"#, self.0).into_bytes())
        }
        fn post_form(&self, _: &str, _: &str) -> Result<Vec<u8>, HttpError> {
            Err(HttpError)
        }
    }
    for (n, target) in [
        "http://idp.example.com/keys",
        "https://127.0.0.1/keys",
        "https://10.0.0.1/keys",
        "https://169.254.169.254/latest/meta-data",
        "https://[::1]/keys",
        "https://user:pw@idp.example.com/keys",
    ]
    .into_iter()
    .enumerate()
    {
        let issuer = format!("https://bad-discovery-{n}.example.com");
        assert!(
            jwks::resolve_jwks_url(&Discovery(target), &issuer, false, false).is_err(),
            "{target}"
        );
    }
}

/// Slow key address: the first request takes `delay` and then succeeds.
struct SlowKeys {
    delay: Duration,
    calls: AtomicUsize,
}

impl HttpClient for SlowKeys {
    fn get(&self, _: &str) -> Result<Vec<u8>, HttpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        Ok(br#"{"keys":[{"kty":"RSA","kid":"a","n":"sXchbm9kdWx1cw","e":"AQAB"}]}"#.to_vec())
    }
    fn post_form(&self, _: &str, _: &str) -> Result<Vec<u8>, HttpError> {
        Err(HttpError)
    }
}

fn ask_together(http: &SlowKeys, url: &str, n: usize) -> Vec<Result<(), jwks::JwksError>> {
    std::thread::scope(|scope| {
        let asks: Vec<_> = (0..n)
            .map(|_| scope.spawn(|| jwks::decoding_key(http, url, "a").map(|_| ())))
            .collect();
        asks.into_iter().map(|ask| ask.join().unwrap()).collect()
    })
}

#[test]
fn concurrent_requests_share_one_key_refresh() {
    let http = SlowKeys {
        delay: Duration::from_millis(300),
        calls: AtomicUsize::new(0),
    };
    let results = ask_together(&http, "https://shared.example.com/keys", 8);
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(http.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn waiting_for_a_key_refresh_is_bounded() {
    let http = SlowKeys {
        delay: Duration::from_secs(4),
        calls: AtomicUsize::new(0),
    };
    let results = ask_together(&http, "https://slow.example.com/keys", 20);
    assert_eq!(http.calls.load(Ordering::SeqCst), 1);
    // The leader gets its answer; followers stop waiting or were never let in.
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .all(|r| matches!(r, Ok(()) | Err(jwks::JwksError::Unavailable))),
        "{results:?}"
    );
}

#[test]
fn a_refused_key_and_an_unreachable_provider_differ() {
    let http = FlakyIssuer::new(2);
    let url = "https://kinds.example.com/keys";
    assert!(jwks::decoding_key(&http, url, "a").is_ok());
    for _ in 0..2 {
        assert_eq!(
            jwks::decoding_key(&http, url, "x").err(),
            Some(jwks::JwksError::Invalid)
        );
    }
    let down = FlakyIssuer::new(0);
    let url = "https://kinds-down.example.com/keys";
    for _ in 0..2 {
        assert_eq!(
            jwks::decoding_key(&down, url, "x").err(),
            Some(jwks::JwksError::Unavailable)
        );
    }
}
