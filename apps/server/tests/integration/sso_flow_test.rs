//! The whole SSO round trip over HTTP, against a small OpenID provider that
//! runs on loopback inside the test: `/auth/sso/start`, the provider's
//! authorize redirect, `/auth/sso/callback`, and the session that results.

use crate::common::TestDb;
use actix_web::cookie::Cookie;
use actix_web::dev::{Service, ServiceResponse};
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, test, web};
use base64::Engine;
use openidconnect::core::{
    CoreEdDsaPrivateSigningKey, CoreGenderClaim, CoreJsonWebKeySet,
    CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm, CoreProviderMetadata,
    CoreResponseType, CoreSubjectIdentifierType, CoreTokenType,
};
use openidconnect::{
    AccessToken, Audience, AuthUrl, AuthenticationMethodReference, ClientId,
    EmptyAdditionalProviderMetadata, EmptyExtraTokenFields, EndUserEmail, IdToken, IdTokenClaims,
    IdTokenFields, IssuerUrl, JsonWebKeyId, JsonWebKeySetUrl, Nonce, PrivateSigningKey,
    ResponseTypes, StandardClaims, StandardTokenResponse, SubjectIdentifier, TokenUrl,
};
use rustrak::auth::{OidcService, OidcState, SsoClaims};
use rustrak::config::OidcConfig;
use rustrak::services::UsersService;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

const CLIENT_ID: &str = "rustrak";
const CLIENT_SECRET: &str = "secret";
const REDIRECT_URL: &str = "http://localhost:8080/auth/sso/callback";

/// The person the provider signs in next.
#[derive(Clone)]
struct ProviderUser {
    subject: String,
    email: String,
    email_verified: bool,
    groups: Vec<String>,
    /// Signed as `amr`, when not empty.
    amr: Vec<String>,
}

struct PendingCode {
    nonce: String,
    code_challenge: String,
}

struct ProviderState {
    issuer: String,
    kid: String,
    signing_key: Arc<CoreEdDsaPrivateSigningKey>,
    user: ProviderUser,
    pending: HashMap<String, PendingCode>,
    /// Signs this nonce instead of the one the client sent.
    forged_nonce: Option<String>,
    /// Audiences signed into `aud` after the client ID. When any are set,
    /// `azp` carries the client ID.
    extra_audiences: Vec<String>,
    /// Leaves the client ID out of `aud`.
    omit_client_audience: bool,
    /// Signs this `azp` instead of the client ID; `Some(None)` signs none.
    forged_authorized_party: Option<Option<String>>,
}

struct FakeProvider {
    issuer: String,
    state: Arc<Mutex<ProviderState>>,
}

/// An Ed25519 key in PKCS#8 PEM, built from a random seed: the DER prefix is
/// fixed for Ed25519, so no key-generation dependency is needed.
fn ed25519_key(kid: &str) -> CoreEdDsaPrivateSigningKey {
    let mut der = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    der.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    der.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        base64::engine::general_purpose::STANDARD.encode(der)
    );
    CoreEdDsaPrivateSigningKey::from_ed25519_pem(&pem, Some(JsonWebKeyId::new(kid.to_string())))
        .expect("a valid Ed25519 key")
}

impl FakeProvider {
    async fn start(user: ProviderUser) -> Self {
        Self::start_on("127.0.0.1:0".parse().unwrap(), user).await
    }

    /// The same provider on a chosen address. A test that needs the provider
    /// to appear late binds the port, drops it, and starts this on it: the
    /// server's discovery has to fail first and succeed later against one
    /// configured issuer URL.
    async fn start_on(addr: std::net::SocketAddr, user: ProviderUser) -> Self {
        let listener = TcpListener::bind(addr).unwrap();
        let issuer = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(Mutex::new(ProviderState {
            issuer: issuer.clone(),
            kid: "key-1".to_string(),
            signing_key: Arc::new(ed25519_key("key-1")),
            user,
            pending: HashMap::new(),
            forged_nonce: None,
            extra_audiences: Vec::new(),
            omit_client_audience: false,
            forged_authorized_party: None,
        }));

        let data = web::Data::from(state.clone());
        let server = HttpServer::new(move || {
            App::new()
                .app_data(data.clone())
                .route(
                    "/.well-known/openid-configuration",
                    web::get().to(discovery),
                )
                .route("/jwks", web::get().to(jwks))
                .route("/authorize", web::get().to(authorize))
                .route("/token", web::post().to(token))
        })
        .workers(1)
        .listen(listener)
        .unwrap()
        .run();
        actix_web::rt::spawn(server);

        FakeProvider { issuer, state }
    }

    fn set_user(&self, user: ProviderUser) {
        self.state.lock().unwrap().user = user;
    }

    fn forge_nonce(&self) {
        self.state.lock().unwrap().forged_nonce = Some("not-the-client-nonce".to_string());
    }

    /// Sign `audience` into every later ID token next to the client ID.
    fn add_audience(&self, audience: &str) {
        self.state
            .lock()
            .unwrap()
            .extra_audiences
            .push(audience.to_string());
    }

    fn omit_client_audience(&self) {
        self.state.lock().unwrap().omit_client_audience = true;
    }

    /// Sign `party` as `azp` in every later ID token, or no `azp` for `None`.
    fn forge_authorized_party(&self, party: Option<&str>) {
        self.state.lock().unwrap().forged_authorized_party = Some(party.map(str::to_string));
    }

    /// Replace the signing key, as providers do on a schedule.
    fn rotate_key(&self) {
        let mut state = self.state.lock().unwrap();
        state.kid = format!("key-{}", uuid::Uuid::new_v4());
        state.signing_key = Arc::new(ed25519_key(&state.kid));
    }

    fn config(&self) -> OidcConfig {
        OidcConfig {
            issuer_url: self.issuer.clone(),
            client_id: CLIENT_ID.to_string(),
            client_secret: CLIENT_SECRET.to_string(),
            redirect_url: REDIRECT_URL.to_string(),
            provider_name: "Pocket ID".to_string(),
            scopes: vec!["openid".into(), "email".into(), "profile".into()],
            allowed_domains: Vec::new(),
            auto_provision: true,
            require_email_verified: true,
            link_existing_accounts: false,
            groups_claim: "groups".to_string(),
            admin_groups: Vec::new(),
            group_roles: Vec::new(),
            additional_trusted_audiences: Vec::new(),
            disable_password_login: false,
            trust_provider_mfa: false,
        }
    }

    /// The same provider, mapping one group to the global admin role.
    fn config_with_admin_group(&self, group: &str) -> OidcConfig {
        let mut config = self.config();
        config.admin_groups = vec![group.to_string()];
        config
    }
}

async fn discovery(state: web::Data<Mutex<ProviderState>>) -> HttpResponse {
    let issuer = state.lock().unwrap().issuer.clone();
    let metadata = CoreProviderMetadata::new(
        IssuerUrl::new(issuer.clone()).unwrap(),
        AuthUrl::new(format!("{issuer}/authorize")).unwrap(),
        JsonWebKeySetUrl::new(format!("{issuer}/jwks")).unwrap(),
        vec![ResponseTypes::new(vec![CoreResponseType::Code])],
        vec![CoreSubjectIdentifierType::Public],
        vec![CoreJwsSigningAlgorithm::EdDsa],
        EmptyAdditionalProviderMetadata {},
    )
    .set_token_endpoint(Some(TokenUrl::new(format!("{issuer}/token")).unwrap()));
    HttpResponse::Ok().json(metadata)
}

async fn jwks(state: web::Data<Mutex<ProviderState>>) -> HttpResponse {
    let key = state.lock().unwrap().signing_key.clone();
    HttpResponse::Ok().json(CoreJsonWebKeySet::new(vec![key.as_verification_key()]))
}

/// Signs the user straight in and redirects back with a code, the way a
/// provider does once its own login succeeds.
async fn authorize(
    state: web::Data<Mutex<ProviderState>>,
    query: web::Query<HashMap<String, String>>,
) -> HttpResponse {
    let code = uuid::Uuid::new_v4().to_string();
    state.lock().unwrap().pending.insert(
        code.clone(),
        PendingCode {
            nonce: query["nonce"].clone(),
            code_challenge: query["code_challenge"].clone(),
        },
    );
    let location = format!(
        "{}?code={code}&state={}",
        query["redirect_uri"], query["state"]
    );
    HttpResponse::Found()
        .insert_header(("Location", location))
        .finish()
}

async fn token(
    req: HttpRequest,
    state: web::Data<Mutex<ProviderState>>,
    form: web::Form<HashMap<String, String>>,
) -> HttpResponse {
    let expected_auth = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}"))
    );
    let authorized = req
        .headers()
        .get("Authorization")
        .and_then(|value| value.to_str().ok())
        == Some(expected_auth.as_str());
    if !authorized {
        return HttpResponse::Unauthorized().json(serde_json::json!({"error": "invalid_client"}));
    }

    let mut state = state.lock().unwrap();
    let Some(pending) = state.pending.remove(&form["code"]) else {
        return HttpResponse::BadRequest().json(serde_json::json!({"error": "invalid_grant"}));
    };
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(form["code_verifier"].as_bytes()));
    if challenge != pending.code_challenge {
        return HttpResponse::BadRequest().json(serde_json::json!({"error": "invalid_grant"}));
    }

    let now = chrono::Utc::now();
    let nonce = state.forged_nonce.clone().unwrap_or(pending.nonce);
    let mut extra = SsoClaims::default();
    extra.insert("groups", serde_json::json!(state.user.groups));
    let audiences = (!state.omit_client_audience)
        .then(|| CLIENT_ID.to_string())
        .into_iter()
        .chain(state.extra_audiences.iter().cloned())
        .map(Audience::new)
        .collect();
    let authorized_party = match &state.forged_authorized_party {
        Some(party) => party.clone().map(ClientId::new),
        None => (!state.extra_audiences.is_empty()).then(|| ClientId::new(CLIENT_ID.to_string())),
    };
    let claims = IdTokenClaims::<SsoClaims, CoreGenderClaim>::new(
        IssuerUrl::new(state.issuer.clone()).unwrap(),
        audiences,
        now + chrono::Duration::minutes(5),
        now,
        StandardClaims::new(SubjectIdentifier::new(state.user.subject.clone()))
            .set_email(Some(EndUserEmail::new(state.user.email.clone())))
            .set_email_verified(Some(state.user.email_verified)),
        extra,
    )
    .set_nonce(Some(Nonce::new(nonce)))
    .set_authorized_party(authorized_party)
    .set_auth_method_refs((!state.user.amr.is_empty()).then(|| {
        state
            .user
            .amr
            .iter()
            .cloned()
            .map(AuthenticationMethodReference::new)
            .collect()
    }));
    let id_token = IdToken::<
        SsoClaims,
        CoreGenderClaim,
        CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm,
    >::new(
        claims,
        state.signing_key.as_ref(),
        CoreJwsSigningAlgorithm::EdDsa,
        None,
        None,
    )
    .unwrap();

    HttpResponse::Ok().json(StandardTokenResponse::<
        IdTokenFields<
            SsoClaims,
            EmptyExtraTokenFields,
            CoreGenderClaim,
            CoreJweContentEncryptionAlgorithm,
            CoreJwsSigningAlgorithm,
        >,
        CoreTokenType,
    >::new(
        AccessToken::new("access-token".to_string()),
        CoreTokenType::Bearer,
        IdTokenFields::new(Some(id_token), EmptyExtraTokenFields {}),
    ))
}

fn person(subject: &str, email: &str) -> ProviderUser {
    ProviderUser {
        subject: subject.to_string(),
        email: email.to_string(),
        email_verified: true,
        groups: Vec::new(),
        amr: Vec::new(),
    }
}

/// The same person, carrying a group list the provider will sign into the ID
/// token.
fn person_in_groups(subject: &str, email: &str, groups: &[&str]) -> ProviderUser {
    ProviderUser {
        groups: groups.iter().map(|group| group.to_string()).collect(),
        ..person(subject, email)
    }
}

/// An instance that already has its owner, as one with SSO configured
/// normally does: SSO never provisions the first owner on its own (#358).
async fn db_with_owner() -> TestDb {
    let db = TestDb::new().await;
    rustrak::services::UsersService::create_user(
        &db.pool,
        &rustrak::models::CreateUserRequest {
            email: "admin@example.com".to_string(),
            password: "owner-password".to_string(),
        },
        rustrak::models::UserRole::Admin,
    )
    .await
    .expect("the owner");
    db
}

async fn rustrak_app(
    pool: &rustrak::db::DbPool,
    oidc: Option<OidcService>,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> + use<>
{
    let mut state = crate::common::state(pool, crate::common::config()).await;
    // What a settled discovery leaves behind: the settings the service was
    // discovered with, plus the provider. Tests of the retry path build the
    // undiscovered state themselves.
    state.oidc = web::Data::new(match oidc {
        Some(service) => OidcState::configured(service.config().clone()).discovered(service),
        None => OidcState::disabled(),
    });
    crate::common::app_with(&state).await
}

fn session_cookie(resp: &ServiceResponse) -> Option<Cookie<'static>> {
    resp.response()
        .cookies()
        .find(|cookie| cookie.name() == rustrak::app::SESSION_COOKIE)
        .map(|cookie| cookie.into_owned())
}

/// What the browser holds after `/auth/sso/start`: its cookie and the query
/// the provider will send back.
struct StartedLogin {
    cookie: Cookie<'static>,
    callback_query: String,
}

async fn start_login<S>(app: &S) -> StartedLogin
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let resp = test::call_service(
        app,
        test::TestRequest::post()
            .uri("/auth/sso/start")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let cookie = session_cookie(&resp).expect("start stores the login protections");
    let body: Value = test::read_body_json(resp).await;
    let authorization_url = body["authorization_url"].as_str().unwrap().to_string();

    // The browser follows the redirect to the provider, which answers with a
    // redirect back to our callback.
    let provider = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let redirect = provider.get(&authorization_url).send().await.unwrap();
    assert_eq!(redirect.status(), 302);
    let location = redirect.headers()["location"].to_str().unwrap();
    let callback_query = location
        .strip_prefix(&format!("{REDIRECT_URL}?"))
        .expect("the provider redirects to the configured callback")
        .to_string();

    StartedLogin {
        cookie,
        callback_query,
    }
}

/// Deliver the provider's redirect to the callback as a browser would.
async fn browser_callback<S>(app: &S, cookie: Cookie<'static>, query: &str) -> ServiceResponse
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    test::call_service(
        app,
        test::TestRequest::get()
            .uri(&format!("/auth/sso/callback?{query}"))
            .insert_header(("Accept", "text/html,application/xhtml+xml"))
            .cookie(cookie)
            .to_request(),
    )
    .await
}

fn location(resp: &ServiceResponse) -> &str {
    resp.headers()
        .get("location")
        .expect("a redirect")
        .to_str()
        .unwrap()
}

async fn current_user<S>(app: &S, cookie: Cookie<'static>) -> Option<Value>
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let resp = test::call_service(
        app,
        test::TestRequest::get()
            .uri("/auth/me")
            .cookie(cookie)
            .to_request(),
    )
    .await;
    if resp.status() == 200 {
        Some(test::read_body_json(resp).await)
    } else {
        None
    }
}

#[actix_web::test]
async fn test_sso_config_reports_the_provider_only_when_configured() {
    let db = TestDb::new().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();

    let app = rustrak_app(&db.pool, Some(service)).await;
    let body: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri("/auth/sso/config")
            .to_request(),
    )
    .await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["provider_name"], "Pocket ID");

    let app = rustrak_app(&db.pool, None).await;
    let body: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri("/auth/sso/config")
            .to_request(),
    )
    .await;
    assert_eq!(body["enabled"], false);
    let start = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/sso/start")
            .to_request(),
    )
    .await;
    assert_eq!(start.status(), 404);
}

/// The state the server now starts with when the provider is unreachable:
/// the settings are known, the provider is not, and everything else serves.
fn undiscovered_settings(issuer_url: &str) -> OidcConfig {
    OidcConfig {
        issuer_url: issuer_url.to_string(),
        client_id: CLIENT_ID.to_string(),
        client_secret: CLIENT_SECRET.to_string(),
        redirect_url: REDIRECT_URL.to_string(),
        provider_name: "Pocket ID".to_string(),
        scopes: vec!["openid".into(), "email".into(), "profile".into()],
        allowed_domains: Vec::new(),
        auto_provision: true,
        require_email_verified: true,
        link_existing_accounts: false,
        groups_claim: "groups".to_string(),
        admin_groups: Vec::new(),
        group_roles: Vec::new(),
        additional_trusted_audiences: Vec::new(),
        disable_password_login: false,
        trust_provider_mfa: false,
    }
}

#[actix_web::test]
async fn test_startup_survives_a_provider_that_cannot_be_reached() {
    // Every other test's provider is up before its state is built. This is
    // the case from #360: a provider that is down at boot must not stop
    // ingest, password login, or the dashboard. `AppState::build` is the
    // function that used to return the error, so it is the one under test.
    let db = TestDb::new().await;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let unreachable = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    drop(listener);

    let mut config = crate::common::config();
    config.oidc = Some(undiscovered_settings(&unreachable));
    // The assertion is that this returns rather than erroring on the
    // unreachable provider.
    let state = rustrak::app::AppState::build(config, db.pool.clone())
        .await
        .expect("a configured but unreachable provider must not fail startup");
    // What main does next: start discovery, which is failing here, and carry
    // on serving.
    state.spawn_oidc_discovery();
    let app = crate::common::app_with(&state).await;

    // The API answers, not a 5xx, on a route with no auth to complicate.
    let health =
        test::call_service(&app, test::TestRequest::get().uri("/health").to_request()).await;
    assert_eq!(health.status(), 200);

    // SSO reports itself unavailable, and its endpoints refuse rather than
    // pretend a login can be started.
    let body: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri("/auth/sso/config")
            .to_request(),
    )
    .await;
    assert_eq!(body["enabled"], false);
    // The label survives, so the page can name the provider it waits for.
    assert_eq!(body["provider_name"], "Pocket ID");
    // From the settings: the operator's choice does not flip during an outage.
    assert_eq!(body["password_login_enabled"], true);

    let start = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/sso/start")
            .to_request(),
    )
    .await;
    assert_eq!(start.status(), 404);
}

#[actix_web::test]
async fn test_a_discovery_failure_no_retry_can_fix_gives_up() {
    // A cleartext issuer on something other than localhost is a settings
    // mistake, not an outage: retrying it would log the same line forever.
    let db = TestDb::new().await;
    let state = OidcState::configured(undiscovered_settings("http://idp.example.com"));
    // Returns instead of looping, which is the observable difference.
    rustrak::auth::discover_with_retry(state.clone()).await;
    let mut built = crate::common::state(&db.pool, crate::common::config()).await;
    built.oidc = web::Data::new(state);
    let app = crate::common::app_with(&built).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri("/auth/sso/config")
            .to_request(),
    )
    .await;
    assert_eq!(body["enabled"], false);
    // The password path stays as the operator left it.
    assert_eq!(body["password_login_enabled"], true);
}

#[actix_web::test]
async fn test_a_late_provider_enables_sso_without_a_restart() {
    // The other half of #360: the provider is down when the server starts and
    // comes up after. One state, one retry loop, one running app: the handler
    // must report the outage first and the recovered provider later, with no
    // rebuild in between.
    let db = db_with_owner().await;
    // Hold the port, learn it, release it, so the issuer URL is known before
    // the provider exists.
    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = reserved.local_addr().unwrap();
    drop(reserved);

    let state = OidcState::configured(undiscovered_settings(&format!(
        "http://127.0.0.1:{}",
        addr.port()
    )));
    let mut built = crate::common::state(&db.pool, crate::common::config()).await;
    built.oidc = web::Data::new(state.clone());
    let app_state = crate::common::app_with(&built).await;

    // Before anything is listening: SSO is off and its endpoints refuse.
    let body: Value = test::call_and_read_body_json(
        &app_state,
        test::TestRequest::get()
            .uri("/auth/sso/config")
            .to_request(),
    )
    .await;
    assert_eq!(body["enabled"], false);
    let start = test::call_service(
        &app_state,
        test::TestRequest::post()
            .uri("/auth/sso/start")
            .to_request(),
    )
    .await;
    assert_eq!(start.status(), 404);

    // Discovery starts against a provider that is down, as `main` does at
    // boot, so its first attempt fails and only the retry can install the
    // service. The port is held by a listener that hangs up on the first
    // connection: that accept is the proof the failed attempt happened, so the
    // provider below can only be reached by a retry. The backoff is shortened
    // so the test does not wait out production's 30s.
    let down = TcpListener::bind(addr).unwrap();
    let (attempted, first_attempt) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = down.accept();
        drop(down);
        let _ = attempted.send(());
    });
    let discovery = actix_web::rt::spawn(rustrak::auth::discover_with_policy(
        state.clone(),
        std::time::Duration::from_millis(200),
        std::time::Duration::from_secs(10),
    ));
    actix_web::rt::time::timeout(std::time::Duration::from_secs(5), first_attempt)
        .await
        .expect("discovery must try the provider while it is down")
        .unwrap();
    assert!(
        state.service().is_none(),
        "the first attempt must fail while the provider is down"
    );
    let provider = FakeProvider::start_on(addr, person("sub-1", "owner@example.com")).await;

    // The handler built before recovery sees the provider once the retry
    // lands, with no rebuild. Bounded, so a broken retry fails instead of
    // hanging.
    let mut enabled = false;
    for _ in 0..100 {
        let body: Value = test::call_and_read_body_json(
            &app_state,
            test::TestRequest::get()
                .uri("/auth/sso/config")
                .to_request(),
        )
        .await;
        if body["enabled"] == true {
            enabled = true;
            break;
        }
        actix_web::rt::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        enabled,
        "the retry must install the provider that came back"
    );
    discovery.await.expect("discovery returns once it succeeds");

    // And the login actually works through the state the handlers hold: the
    // browser callback redirects home with a session, after provisioning.
    let login = start_login(&app_state).await;
    let resp = browser_callback(&app_state, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/");
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        2,
        "the owner and the account SSO provisioned"
    );
    drop(provider);
}

#[actix_web::test]
async fn test_sso_round_trip_provisions_the_account_and_signs_it_in() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(resp.status(), 302);
    assert_eq!(location(&resp), "/");
    let cookie = session_cookie(&resp).expect("the callback signs the browser in");
    let me = current_user(&app, cookie)
        .await
        .expect("the new session is authenticated");
    assert_eq!(me["email"], "owner@example.com");
    assert_eq!(
        me["is_admin"], false,
        "an account SSO provisions joins as a member"
    );
    assert_eq!(
        me["has_password"], false,
        "an account SSO provisions signs in through SSO only"
    );
}

#[actix_web::test]
async fn test_sso_callback_answers_json_to_a_non_browser_client() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/auth/sso/callback?{}", login.callback_query))
            .insert_header(("Accept", "application/json"))
            .cookie(login.cookie)
            .to_request(),
    )
    .await;

    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["user"]["email"], "owner@example.com");
}

#[actix_web::test]
async fn test_sso_callback_rejects_a_state_it_did_not_issue() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let code = login.callback_query.split('&').next().unwrap();
    let resp = browser_callback(&app, login.cookie, &format!("{code}&state=forged")).await;

    assert_eq!(resp.status(), 302);
    assert_eq!(location(&resp), "/login?error=sso");
    let cookie = session_cookie(&resp).expect("the one-time values are cleared");
    assert!(current_user(&app, cookie).await.is_none());
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        1,
        "only the owner: the rejected login provisioned nobody"
    );
}

#[actix_web::test]
async fn test_sso_callback_cannot_be_replayed() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let first = browser_callback(&app, login.cookie.clone(), &login.callback_query).await;
    assert_eq!(location(&first), "/");

    // The same cookie and query again, as an attacker holding both would send.
    let replay = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&replay), "/login?error=sso");
}

#[actix_web::test]
async fn test_sso_rejects_an_id_token_signed_for_another_login() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    provider.forge_nonce();
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/login?error=sso");
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        1,
        "only the owner: the rejected login provisioned nobody"
    );
}

async fn create_password_account(pool: &rustrak::db::DbPool, email: &str) -> rustrak::models::User {
    UsersService::create_user(
        pool,
        &rustrak::models::CreateUserRequest {
            email: email.to_string(),
            password: "password123".to_string(),
        },
        rustrak::models::UserRole::Admin,
    )
    .await
    .unwrap()
}

async fn confirm_link<S>(app: &S, cookie: Cookie<'static>, password: &str) -> ServiceResponse
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    test::call_service(
        app,
        test::TestRequest::post()
            .uri("/auth/sso/link")
            .cookie(cookie)
            .set_json(serde_json::json!({ "password": password }))
            .to_request(),
    )
    .await
}

#[actix_web::test]
async fn test_sso_asks_the_owner_of_an_existing_account_for_its_password() {
    let db = TestDb::new().await;
    let existing = create_password_account(&db.pool, "owner@example.com").await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/link-account");
    let cookie = session_cookie(&resp).expect("the pending link lives in the session");
    assert!(
        current_user(&app, cookie.clone()).await.is_none(),
        "nobody is signed in until the password is given"
    );

    let pending: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri("/auth/sso/link")
            .cookie(cookie.clone())
            .to_request(),
    )
    .await;
    assert_eq!(pending["email"], "owner@example.com");
    assert_eq!(pending["provider_name"], "Pocket ID");

    let wrong = confirm_link(&app, cookie.clone(), "not-the-password").await;
    assert_eq!(wrong.status(), 401);

    let right = confirm_link(&app, cookie.clone(), "password123").await;
    assert_eq!(right.status(), 200);
    let signed_in = session_cookie(&right).expect("confirming signs the browser in");
    let me = current_user(&app, signed_in).await.unwrap();
    assert_eq!(me["id"], existing.id);

    // Linked for good: the next SSO login goes straight in.
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/");
}

#[actix_web::test]
async fn test_sso_link_asks_for_the_second_factor_of_an_account_that_has_one() {
    use rustrak::services::TwoFactorService;
    use rustrak::services::two_factor::{base32_decode, generate_secret, hotp, step_at};

    let db = TestDb::new().await;
    let existing = create_password_account(&db.pool, "owner@example.com").await;
    let secret = generate_secret();
    let step = step_at(chrono::Utc::now().timestamp());
    TwoFactorService::enable(&db.pool, existing.id, &secret, step - 1)
        .await
        .unwrap();
    let code = format!(
        "{:06}",
        hotp(&base32_decode(&secret).unwrap(), step as u64).unwrap()
    );
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/link-account");
    let cookie = session_cookie(&resp).unwrap();

    // The password alone neither signs in nor links.
    let resp = confirm_link(&app, cookie.clone(), "password123").await;
    assert_eq!(resp.status(), 202);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body, serde_json::json!({ "two_factor_required": true }));
    assert!(current_user(&app, cookie.clone()).await.is_none());
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/link-account", "nothing was linked yet");
    let cookie = session_cookie(&resp).unwrap();

    let link = |code: &str| {
        test::TestRequest::post()
            .uri("/auth/sso/link")
            .cookie(cookie.clone())
            .set_json(serde_json::json!({ "password": "password123", "code": code }))
            .to_request()
    };
    // None of the steps the server could accept, with room for the clock.
    let key = base32_decode(&secret).unwrap();
    let near: Vec<String> = (-3..=3)
        .map(|offset| format!("{:06}", hotp(&key, (step + offset) as u64).unwrap()))
        .collect();
    let wrong = (0..)
        .map(|n| format!("{n:06}"))
        .find(|candidate| !near.contains(candidate))
        .unwrap();
    assert_eq!(test::call_service(&app, link(&wrong)).await.status(), 401);

    let right = test::call_service(&app, link(&code)).await;
    assert_eq!(right.status(), 200);
    let signed_in = session_cookie(&right).unwrap();
    assert_eq!(
        current_user(&app, signed_in).await.unwrap()["id"],
        existing.id
    );
}

#[actix_web::test]
async fn test_sso_link_confirmation_needs_a_pending_link() {
    let db = TestDb::new().await;
    create_password_account(&db.pool, "owner@example.com").await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    // A fresh browser that never went through the provider.
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/sso/link")
            .set_json(serde_json::json!({ "password": "password123" }))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 404);
    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri("/auth/sso/link").to_request(),
    )
    .await;
    assert_eq!(resp.status(), 404);
}

#[actix_web::test]
async fn test_sso_links_an_existing_account_directly_when_the_operator_allows_it() {
    let db = TestDb::new().await;
    let existing = create_password_account(&db.pool, "owner@example.com").await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let mut config = provider.config();
    config.link_existing_accounts = true;
    let app = rustrak_app(&db.pool, Some(OidcService::discover(config).await.unwrap())).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    let me = current_user(&app, session_cookie(&resp).unwrap())
        .await
        .expect("with linking enabled the existing account signs in");
    assert_eq!(me["id"], existing.id);
}

/// An account linked to SSO, with two-factor sign-in on; returns its secret.
async fn linked_with_two_factor(
    db: &TestDb,
    provider: &FakeProvider,
    trust_provider_mfa: bool,
) -> (
    impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
    String,
) {
    let existing = create_password_account(&db.pool, "owner@example.com").await;
    let secret = rustrak::services::two_factor::generate_secret();
    let step = rustrak::services::two_factor::step_at(chrono::Utc::now().timestamp());
    rustrak::services::TwoFactorService::enable(&db.pool, existing.id, &secret, step - 2)
        .await
        .unwrap();
    let mut config = provider.config();
    config.link_existing_accounts = true;
    config.trust_provider_mfa = trust_provider_mfa;
    let app = rustrak_app(&db.pool, Some(OidcService::discover(config).await.unwrap())).await;
    (app, secret)
}

#[actix_web::test]
async fn test_an_sso_login_asks_for_the_code_of_an_account_with_two_factor() {
    use rustrak::services::two_factor::{base32_decode, hotp, step_at};

    let db = TestDb::new().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let (app, secret) = linked_with_two_factor(&db, &provider, false).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/login?step=two-factor");
    let cookie = session_cookie(&resp).unwrap();
    assert!(current_user(&app, cookie.clone()).await.is_none());

    let step = step_at(chrono::Utc::now().timestamp());
    let code = format!(
        "{:06}",
        hotp(&base32_decode(&secret).unwrap(), step as u64).unwrap()
    );
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/login/two-factor")
            .cookie(cookie)
            .set_json(serde_json::json!({ "code": code }))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert!(
        current_user(&app, session_cookie(&resp).unwrap())
            .await
            .is_some()
    );

    // A client that does not want HTML gets the same answer as a password login.
    let login = start_login(&app).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/auth/sso/callback?{}", login.callback_query))
            .cookie(login.cookie)
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 202);
}

#[actix_web::test]
async fn test_an_operator_can_trust_the_providers_own_mfa() {
    let db = TestDb::new().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let (app, _) = linked_with_two_factor(&db, &provider, true).await;

    // The provider says it asked for a second factor: that one is enough.
    provider.set_user(ProviderUser {
        amr: vec!["pwd".to_string(), "mfa".to_string()],
        ..person("sub-1", "owner@example.com")
    });
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/");

    // A password alone at the provider is not.
    provider.set_user(ProviderUser {
        amr: vec!["pwd".to_string()],
        ..person("sub-1", "owner@example.com")
    });
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/login?step=two-factor");
}

#[actix_web::test]
async fn test_sso_keeps_working_after_the_provider_rotates_its_keys() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    // Discovery ran at startup; the provider rotates afterwards.
    provider.rotate_key();
    provider.set_user(person("sub-1", "owner@example.com"));
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(
        location(&resp),
        "/",
        "an ID token signed with the new key must verify"
    );
}

#[actix_web::test]
async fn test_sso_turns_away_an_email_outside_the_allowed_domains() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "someone@elsewhere.org")).await;
    let mut config = provider.config();
    config.allowed_domains = vec!["example.com".to_string()];
    let app = rustrak_app(&db.pool, Some(OidcService::discover(config).await.unwrap())).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/login?error=sso");

    provider.set_user(person("sub-2", "someone@Example.com"));
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/", "the domain comparison ignores case");
}

#[actix_web::test]
async fn test_sso_turns_away_an_unverified_email_when_verification_is_required() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(ProviderUser {
        email_verified: false,
        ..person("sub-1", "owner@example.com")
    })
    .await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/login?error=sso");
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        1,
        "only the owner: the rejected login provisioned nobody"
    );
}

#[actix_web::test]
async fn test_sso_callback_handles_the_provider_refusing_the_login() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let state = login
        .callback_query
        .split('&')
        .find(|pair| pair.starts_with("state="))
        .unwrap();
    let resp = browser_callback(&app, login.cookie, &format!("error=access_denied&{state}")).await;

    assert_eq!(location(&resp), "/login?error=sso");
}

#[actix_web::test]
async fn test_sso_does_not_sign_in_a_disabled_account() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let first = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(
        location(&first),
        "/",
        "the account signs in while it is active"
    );
    let disabled =
        sqlx::query("UPDATE users SET is_active = FALSE WHERE email = 'owner@example.com'")
            .execute(&db.pool)
            .await
            .unwrap();
    assert_eq!(disabled.rows_affected(), 1);

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/login?error=sso");
}

#[actix_web::test]
async fn test_sso_callback_tells_a_non_browser_client_to_confirm_the_link() {
    let db = TestDb::new().await;
    create_password_account(&db.pool, "owner@example.com").await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/auth/sso/callback?{}", login.callback_query))
            .insert_header(("Accept", "application/json"))
            .cookie(login.cookie)
            .to_request(),
    )
    .await;

    assert_eq!(resp.status(), 409);
    let cookie = session_cookie(&resp).expect("the pending link is kept for the client");
    let resp = confirm_link(&app, cookie, "password123").await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
async fn test_sso_groups_decide_the_role_of_the_account() {
    let db = TestDb::new().await;
    let provider = FakeProvider::start(person_in_groups(
        "sub-1",
        "owner@example.com",
        &["rustrak-admins"],
    ))
    .await;
    let service = OidcService::discover(provider.config_with_admin_group("rustrak-admins"))
        .await
        .unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(resp.status(), 302);
    let cookie = session_cookie(&resp).expect("the callback signs the browser in");
    let me = current_user(&app, cookie)
        .await
        .expect("the new session is authenticated");
    assert_eq!(me["role"], "admin", "a member of the admin group is admin");

    provider.set_user(person_in_groups("sub-2", "second@example.com", &["users"]));
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    let cookie = session_cookie(&resp).expect("the callback signs the browser in");
    let me = current_user(&app, cookie)
        .await
        .expect("the new session is authenticated");
    assert_eq!(me["role"], "member", "everyone else is a member");

    provider.set_user(person_in_groups(
        "sub-2",
        "second@example.com",
        &["users", "rustrak-admins"],
    ));
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    let cookie = session_cookie(&resp).expect("the callback signs the browser in");
    let me = current_user(&app, cookie)
        .await
        .expect("the session is authenticated");
    assert_eq!(
        me["role"], "admin",
        "joining the group promotes on the next login"
    );
}

#[actix_web::test]
async fn test_password_login_can_be_disabled_without_blocking_the_superuser() {
    let db = TestDb::new().await;
    let primary = create_password_account(&db.pool, "owner@example.com").await;
    let member = UsersService::create_user(
        &db.pool,
        &rustrak::models::CreateUserRequest {
            email: "member@example.com".to_string(),
            password: "password123".to_string(),
        },
        rustrak::models::UserRole::Member,
    )
    .await
    .unwrap();

    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let mut config = provider.config();
    config.disable_password_login = true;
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri("/auth/sso/config")
            .to_request(),
    )
    .await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["password_login_enabled"], false);

    let denied = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/login")
            .set_json(serde_json::json!({
                "email": member.email,
                "password": "password123",
            }))
            .to_request(),
    )
    .await;
    assert_eq!(
        denied.status(),
        403,
        "a non-primary account must not sign in with a password"
    );

    // The documented break-glass: the account CREATE_SUPERUSER creates.
    let allowed = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/login")
            .set_json(serde_json::json!({
                "email": primary.email,
                "password": "password123",
            }))
            .to_request(),
    )
    .await;
    assert_eq!(
        allowed.status(),
        200,
        "the primary account stays as break-glass"
    );
}

/// Without auto-provisioning an invitation is the only way to create an
/// account, so SSO-only must still let it be accepted. What it must not do is
/// sign the browser in on a password: the account comes into being and the
/// person enters through the provider like everyone else.
#[actix_web::test]
async fn test_accepting_an_invitation_under_sso_only_does_not_sign_in() {
    let db = TestDb::new().await;
    create_password_account(&db.pool, "owner@example.com").await;
    sqlx::query(
        "INSERT INTO invitations (token, email, role, status, expires_at) VALUES ($1, $2, 'member', 'pending', $3)",
    )
    .bind("sso-only-invite")
    .bind("invitee@example.com")
    .bind(chrono::Utc::now() + chrono::Duration::days(1))
    .execute(&db.pool)
    .await
    .unwrap();

    let provider = FakeProvider::start(person("sub-1", "invitee@example.com")).await;
    let mut config = provider.config();
    config.disable_password_login = true;
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/accept-invitation")
            .set_json(serde_json::json!({
                "token": "sso-only-invite",
                "password": "password123",
            }))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let cookie = session_cookie(&resp);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["user"]["email"], "invitee@example.com");
    assert_eq!(body["signed_in"], false);

    let mut me = test::TestRequest::get().uri("/auth/me");
    if let Some(cookie) = cookie {
        me = me.cookie(cookie);
    }
    let me = test::call_service(&app, me.to_request()).await;
    assert_eq!(me.status(), 401, "no session comes out of a password");
}

/// A browser already signed in as someone else must not stay signed in as
/// them after creating a different account it cannot enter with a password:
/// the page says "now sign in through SSO" while the cookie still says A.
#[actix_web::test]
async fn test_accepting_an_invitation_under_sso_only_ends_an_existing_session() {
    let db = TestDb::new().await;
    let primary = create_password_account(&db.pool, "owner@example.com").await;
    sqlx::query(
        "INSERT INTO invitations (token, email, role, status, expires_at) VALUES ($1, $2, 'member', 'pending', $3)",
    )
    .bind("sso-only-invite")
    .bind("invitee@example.com")
    .bind(chrono::Utc::now() + chrono::Duration::days(1))
    .execute(&db.pool)
    .await
    .unwrap();

    let provider = FakeProvider::start(person("sub-1", "invitee@example.com")).await;
    let mut config = provider.config();
    config.disable_password_login = true;
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    // The primary account is the one that may still use its password.
    let login = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/login")
            .set_json(serde_json::json!({
                "email": primary.email,
                "password": "password123",
            }))
            .to_request(),
    )
    .await;
    assert_eq!(login.status(), 200);
    let signed_in_as_primary = session_cookie(&login).expect("a session cookie");

    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/accept-invitation")
            .cookie(signed_in_as_primary.clone())
            .set_json(serde_json::json!({
                "token": "sso-only-invite",
                "password": "password123",
            }))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let cookie = session_cookie(&resp).unwrap_or(signed_in_as_primary);

    let me = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/auth/me")
            .cookie(cookie)
            .to_request(),
    )
    .await;
    assert_eq!(me.status(), 401, "the previous session must end");
}

#[actix_web::test]
async fn test_accepting_an_invitation_signs_in_when_passwords_are_allowed() {
    let db = TestDb::new().await;
    create_password_account(&db.pool, "owner@example.com").await;
    sqlx::query(
        "INSERT INTO invitations (token, email, role, status, expires_at) VALUES ($1, $2, 'member', 'pending', $3)",
    )
    .bind("plain-invite")
    .bind("invitee@example.com")
    .bind(chrono::Utc::now() + chrono::Duration::days(1))
    .execute(&db.pool)
    .await
    .unwrap();

    let provider = FakeProvider::start(person("sub-1", "invitee@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/accept-invitation")
            .set_json(serde_json::json!({
                "token": "plain-invite",
                "password": "password123",
            }))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let cookie = session_cookie(&resp).expect("a session cookie");
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["signed_in"], true);

    let me = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/auth/me")
            .cookie(cookie)
            .to_request(),
    )
    .await;
    assert_eq!(me.status(), 200);
}

#[actix_web::test]
async fn test_sso_config_says_password_login_is_available_by_default() {
    let db = TestDb::new().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri("/auth/sso/config")
            .to_request(),
    )
    .await;
    assert_eq!(body["password_login_enabled"], true);
}

#[actix_web::test]
async fn test_sso_rejects_an_id_token_with_an_audience_it_does_not_trust() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    provider.add_audience("trusted-audience");
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/login?error=sso");
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        1,
        "only the owner: the rejected login provisioned nobody"
    );
}

#[actix_web::test]
async fn test_sso_accepts_an_additional_audience_it_is_told_to_trust() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    provider.add_audience("trusted-audience");
    let mut config = provider.config();
    config.additional_trusted_audiences = vec!["trusted-audience".to_string()];
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/");
    let cookie = session_cookie(&resp).expect("the callback signs the browser in");
    let me = current_user(&app, cookie)
        .await
        .expect("the new session is authenticated");
    assert_eq!(me["email"], "owner@example.com");
}

#[actix_web::test]
async fn test_sso_trusting_one_audience_does_not_trust_another() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    provider.add_audience("trusted-audience");
    provider.add_audience("untrusted-audience");
    let mut config = provider.config();
    config.additional_trusted_audiences = vec!["trusted-audience".to_string()];
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/login?error=sso");
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        1,
        "only the owner: the rejected login provisioned nobody"
    );
}

#[actix_web::test]
async fn test_sso_rejects_a_trusted_audience_without_the_client_id() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    provider.omit_client_audience();
    provider.add_audience("trusted-audience");
    let mut config = provider.config();
    config.additional_trusted_audiences = vec!["trusted-audience".to_string()];
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/login?error=sso");
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        1,
        "only the owner: the rejected login provisioned nobody"
    );
}

#[actix_web::test]
async fn test_sso_rejects_several_audiences_without_an_authorized_party() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    provider.add_audience("trusted-audience");
    provider.forge_authorized_party(None);
    let mut config = provider.config();
    config.additional_trusted_audiences = vec!["trusted-audience".to_string()];
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/login?error=sso");
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        1,
        "only the owner: the rejected login provisioned nobody"
    );
}

#[actix_web::test]
async fn test_sso_rejects_an_authorized_party_other_than_the_client() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    provider.add_audience("trusted-audience");
    provider.forge_authorized_party(Some("trusted-audience"));
    let mut config = provider.config();
    config.additional_trusted_audiences = vec!["trusted-audience".to_string()];
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/login?error=sso");
    assert_eq!(
        UsersService::user_count(&db.pool).await.unwrap(),
        1,
        "only the owner: the rejected login provisioned nobody"
    );
}

#[actix_web::test]
async fn test_sso_leaves_azp_alone_when_the_client_is_the_only_audience() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "owner@example.com")).await;
    provider.forge_authorized_party(Some("another-client"));
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;

    assert_eq!(location(&resp), "/");
}

/// An account provisioned from an unverified email never proved it owns that
/// address, so a later verified identity for it is not linked on the
/// provider's word: the attacker who claimed the address first stays a member
/// and the victim's identity lands nowhere.
#[actix_web::test]
async fn test_sso_does_not_auto_link_into_an_account_provisioned_unverified() {
    let db = TestDb::new().await;
    create_password_account(&db.pool, "owner@example.com").await;
    let provider = FakeProvider::start(ProviderUser {
        subject: "att".to_string(),
        email: "v@example.com".to_string(),
        email_verified: false,
        groups: Vec::new(),
        amr: Vec::new(),
    })
    .await;
    let mut config = provider.config_with_admin_group("admins");
    config.auto_provision = true;
    config.link_existing_accounts = true;
    config.require_email_verified = false;
    let service = OidcService::discover(config).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    let attacker = session_cookie(&resp).expect("attacker signed in");

    provider.set_user(person_in_groups("vic", "v@example.com", &["admins"]));
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    // The account SSO provisioned has no password to confirm a link with.
    assert!(location(&resp).starts_with("/login"), "{}", location(&resp));

    let me = current_user(&app, attacker)
        .await
        .expect("attacker session");
    assert_eq!(me["role"], "member");
    let linked: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM oidc_identities WHERE subject = 'vic'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(linked, 0, "the victim's identity must not be linked");
}

/// `/auth/sso/start` renews whatever session the cookie names. The renewed
/// session must not carry the signed-in identity: a renewal still in flight
/// when the user changes their password would otherwise save it again under
/// a fresh id, outliving the revocation.
#[actix_web::test]
async fn test_sso_start_renews_into_a_signed_out_session() {
    let provider = FakeProvider::start(person("sub-1", "idp@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let db = TestDb::new().await;
    let app = rustrak_app(&db.pool, Some(service)).await;
    crate::common::seed_user(
        &db.pool,
        "victim@example.com",
        rustrak::models::UserRole::Member,
    )
    .await;
    let signed_in = crate::common::login(&app, "victim@example.com").await;

    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/sso/start")
            .cookie(signed_in)
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);

    let renewed = session_cookie(&resp).expect("renewed cookie");
    assert!(
        current_user(&app, renewed).await.is_none(),
        "the renewed session must not be signed in"
    );
}

// ---------------------------------------------------------------------------
// Accounts created ahead of their first SSO sign-in (#728)
// ---------------------------------------------------------------------------

/// The owner's bearer token on an instance from [`db_with_owner`].
async fn owner_token(pool: &rustrak::db::DbPool) -> String {
    let owner = UsersService::get_by_email(pool, "admin@example.com")
        .await
        .unwrap()
        .unwrap();
    crate::common::token_for(pool, owner.id).await
}

async fn create_ahead<S>(app: &S, token: &str, body: Value) -> ServiceResponse
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    test::call_service(
        app,
        test::TestRequest::post()
            .uri("/api/team")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(body)
            .to_request(),
    )
    .await
}

/// Neither linking nor provisioning: only accounts created ahead get in.
fn allowlist_config(provider: &FakeProvider) -> OidcConfig {
    let mut config = provider.config();
    config.auto_provision = false;
    config.link_existing_accounts = false;
    config
}

#[actix_web::test]
async fn test_an_account_created_ahead_links_on_its_first_sso_sign_in() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "new@example.com")).await;
    let service = OidcService::discover(allowlist_config(&provider))
        .await
        .unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;
    let token = owner_token(&db.pool).await;

    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "New@Example.com", "role": "member" }),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(created["email"], "new@example.com");
    assert_eq!(created["role"], "member");
    assert!(created["last_login"].is_null());

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/");
    let me = current_user(&app, session_cookie(&resp).unwrap())
        .await
        .expect("the account created ahead signs in");
    assert_eq!(me["id"], created["id"]);
    assert_eq!(me["has_password"], false);
}

#[actix_web::test]
async fn test_an_account_created_ahead_has_no_password() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "new@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;
    let token = owner_token(&db.pool).await;
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "new@example.com", "role": "member" }),
    )
    .await;
    assert_eq!(resp.status(), 201);

    for password in ["", "password123"] {
        let resp = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/auth/login")
                .set_json(serde_json::json!({ "email": "new@example.com", "password": password }))
                .to_request(),
        )
        .await;
        assert_eq!(resp.status(), 401, "password {password:?} must not sign in");
    }
}

#[actix_web::test]
async fn test_an_account_created_ahead_is_not_linked_from_an_unverified_email() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(ProviderUser {
        email_verified: false,
        ..person("sub-1", "new@example.com")
    })
    .await;
    let mut config = allowlist_config(&provider);
    config.require_email_verified = false;
    let app = rustrak_app(&db.pool, Some(OidcService::discover(config).await.unwrap())).await;
    let token = owner_token(&db.pool).await;
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "new@example.com", "role": "member" }),
    )
    .await;
    assert_eq!(resp.status(), 201);

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_ne!(location(&resp), "/", "an unverified email links nothing");
    assert!(
        current_user(&app, session_cookie(&resp).unwrap())
            .await
            .is_none()
    );
}

#[actix_web::test]
async fn test_an_account_created_ahead_links_only_its_first_identity() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "new@example.com")).await;
    let service = OidcService::discover(allowlist_config(&provider))
        .await
        .unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;
    let token = owner_token(&db.pool).await;
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "new@example.com", "role": "member" }),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/");

    // Another identity at the provider claiming the same email.
    provider.set_user(person("sub-2", "new@example.com"));
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_ne!(location(&resp), "/");
    assert!(
        current_user(&app, session_cookie(&resp).unwrap())
            .await
            .is_none()
    );
}

#[actix_web::test]
async fn test_an_account_created_with_a_subject_ignores_the_email_claim() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-2", "new@example.com")).await;
    let service = OidcService::discover(allowlist_config(&provider))
        .await
        .unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;
    let token = owner_token(&db.pool).await;
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "new@example.com", "role": "member", "sso_subject": "sub-1" }),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;

    // The right email from the wrong subject gets nothing.
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_ne!(location(&resp), "/");

    // The subject signs in, whatever email it now carries.
    provider.set_user(person("sub-1", "renamed@example.com"));
    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(location(&resp), "/");
    let me = current_user(&app, session_cookie(&resp).unwrap())
        .await
        .unwrap();
    assert_eq!(me["id"], created["id"]);
}

#[actix_web::test]
async fn test_creating_an_account_ahead_is_refused_when_it_cannot_be_done() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "new@example.com")).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;
    let token = owner_token(&db.pool).await;
    let body = |email: &str, role: &str| serde_json::json!({ "email": email, "role": role });

    // Taken email, twice over: an account, then a subject already linked.
    let resp = create_ahead(&app, &token, body("admin@example.com", "member")).await;
    assert_eq!(resp.status(), 409);
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "a@example.com", "role": "member", "sso_subject": "s" }),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "b@example.com", "role": "member", "sso_subject": "s" }),
    )
    .await;
    assert_eq!(resp.status(), 409);
    assert!(
        UsersService::get_by_email(&db.pool, "b@example.com")
            .await
            .unwrap()
            .is_none(),
        "a refused subject leaves no account behind"
    );

    let resp = create_ahead(&app, &token, body("not-an-email", "member")).await;
    assert_eq!(resp.status(), 400);
    let resp = create_ahead(&app, &token, body("c@example.com", "superuser")).await;
    assert_eq!(resp.status(), 400);

    // Without users:create.
    let member = crate::common::seed_user(
        &db.pool,
        "member@example.com",
        rustrak::models::UserRole::Member,
    )
    .await;
    let member_token = crate::common::token_for(&db.pool, member.id).await;
    let resp = create_ahead(&app, &member_token, body("c@example.com", "member")).await;
    assert_eq!(resp.status(), 403);

    // With users:create, but not an owner: no owners.
    let role = crate::common::ensure_role(&db.pool, "Workspace Admin").await;
    rustrak::services::RoleService::assign(&db.pool, member.id, role, None)
        .await
        .unwrap();
    let resp = create_ahead(&app, &member_token, body("c@example.com", "admin")).await;
    assert_eq!(resp.status(), 403);
    let resp = create_ahead(&app, &member_token, body("c@example.com", "member")).await;
    assert_eq!(resp.status(), 201);
}

#[actix_web::test]
async fn test_creating_an_account_ahead_needs_sso() {
    let db = db_with_owner().await;
    let app = rustrak_app(&db.pool, None).await;
    let token = owner_token(&db.pool).await;
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "new@example.com", "role": "member" }),
    )
    .await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
async fn test_an_mcp_client_creates_an_account_ahead() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "new@example.com")).await;
    let service = OidcService::discover(allowlist_config(&provider))
        .await
        .unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;
    let token = owner_token(&db.pool).await;
    test::call_service(&app, crate::common::set_mcp(&token, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        crate::common::call_tool(
            Some(&token),
            "create_team_member",
            serde_json::json!({ "email": "New@Example.com", "role": "member" }),
        )
        .to_request(),
    )
    .await;
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no tool output in {body}"));
    let created: Value = serde_json::from_str(text).unwrap();
    assert_eq!(created["email"], "new@example.com");

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    let me = current_user(&app, session_cookie(&resp).unwrap())
        .await
        .expect("the account the MCP client created signs in");
    assert_eq!(me["id"], created["id"]);
}

#[actix_web::test]
async fn test_a_linked_account_without_a_password_is_never_linked_by_email() {
    for subject in [None, Some("sub-1")] {
        let db = db_with_owner().await;
        let provider = FakeProvider::start(person("sub-1", "new@example.com")).await;
        let mut config = allowlist_config(&provider);
        config.link_existing_accounts = true;
        let app = rustrak_app(&db.pool, Some(OidcService::discover(config).await.unwrap())).await;
        let token = owner_token(&db.pool).await;
        let mut body = serde_json::json!({ "email": "new@example.com", "role": "member" });
        if let Some(subject) = subject {
            body["sso_subject"] = subject.into();
        }
        assert_eq!(create_ahead(&app, &token, body).await.status(), 201);
        let login = start_login(&app).await;
        let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
        assert_eq!(location(&resp), "/", "{subject:?}");

        // Another identity claiming the same verified email, with linking on.
        provider.set_user(person("sub-2", "new@example.com"));
        let login = start_login(&app).await;
        let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
        assert_ne!(location(&resp), "/", "{subject:?}");
        assert!(
            current_user(&app, session_cookie(&resp).unwrap())
                .await
                .is_none(),
            "{subject:?}"
        );
    }
}

#[actix_web::test]
async fn test_a_blank_subject_is_no_subject() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "new@example.com")).await;
    let service = OidcService::discover(allowlist_config(&provider))
        .await
        .unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;
    let token = owner_token(&db.pool).await;
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "new@example.com", "role": "member", "sso_subject": "  " }),
    )
    .await;
    assert_eq!(resp.status(), 201);

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(
        location(&resp),
        "/",
        "the email links it, as with no subject"
    );
}

#[actix_web::test]
async fn test_a_subject_is_stored_exactly_as_given() {
    let db = db_with_owner().await;
    let provider = FakeProvider::start(person("sub-1", "new@example.com")).await;
    let service = OidcService::discover(allowlist_config(&provider))
        .await
        .unwrap();
    let app = rustrak_app(&db.pool, Some(service)).await;
    let token = owner_token(&db.pool).await;
    let resp = create_ahead(
        &app,
        &token,
        serde_json::json!({ "email": "new@example.com", "role": "member", "sso_subject": " sub-1 " }),
    )
    .await;
    assert_eq!(resp.status(), 201);

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_ne!(location(&resp), "/", "`sub-1` is not ` sub-1 `");
}

/// Whoever sends an invitation holds its token too, so accepting one proves
/// nothing about who owns the email: the inviter can accept it himself, with
/// a password he keeps. The provider's word alone must not link a person into
/// such an account, or they would share it, and its SSO role, with him.
#[actix_web::test]
async fn test_sso_does_not_link_an_invited_account_on_the_providers_word() {
    let db = db_with_owner().await;
    sqlx::query(
        "INSERT INTO invitations (token, email, role, status, expires_at) VALUES ($1, $2, 'member', 'pending', $3)",
    )
    .bind("held-by-the-inviter")
    .bind("newhire@example.com")
    .bind(chrono::Utc::now() + chrono::Duration::days(1))
    .execute(&db.pool)
    .await
    .unwrap();

    let provider = FakeProvider::start(person_in_groups(
        "sub-newhire",
        "newhire@example.com",
        &["rustrak-admins"],
    ))
    .await;
    let mut config = provider.config_with_admin_group("rustrak-admins");
    config.link_existing_accounts = true;
    let app = rustrak_app(&db.pool, Some(OidcService::discover(config).await.unwrap())).await;

    let accepted = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/auth/accept-invitation")
            .set_json(serde_json::json!({
                "token": "held-by-the-inviter",
                "password": "the-inviter-chose-it",
            }))
            .to_request(),
    )
    .await;
    assert_eq!(accepted.status(), 201);

    let login = start_login(&app).await;
    let resp = browser_callback(&app, login.cookie, &login.callback_query).await;
    assert_eq!(
        location(&resp),
        "/link-account",
        "the account's password is asked for"
    );
    let cookie = session_cookie(&resp).expect("the pending link lives in the session");
    assert!(current_user(&app, cookie).await.is_none());

    let role: String = sqlx::query_scalar("SELECT role FROM users WHERE email = $1")
        .bind("newhire@example.com")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(role, "member", "the provider's groups reached nobody");
}

/// Accounts that came from an invitation before accepting one stopped
/// counting as proof of the email lose that mark too: one the inviter
/// accepted himself must not be waiting for its person's first SSO login.
#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn the_migration_unverifies_accounts_that_came_from_an_invitation() {
    use sqlx::migrate::Migrator;
    use std::borrow::Cow;

    const VERSION: i64 = 20261231000001;
    let dir = tempfile::tempdir().unwrap();
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(dir.path().join("m.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
    let all = sqlx::migrate!("./migrations/sqlite");
    let mut before = Migrator::new(std::path::Path::new("./migrations/sqlite"))
        .await
        .unwrap();
    before.migrations = Cow::Owned(
        all.migrations
            .iter()
            .filter(|m| m.version < VERSION)
            .cloned()
            .collect(),
    );
    before.run(&pool).await.unwrap();

    for email in [
        "invited@example.com",
        "legacy-case@example.com",
        "direct@example.com",
        "not-yet@example.com",
    ] {
        sqlx::query("INSERT INTO users (email, password_hash, role) VALUES ($1, 'hash', 'member')")
            .bind(email)
            .execute(&pool)
            .await
            .unwrap();
    }
    for (token, email, status) in [
        ("a", "invited@example.com", "accepted"),
        // Stored before emails were normalized.
        ("b", "Legacy-Case@Example.com", "accepted"),
        // Revoked: the account with this email did not come from it.
        ("c", "not-yet@example.com", "revoked"),
    ] {
        sqlx::query(
            "INSERT INTO invitations (id, token, email, role, status, expires_at) \
             VALUES ($1, $1, $2, 'member', $3, datetime('now'))",
        )
        .bind(token)
        .bind(email)
        .bind(status)
        .execute(&pool)
        .await
        .unwrap();
    }

    all.run(&pool).await.unwrap();

    let verified: Vec<(String, bool)> =
        sqlx::query_as("SELECT email, email_verified FROM users ORDER BY email")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        verified,
        [
            ("direct@example.com".to_string(), true),
            ("invited@example.com".to_string(), false),
            ("legacy-case@example.com".to_string(), false),
            ("not-yet@example.com".to_string(), true),
        ]
    );
}

/// Under a sub-path, the provider's answer lands on the dashboard's page
/// there, not on whatever the host serves at `/login`.
#[actix_web::test]
async fn a_callback_under_a_sub_path_redirects_inside_it() {
    let provider = FakeProvider::start(person("sub-path", "someone@example.com")).await;
    let db = db_with_owner().await;
    let mut config = crate::common::config();
    config.public_url = Some("https://example.com/rustrak".to_string());
    let mut state = crate::common::state(&db.pool, config).await;
    let service = OidcService::discover(provider.config()).await.unwrap();
    state.oidc =
        web::Data::new(OidcState::configured(service.config().clone()).discovered(service));
    let app = crate::common::app_with(&state).await;

    let request = test::TestRequest::get()
        .uri("/rustrak/auth/sso/callback?code=forged&state=forged")
        .insert_header(("Accept", "text/html"))
        .to_request();
    let resp = test::call_service(&app, request).await;
    assert_eq!(resp.status(), 302);
    assert_eq!(location(&resp), "/rustrak/login?error=sso");
}
