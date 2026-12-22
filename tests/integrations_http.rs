//! Script HTTP: only public addresses, every DNS answer and redirect checked,
//! credentials dropped across origins, bounded size and time, and generic
//! failures. The test seam maps fake host names to local servers.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use formalys::js::test_seam;
use js::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

/// An async function that performs one request with the given arguments.
fn fetch_function() -> Value {
    json!({"kind":"function","name":"SALES_Fetch","app":"sales","model":"Base","layer":"DEV",
        "label":"Fetch","executionMode":"async",
        "code":"const r = await services.http.request(args); return { status: r.status, text: r.text, json: r.json };"})
}

/// A local HTTP server that answers each connection with the next reply and
/// records the request head it received.
struct FakeWeb {
    address: SocketAddr,
    heads: Arc<Mutex<Vec<String>>>,
}

fn fake_web(replies: Vec<Vec<u8>>) -> FakeWeb {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let log = heads.clone();
    thread::spawn(move || {
        for reply in replies {
            let Ok((mut socket, _)) = listener.accept() else {
                return;
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut head = String::new();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            log.lock().unwrap().push(head);
            let _ = socket.write_all(&reply);
        }
    });
    FakeWeb { address, heads }
}

/// A reply that never finishes, so only the time limit can end the request.
fn silent_web() -> FakeWeb {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((socket, _)) = listener.accept() {
            thread::sleep(Duration::from_secs(4));
            drop(socket);
        }
    });
    FakeWeb {
        address,
        heads: Arc::new(Mutex::new(Vec::new())),
    }
}

fn ok_json(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn redirect(to: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .into_bytes()
}

/// Maps a fake host name to the given server and lets that exact address through.
fn serve_as(host: &str, web: &FakeWeb) {
    test_seam::map_host(host, &[web.address]);
    test_seam::allow(web.address);
}

async fn fetch(app: &axum::Router, owner: &str, args: Value) -> Reply {
    call(app, owner, "SALES_Fetch", args).await
}

#[tokio::test]
async fn a_public_style_request_returns_status_and_body() {
    let web = fake_web(vec![ok_json("{\"ok\":true}")]);
    serve_as("fetch.example.test", &web);
    let (_dir, app, owner) = owner_site("http-happy").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://fetch.example.test:{}/data", web.address.port());
    let reply = fetch(
        &app,
        &owner,
        json!({"url": url, "headers": {"x-trace": "synthetic"}}),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(reply.json()["status"], 200);
    assert_eq!(reply.json()["json"]["ok"], true);
    assert!(
        web.heads.lock().unwrap()[0]
            .to_ascii_lowercase()
            .contains("x-trace: synthetic")
    );
}

// The refusal tests point at a real local server that is never allowed, so a
// missing check would reach it and the server would record the request.

#[tokio::test]
async fn a_private_address_is_refused_and_the_failure_stays_generic() {
    let unlisted = fake_web(vec![ok_json("{}")]);
    let (_dir, app, owner) = owner_site("http-private").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://{}/internal/secret-path?token=abc", unlisted.address);
    let reply = fetch(&app, &owner, json!({"url": url})).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    let text = String::from_utf8_lossy(&reply.body);
    assert!(
        !text.contains("secret-path") && !text.contains("token"),
        "{text}"
    );
    assert!(
        unlisted.heads.lock().unwrap().is_empty(),
        "a private address was contacted"
    );
}

#[tokio::test]
async fn a_public_name_that_answers_a_private_address_is_refused() {
    let unlisted = fake_web(vec![ok_json("{}")]);
    test_seam::map_host("sneaky.example.test", &[unlisted.address]);
    let (_dir, app, owner) = owner_site("http-dns-private").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://sneaky.example.test:{}/", unlisted.address.port());
    let reply = fetch(&app, &owner, json!({"url": url})).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        unlisted.heads.lock().unwrap().is_empty(),
        "a private answer was contacted"
    );
}

#[tokio::test]
async fn a_dns_answer_that_changes_between_hops_is_checked_again() {
    let second = fake_web(vec![ok_json("{}")]);
    let first = fake_web(vec![redirect("http://rebind.example.test/next")]);
    // First answer: the allowed server. Second answer: a private server, never allowed.
    test_seam::map_host("rebind.example.test", &[first.address, second.address]);
    test_seam::allow(first.address);
    let (_dir, app, owner) = owner_site("http-rebind").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://rebind.example.test:{}/", first.address.port());
    let reply = fetch(&app, &owner, json!({"url": url})).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(first.heads.lock().unwrap().len(), 1);
    assert!(
        second.heads.lock().unwrap().is_empty(),
        "the changed answer was contacted"
    );
}

#[tokio::test]
async fn a_redirect_to_a_private_address_is_refused() {
    let unlisted = fake_web(vec![ok_json("{}")]);
    let first = fake_web(vec![redirect(&format!(
        "http://{}/admin",
        unlisted.address
    ))]);
    serve_as("redirect.example.test", &first);
    let (_dir, app, owner) = owner_site("http-redirect-private").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://redirect.example.test:{}/", first.address.port());
    let reply = fetch(&app, &owner, json!({"url": url})).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!String::from_utf8_lossy(&reply.body).contains("admin"));
    assert!(
        unlisted.heads.lock().unwrap().is_empty(),
        "the redirect target was contacted"
    );
}

#[tokio::test]
async fn credentials_do_not_follow_a_redirect_to_another_origin() {
    let second = fake_web(vec![ok_json("{}")]);
    let first = fake_web(vec![redirect(&format!(
        "http://second.example.test:{}/done",
        second.address.port()
    ))]);
    serve_as("first.example.test", &first);
    serve_as("second.example.test", &second);
    let (_dir, app, owner) = owner_site("http-credentials").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://first.example.test:{}/start", first.address.port());
    let reply = fetch(
        &app,
        &owner,
        json!({"url": url, "headers": {"authorization": "Bearer synthetic-token", "cookie": "synthetic=1"}}),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert!(
        first.heads.lock().unwrap()[0]
            .to_ascii_lowercase()
            .contains("authorization")
    );
    let moved = second.heads.lock().unwrap()[0].to_ascii_lowercase();
    assert!(
        !moved.contains("authorization") && !moved.contains("cookie"),
        "{moved}"
    );
}

#[tokio::test]
async fn a_response_over_five_mib_is_refused() {
    let big = vec![b'a'; 6 * 1024 * 1024];
    let mut reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        big.len()
    )
    .into_bytes();
    reply.extend(big);
    let web = fake_web(vec![reply]);
    serve_as("big.example.test", &web);
    let (_dir, app, owner) = owner_site("http-too-large").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://big.example.test:{}/", web.address.port());
    let refused = fetch(&app, &owner, json!({"url": url})).await;
    assert_eq!(refused.status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn a_request_that_never_answers_ends_at_its_own_timeout() {
    let web = silent_web();
    serve_as("silent.example.test", &web);
    let (_dir, app, owner) = owner_site("http-timeout").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://silent.example.test:{}/", web.address.port());
    let started = Instant::now();
    let reply = fetch(&app, &owner, json!({"url": url, "timeoutMs": 500})).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_non_http_scheme_is_refused_before_any_connection() {
    let (_dir, app, owner) = owner_site("http-scheme").await;
    publish(&app, &owner, fetch_function()).await;
    let refused = fetch(&app, &owner, json!({"url": "file:///etc/passwd"})).await;
    assert_eq!(refused.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!String::from_utf8_lossy(&refused.body).contains("passwd"));
}

#[tokio::test]
async fn a_non_success_status_is_returned_as_data() {
    let web = fake_web(vec![format!(
        "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\nmiss"
    )
    .into_bytes()]);
    serve_as("missing.example.test", &web);
    let (_dir, app, owner) = owner_site("http-status").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://missing.example.test:{}/", web.address.port());
    let reply = fetch(&app, &owner, json!({"url": url})).await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(reply.json()["status"], 404);
    assert_eq!(reply.json()["text"], "miss");
}

#[tokio::test]
async fn ip_literal_forms_that_name_loopback_are_refused() {
    let (_dir, app, owner) = owner_site("http-ip-forms").await;
    publish(&app, &owner, fetch_function()).await;
    for url in [
        "http://2130706433/",
        "http://0x7f.1/",
        "http://[::ffff:7f00:1]/",
        "http://127.0.0.1/",
    ] {
        let reply = fetch(&app, &owner, json!({"url": url})).await;
        assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR, "{url}");
    }
}

#[tokio::test]
async fn redirects_stop_after_five_hops() {
    let web = fake_web(vec![redirect("/again"); 6]);
    serve_as("loop.example.test", &web);
    let (_dir, app, owner) = owner_site("http-hops").await;
    publish(&app, &owner, fetch_function()).await;
    let url = format!("http://loop.example.test:{}/", web.address.port());
    let reply = fetch(&app, &owner, json!({"url": url})).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        web.heads.lock().unwrap().len(),
        6,
        "the sixth redirect is the last request"
    );
}
