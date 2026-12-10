//! `RUSTRAK_AUTH_TRUSTED_NETWORKS`: a request whose socket comes from a
//! trusted network acts as the owner with no sign-in (#732), and nothing a
//! browser page can send turns that into access for another site.

use crate::common::TestDb;
use actix_web::test;
use rustrak::models::{CreateUserRequest, UserRole};
use rustrak::services::UsersService;
use serde_json::Value;
use std::net::SocketAddr;

const LOOPBACK: &str = "127.0.0.1:40000";

async fn user(pool: &rustrak::db::DbPool, email: &str, role: UserRole) {
    let req = CreateUserRequest {
        email: email.to_string(),
        password: "password123".to_string(),
    };
    UsersService::create_user(pool, &req, role).await.unwrap();
}

/// An app trusting `networks`, with an owner and a later member.
async fn app(
    networks: &[&str],
) -> (
    TestDb,
    impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
) {
    let db = TestDb::new().await;
    user(&db.pool, "owner@example.com", UserRole::Admin).await;
    user(&db.pool, "member@example.com", UserRole::Member).await;
    let mut config = crate::common::config();
    config.auth_trusted_networks = networks.iter().map(|n| n.parse().unwrap()).collect();
    let app = crate::common::app_with_config(&db.pool, config).await;
    (db, app)
}

fn me(peer: &str) -> test::TestRequest {
    test::TestRequest::get()
        .uri("/auth/me")
        .peer_addr(peer.parse::<SocketAddr>().unwrap())
        .insert_header(("Host", "localhost:8080"))
}

#[actix_web::test]
async fn a_trusted_peer_acts_as_the_owner_without_signing_in() {
    let (_db, app) = app(&["127.0.0.0/8"]).await;

    let resp = test::call_service(&app, me(LOOPBACK).to_request()).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["email"], "owner@example.com");

    let projects = test::TestRequest::get()
        .uri("/api/projects")
        .peer_addr(LOOPBACK.parse().unwrap())
        .insert_header(("Host", "localhost:8080"))
        .to_request();
    assert_eq!(test::call_service(&app, projects).await.status(), 200);
}

#[actix_web::test]
async fn an_ipv4_mapped_peer_matches_an_ipv4_network() {
    let (_db, app) = app(&["10.0.0.0/8"]).await;
    let resp = test::call_service(&app, me("[::ffff:10.1.2.3]:40000").to_request()).await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
async fn a_peer_outside_the_networks_must_sign_in() {
    let (_db, app) = app(&["10.0.0.0/8"]).await;
    let resp = test::call_service(&app, me(LOOPBACK).to_request()).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
async fn nothing_is_trusted_by_default() {
    let (_db, app) = app(&[]).await;
    let resp = test::call_service(&app, me(LOOPBACK).to_request()).await;
    assert_eq!(resp.status(), 401);
}

/// CORS allows any origin, so without this any page the operator opens could
/// read the API through their browser, which connects from a trusted address.
#[actix_web::test]
async fn a_request_from_another_site_is_not_trusted() {
    let (_db, app) = app(&["127.0.0.0/8"]).await;

    let by_origin = me(LOOPBACK)
        .insert_header(("Origin", "https://evil.example"))
        .to_request();
    assert_eq!(test::call_service(&app, by_origin).await.status(), 401);

    // A dev server on another port is the same site, not the same origin.
    let by_fetch_site = me(LOOPBACK)
        .insert_header(("Sec-Fetch-Site", "same-site"))
        .to_request();
    assert_eq!(test::call_service(&app, by_fetch_site).await.status(), 401);
}

/// DNS rebinding: a page on evil.example whose name now resolves to
/// 127.0.0.1 is same-origin with itself, but it names its own host.
#[actix_web::test]
async fn a_host_that_is_not_this_server_is_not_trusted() {
    let (_db, app) = app(&["127.0.0.0/8"]).await;
    let req = me(LOOPBACK)
        .insert_header(("Host", "evil.example:8080"))
        .insert_header(("Sec-Fetch-Site", "same-origin"))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 401);

    // A same-origin fetch sets any header with no preflight, so a forwarded
    // host must not stand in for the one the browser sent.
    for (name, value) in [
        ("X-Forwarded-Host", "localhost:8080"),
        ("Forwarded", "host=localhost:8080"),
    ] {
        let req = me(LOOPBACK)
            .insert_header(("Host", "evil.example:8080"))
            .insert_header((name, value))
            .insert_header(("Sec-Fetch-Site", "same-origin"))
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 401, "{name}");
    }
}

#[actix_web::test]
async fn the_dashboard_itself_is_trusted() {
    let (_db, app) = app(&["127.0.0.0/8"]).await;
    let req = me(LOOPBACK)
        .insert_header(("Sec-Fetch-Site", "same-origin"))
        .insert_header(("Origin", "http://localhost:8080"))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);
}

#[::core::prelude::v1::test]
fn a_malformed_network_is_rejected() {
    for bad in ["10.0.0.0/33", "::/129", "localhost", "10.0.0.0/", ""] {
        assert!(
            bad.parse::<rustrak::auth::TrustedNetwork>().is_err(),
            "{bad:?} must not parse"
        );
    }
    assert!("::1".parse::<rustrak::auth::TrustedNetwork>().is_ok());
}

/// A configured IPv4-mapped address is the IPv4 address, prefix and all.
#[::core::prelude::v1::test]
fn a_mapped_network_trusts_only_its_ipv4_addresses() {
    let net = |s: &str| s.parse::<rustrak::auth::TrustedNetwork>().unwrap();
    let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();

    let one = net("::ffff:127.0.0.1");
    assert!(one.contains(ip("127.0.0.1")));
    assert!(one.contains(ip("::ffff:127.0.0.1")));
    assert!(!one.contains(ip("203.0.113.25")));
    assert!(!one.contains(ip("127.0.0.2")));

    let range = net("::ffff:10.0.0.0/104");
    assert!(range.contains(ip("10.9.9.9")));
    assert!(!range.contains(ip("11.0.0.1")));

    assert!(
        "::ffff:0.0.0.0/95"
            .parse::<rustrak::auth::TrustedNetwork>()
            .is_err()
    );
}
