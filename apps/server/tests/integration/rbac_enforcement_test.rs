//! Endpoints enforce exactly the permission they need, on the scope it applies to.

use crate::common::TestDb;
use actix_web::test;
use rustrak::db::DbPool;
use rustrak::models::rbac::{Action, Resource};
use rustrak::models::{CreateAuthToken, CreateProject, CreateUserRequest, Permission, UserRole};
use rustrak::services::{AuthTokenService, ProjectService, RoleService, UsersService};
use serde_json::Value;

/// A user holding one custom role made of `perms`, on the instance or one
/// project, and a bearer token for them.
pub(super) async fn user_with(
    pool: &DbPool,
    perms: &[(Resource, Action)],
    project: Option<i32>,
) -> String {
    let n = RoleService::list(pool).await.unwrap().len();
    let email = format!("u{n}@example.com");
    let user = UsersService::create_user(
        pool,
        &CreateUserRequest {
            email,
            password: "password123".into(),
        },
        UserRole::Member,
    )
    .await
    .unwrap();
    let role = RoleService::create(
        pool,
        &format!("custom {n}"),
        "",
        perms
            .iter()
            .map(|&(resource, action)| Permission { resource, action })
            .collect(),
        vec![],
    )
    .await
    .unwrap();
    RoleService::assign(pool, user.id, role.id, project)
        .await
        .unwrap();
    AuthTokenService::create_for_user(pool, CreateAuthToken::default(), Some(user.id))
        .await
        .unwrap()
        .token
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

async fn status<S>(app: &S, method: &str, uri: &str, token: &str) -> u16
where
    S: actix_web::dev::Service<
            actix_http::Request,
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
        >,
{
    let req = match method {
        "GET" => test::TestRequest::get(),
        "DELETE" => test::TestRequest::delete(),
        _ => unreachable!(),
    }
    .uri(uri)
    .insert_header(("Authorization", format!("Bearer {token}")))
    .to_request();
    test::call_service(app, req).await.status().as_u16()
}

/// Reading an integration shows it is there; only who may change it sees what
/// it holds.
#[actix_web::test]
async fn integration_credentials_are_masked_without_integrations_update() {
    let db = TestDb::new().await;
    let writer = user_with(
        &db.pool,
        &[
            (Resource::Integrations, Action::Create),
            (Resource::Integrations, Action::Update),
        ],
        None,
    )
    .await;
    let reader = user_with(&db.pool, &[(Resource::Integrations, Action::Read)], None).await;
    let creator = user_with(&db.pool, &[(Resource::Integrations, Action::Create)], None).await;
    let app = crate::common::app(&db.pool).await;

    let req = test::TestRequest::post()
        .uri("/api/integrations")
        .insert_header(("Authorization", format!("Bearer {writer}")))
        .set_json(serde_json::json!({
            "name": "hook",
            "provider_type": "webhook",
            "credentials": {
                "url": "https://example.com/SECRETPATH",
                "secret": "SECRETVALUE",
                "headers": { "X-Key": "SECRETHEADER" },
            },
        }))
        .to_request();
    let created: Value = test::call_and_read_body_json(&app, req).await;
    let id = created["id"].as_i64().unwrap();

    for token in [&reader, &creator] {
        for uri in [
            "/api/integrations".to_string(),
            format!("/api/integrations/{id}"),
        ] {
            let req = test::TestRequest::get()
                .uri(&uri)
                .insert_header(("Authorization", format!("Bearer {token}")))
                .to_request();
            let body = test::call_and_read_body(&app, req).await;
            let text = String::from_utf8_lossy(&body);
            assert!(text.contains("hook"), "{uri}: {text}");
            assert!(!text.contains("SECRET"), "{uri}: {text}");
        }
    }

    let req = test::TestRequest::get()
        .uri(&format!("/api/integrations/{id}"))
        .insert_header(("Authorization", format!("Bearer {writer}")))
        .to_request();
    let full: Value = test::call_and_read_body_json(&app, req).await;
    assert_eq!(full["credentials"]["url"], "https://example.com/SECRETPATH");
    assert_eq!(full["credentials"]["secret"], "****");
    assert_eq!(full["credentials"]["headers"]["X-Key"], "****");

    // Not even who may change it reads a secret back, from any route that
    // returns the channel (#658).
    let req = test::TestRequest::get()
        .uri("/api/integrations")
        .insert_header(("Authorization", format!("Bearer {writer}")))
        .to_request();
    let body = test::call_and_read_body(&app, req).await;
    let text = String::from_utf8_lossy(&body);
    assert!(
        !text.contains("SECRETVALUE") && !text.contains("SECRETHEADER"),
        "{text}"
    );
    let text = created.to_string();
    assert!(
        !text.contains("SECRETVALUE") && !text.contains("SECRETHEADER"),
        "{text}"
    );
}

/// A secret is write-only, so an update that leaves it out, or sends back the
/// mask it read, keeps the stored one (#658).
#[actix_web::test]
async fn an_update_without_a_secret_keeps_the_stored_one() {
    let db = TestDb::new().await;
    let writer = user_with(
        &db.pool,
        &[
            (Resource::Integrations, Action::Create),
            (Resource::Integrations, Action::Update),
        ],
        None,
    )
    .await;
    let app = crate::common::app(&db.pool).await;

    let send = |method: &str, uri: String, body: Value| {
        match method {
            "POST" => test::TestRequest::post(),
            _ => test::TestRequest::patch(),
        }
        .uri(&uri)
        .insert_header(("Authorization", format!("Bearer {writer}")))
        .set_json(body)
        .to_request()
    };
    let create = |name: &str, provider: &str, credentials: Value| {
        send(
            "POST",
            "/api/integrations".into(),
            serde_json::json!({ "name": name, "provider_type": provider, "credentials": credentials }),
        )
    };
    let stored = |id: i64| {
        let pool = db.pool.clone();
        async move {
            rustrak::services::AlertService::get_channel(&pool, id as i32)
                .await
                .unwrap()
                .credentials
        }
    };

    // Webhook: secret left out, one header sent back masked, one header new.
    let created: Value = test::call_and_read_body_json(
        &app,
        create(
            "hook",
            "webhook",
            serde_json::json!({
                "url": "https://example.com/a",
                "secret": "SIGNING",
                "headers": { "X-Key": "HEADER", "X-Old": "gone" },
            }),
        ),
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    let res = test::call_service(
        &app,
        send(
            "PATCH",
            format!("/api/integrations/{id}"),
            serde_json::json!({ "credentials": {
                "url": "https://example.com/b",
                "headers": { "X-Key": "****", "X-New": "fresh" },
            }}),
        ),
    )
    .await;
    assert_eq!(res.status(), 200);
    let creds = stored(id).await;
    assert_eq!(creds["url"], "https://example.com/b");
    assert_eq!(creds["secret"], "SIGNING");
    assert_eq!(
        creds["headers"],
        serde_json::json!({ "X-Key": "HEADER", "X-New": "fresh" })
    );

    // Email: what the dashboard sends when the password field stays blank.
    let created: Value = test::call_and_read_body_json(
        &app,
        create(
            "mail",
            "email",
            serde_json::json!({
                "smtp_host": "smtp.example.com",
                "smtp_port": 587,
                "smtp_username": "user",
                "smtp_password": "PASSWORD",
                "from_address": "alerts@example.com",
            }),
        ),
    )
    .await;
    assert_eq!(created["credentials"]["smtp_password"], "****");
    let id = created["id"].as_i64().unwrap();
    let res = test::call_service(
        &app,
        send(
            "PATCH",
            format!("/api/integrations/{id}"),
            serde_json::json!({ "credentials": {
                "smtp_host": "smtp2.example.com",
                "smtp_port": 587,
                "smtp_username": "user",
                "from_address": "alerts@example.com",
            }}),
        ),
    )
    .await;
    assert_eq!(res.status(), 200);
    let creds = stored(id).await;
    assert_eq!(creds["smtp_host"], "smtp2.example.com");
    assert_eq!(creds["smtp_password"], "PASSWORD");

    // Slack bot: blank token keeps it; switching to a webhook drops it.
    let created: Value = test::call_and_read_body_json(
        &app,
        create(
            "slack",
            "slack",
            serde_json::json!({ "method": "bot_token", "token": "xoxb-REAL", "channel": "#a" }),
        ),
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    let res = test::call_service(
        &app,
        send(
            "PATCH",
            format!("/api/integrations/{id}"),
            serde_json::json!({ "credentials": { "method": "bot_token", "channel": "#b" } }),
        ),
    )
    .await;
    assert_eq!(res.status(), 200);
    assert_eq!(stored(id).await["token"], "xoxb-REAL");
    let res = test::call_service(
        &app,
        send(
            "PATCH",
            format!("/api/integrations/{id}"),
            serde_json::json!({ "credentials": {
                "method": "webhook",
                "webhook_url": "https://hooks.slack.com/services/T/B/X",
            }}),
        ),
    )
    .await;
    assert_eq!(res.status(), 200);
    assert!(stored(id).await.get("token").is_none());
}

/// A mask is only ever resolved, never saved: a header renamed in case keeps
/// its value, and one the server cannot resolve is refused (#685 review).
#[actix_web::test]
async fn a_mask_that_cannot_be_resolved_is_refused() {
    use rustrak::models::{CreateAlertIntegration, ProviderType, UpdateAlertIntegration};
    use rustrak::services::AlertService;
    let db = TestDb::new().await;
    let smtp = rustrak::config::SmtpSettings::default();
    let channel = AlertService::create_channel(
        &db.pool,
        &smtp,
        CreateAlertIntegration {
            name: "hook".into(),
            provider_type: ProviderType::Webhook,
            credentials: serde_json::json!({
                "url": "https://example.com/a",
                "headers": { "Authorization": "Bearer REAL" },
            }),
            is_enabled: true,
        },
    )
    .await
    .unwrap();
    let update = |credentials: Value| {
        AlertService::update_channel(
            &db.pool,
            &smtp,
            channel.id,
            UpdateAlertIntegration {
                name: None,
                credentials: Some(credentials),
                is_enabled: None,
            },
        )
    };

    let saved = update(serde_json::json!({
        "url": "https://example.com/a",
        "headers": { "authorization": "****" },
    }))
    .await
    .unwrap();
    assert_eq!(
        saved.credentials["headers"],
        serde_json::json!({ "authorization": "Bearer REAL" })
    );

    for credentials in [
        serde_json::json!({ "url": "https://example.com/a", "headers": { "X-Other": "****" } }),
        serde_json::json!({ "url": "https://example.com/a", "secret": "****" }),
    ] {
        let err = update(credentials.clone()).await.unwrap_err();
        assert!(
            matches!(err, rustrak::error::AppError::Validation(_)),
            "{credentials}: {err:?}"
        );
    }
    let stored = AlertService::get_channel(&db.pool, channel.id)
        .await
        .unwrap()
        .credentials;
    assert!(!stored.to_string().contains("****"), "{stored}");
}

#[actix_web::test]
async fn a_settings_permission_opens_only_that_settings_area() {
    let db = TestDb::new().await;
    let p = project(&db.pool, "p").await;
    let token = user_with(&db.pool, &[(Resource::Integrations, Action::Read)], None).await;
    let app = crate::common::app(&db.pool).await;

    assert_eq!(status(&app, "GET", "/api/integrations", &token).await, 200);
    assert_eq!(
        status(&app, "DELETE", "/api/integrations/999", &token).await,
        403
    );
    assert_eq!(
        status(&app, "GET", &format!("/api/projects/{p}/issues"), &token).await,
        404,
        "a settings role sees no project"
    );
}

#[actix_web::test]
async fn metric_monitors_need_the_monitors_and_metrics_permissions() {
    let db = TestDb::new().await;
    let p1 = project(&db.pool, "p1").await;
    let reader = user_with(
        &db.pool,
        &[
            (Resource::Monitors, Action::Read),
            (Resource::Metrics, Action::Read),
        ],
        Some(p1),
    )
    .await;
    let metrics_only = user_with(&db.pool, &[(Resource::Metrics, Action::Read)], Some(p1)).await;
    // A monitor shows its metric's value: who cannot read metrics cannot
    // read it there either.
    let monitors_only = user_with(&db.pool, &[(Resource::Monitors, Action::Read)], Some(p1)).await;
    let app = crate::common::app(&db.pool).await;
    let uri = format!("/api/projects/{p1}/metric-monitors");

    assert_eq!(status(&app, "GET", &uri, &reader).await, 200);
    assert_eq!(status(&app, "GET", &uri, &metrics_only).await, 403);
    assert_eq!(status(&app, "GET", &uri, &monitors_only).await, 403);
    // Reading them is not making them.
    let create = test::TestRequest::post()
        .uri(&uri)
        .insert_header(("Authorization", format!("Bearer {reader}")))
        .set_json(serde_json::json!({
            "name": "Jobs", "metric_name": "jobs", "metric_type": "counter",
            "aggregate": "sum", "window_minutes": 5, "comparison": "above", "threshold": 1,
        }))
        .to_request();
    assert_eq!(test::call_service(&app, create).await.status(), 403);
}

#[actix_web::test]
async fn reading_metrics_needs_the_metrics_permission() {
    let db = TestDb::new().await;
    let p1 = project(&db.pool, "p1").await;
    let logs_only = user_with(&db.pool, &[(Resource::Logs, Action::Read)], Some(p1)).await;
    let metrics = user_with(&db.pool, &[(Resource::Metrics, Action::Read)], Some(p1)).await;
    let app = crate::common::app(&db.pool).await;

    for path in [
        "",
        "/timeseries?name=m&type=counter&aggregate=sum",
        "/samples?name=m&type=counter",
        "/attributes?name=m&type=counter",
    ] {
        let uri = format!("/api/projects/{p1}/metrics{path}");
        assert_eq!(status(&app, "GET", &uri, &logs_only).await, 403, "{path}");
        assert_eq!(status(&app, "GET", &uri, &metrics).await, 200, "{path}");
    }
}

#[actix_web::test]
async fn a_project_role_reaches_only_its_project_and_its_resources() {
    let db = TestDb::new().await;
    let p1 = project(&db.pool, "p1").await;
    let p2 = project(&db.pool, "p2").await;
    let token = user_with(&db.pool, &[(Resource::Logs, Action::Read)], Some(p1)).await;
    let app = crate::common::app(&db.pool).await;

    assert_eq!(
        status(&app, "GET", &format!("/api/projects/{p1}/logs"), &token).await,
        200
    );
    assert_eq!(
        status(&app, "GET", &format!("/api/projects/{p1}/issues"), &token).await,
        403
    );
    assert_eq!(
        status(&app, "GET", &format!("/api/projects/{p2}/logs"), &token).await,
        404
    );
    assert_eq!(status(&app, "GET", "/api/integrations", &token).await, 403);

    let req = test::TestRequest::get()
        .uri("/api/projects")
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    let body: Value = test::read_body_json(test::call_service(&app, req).await).await;
    let ids: Vec<i64> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, vec![p1 as i64]);
}

#[actix_web::test]
async fn an_instance_project_permission_reaches_every_project() {
    let db = TestDb::new().await;
    let p1 = project(&db.pool, "p1").await;
    let p2 = project(&db.pool, "p2").await;
    let token = user_with(&db.pool, &[(Resource::Issues, Action::Read)], None).await;
    let app = crate::common::app(&db.pool).await;

    for p in [p1, p2] {
        assert_eq!(
            status(&app, "GET", &format!("/api/projects/{p}/issues"), &token).await,
            200
        );
    }
}

#[actix_web::test]
async fn creating_a_project_needs_the_permission_and_a_way_to_reach_it() {
    let db = TestDb::new().await;
    let without = user_with(&db.pool, &[(Resource::Issues, Action::Read)], None).await;
    let blind = user_with(&db.pool, &[(Resource::Projects, Action::Create)], None).await;
    let with = user_with(
        &db.pool,
        &[
            (Resource::Projects, Action::Create),
            (Resource::Issues, Action::Read),
        ],
        None,
    )
    .await;
    let app = crate::common::app(&db.pool).await;

    let create = |token: &str| {
        test::TestRequest::post()
            .uri("/api/projects")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(serde_json::json!({ "name": "new" }))
            .to_request()
    };
    assert_eq!(
        test::call_service(&app, create(&without)).await.status(),
        403
    );
    assert_eq!(
        test::call_service(&app, create(&blind)).await.status(),
        403,
        "they could never see what they created"
    );
    let resp = test::call_service(&app, create(&with)).await;
    assert_eq!(resp.status(), 201);
    let id = test::read_body_json::<Value, _>(resp).await["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        status(&app, "GET", &format!("/api/projects/{id}/issues"), &with).await,
        200
    );
}
