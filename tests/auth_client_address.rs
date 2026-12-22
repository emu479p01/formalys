#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use formalys::{
    auth::client_address::{ProxyTrust, TrustedRange, client_key},
    server,
};
use serde_json::json;
use tower::ServiceExt;

/// A request from `peer`, optionally through a trusted proxy that sets the
/// `x-forwarded-for` header. `trust` is what the serve command installs.
async fn login_from(
    app: &axum::Router,
    peer: &str,
    trust: Option<&ProxyTrust>,
    forwarded: Option<&str>,
    password: &str,
) -> Reply {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/api/login")
        .header("host", HOST)
        .header("origin", ORIGIN)
        .header("content-type", "application/json");
    if let Some(value) = forwarded {
        builder = builder.header("x-forwarded-for", value);
    }
    let body = json!({"email": OWNER, "password": password}).to_string();
    let mut request = builder.body(Body::from(body)).unwrap();
    let addr: std::net::SocketAddr = format!("{peer}:40000").parse().unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(addr));
    if let Some(trust) = trust {
        request.extensions_mut().insert(trust.clone());
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap()
        .to_vec();
    Reply {
        status,
        headers,
        body,
    }
}

fn behind_proxy() -> ProxyTrust {
    ProxyTrust {
        ranges: vec![TrustedRange::parse("127.0.0.1").unwrap()],
        header: Some(formalys::auth::client_address::ClientHeader::XForwardedFor),
    }
}

const WRONG: &str = "wrong-password-value";

#[tokio::test]
async fn spoofed_header_from_an_untrusted_peer_counts_against_the_peer() {
    let dir = Dir::new("ca-spoof");
    init_local_password(dir.path());
    let app = app(dir.path());
    let trust = behind_proxy();
    // The attacker is not a proxy, so the forwarded header is ignored: each
    // attempt counts against the attacker's own address, whatever it claims.
    for n in 0..5 {
        let claim = format!("203.0.113.{}", 20 + n);
        let denied = login_from(&app, "198.51.100.4", Some(&trust), Some(&claim), WRONG).await;
        assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    }
    let claim = "203.0.113.99";
    let locked = login_from(&app, "198.51.100.4", Some(&trust), Some(claim), PASSWORD).await;
    assert_eq!(locked.status, StatusCode::UNAUTHORIZED, "peer is locked");
    // The address it claims is a different source and is not refused.
    let other = login_from(&app, "198.51.100.5", Some(&trust), Some(claim), PASSWORD).await;
    assert_eq!(other.status, StatusCode::OK);
}

#[tokio::test]
async fn two_clients_behind_one_proxy_are_limited_separately() {
    let dir = Dir::new("ca-two");
    init_local_password(dir.path());
    let app = app(dir.path());
    let trust = behind_proxy();
    for _ in 0..5 {
        let denied = login_from(&app, "127.0.0.1", Some(&trust), Some("203.0.113.7"), WRONG).await;
        assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    }
    let locked = login_from(
        &app,
        "127.0.0.1",
        Some(&trust),
        Some("203.0.113.7"),
        PASSWORD,
    )
    .await;
    assert_eq!(
        locked.status,
        StatusCode::UNAUTHORIZED,
        "the failing client is locked"
    );
    let other = login_from(
        &app,
        "127.0.0.1",
        Some(&trust),
        Some("203.0.113.8"),
        PASSWORD,
    )
    .await;
    assert_eq!(
        other.status,
        StatusCode::OK,
        "a second client behind the same proxy is not refused"
    );
}

#[tokio::test]
async fn without_trusted_proxy_the_proxy_address_is_shared_by_everyone() {
    let dir = Dir::new("ca-shared");
    init_local_password(dir.path());
    let app = app(dir.path());
    for _ in 0..5 {
        let denied = login_from(&app, "127.0.0.1", None, Some("203.0.113.7"), WRONG).await;
        assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    }
    // The header is ignored, so the second client shares the proxy's source.
    let other = login_from(&app, "127.0.0.1", None, Some("203.0.113.8"), PASSWORD).await;
    assert_eq!(other.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_office_behind_one_address_signs_in_together() {
    let dir = Dir::new("ca-office");
    init_local_password(dir.path());
    let app = app(dir.path());
    let trust = behind_proxy();
    let mut tasks = Vec::new();
    for _ in 0..10 {
        let app = app.clone();
        let trust = trust.clone();
        tasks.push(tokio::spawn(async move {
            login_from(
                &app,
                "127.0.0.1",
                Some(&trust),
                Some("203.0.113.50"),
                PASSWORD,
            )
            .await
            .status
        }));
    }
    for task in tasks {
        let status = task.await.unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "every person of the office gets in, none is turned away as busy"
        );
    }
}

#[test]
fn serve_refuses_a_range_covering_every_address() {
    for range in ["0.0.0.0/0", "::/0"] {
        let args = serve_args(&[
            "--trusted-proxy",
            range,
            "--client-address-header",
            "cf-connecting-ip",
        ]);
        let err = run_serve(&args).expect_err("wide range must be refused");
        assert_eq!(err.0, 2, "{range}");
        assert!(err.1.contains("covers every address"), "{range}: {}", err.1);
    }
}

#[test]
fn serve_needs_both_proxy_and_header_and_a_known_header() {
    let only_proxy = serve_args(&["--trusted-proxy", "127.0.0.1"]);
    assert!(run_serve(&only_proxy).is_err());
    let only_header = serve_args(&["--client-address-header", "x-forwarded-for"]);
    assert!(run_serve(&only_header).is_err());
    let unknown = serve_args(&[
        "--trusted-proxy",
        "127.0.0.1",
        "--client-address-header",
        "x-real-ip",
    ]);
    let err = run_serve(&unknown).expect_err("unknown header");
    assert!(err.1.contains("cf-connecting-ip or x-forwarded-for"));
    let bad_range = serve_args(&[
        "--trusted-proxy",
        "10.0.0.0/40",
        "--client-address-header",
        "cf-connecting-ip",
    ]);
    assert!(run_serve(&bad_range).is_err());
}

fn serve_args(extra: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = [
        "serve",
        "--state-dir",
        "/nonexistent/formalys-state",
        "--listen",
        "127.0.0.1:8443",
        "--tls-cert",
        "/nonexistent/cert.pem",
        "--tls-key",
        "/nonexistent/key.pem",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    args.extend(extra.iter().map(|s| (*s).to_string()));
    args
}

fn run_serve(args: &[String]) -> Result<(), (u8, String)> {
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(server::instance(args))
}

/// The key for a request from the trusted proxy with these header values.
fn key(values: &[&str]) -> String {
    let trust = ProxyTrust {
        ranges: vec![
            TrustedRange::parse("10.0.0.0/8").unwrap(),
            TrustedRange::parse("2001:db8:ffff::/48").unwrap(),
        ],
        header: Some(formalys::auth::client_address::ClientHeader::XForwardedFor),
    };
    let mut headers = axum::http::HeaderMap::new();
    for value in values {
        headers.append("x-forwarded-for", value.parse().unwrap());
    }
    client_key(&trust, Some("10.0.0.5".parse().unwrap()), &headers)
}

#[test]
fn what_the_visitor_wrote_left_of_the_client_address_does_not_matter() {
    for junk in ["x", "", "unknown", "203.0.113.200", "1.2.3.4.5"] {
        assert_eq!(
            key(&[&format!("{junk}, 203.0.113.7")]),
            "203.0.113.7",
            "{junk}"
        );
        assert_eq!(
            key(&[junk, "203.0.113.7, 10.1.1.1"]),
            "203.0.113.7",
            "{junk}"
        );
    }
    assert_eq!(key(&["203.0.113.9", "203.0.113.7"]), "203.0.113.7");
}

#[test]
fn a_bad_address_before_a_client_is_found_falls_back_to_the_proxy() {
    assert_eq!(key(&["203.0.113.7, x"]), "10.0.0.5");
    assert_eq!(key(&["203.0.113.7, x, 10.1.1.1"]), "10.0.0.5");
    assert_eq!(key(&["203.0.113.7", ""]), "10.0.0.5");
    // Only trusted hops: there is no client to name.
    assert_eq!(key(&["10.1.1.1, 10.2.2.2"]), "10.0.0.5");
    assert_eq!(key(&[]), "10.0.0.5");
}

#[test]
fn ipv6_mapped_and_port_forms_are_read() {
    assert_eq!(
        key(&["x, 2001:db8:1:2:3::4, 2001:db8:ffff::1"]),
        "2001:db8:1:2::/64"
    );
    assert_eq!(key(&["::ffff:203.0.113.7, ::ffff:10.1.1.1"]), "203.0.113.7");
    assert_eq!(key(&["203.0.113.7:51000, 10.1.1.1:80"]), "203.0.113.7");
    assert_eq!(key(&["[2001:db8:1:2::4]:443"]), "2001:db8:1:2::/64");
    assert_eq!(key(&["[2001:db8:1:2::4]"]), "2001:db8:1:2::/64");
}
