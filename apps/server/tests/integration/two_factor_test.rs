//! Two-factor sign-in: setup, the code step of a password login, recovery
//! codes, turning it off, and an admin's reset.

use actix_web::cookie::Cookie;
use actix_web::dev::{Service, ServiceResponse};
use actix_web::test;
use chrono::Utc;
use rustrak::models::UserRole;
use rustrak::services::two_factor::{base32_decode, hotp, step_at};
use serde_json::{Value, json};

use crate::common::{TestDb, login, seed_user, token_for};

trait App: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {}
impl<S> App for S where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>
{
}

/// The session cookie a response set, or the one sent when it set none.
fn next_cookie(resp: &ServiceResponse, sent: Option<&Cookie<'static>>) -> Option<Cookie<'static>> {
    resp.response()
        .cookies()
        .next()
        .map(|c| c.into_owned())
        .or_else(|| sent.cloned())
}

async fn post(
    app: &impl App,
    uri: &str,
    cookie: Option<&Cookie<'static>>,
    body: Value,
) -> ServiceResponse {
    let mut req = test::TestRequest::post().uri(uri).set_json(body);
    if let Some(c) = cookie {
        req = req.cookie(c.clone());
    }
    test::call_service(app, req.to_request()).await
}

fn now_step() -> i64 {
    step_at(Utc::now().timestamp())
}

/// The code of `secret` at `step`.
fn code_at(secret: &str, step: i64) -> String {
    let key = base32_decode(secret).unwrap();
    format!("{:06}", hotp(&key, step as u64).unwrap())
}

/// A six-digit code the server cannot accept for `secret`: none of the steps
/// around now, with room for the clock to move during the test.
fn wrong_code(secret: &str) -> String {
    let near: Vec<String> = (-3..=3).map(|offset| code(secret, offset)).collect();
    (0..)
        .map(|n| format!("{n:06}"))
        .find(|candidate| !near.contains(candidate))
        .unwrap()
}

/// The code of `secret` `offset` steps from now.
fn code(secret: &str, offset: i64) -> String {
    code_at(secret, now_step() + offset)
}

/// Turns two-factor sign-in on for a signed-in user; returns the secret, the
/// recovery codes and the step of the code it confirmed.
async fn enable(app: &impl App, cookie: &mut Cookie<'static>) -> (String, Vec<String>, i64) {
    let resp = post(
        app,
        "/auth/me/two-factor/setup",
        Some(cookie),
        json!({ "password": "password123" }),
    )
    .await;
    assert_eq!(resp.status(), 200);
    *cookie = next_cookie(&resp, Some(cookie)).unwrap();
    let body: Value = test::read_body_json(resp).await;
    let secret = body["secret"].as_str().unwrap().to_string();
    assert!(
        body["otpauth_uri"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/Rustrak:")
    );

    let step = now_step();
    let resp = post(
        app,
        "/auth/me/two-factor/enable",
        Some(cookie),
        json!({ "code": code_at(&secret, step) }),
    )
    .await;
    assert_eq!(resp.status(), 200);
    // Turning it on ends every session but this one, under a new id.
    *cookie = next_cookie(&resp, Some(cookie)).unwrap();
    let body: Value = test::read_body_json(resp).await;
    let codes: Vec<String> = serde_json::from_value(body["recovery_codes"].clone()).unwrap();
    assert_eq!(codes.len(), 10);
    (secret, codes, step)
}

/// The password step; returns the response's cookie and status.
async fn password_step(app: &impl App, email: &str) -> (u16, Option<Cookie<'static>>, Value) {
    let resp = post(
        app,
        "/auth/login",
        None,
        json!({ "email": email, "password": "password123" }),
    )
    .await;
    let status = resp.status().as_u16();
    let cookie = next_cookie(&resp, None);
    let body: Value = test::read_body_json(resp).await;
    (status, cookie, body)
}

async fn me_status(app: &impl App, cookie: &Cookie<'static>) -> u16 {
    let req = test::TestRequest::get()
        .uri("/auth/me")
        .cookie(cookie.clone())
        .to_request();
    test::call_service(app, req).await.status().as_u16()
}

#[actix_web::test]
async fn a_password_login_waits_for_the_code_when_two_factor_is_on() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "ana@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "ana@x.com").await;
    let (secret, _, step) = enable(&app, &mut cookie).await;

    let (status, pending, body) = password_step(&app, "ana@x.com").await;
    assert_eq!(status, 202);
    assert_eq!(body, json!({ "two_factor_required": true }));
    let pending = pending.expect("session cookie");
    // The password alone signs nobody in.
    assert_eq!(me_status(&app, &pending).await, 401);

    let resp = post(
        &app,
        "/auth/login/two-factor",
        Some(&pending),
        json!({ "code": wrong_code(&secret) }),
    )
    .await;
    assert_eq!(resp.status(), 401);

    // The code of the step `enable` used is spent; the next one works.
    let resp = post(
        &app,
        "/auth/login/two-factor",
        Some(&pending),
        json!({ "code": code_at(&secret, step) }),
    )
    .await;
    assert_eq!(resp.status(), 401, "a code is accepted once only");

    // As an app shows it, with a space in the middle.
    let next = code_at(&secret, step + 1);
    let resp = post(
        &app,
        "/auth/login/two-factor",
        Some(&pending),
        json!({ "code": format!("{} {}", &next[..3], &next[3..]) }),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let signed_in = next_cookie(&resp, Some(&pending)).unwrap();
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["user"]["email"], "ana@x.com");
    assert_eq!(me_status(&app, &signed_in).await, 200);

    // The pending sign-in is gone with it.
    let resp = post(
        &app,
        "/auth/login/two-factor",
        Some(&signed_in),
        json!({ "code": code(&secret, 1) }),
    )
    .await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
async fn turning_two_factor_on_ends_the_other_sessions() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "eve@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let other = login(&app, "eve@x.com").await;
    let mut cookie = login(&app, "eve@x.com").await;
    let before = cookie.clone();
    enable(&app, &mut cookie).await;

    assert_eq!(me_status(&app, &other).await, 401, "another browser");
    assert_eq!(
        me_status(&app, &before).await,
        401,
        "the old id of this one"
    );
    assert_eq!(me_status(&app, &cookie).await, 200, "this browser stays in");
}

#[actix_web::test]
async fn a_recovery_code_signs_in_once() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "ben@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "ben@x.com").await;
    let (_, codes, _) = enable(&app, &mut cookie).await;

    let (_, pending, _) = password_step(&app, "ben@x.com").await;
    let pending = pending.unwrap();
    // As typed by a person: uppercase, with spaces.
    let typed = format!(" {} ", codes[0].to_uppercase());
    let resp = post(
        &app,
        "/auth/login/two-factor",
        Some(&pending),
        json!({ "code": typed }),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let signed_in = next_cookie(&resp, Some(&pending)).unwrap();

    let req = test::TestRequest::get()
        .uri("/auth/me/two-factor")
        .cookie(signed_in)
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["recovery_codes_remaining"], 9);

    let (_, pending, _) = password_step(&app, "ben@x.com").await;
    let resp = post(
        &app,
        "/auth/login/two-factor",
        pending.as_ref(),
        json!({ "code": codes[0] }),
    )
    .await;
    assert_eq!(resp.status(), 401, "a recovery code works once");
}

#[actix_web::test]
async fn guesses_at_the_code_are_rate_limited_per_account() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "cy@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "cy@x.com").await;
    let (secret, _, _) = enable(&app, &mut cookie).await;

    for round in 0..2 {
        // A fresh password step does not reset the count.
        let (_, pending, _) = password_step(&app, "cy@x.com").await;
        let tries = if round == 0 { 3 } else { 2 };
        for _ in 0..tries {
            let resp = post(
                &app,
                "/auth/login/two-factor",
                pending.as_ref(),
                json!({ "code": wrong_code(&secret) }),
            )
            .await;
            assert_eq!(resp.status(), 401, "round {round}");
        }
    }
    let (_, pending, _) = password_step(&app, "cy@x.com").await;
    let resp = post(
        &app,
        "/auth/login/two-factor",
        pending.as_ref(),
        json!({ "code": code(&secret, 1) }),
    )
    .await;
    assert_eq!(resp.status(), 429);
}

/// A sign-in left over from before a password change is refused without
/// spending the account's code budget.
#[actix_web::test]
async fn a_stale_sign_in_spends_no_code_attempt() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "flo@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "flo@x.com").await;
    let (secret, _, _) = enable(&app, &mut cookie).await;

    let mut stale = Vec::new();
    for _ in 0..6 {
        stale.push(password_step(&app, "flo@x.com").await.1);
    }
    let resp = post(
        &app,
        "/auth/me/password",
        Some(&cookie),
        json!({ "current_password": "password123", "new_password": "password456" }),
    )
    .await;
    assert_eq!(resp.status(), 204);
    for pending in &stale {
        let resp = post(
            &app,
            "/auth/login/two-factor",
            pending.as_ref(),
            json!({ "code": wrong_code(&secret) }),
        )
        .await;
        assert_eq!(resp.status(), 401);
    }

    let resp = post(
        &app,
        "/auth/login",
        None,
        json!({ "email": "flo@x.com", "password": "password456" }),
    )
    .await;
    assert_eq!(resp.status(), 202);
    let pending = next_cookie(&resp, None);
    let resp = post(
        &app,
        "/auth/login/two-factor",
        pending.as_ref(),
        json!({ "code": code(&secret, 1) }),
    )
    .await;
    assert_eq!(resp.status(), 200);
}

/// Guessing the password where a signed-in session confirms it (to turn
/// two-factor sign-in off, say) spends the same budget a password login does.
#[actix_web::test]
async fn guesses_at_the_password_behind_a_session_are_rate_limited() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "gus@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "gus@x.com").await;
    enable(&app, &mut cookie).await;

    let mut statuses = Vec::new();
    for _ in 0..10 {
        let resp = post(
            &app,
            "/auth/me/two-factor/disable",
            Some(&cookie),
            json!({ "password": "wrong" }),
        )
        .await;
        statuses.push(resp.status().as_u16());
    }
    assert_eq!(statuses.last(), Some(&429), "{statuses:?}");
    let resp = post(
        &app,
        "/auth/me/two-factor/disable",
        Some(&cookie),
        json!({ "password": "password123" }),
    )
    .await;
    assert_eq!(resp.status(), 429, "even the right password waits");
}

/// The code budget is not the password one: a login whose "email" names the
/// budget's key must not spend another account's codes.
#[actix_web::test]
async fn password_logins_cannot_spend_an_accounts_code_budget() {
    let db = TestDb::new().await;
    let user = seed_user(&db.pool, "hal@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "hal@x.com").await;
    let (_, codes, _) = enable(&app, &mut cookie).await;

    for email in [format!("two-factor:{}", user.id), user.id.to_string()] {
        for _ in 0..11 {
            post(
                &app,
                "/auth/login",
                None,
                json!({ "email": email, "password": "x" }),
            )
            .await;
        }
    }

    let (_, pending, _) = password_step(&app, "hal@x.com").await;
    let resp = post(
        &app,
        "/auth/login/two-factor",
        pending.as_ref(),
        json!({ "code": codes[0] }),
    )
    .await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
async fn setup_needs_the_password_and_enable_the_right_code() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "dee@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let cookie = login(&app, "dee@x.com").await;

    let resp = post(
        &app,
        "/auth/me/two-factor/setup",
        Some(&cookie),
        json!({ "password": "wrong" }),
    )
    .await;
    assert_eq!(resp.status(), 400);

    let resp = post(
        &app,
        "/auth/me/two-factor/enable",
        Some(&cookie),
        json!({ "code": "123456" }),
    )
    .await;
    assert_eq!(resp.status(), 404, "no setup in progress");

    let resp = post(
        &app,
        "/auth/me/two-factor/setup",
        Some(&cookie),
        json!({ "password": "password123" }),
    )
    .await;
    let cookie = next_cookie(&resp, Some(&cookie)).unwrap();
    let body: Value = test::read_body_json(resp).await;
    let secret = body["secret"].as_str().unwrap().to_string();
    let wrong = wrong_code(&secret);
    let resp = post(
        &app,
        "/auth/me/two-factor/enable",
        Some(&cookie),
        json!({ "code": wrong }),
    )
    .await;
    assert_eq!(resp.status(), 400);

    // Still off: the password alone signs in.
    let (status, _, _) = password_step(&app, "dee@x.com").await;
    assert_eq!(status, 200);
}

#[actix_web::test]
async fn turning_it_off_needs_the_password() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "eve@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "eve@x.com").await;
    enable(&app, &mut cookie).await;

    let resp = post(
        &app,
        "/auth/me/two-factor/disable",
        Some(&cookie),
        json!({ "password": "wrong" }),
    )
    .await;
    assert_eq!(resp.status(), 400);
    let resp = post(
        &app,
        "/auth/me/two-factor/disable",
        Some(&cookie),
        json!({ "password": "password123" }),
    )
    .await;
    assert_eq!(resp.status(), 204);

    let (status, _, _) = password_step(&app, "eve@x.com").await;
    assert_eq!(status, 200);
}

#[actix_web::test]
async fn new_recovery_codes_replace_the_old_ones() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "fay@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "fay@x.com").await;
    let (_, old, _) = enable(&app, &mut cookie).await;

    let resp = post(
        &app,
        "/auth/me/two-factor/recovery-codes",
        Some(&cookie),
        json!({ "password": "password123" }),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    let new: Vec<String> = serde_json::from_value(body["recovery_codes"].clone()).unwrap();

    let (_, pending, _) = password_step(&app, "fay@x.com").await;
    let resp = post(
        &app,
        "/auth/login/two-factor",
        pending.as_ref(),
        json!({ "code": old[0] }),
    )
    .await;
    assert_eq!(resp.status(), 401);
    let resp = post(
        &app,
        "/auth/login/two-factor",
        pending.as_ref(),
        json!({ "code": new[0] }),
    )
    .await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
async fn an_admin_resets_a_member_and_ends_their_sessions() {
    let db = TestDb::new().await;
    let owner = seed_user(&db.pool, "owner@x.com", UserRole::Admin).await;
    let member = seed_user(&db.pool, "gus@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let member_cookie = login(&app, "gus@x.com").await;
    let mut member_cookie = member_cookie;
    enable(&app, &mut member_cookie).await;

    let owner_token = token_for(&db.pool, owner.id).await;
    let req = test::TestRequest::get()
        .uri("/api/team")
        .insert_header(("Authorization", format!("Bearer {owner_token}")))
        .to_request();
    let team: Value = test::call_and_read_body_json(&app, req).await;
    let row = team
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["id"] == member.id)
        .unwrap();
    assert_eq!(row["two_factor_enabled"], true);

    let reset = |token: String, id: i32| {
        test::TestRequest::delete()
            .uri(&format!("/api/team/{id}/two-factor"))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };

    // A member cannot, and nobody resets their own around the password.
    let member_token = token_for(&db.pool, member.id).await;
    let resp = test::call_service(&app, reset(member_token, owner.id)).await;
    assert_eq!(resp.status(), 403);
    let resp = test::call_service(&app, reset(owner_token.clone(), owner.id)).await;
    assert_eq!(resp.status(), 403);

    let resp = test::call_service(&app, reset(owner_token.clone(), member.id)).await;
    assert_eq!(resp.status(), 204);
    assert_eq!(me_status(&app, &member_cookie).await, 401);
    let (status, _, _) = password_step(&app, "gus@x.com").await;
    assert_eq!(status, 200);

    let resp = test::call_service(&app, reset(owner_token, member.id)).await;
    assert_eq!(resp.status(), 404, "already off");
}

/// Signing in keeps the session's state, so a setup another account started
/// in the same browser is not this one's to finish.
#[actix_web::test]
async fn a_setup_belongs_to_the_user_who_started_it() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "ivy@x.com", UserRole::Member).await;
    seed_user(&db.pool, "jo@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let ivy = login(&app, "ivy@x.com").await;

    let resp = post(
        &app,
        "/auth/me/two-factor/setup",
        Some(&ivy),
        json!({ "password": "password123" }),
    )
    .await;
    let ivy = next_cookie(&resp, Some(&ivy)).unwrap();
    let body: Value = test::read_body_json(resp).await;
    let secret = body["secret"].as_str().unwrap().to_string();

    // Jo signs in in the same browser, without signing Ivy out.
    let resp = post(
        &app,
        "/auth/login",
        Some(&ivy),
        json!({ "email": "jo@x.com", "password": "password123" }),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let jo = next_cookie(&resp, Some(&ivy)).unwrap();

    let resp = post(
        &app,
        "/auth/me/two-factor/enable",
        Some(&jo),
        json!({ "code": code(&secret, 0) }),
    )
    .await;
    assert_eq!(resp.status(), 404);
}

/// A pending sign-in holds no `user_id`, so revoking sessions on a new
/// password cannot reach it: it ends because the password it was started with
/// is not the account's any more, and spends no code doing so.
#[actix_web::test]
async fn a_new_password_ends_a_pending_sign_in() {
    let db = TestDb::new().await;
    let kai = seed_user(&db.pool, "kai@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "kai@x.com").await;
    let (_, codes, _) = enable(&app, &mut cookie).await;

    let (status, pending, _) = password_step(&app, "kai@x.com").await;
    assert_eq!(status, 202);

    let kai = rustrak::services::UsersService::get_by_id(&db.pool, kai.id)
        .await
        .unwrap()
        .unwrap();
    rustrak::services::UsersService::change_password(&db.pool, kai, "password123", "new-one")
        .await
        .unwrap();

    let resp = post(
        &app,
        "/auth/login/two-factor",
        pending.as_ref(),
        json!({ "code": codes[0] }),
    )
    .await;
    assert_eq!(resp.status(), 401);
    let left: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM user_recovery_codes WHERE used_at IS NULL")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(left.0, 10, "no code spent");
}

/// Two sign-ins redeeming one code at the same moment: the conditional write
/// lets exactly one through, whichever kind of code it is.
async fn redeemed_once(app: &impl App, email: &str, code: &str) {
    let (_, first, _) = password_step(app, email).await;
    let (_, second, _) = password_step(app, email).await;
    let (first, second) = (first.unwrap(), second.unwrap());
    let (a, b) = tokio::join!(
        post(
            app,
            "/auth/login/two-factor",
            Some(&first),
            json!({ "code": code })
        ),
        post(
            app,
            "/auth/login/two-factor",
            Some(&second),
            json!({ "code": code })
        ),
    );

    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 401]);
    for (resp, pending) in [(a, first), (b, second)] {
        let signed_in = resp.status() == 200;
        let cookie = next_cookie(&resp, Some(&pending)).unwrap();
        let expected = if signed_in { 200 } else { 401 };
        assert_eq!(me_status(app, &cookie).await, expected);
    }
}

#[actix_web::test]
async fn a_recovery_code_redeemed_twice_at_once_signs_in_once() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "lee@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "lee@x.com").await;
    let (_, codes, _) = enable(&app, &mut cookie).await;

    redeemed_once(&app, "lee@x.com", &codes[0]).await;
}

#[actix_web::test]
async fn a_totp_code_redeemed_twice_at_once_signs_in_once() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "max@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "max@x.com").await;
    let (secret, _, step) = enable(&app, &mut cookie).await;

    redeemed_once(&app, "max@x.com", &code_at(&secret, step + 1)).await;
}

/// Only wrong codes count: someone who signs in often is never locked out.
#[actix_web::test]
async fn right_codes_do_not_use_up_the_code_budget() {
    let db = TestDb::new().await;
    seed_user(&db.pool, "noa@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "noa@x.com").await;
    let (_, codes, _) = enable(&app, &mut cookie).await;

    for code in &codes[..7] {
        let (_, pending, _) = password_step(&app, "noa@x.com").await;
        let resp = post(
            &app,
            "/auth/login/two-factor",
            pending.as_ref(),
            json!({ "code": code }),
        )
        .await;
        assert_eq!(resp.status(), 200);
    }
}

/// Recovery codes exist only while two-factor sign-in is on: turning it off
/// takes them along, and new ones cannot be made for an account without it.
#[actix_web::test]
async fn recovery_codes_do_not_outlive_two_factor() {
    use rustrak::services::TwoFactorService;

    let db = TestDb::new().await;
    let user = seed_user(&db.pool, "oz@x.com", UserRole::Member).await;
    let app = crate::common::app(&db.pool).await;
    let mut cookie = login(&app, "oz@x.com").await;
    enable(&app, &mut cookie).await;
    let codes = || async {
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM user_recovery_codes")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        n
    };
    assert_eq!(codes().await, 10);

    assert!(TwoFactorService::disable(&db.pool, user.id).await.unwrap());
    assert_eq!(codes().await, 0);

    // A regeneration that lost the race with turning it off writes nothing.
    let regenerated = TwoFactorService::regenerate_recovery_codes(&db.pool, user.id)
        .await
        .unwrap();
    assert!(regenerated.is_none());
    assert_eq!(codes().await, 0);

    // And the schema refuses a code with no enrollment behind it.
    let orphan =
        sqlx::query("INSERT INTO user_recovery_codes (user_id, code_hash) VALUES ($1, 'x')")
            .bind(user.id)
            .execute(&db.pool)
            .await;
    assert!(orphan.is_err());
}
