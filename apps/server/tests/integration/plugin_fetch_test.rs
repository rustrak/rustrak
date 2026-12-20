//! Outbound HTTP: a plugin calls the hosts its config allows with
//! `ctx.fetch`, never any other, not even through a redirect, within its
//! time budget and a cap on what it reads back.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use actix_web::http::StatusCode;
use actix_web::test;
use rustrak::plugins::host::Source;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::common::{
    self, TestDb,
    plugins::{hello_rtp, hello_rtp_with},
};

/// A server on 127.0.0.1 (the host hello allows): `/echo` answers with the
/// request's method, its `x-plugin` header and its body; `/slow` takes three
/// seconds; `/big` sends 6 MB; `/redirect?to=<url>` redirects.
struct Target {
    base: String,
    hits: Arc<AtomicUsize>,
    /// Requests marked as sent by Rustrak, which never act as the owner.
    marked: Arc<AtomicUsize>,
}

impl Target {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        let marked = Arc::new(AtomicUsize::new(0));
        let seen_marked = marked.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                counted.fetch_add(1, Ordering::SeqCst);
                let marked = seen_marked.clone();
                tokio::spawn(async move {
                    let (head, body) = read_request(&mut socket).await;
                    if head.to_ascii_lowercase().contains("x-rustrak-outbound: ") {
                        marked.fetch_add(1, Ordering::SeqCst);
                    }
                    let target = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let method = head.split_whitespace().next().unwrap_or("").to_string();
                    let plugin = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("x-plugin: ")
                                .map(str::to_string)
                        })
                        .unwrap_or_default();
                    let reply = if target == "/echo" {
                        reply(
                            200,
                            &format!("x-echo: {method}/{plugin}\r\n"),
                            body.as_bytes(),
                        )
                    } else if target == "/slow" {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        reply(200, "", b"late")
                    } else if target == "/big" {
                        reply(200, "", &vec![b'x'; 6 << 20])
                    } else if let Some(to) = target.strip_prefix("/redirect?to=") {
                        reply(302, &format!("location: {to}\r\n"), b"")
                    } else {
                        reply(404, "", b"")
                    };
                    let _ = socket.write_all(&reply).await;
                });
            }
        });
        Self { base, hits, marked }
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> (String, String) {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = socket.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&data).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let length: usize = text[..end]
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length: ")?
                        .trim()
                        .parse()
                        .ok()
                })
                .unwrap_or(0);
            if data.len() >= end + 4 + length {
                return (
                    text[..end].to_string(),
                    text[end + 4..end + 4 + length].to_string(),
                );
            }
        }
    }
    (String::from_utf8_lossy(&data).to_string(), String::new())
}

fn reply(status: u16, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} X\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// `POST /api/plugins/hello/fetch` with `call`: its status, its body and
/// how long the request took.
async fn fetch(rtp: Vec<u8>, call: Value) -> (StatusCode, String, Duration) {
    let db = TestDb::new().await;
    let state = common::state(&db.pool, common::config()).await;
    state
        .plugins
        .install(&db.pool, rtp, Source::Upload)
        .await
        .unwrap();
    let app = common::app_with(&state).await;
    let token = common::create_test_token(&db.pool).await;
    let req = test::TestRequest::post()
        .uri("/api/plugins/hello/fetch")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(call)
        .to_request();
    let started = Instant::now();
    let resp = test::call_service(&app, req).await;
    let took = started.elapsed();
    let status = resp.status();
    let body = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    (status, body, took)
}

#[actix_web::test]
async fn a_plugin_calls_a_host_it_allows() {
    let target = Target::start().await;
    let (status, body, _) = fetch(
        hello_rtp(),
        json!({"url": format!("{}/echo", target.base), "method": "POST", "body": "ping"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Its method, its headers and its body reached the server; the status,
    // a header and the body came back.
    assert_eq!(body, "200 POST/hello ping");
    assert_eq!(target.marked.load(Ordering::SeqCst), 1);
}

#[actix_web::test]
async fn a_host_it_does_not_allow_is_never_contacted() {
    let target = Target::start().await;
    let other = target.base.replace("127.0.0.1", "localhost");
    let (status, body, _) = fetch(hello_rtp(), json!({"url": format!("{other}/echo")})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("localhost is not among the hosts"), "{body}");
    assert_eq!(target.hits(), 0);
}

#[actix_web::test]
async fn a_redirect_to_a_host_it_does_not_allow_is_not_followed() {
    let target = Target::start().await;
    let elsewhere = Target::start().await;
    let to = elsewhere.base.replace("127.0.0.1", "localhost");
    let (status, body, _) = fetch(
        hello_rtp(),
        json!({"url": format!("{}/redirect?to={to}/echo", target.base)}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("localhost is not among the hosts"), "{body}");
    assert_eq!(elsewhere.hits(), 0);
}

#[actix_web::test]
async fn a_request_stops_at_its_timeout() {
    let target = Target::start().await;
    let (status, body, took) = fetch(
        hello_rtp(),
        json!({"url": format!("{}/slow", target.base), "timeout_ms": 200}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("timed out"), "{body}");
    assert!(took < Duration::from_secs(1), "{took:?}");
}

#[actix_web::test]
async fn a_request_never_outlives_the_call() {
    let target = Target::start().await;
    // No timeout of its own: the route's 2 seconds bound it, and the
    // server's 3 never hold the call. With the time spent, the plugin may
    // answer with the timeout or be cut off itself: either ends the call.
    let (status, body, took) =
        fetch(hello_rtp(), json!({"url": format!("{}/slow", target.base)})).await;
    assert!(
        body.contains("timed out") || status == StatusCode::GATEWAY_TIMEOUT,
        "{status} {body}"
    );
    assert!(took < Duration::from_millis(2500), "{took:?}");
}

#[actix_web::test]
async fn a_response_over_the_cap_is_refused() {
    let target = Target::start().await;
    let (status, body, _) =
        fetch(hello_rtp(), json!({"url": format!("{}/big", target.base)})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("over 5 MB"), "{body}");
}

#[actix_web::test]
async fn a_plugin_that_declares_no_hosts_has_no_network() {
    let target = Target::start().await;
    let offline = hello_rtp_with(|toml| {
        toml.lines()
            .filter(|l| !l.starts_with("allowed_hosts") && !l.starts_with("host_settings"))
            .collect::<Vec<_>>()
            .join("\n")
    });
    let (status, body, _) = fetch(offline, json!({"url": format!("{}/echo", target.base)})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("declares no hosts"), "{body}");
    assert_eq!(target.hits(), 0);
}

#[actix_web::test]
async fn an_admin_allows_more_hosts_in_the_plugins_settings() {
    let target = Target::start().await;
    let db = TestDb::new().await;
    let state = common::state(&db.pool, common::config()).await;
    state
        .plugins
        .install(&db.pool, hello_rtp(), Source::Upload)
        .await
        .unwrap();
    let app = common::app_with(&state).await;
    let token = common::create_test_token(&db.pool).await;
    let localhost = format!("{}/echo", target.base.replace("127.0.0.1", "localhost"));
    let call = |url: String| {
        test::TestRequest::post()
            .uri("/api/plugins/hello/fetch")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({"url": url}))
            .to_request()
    };
    let settings = |value: &str| {
        test::TestRequest::put()
            .uri("/api/settings/plugins/hello/settings")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({"apiHosts": value}))
            .to_request()
    };

    let resp = test::call_service(&app, call(localhost.clone())).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "not yet allowed");

    // Something that is not a host is refused, and allows nothing.
    let resp = test::call_service(&app, settings("https://localhost")).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    assert!(body.contains("apiHosts"), "{body}");

    // Several hosts, a wildcard among them.
    let resp = test::call_service(&app, settings("*.example.com, localhost")).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = test::call_service(&app, call(localhost.clone())).await;
    let body = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    assert_eq!(body, "200 GET/hello ");

    // Taken back: refused again, from the next request on.
    test::call_service(&app, settings("")).await;
    let resp = test::call_service(&app, call(localhost)).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(target.hits(), 1);
}
