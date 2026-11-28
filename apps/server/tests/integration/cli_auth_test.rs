//! Browser sign-in for the CLI, end to end.
//!
//! The flow has four steps, and each test walks it the way the CLI does:
//! the consent read, the approval that mints a code, the redemption that mints
//! a token, and using that token against the API.

use crate::common::TestDb;
use actix_web::test;
use base64::Engine;
use serde_json::{json, Value};

/// A PKCE pair, as the CLI makes one: 32 random bytes, base64url, no padding.
fn pkce() -> (String, String) {
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode([7u8; 32])
        .trim_end_matches('=')
        .to_string();
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()))
        .trim_end_matches('=')
        .to_string();
    (verifier, challenge)
}

use sha2::Digest;

/// Signs a user in, returning the session cookie.
///
/// Takes the app rather than building one: `Config::default()` generates a new
/// session signing key per instance, so a cookie from one app cannot be read by
/// the next.
async fn sign_in<A>(app: &A, db: &TestDb, email: &str, password: &str) -> String
where
    A: actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
{
    use rustrak::models::{CreateUserRequest, UserRole};
    use rustrak::services::UsersService;
    if UsersService::get_by_email(&db.pool, email)
        .await
        .unwrap()
        .is_none()
    {
        UsersService::create_user(
            &db.pool,
            &CreateUserRequest {
                email: email.to_string(),
                password: password.to_string(),
            },
            UserRole::Admin,
        )
        .await
        .unwrap();
    }
    let response = test::call_service(
        app,
        test::TestRequest::post()
            .uri("/auth/login")
            .set_json(json!({ "email": email, "password": password }))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), 200, "sign-in must succeed for the flow");
    // The whole header, attributes included: the session middleware reads the
    // cookie back through it, as `auth_test` does.
    response
        .headers()
        .get("set-cookie")
        .expect("a session cookie")
        .to_str()
        .unwrap()
        .to_string()
}

/// Approves a request and returns the code from the redirect.
async fn approve<A>(app: &A, cookie: &str, body: Value) -> String
where
    A: actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
{
    let response = test::call_service(
        app,
        test::TestRequest::post()
            .uri("/api/cli/authorize")
            .insert_header(("Cookie", cookie))
            .set_json(body)
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), 200, "approval must succeed");
    let json: Value = test::read_body_json(response).await;
    let redirect = json["redirect_to"].as_str().unwrap();
    let query = redirect.split_once('?').unwrap().1;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("code="))
        .expect("the redirect carries a code")
        .to_string()
}

fn request(challenge: &str, redirect: &str) -> Value {
    json!({
        "redirect_uri": redirect,
        "state": "cli-state",
        "code_challenge": challenge,
        "client_name": "rustrak CLI",
    })
}

#[actix_web::test]
async fn a_browser_sign_in_mints_a_usable_api_token() {
    let db = TestDb::new().await;
    let app = crate::common::app(&db.pool).await;
    let cookie = sign_in(&app, &db, "cli@example.com", "password123").await;
    let (verifier, challenge) = pkce();
    let redirect = "http://127.0.0.1:49581/callback";

    let code = approve(
        &app,
        &cookie,
        json!({
            "request": request(&challenge, redirect),
            "approve": true,
            "read_only": false,
        }),
    )
    .await;

    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!(
                "/api/cli/token?code={code}&code_verifier={verifier}&redirect_uri={redirect}"
            ))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), 200, "the code must redeem");
    let json: Value = test::read_body_json(response).await;
    let token = json["token"].as_str().unwrap();
    // The point of the flow: an ordinary API token, not a second credential.
    assert_eq!(token.len(), 40, "an API token is 40 hex characters");
    assert!(token.chars().all(|c| c.is_ascii_hexdigit()));

    // And it works against the API like any other.
    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/projects")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), 200, "the minted token must authenticate");
}

#[actix_web::test]
async fn a_read_only_approval_cannot_write() {
    let db = TestDb::new().await;
    let app = crate::common::app(&db.pool).await;
    let cookie = sign_in(&app, &db, "readonly@example.com", "password123").await;
    let (verifier, challenge) = pkce();
    let redirect = "http://127.0.0.1:49581/callback";

    let code = approve(
        &app,
        &cookie,
        json!({
            "request": request(&challenge, redirect),
            "approve": true,
            "read_only": true,
        }),
    )
    .await;

    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!(
                "/api/cli/token?code={code}&code_verifier={verifier}&redirect_uri={redirect}"
            ))
            .to_request(),
    )
    .await;
    let json: Value = test::read_body_json(response).await;
    let token = json["token"].as_str().unwrap().to_string();

    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/projects")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), 200, "a read-only token reads");

    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/projects")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(json!({ "name": "should not exist" }))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), 403, "a read-only token must not write");
}

#[actix_web::test]
async fn a_code_is_single_use() {
    let db = TestDb::new().await;
    let app = crate::common::app(&db.pool).await;
    let cookie = sign_in(&app, &db, "once@example.com", "password123").await;
    let (verifier, challenge) = pkce();
    let redirect = "http://127.0.0.1:49581/callback";
    let code = approve(
        &app,
        &cookie,
        json!({ "request": request(&challenge, redirect), "approve": true }),
    )
    .await;

    let uri =
        format!("/api/cli/token?code={code}&code_verifier={verifier}&redirect_uri={redirect}");
    let first = test::call_service(&app, test::TestRequest::get().uri(&uri).to_request()).await;
    assert_eq!(first.status(), 200);
    let second = test::call_service(&app, test::TestRequest::get().uri(&uri).to_request()).await;
    assert_eq!(second.status(), 400, "a spent code must not redeem again");
}

/// A wrong verifier is not a retryable mistake: the code is burned, so a
/// stolen code cannot be guessed at. This caught a real bug — the delete ran
/// in a transaction that was rolled back on the early return, leaving the code
/// live for a second attempt.
#[actix_web::test]
async fn a_wrong_verifier_burns_the_code() {
    let db = TestDb::new().await;
    let app = crate::common::app(&db.pool).await;
    let cookie = sign_in(&app, &db, "burn@example.com", "password123").await;
    let (verifier, challenge) = pkce();
    let redirect = "http://127.0.0.1:49581/callback";
    let code = approve(
        &app,
        &cookie,
        json!({ "request": request(&challenge, redirect), "approve": true }),
    )
    .await;

    let wrong = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([9u8; 32]);
    let attempt = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!(
                "/api/cli/token?code={code}&code_verifier={wrong}&redirect_uri={redirect}"
            ))
            .to_request(),
    )
    .await;
    assert_eq!(attempt.status(), 400);

    let retry = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!(
                "/api/cli/token?code={code}&code_verifier={verifier}&redirect_uri={redirect}"
            ))
            .to_request(),
    )
    .await;
    assert_eq!(
        retry.status(),
        400,
        "the code must be burned, not left redeemable"
    );
}

#[actix_web::test]
async fn a_public_redirect_is_refused() {
    let db = TestDb::new().await;
    let app = crate::common::app(&db.pool).await;
    let cookie = sign_in(&app, &db, "redirect@example.com", "password123").await;
    let (_, challenge) = pkce();

    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/cli/authorize")
            .insert_header(("Cookie", cookie))
            .set_json(json!({
                "request": request(&challenge, "https://evil.example/callback"),
                "approve": true,
            }))
            .to_request(),
    )
    .await;
    assert_eq!(
        response.status(),
        400,
        "a code must never be sent to a host the CLI is not listening on"
    );
}

#[actix_web::test]
async fn denying_returns_an_error_and_mints_nothing() {
    let db = TestDb::new().await;
    let app = crate::common::app(&db.pool).await;
    let cookie = sign_in(&app, &db, "deny@example.com", "password123").await;
    let (_, challenge) = pkce();
    let redirect = "http://127.0.0.1:49581/callback";

    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/cli/authorize")
            .insert_header(("Cookie", cookie))
            .set_json(json!({
                "request": request(&challenge, redirect),
                "approve": false,
            }))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), 200);
    let json: Value = test::read_body_json(response).await;
    let redirect_to = json["redirect_to"].as_str().unwrap();
    assert!(redirect_to.contains("error=access_denied"));
    assert!(!redirect_to.contains("code="), "no code on a refusal");
}
