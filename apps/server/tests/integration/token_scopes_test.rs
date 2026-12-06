//! API tokens: hashed at rest, limited to chosen permissions and projects,
//! never beyond their owner, and optionally expiring.

use crate::common::TestDb;
use actix_web::{cookie::Cookie, test};
use rustrak::db::DbPool;
use rustrak::models::rbac::{Action, Resource};
use rustrak::models::{CreateProject, CreateUserRequest, UserRole};
use rustrak::services::{AuthTokenService, ProjectService, UsersService};
use serde_json::{Value, json};

async fn status<S>(app: &S, uri: &str, token: &str) -> u16
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let req = test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    test::call_service(app, req).await.status().as_u16()
}

async fn owner_token(pool: &DbPool) -> (i32, String) {
    let u = UsersService::create_user(
        pool,
        &CreateUserRequest {
            email: "o@x.com".into(),
            password: "password123".into(),
        },
        UserRole::Admin,
    )
    .await
    .unwrap();
    let t = AuthTokenService::create_for_user(
        pool,
        rustrak::models::CreateAuthToken::default(),
        Some(u.id),
    )
    .await
    .unwrap();
    (u.id, t.token)
}

async fn project(pool: &DbPool, name: &str) -> i32 {
    ProjectService::create(
        pool,
        CreateProject {
            name: name.into(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id
}

/// Signs in, for what only a session may do.
async fn login<S>(app: &S, email: &str) -> Cookie<'static>
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let req = test::TestRequest::post()
        .uri("/auth/login")
        .set_json(json!({ "email": email, "password": "password123" }))
        .to_request();
    let resp = test::call_service(app, req).await;
    assert_eq!(resp.status(), 200);

    resp.response().cookies().next().unwrap().into_owned()
}

async fn create<S>(app: &S, session: &Cookie<'static>, body: Value) -> (u16, Value)
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let req = test::TestRequest::post()
        .uri("/api/tokens")
        .cookie(session.clone())
        .set_json(body)
        .to_request();
    let resp = test::call_service(app, req).await;
    let status = resp.status().as_u16();
    (status, test::read_body_json(resp).await)
}

#[actix_web::test]
async fn a_token_is_limited_to_its_permissions_and_projects() {
    let db = TestDb::new().await;
    owner_token(&db.pool).await;
    let p1 = project(&db.pool, "p1").await;
    let p2 = project(&db.pool, "p2").await;
    let app = crate::common::app(&db.pool).await;
    let session = login(&app, "o@x.com").await;

    let (code, body) = create(
        &app,
        &session,
        json!({
            "description": "ci",
            "permissions": [{ "resource": "logs", "action": "read" }],
            "project_ids": [p1],
        }),
    )
    .await;
    assert_eq!(code, 201, "{body}");
    assert_eq!(
        body["permissions"],
        json!([{ "resource": "logs", "action": "read" }])
    );
    assert_eq!(body["project_ids"], json!([p1]));
    let scoped = body["token"].as_str().unwrap().to_string();

    assert_eq!(
        status(&app, &format!("/api/projects/{p1}/logs"), &scoped).await,
        200
    );
    assert_eq!(
        status(&app, &format!("/api/projects/{p1}/issues"), &scoped).await,
        403
    );
    assert_eq!(
        status(&app, &format!("/api/projects/{p2}/logs"), &scoped).await,
        404
    );
    assert_eq!(status(&app, "/api/integrations", &scoped).await, 403);
}

#[actix_web::test]
async fn a_token_never_exceeds_its_owner() {
    let db = TestDb::new().await;
    let p = project(&db.pool, "p").await;
    let member = UsersService::create_user(
        &db.pool,
        &CreateUserRequest {
            email: "m@x.com".into(),
            password: "password123".into(),
        },
        UserRole::Member,
    )
    .await
    .unwrap();
    crate::common::grant_project_role(&db.pool, p, member.id, "Viewer")
        .await
        .unwrap();
    let t = AuthTokenService::create_for_user(
        &db.pool,
        rustrak::models::CreateAuthToken::default(),
        Some(member.id),
    )
    .await
    .unwrap();
    let app = crate::common::app(&db.pool).await;

    assert_eq!(
        status(&app, &format!("/api/projects/{p}/issues"), &t.token).await,
        200
    );
    // One channel, with its credentials, is `integrations:read`'s alone.
    assert_eq!(status(&app, "/api/integrations/1", &t.token).await, 403);
}

/// `api-tokens:create` is what makes a token, for anyone who is not an owner.
#[actix_web::test]
async fn creating_a_token_needs_the_permission() {
    let db = TestDb::new().await;
    let u = UsersService::create_user(
        &db.pool,
        &CreateUserRequest {
            email: "noperm@example.com".into(),
            password: "password123".into(),
        },
        UserRole::Member,
    )
    .await
    .unwrap();
    let app = crate::common::app(&db.pool).await;
    let session = login(&app, "noperm@example.com").await;

    let (status, _) = create(&app, &session, json!({"description": "t"})).await;
    assert_eq!(status, 403);

    rustrak::services::RoleService::set_assignments(
        &db.pool,
        u.id,
        &[],
        Some(&rustrak::models::PersonalAccess {
            plugin_permissions: None,
            permissions: vec![rustrak::models::Permission {
                resource: Resource::ApiTokens,
                action: Action::Create,
            }],
            project_ids: None,
        }),
    )
    .await
    .unwrap();
    let (status, _) = create(&app, &session, json!({"description": "t"})).await;
    assert_eq!(status, 201);
}

/// Creates a token with another token, as automation does.
async fn mint<S>(app: &S, token: &str, body: Value) -> (u16, Value)
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let req = test::TestRequest::post()
        .uri("/api/tokens")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(body)
        .to_request();
    let resp = test::call_service(app, req).await;
    let status = resp.status().as_u16();
    (status, test::read_body_json(resp).await)
}

/// A token with `api-tokens:create` mints a narrower one, for automation.
#[actix_web::test]
async fn a_token_creates_a_narrower_token() {
    let db = TestDb::new().await;
    let (_, unrestricted) = owner_token(&db.pool).await;
    let p = project(&db.pool, "p").await;
    let app = crate::common::app(&db.pool).await;

    let (code, body) = mint(
        &app,
        &unrestricted,
        json!({
            "permissions": [{ "resource": "logs", "action": "read" }],
            "project_ids": [p],
        }),
    )
    .await;
    assert_eq!(code, 201, "{body}");
    let child = body["token"].as_str().unwrap();
    assert_eq!(
        status(&app, &format!("/api/projects/{p}/logs"), child).await,
        200
    );
    assert_eq!(
        status(&app, &format!("/api/projects/{p}/issues"), child).await,
        403
    );
}

/// A token minting `{ permissions, project_ids, expires_at }`.
async fn limited_token(
    pool: &DbPool,
    owner_id: i32,
    project_ids: Option<Vec<i32>>,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
) -> String {
    let p = |resource, action| rustrak::models::Permission { resource, action };
    AuthTokenService::create_for_user(
        pool,
        rustrak::models::CreateAuthToken {
            permissions: Some(vec![
                p(Resource::ApiTokens, Action::Create),
                p(Resource::Logs, Action::Read),
            ]),
            project_ids,
            expires_at,
            ..Default::default()
        },
        Some(owner_id),
    )
    .await
    .unwrap()
    .token
}

/// Never more than the token creating it: what it leaves out, it inherits.
#[actix_web::test]
async fn a_minted_token_never_holds_more_permissions_than_its_creator() {
    let db = TestDb::new().await;
    let (owner_id, _) = owner_token(&db.pool).await;
    let p = project(&db.pool, "p").await;
    let parent = limited_token(&db.pool, owner_id, None, None).await;
    let app = crate::common::app(&db.pool).await;

    let (code, _) = mint(
        &app,
        &parent,
        json!({ "permissions": [{ "resource": "issues", "action": "read" }] }),
    )
    .await;
    assert_eq!(code, 403);

    let (code, body) = mint(&app, &parent, json!({})).await;
    assert_eq!(code, 201, "{body}");
    let child = body["token"].as_str().unwrap();
    assert_eq!(
        status(&app, &format!("/api/projects/{p}/logs"), child).await,
        200
    );
    assert_eq!(
        status(&app, &format!("/api/projects/{p}/issues"), child).await,
        403
    );
}

#[actix_web::test]
async fn a_minted_token_never_reaches_more_projects_than_its_creator() {
    let db = TestDb::new().await;
    let (owner_id, _) = owner_token(&db.pool).await;
    let p1 = project(&db.pool, "p1").await;
    let p2 = project(&db.pool, "p2").await;
    let parent = limited_token(&db.pool, owner_id, Some(vec![p1]), None).await;
    let app = crate::common::app(&db.pool).await;

    let (code, _) = mint(&app, &parent, json!({ "project_ids": [p1, p2] })).await;
    assert_eq!(code, 403);

    let (code, body) = mint(&app, &parent, json!({})).await;
    assert_eq!(code, 201, "{body}");
    let child = body["token"].as_str().unwrap();
    assert_eq!(
        status(&app, &format!("/api/projects/{p1}/logs"), child).await,
        200
    );
    assert_eq!(
        status(&app, &format!("/api/projects/{p2}/logs"), child).await,
        404
    );
}

#[actix_web::test]
async fn a_minted_token_never_outlives_its_creator() {
    let db = TestDb::new().await;
    let (owner_id, _) = owner_token(&db.pool).await;
    let expires = chrono::Utc::now() + chrono::Duration::days(1);
    let parent = limited_token(&db.pool, owner_id, None, Some(expires)).await;
    let app = crate::common::app(&db.pool).await;

    let later = expires + chrono::Duration::days(1);
    let (code, _) = mint(&app, &parent, json!({ "expires_at": later })).await;
    assert_eq!(code, 400);

    let (code, body) = mint(&app, &parent, json!({})).await;
    assert_eq!(code, 201, "{body}");
    let inherited: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(body["expires_at"].clone()).unwrap();
    assert_eq!(inherited.timestamp(), expires.timestamp());
}

/// Revoking a token revokes what it minted, and what those minted.
#[actix_web::test]
async fn revoking_a_token_revokes_the_tokens_it_created() {
    let db = TestDb::new().await;
    let (_, owner) = owner_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    let (_, parent) = mint(&app, &owner, json!({})).await;
    let (_, child) = mint(&app, parent["token"].as_str().unwrap(), json!({})).await;
    let (_, grandchild) = mint(&app, child["token"].as_str().unwrap(), json!({})).await;

    let req = test::TestRequest::delete()
        .uri(&format!("/api/tokens/{}", parent["id"]))
        .insert_header(("Authorization", format!("Bearer {owner}")))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 204);

    for t in [&child, &grandchild] {
        assert_eq!(
            status(&app, "/api/tokens", t["token"].as_str().unwrap()).await,
            401
        );
    }
    assert_eq!(status(&app, "/api/tokens", &owner).await, 200);
}

/// A chain of tokens is bounded, so revoking its root always cascades:
/// SQLite stops a cascade 1000 levels down and rolls the revocation back.
#[actix_web::test]
async fn a_chain_of_minted_tokens_stops_at_sixteen() {
    let db = TestDb::new().await;
    let (_, mut token) = owner_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    for _ in 0..16 {
        let (code, body) = mint(&app, &token, json!({})).await;
        assert_eq!(code, 201, "{body}");
        token = body["token"].as_str().unwrap().to_string();
    }
    let (code, _) = mint(&app, &token, json!({})).await;
    assert_eq!(code, 400);
}

/// The listing says which token made which, so revoking one warns first.
#[actix_web::test]
async fn a_token_shows_the_token_that_created_it() {
    let db = TestDb::new().await;
    let (owner_id, owner) = owner_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    let (_, parent) = mint(&app, &owner, json!({})).await;
    let (_, child) = mint(&app, parent["token"].as_str().unwrap(), json!({})).await;

    let req = test::TestRequest::get()
        .uri("/api/tokens")
        .insert_header(("Authorization", format!("Bearer {owner}")))
        .to_request();
    let listed: Vec<Value> = test::read_body_json(test::call_service(&app, req).await).await;
    let of = |id: &Value| listed.iter().find(|t| &t["id"] == id).unwrap().clone();
    assert_eq!(of(&child["id"])["parent_token_id"], parent["id"]);
    // Its owner's: one with none would be a legacy token, holding everything.
    assert_eq!(of(&child["id"])["user_id"], owner_id);
    let unparented = listed.iter().filter(|t| t["parent_token_id"].is_null());
    assert_eq!(
        unparented.count(),
        1,
        "only the owner's, made without a token"
    );
}

#[actix_web::test]
async fn a_token_without_api_tokens_create_cannot_create_tokens() {
    let db = TestDb::new().await;
    let (owner_id, _) = owner_token(&db.pool).await;
    let limited = AuthTokenService::create_for_user(
        &db.pool,
        rustrak::models::CreateAuthToken {
            permissions: Some(vec![rustrak::models::Permission {
                resource: Resource::Logs,
                action: Action::Read,
            }]),
            ..Default::default()
        },
        Some(owner_id),
    )
    .await
    .unwrap()
    .token;
    let app = crate::common::app(&db.pool).await;

    let (code, _) = mint(&app, &limited, json!({ "description": "minted" })).await;
    assert_eq!(code, 403);
}

#[actix_web::test]
async fn a_token_cannot_be_given_what_its_owner_does_not_hold() {
    let db = TestDb::new().await;
    let p = project(&db.pool, "p").await;
    let member = UsersService::create_user(
        &db.pool,
        &CreateUserRequest {
            email: "m@x.com".into(),
            password: "password123".into(),
        },
        UserRole::Member,
    )
    .await
    .unwrap();
    crate::common::grant_project_role(&db.pool, p, member.id, "Viewer")
        .await
        .unwrap();
    let app = crate::common::app(&db.pool).await;
    let session = login(&app, "m@x.com").await;

    let (code, _) = create(
        &app,
        &session,
        json!({ "permissions": [{ "resource": "storage", "action": "delete" }] }),
    )
    .await;
    assert_eq!(code, 403);
    let (code, body) = create(
        &app,
        &session,
        json!({ "permissions": [{ "resource": "logs", "action": "read" }] }),
    )
    .await;
    assert_eq!(code, 201, "held on one project is enough: {body}");
}

#[actix_web::test]
async fn an_expired_token_is_refused() {
    let db = TestDb::new().await;
    owner_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    // The API refuses a past expiry, so the token expires after it is made.
    let expired = AuthTokenService::create(
        &db.pool,
        rustrak::models::CreateAuthToken {
            expires_at: Some(chrono::Utc::now() - chrono::Duration::days(1)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(status(&app, "/api/tokens", &expired.token).await, 401);
}

#[actix_web::test]
async fn tokens_are_stored_hashed_and_shown_only_once() {
    let db = TestDb::new().await;
    let (_, owner) = owner_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    let session = login(&app, "o@x.com").await;
    let (_, body) = create(&app, &session, json!({ "description": "x" })).await;
    let raw = body["token"].as_str().unwrap();
    let id = body["id"].as_i64().unwrap();

    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM auth_tokens WHERE token = $1")
        .bind(raw)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0, "the raw token is never stored");

    let req = test::TestRequest::get()
        .uri(&format!("/api/tokens/{id}"))
        .insert_header(("Authorization", format!("Bearer {owner}")))
        .to_request();
    let shown: Value = test::read_body_json(test::call_service(&app, req).await).await;
    assert!(shown.get("token").is_none(), "{shown}");
    assert_eq!(shown["token_prefix"], format!("{}...", &raw[..8]));
}

#[actix_web::test]
async fn tokens_written_before_hashing_keep_working_once_hashed() {
    let db = TestDb::new().await;
    let raw = "0123456789abcdef0123456789abcdef01234567";
    sqlx::query("INSERT INTO auth_tokens (token, description) VALUES ($1, 'legacy')")
        .bind(raw)
        .execute(&db.pool)
        .await
        .unwrap();
    AuthTokenService::hash_plaintext_tokens(&db.pool)
        .await
        .unwrap();
    assert!(
        AuthTokenService::get_by_token(&db.pool, raw)
            .await
            .unwrap()
            .is_some()
    );
    let app = crate::common::app(&db.pool).await;
    assert_eq!(status(&app, "/api/tokens", raw).await, 200);
}

/// An empty list limits to nothing; only an omitted one means unlimited. Each
/// case empties one field, so a regression in either changes its own answer.
#[actix_web::test]
async fn an_empty_scope_field_reaches_nothing() {
    let db = TestDb::new().await;
    owner_token(&db.pool).await;
    let p = project(&db.pool, "p").await;
    let app = crate::common::app(&db.pool).await;
    let session = login(&app, "o@x.com").await;
    let logs = json!([{ "resource": "logs", "action": "read" }]);

    for scope in [
        json!({ "permissions": [], "project_ids": [p] }),
        json!({ "permissions": logs, "project_ids": [] }),
    ] {
        let (code, body) = create(&app, &session, scope).await;
        assert_eq!(code, 201, "{body}");
        let token = body["token"].as_str().unwrap();
        assert_eq!(
            status(&app, &format!("/api/projects/{p}/logs"), token).await,
            404,
            "{body}"
        );
    }
}
