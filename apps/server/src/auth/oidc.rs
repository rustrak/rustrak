use openidconnect::core::{
    CoreAuthDisplay, CoreAuthPrompt, CoreErrorResponseType, CoreGenderClaim, CoreJsonWebKey,
    CoreJsonWebKeySet, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm,
    CoreProviderMetadata, CoreResponseType, CoreRevocableToken, CoreRevocationErrorResponse,
    CoreTokenIntrospectionResponse, CoreTokenType,
};
use openidconnect::{
    AdditionalClaims, AsyncHttpClient, AuthenticationFlow, AuthorizationCode,
    ClaimsVerificationError, Client, ClientId, ClientSecret, CsrfToken, EmptyExtraTokenFields,
    EndpointMaybeSet, EndpointNotSet, EndpointSet, HttpRequest, HttpResponse, IdTokenFields,
    IssuerUrl, Nonce, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    StandardErrorResponse, StandardTokenResponse,
};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::config::OidcConfig;
use crate::error::{AppError, AppResult};
use crate::models::user::OidcIdentity;
use crate::services::OidcLinkPolicy;

/// The claims this server keeps beyond the registered set.
///
/// It is a map rather than a fixed field because the claim that carries groups
/// is operator-configurable (`OIDC_GROUPS_CLAIM`): providers call it `groups`,
/// `roles`, `memberOf` and more. Only the names the operator asks about are
/// read; everything else stays untyped, as the provider sent it.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct SsoClaims {
    #[serde(flatten)]
    claims: serde_json::Map<String, serde_json::Value>,
}

impl AdditionalClaims for SsoClaims {}

impl SsoClaims {
    /// Values of a claim that is expected to be a group list.
    ///
    /// A JSON array is taken entry by entry: a group called `staff,admins` is
    /// one group, and no entry is ever split. A single string is the one form
    /// that has to be separated, because that is what a comma-separated claim
    /// looks like on the wire. Anything else is no groups.
    pub fn groups(&self, claim: &str) -> Vec<String> {
        match self.claims.get(claim) {
            Some(serde_json::Value::Array(values)) => values
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|group| !group.is_empty())
                .map(str::to_string)
                .collect(),
            Some(serde_json::Value::String(value)) => value
                .split(',')
                .map(str::trim)
                .filter(|group| !group.is_empty())
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Insert a claim. Used by the tests' fake provider to sign a group list.
    pub fn insert(&mut self, name: &str, value: serde_json::Value) {
        self.claims.insert(name.to_string(), value);
    }
}

/// Token response whose ID token keeps the provider's extra claims, so the
/// configured groups claim survives validation.
type SsoTokenResponse = StandardTokenResponse<
    IdTokenFields<
        SsoClaims,
        EmptyExtraTokenFields,
        CoreGenderClaim,
        CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm,
    >,
    CoreTokenType,
>;

/// The core client with extra claims: identical to [`CoreClient`] except for
/// the claim type, which is what makes `groups` readable after verification.
type SsoClient = Client<
    SsoClaims,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    SsoTokenResponse,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    // The state `from_provider_metadata` returns: discovery found the
    // authorization endpoint, and the token endpoint may or may not be there.
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

/// Values that must be retained in the encrypted browser session while the
/// user authenticates with the identity provider.
pub struct OidcAuthorization {
    pub url: String,
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
}

/// OIDC provider metadata and the client used for authorization and token exchange.
#[derive(Clone)]
pub struct OidcService {
    metadata: CoreProviderMetadata,
    http_client: HttpsClient,
    config: OidcConfig,
}

/// The SSO settings and this process's discovery result.
///
/// `config` is what the operator asked for and never changes; `service` is the
/// provider this process has discovered so far, empty until discovery
/// succeeds. Startup no longer refuses to run when the provider is briefly
/// unreachable: error ingest has nothing to do with login, so a provider
/// outage at boot must not stop it (a restart, or an identity provider
/// starting after the server, would otherwise be a self-inflicted outage).
#[derive(Clone)]
pub struct OidcState {
    config: Option<OidcConfig>,
    service: Arc<RwLock<Option<OidcService>>>,
}

impl OidcState {
    /// Nothing configured: SSO is off and no discovery is attempted.
    pub fn disabled() -> Self {
        Self {
            config: None,
            service: Arc::new(RwLock::new(None)),
        }
    }

    /// The configured provider, before (or without) a successful discovery.
    pub fn configured(config: OidcConfig) -> Self {
        Self {
            config: Some(config),
            service: Arc::new(RwLock::new(None)),
        }
    }

    /// The configured provider with discovery already done, which is the
    /// state a caller that just discovered it can hand over in one step.
    pub fn discovered(self, service: OidcService) -> Self {
        self.install(service);
        self
    }

    /// The operator's settings, if SSO is configured at all.
    pub fn config(&self) -> Option<&OidcConfig> {
        self.config.as_ref()
    }

    /// The provider, if this process has discovered it.
    ///
    /// Handlers call this per request: discovery finishes in the background,
    /// so a server that started while the provider was down gets SSO without a
    /// restart, and `None` here only means "not reachable, try again later".
    pub fn service(&self) -> Option<OidcService> {
        self.service.read().ok().and_then(|slot| slot.clone())
    }

    /// Record a discovery result. The last writer wins: a retry that succeeds
    /// replaces nothing but the empty slot, and a later retry never runs once
    /// the slot is filled by the worker.
    pub fn install(&self, service: OidcService) {
        if let Ok(mut slot) = self.service.write() {
            slot.replace(service);
        }
    }

    /// Whether password sign-in is turned off. Read from the config rather
    /// than the service, so the answer is the same before discovery succeeds:
    /// a provider outage must not quietly re-enable the password path the
    /// operator turned off.
    pub fn password_login_disabled(&self) -> bool {
        self.config
            .as_ref()
            .is_some_and(|config| config.disable_password_login)
    }

    /// The administrator-defined provider label, shown even before discovery
    /// so the login page can name the provider it is waiting for.
    pub fn provider_name(&self) -> Option<&str> {
        self.config
            .as_ref()
            .map(|config| config.provider_name.as_str())
    }
}

/// How long to wait before the first retry of a failed discovery, and the
/// ceiling it backs off to. Retries are capped rather than unbounded so a
/// provider that stays down costs one request every few minutes, while a
/// provider that comes back is picked up within that window.
pub const DISCOVERY_RETRY_START: Duration = Duration::from_secs(30);
pub const DISCOVERY_RETRY_MAX: Duration = Duration::from_secs(15 * 60);

/// How long one discovery attempt may take, across the metadata fetch and
/// both endpoint checks. The provider is a local or nearby endpoint in
/// practice; ten seconds covers it, and bounding the attempt is what keeps a
/// stalled connection from parking the retry loop forever.
pub const DISCOVERY_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);

/// Start discovery on the runtime without waiting for it.
///
/// `tokio::spawn` rather than [`crate::workers::supervise`]: discovery returns
/// once it succeeds, so there is nothing to restart, and a failure is already
/// retried inside [`discover_with_retry`].
pub fn spawn_discovery(state: OidcState) {
    tokio::spawn(discover_with_retry(state));
}

/// Try again later, or never: the difference one failed discovery makes.
#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    /// The provider is unreachable, its connection failed or it answered an
    /// error a later attempt can get past.
    #[error("{0}")]
    Retryable(String),
    /// The settings or the discovery document are wrong in a way a retry
    /// cannot change, so retrying would only repeat the same log line.
    #[error("{0}")]
    Permanent(String),
}

/// Discover the provider, retrying with backoff until it answers.
///
/// The first attempt is made straight away, so the common case (provider
/// reachable) enables SSO before the first request needs it. A failure is
/// logged and retried rather than returned: the server keeps serving ingest
/// and password login, `/auth/sso/config` reports SSO as unavailable, and the
/// provider coming back needs no restart. A failure no retry can fix stops the
/// loop after one attempt. Returns once discovery has succeeded, on a
/// permanent failure, or never (the process is shutting down).
pub async fn discover_with_retry(state: OidcState) {
    discover_with_policy(state, DISCOVERY_RETRY_START, DISCOVERY_ATTEMPT_TIMEOUT).await
}

/// The retry loop, with the two delays supplied so a test can run it fast.
///
/// Same behaviour as [`discover_with_retry`]; the parameters exist because a
/// test of the recovery path would otherwise wait out the production backoff.
pub async fn discover_with_policy(
    state: OidcState,
    retry_start: Duration,
    attempt_timeout: Duration,
) {
    let Some(config) = state.config().cloned() else {
        return;
    };

    let mut delay = retry_start;
    loop {
        // A provider that sends response headers and then stalls would hold
        // this await forever, and the retry delay below would never be
        // reached. The attempt gets its own deadline; expiry is just another
        // failure to retry, since the next attempt builds a fresh client.
        let attempt =
            tokio::time::timeout(attempt_timeout, OidcService::discover(config.clone())).await;
        let outcome = match attempt {
            Ok(result) => result,
            Err(_) => Err(DiscoveryError::Retryable(format!(
                "OIDC discovery attempt timed out after {}s",
                attempt_timeout.as_secs()
            ))),
        };

        match outcome {
            Ok(service) => {
                log::info!("OpenID Connect SSO enabled ({})", service.provider_name());
                state.install(service);
                return;
            }
            Err(DiscoveryError::Permanent(err)) => {
                log::error!(
                    "OIDC SSO is off: {err}. This needs a configuration change; not retrying"
                );
                return;
            }
            Err(DiscoveryError::Retryable(err)) => {
                log::warn!(
                    "OIDC discovery failed, retrying in {}s; ingest and password login are unaffected: {err}",
                    delay.as_secs()
                );
            }
        }

        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(DISCOVERY_RETRY_MAX);
    }
}
/// HTTP client that rejects cleartext requests (loopback aside) before any
/// OIDC data is sent. It wraps the server's own `reqwest` rather than the one
/// `openidconnect` would bring, so the binary carries one HTTP stack.
#[derive(Clone)]
struct HttpsClient(reqwest::Client);

#[derive(Debug, thiserror::Error)]
enum OidcHttpError {
    #[error("OIDC endpoint must use HTTPS: {0}")]
    InsecureEndpoint(String),
    #[error(transparent)]
    Request(#[from] reqwest::Error),
}

impl<'c> AsyncHttpClient<'c> for HttpsClient {
    type Error = OidcHttpError;
    type Future =
        Pin<Box<dyn Future<Output = Result<HttpResponse, Self::Error>> + Send + Sync + 'c>>;

    /// Execute an OIDC request only when its destination uses HTTPS.
    fn call(&'c self, request: HttpRequest) -> Self::Future {
        Box::pin(async move {
            let uri = request.uri().to_string();
            let secure =
                openidconnect::url::Url::parse(&uri).is_ok_and(|url| is_secure_transport(&url));
            if !secure {
                return Err(OidcHttpError::InsecureEndpoint(uri));
            }

            let response = self.0.execute(reqwest::Request::try_from(request)?).await?;
            let status = response.status();
            let headers = response.headers().clone();
            let mut converted = HttpResponse::new(response.bytes().await?.to_vec());
            *converted.status_mut() = status;
            *converted.headers_mut() = headers;
            Ok(converted)
        })
    }
}

/// HTTPS, or plain HTTP to this machine, where there is no network to
/// eavesdrop on. The exception is what lets a provider run next to the server
/// in development.
fn is_secure_transport(url: &openidconnect::url::Url) -> bool {
    use openidconnect::url::Host;

    match url.scheme() {
        "https" => true,
        "http" => match url.host() {
            Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

/// Reject an endpoint advertised by the provider unless it uses HTTPS.
fn require_https(url: &openidconnect::url::Url, endpoint: &str) -> AppResult<()> {
    if is_secure_transport(url) {
        Ok(())
    } else {
        Err(AppError::Internal(format!(
            "OIDC {endpoint} must use HTTPS"
        )))
    }
}

impl OidcService {
    /// The settings this provider was discovered with.
    pub fn config(&self) -> &OidcConfig {
        &self.config
    }

    /// Check the settings that can be checked without the network.
    ///
    /// A malformed issuer URL or a cleartext one is an operator mistake, not
    /// an outage: retrying it would never succeed, so the caller can refuse to
    /// start rather than log the same line every backoff interval.
    pub fn validate_config(config: &OidcConfig) -> AppResult<()> {
        let issuer = IssuerUrl::new(config.issuer_url.clone())
            .map_err(|e| AppError::Internal(format!("Invalid OIDC issuer URL: {e}")))?;
        require_https(issuer.url(), "issuer URL")
    }

    /// Discover the provider. Startup no longer calls this on the request
    /// path: [`discover_with_retry`] runs it in the background, and a failure
    /// is a retry rather than a refusal to serve.
    ///
    /// The error says whether another attempt could ever succeed. A malformed
    /// issuer, a cleartext endpoint the provider advertises, or a discovery
    /// document that does not parse is the provider's configuration and stays
    /// what it is until someone changes it; an unreachable provider, a TLS
    /// error or a 5xx may clear up on its own.
    pub async fn discover(config: OidcConfig) -> Result<Self, DiscoveryError> {
        Self::validate_config(&config).map_err(|e| DiscoveryError::Permanent(e.to_string()))?;
        let issuer = IssuerUrl::new(config.issuer_url.clone())
            .map_err(|e| DiscoveryError::Permanent(format!("Invalid OIDC issuer URL: {e}")))?;
        let http_client = HttpsClient(
            reqwest::ClientBuilder::new()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| {
                    DiscoveryError::Permanent(format!("Failed to create OIDC HTTP client: {e}"))
                })?,
        );
        let metadata = CoreProviderMetadata::discover_async(issuer, &http_client)
            .await
            .map_err(|e| DiscoveryError::Retryable(format!("OIDC discovery failed: {e}")))?;
        require_https(
            metadata.authorization_endpoint().url(),
            "authorization endpoint",
        )
        .map_err(|e| DiscoveryError::Permanent(e.to_string()))?;
        if let Some(token_endpoint) = metadata.token_endpoint() {
            require_https(token_endpoint.url(), "token endpoint")
                .map_err(|e| DiscoveryError::Permanent(e.to_string()))?;
        }

        Ok(Self {
            metadata,
            http_client,
            config,
        })
    }

    /// Return the administrator-defined provider label shown on the login page.
    pub fn provider_name(&self) -> &str {
        &self.config.provider_name
    }

    /// What a login may do with an identity that is not linked yet.
    pub fn link_policy(&self) -> OidcLinkPolicy {
        OidcLinkPolicy {
            auto_provision: self.config.auto_provision,
            link_existing_accounts: self.config.link_existing_accounts,
            admin_groups: self.config.admin_groups.clone(),
            group_roles: self.config.group_roles.clone(),
        }
    }

    /// Whether the operator turned password sign-in off.
    pub fn password_login_disabled(&self) -> bool {
        self.config.disable_password_login
    }

    /// Build an authorization URL and fresh state, nonce, and PKCE protections.
    pub fn authorization_url(&self) -> AppResult<OidcAuthorization> {
        let client = SsoClient::from_provider_metadata(
            self.metadata.clone(),
            ClientId::new(self.config.client_id.clone()),
            Some(ClientSecret::new(self.config.client_secret.clone())),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.config.redirect_url.clone())
                .map_err(|e| AppError::Internal(format!("Invalid OIDC redirect URL: {e}")))?,
        );

        let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .authorize_url(
                AuthenticationFlow::<CoreResponseType>::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .set_pkce_challenge(pkce_challenge);
        for scope in &self.config.scopes {
            if scope != "openid" {
                request = request.add_scope(Scope::new(scope.clone()));
            }
        }
        let (url, state, nonce) = request.url();

        Ok(OidcAuthorization {
            url: url.to_string(),
            state: state.secret().to_string(),
            nonce: nonce.secret().to_string(),
            pkce_verifier: pkce_verifier.secret().to_string(),
        })
    }

    /// Exchange an authorization code and return identity claims after
    /// validation, and whether the provider's own second factor counts as
    /// Rustrak's (`OIDC_TRUST_PROVIDER_MFA` and an `amr` holding `mfa`).
    pub async fn exchange_code(
        &self,
        code: String,
        pkce_verifier: String,
        nonce: String,
    ) -> AppResult<(OidcIdentity, bool)> {
        // Keys are fetched per login, not kept from discovery: providers rotate
        // them, and a set cached at startup would reject every token signed
        // after the rotation until a restart.
        let jwks = CoreJsonWebKeySet::fetch_async(self.metadata.jwks_uri(), &self.http_client)
            .await
            .map_err(|e| AppError::Internal(format!("Failed to fetch OIDC signing keys: {e}")))?;
        let client = SsoClient::from_provider_metadata(
            self.metadata.clone().set_jwks(jwks),
            ClientId::new(self.config.client_id.clone()),
            Some(ClientSecret::new(self.config.client_secret.clone())),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.config.redirect_url.clone())
                .map_err(|e| AppError::Internal(format!("Invalid OIDC redirect URL: {e}")))?,
        );

        let token = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|_| AppError::Internal("OIDC provider has no token endpoint".to_string()))?
            .set_pkce_verifier(PkceCodeVerifier::new(pkce_verifier))
            .request_async(&self.http_client)
            .await
            .map_err(|e| {
                log::warn!("OIDC code exchange failed: {e}");
                AppError::Unauthorized("SSO authentication failed".to_string())
            })?;
        let id_token = token.extra_fields().id_token().ok_or_else(|| {
            AppError::Unauthorized("OIDC provider did not return an ID token".to_string())
        })?;
        // `openidconnect` requires the client ID in `aud`. This callback
        // decides which other audiences it accepts.
        let trusted = &self.config.additional_trusted_audiences;
        let verifier = client
            .id_token_verifier()
            .set_other_audience_verifier_fn(|aud| trusted.iter().any(|t| t == aud.as_str()));
        let claims = id_token
            .claims(&verifier, &Nonce::new(nonce))
            .map_err(|e| {
                if matches!(e, ClaimsVerificationError::InvalidAudience(_)) {
                    log::warn!(
                        "OIDC ID token validation failed: {e}. If your provider adds this \
                         audience on purpose, list it in OIDC_ADDITIONAL_TRUSTED_AUDIENCES"
                    );
                } else {
                    log::warn!("OIDC ID token validation failed: {e}");
                }
                AppError::Unauthorized("SSO identity token is invalid".to_string())
            })?;

        // `openidconnect` leaves `azp` unchecked. With several audiences it is
        // what tells a token issued to this client from one issued to another
        // client that also lists this one, so it must name this client.
        if claims.audiences().len() > 1
            && claims.authorized_party().map(|azp| azp.as_str())
                != Some(self.config.client_id.as_str())
        {
            log::warn!(
                "OIDC ID token validation failed: the token has several audiences, \
                 so its azp claim must be the client ID"
            );
            return Err(AppError::Unauthorized(
                "SSO identity token is invalid".to_string(),
            ));
        }

        let email = claims
            .email()
            .map(|value| value.as_str().trim().to_string())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                AppError::Forbidden("SSO provider did not supply an email address".to_string())
            })?;

        let email_verified = claims.email_verified() == Some(true);

        if self.config.require_email_verified && !email_verified {
            return Err(AppError::Forbidden(
                "SSO provider did not verify the email address".to_string(),
            ));
        }

        if !self.config.allowed_domains.is_empty() {
            let domain = email
                .rsplit_once('@')
                .map(|(_, domain)| domain.to_ascii_lowercase());
            if !domain.is_some_and(|domain| {
                self.config
                    .allowed_domains
                    .iter()
                    .any(|allowed| allowed == &domain)
            }) {
                return Err(AppError::Forbidden(
                    "Email domain is not allowed to use SSO".to_string(),
                ));
            }
        }

        let trusted_mfa = self.config.trust_provider_mfa
            && claims
                .auth_method_refs()
                .is_some_and(|amr| amr.iter().any(|method| method.as_str() == "mfa"));
        let identity = OidcIdentity {
            issuer: claims.issuer().as_str().to_string(),
            subject: claims.subject().as_str().to_string(),
            email,
            email_verified,
            // From the validated ID token only: the groups decide a role, so
            // they must come from the same signed, audience-checked document
            // as the subject.
            groups: claims.additional_claims().groups(&self.config.groups_claim),
        };
        Ok((identity, trusted_mfa))
    }
}

#[cfg(test)]
mod tests {
    use super::{HttpsClient, OidcHttpError, SsoClaims, require_https};
    use openidconnect::{AsyncHttpClient, http, url::Url};

    /// A group name that contains a comma is one group. Splitting entries would
    /// invent memberships the provider never asserted.
    #[test]
    fn groups_from_an_array_are_never_split() {
        let mut claims = SsoClaims::default();
        claims.insert("groups", serde_json::json!(["staff,admins", " ops "]));

        assert_eq!(claims.groups("groups"), ["staff,admins", "ops"]);
    }

    /// Some providers send one comma-separated string instead of an array, and
    /// that form does have to be split.
    #[test]
    fn groups_from_a_string_are_split_on_commas() {
        let mut claims = SsoClaims::default();
        claims.insert("groups", serde_json::json!("admins, ops ,,"));

        assert_eq!(claims.groups("groups"), ["admins", "ops"]);
    }

    #[test]
    fn groups_ignore_claims_that_are_not_group_lists() {
        let mut claims = SsoClaims::default();
        claims.insert("groups", serde_json::json!({"admins": true}));

        assert!(claims.groups("groups").is_empty());
        assert!(claims.groups("missing").is_empty());
    }

    #[test]
    fn oidc_endpoints_require_https() {
        let secure = Url::parse("https://id.example.com/authorize").unwrap();
        let insecure = Url::parse("http://id.example.com/authorize").unwrap();

        assert!(require_https(&secure, "authorization endpoint").is_ok());
        assert!(require_https(&insecure, "authorization endpoint").is_err());
    }

    #[test]
    fn oidc_endpoints_on_loopback_may_use_plain_http() {
        for local in [
            "http://localhost:1411/authorize",
            "http://127.0.0.1:1411/authorize",
            "http://[::1]:1411/authorize",
        ] {
            let url = Url::parse(local).unwrap();
            assert!(require_https(&url, "issuer URL").is_ok(), "{local}");
        }
        for remote in [
            "http://localhost.example.com/authorize",
            "http://10.0.0.5/authorize",
        ] {
            let url = Url::parse(remote).unwrap();
            assert!(require_https(&url, "issuer URL").is_err(), "{remote}");
        }
    }

    #[actix_rt::test]
    async fn oidc_http_client_allows_cleartext_to_loopback() {
        let client = HttpsClient(reqwest::Client::new());
        // Nothing listens on port 9; the point is that the scheme check lets
        // the request through to the network layer.
        let request = http::Request::builder()
            .uri("http://127.0.0.1:9/.well-known/openid-configuration")
            .body(Vec::new())
            .unwrap();

        let error = AsyncHttpClient::call(&client, request).await.unwrap_err();
        assert!(matches!(error, OidcHttpError::Request(_)));
    }

    #[actix_rt::test]
    async fn oidc_http_client_rejects_cleartext_requests() {
        let client = HttpsClient(reqwest::Client::new());
        let request = http::Request::builder()
            .uri("http://id.example.com/.well-known/openid-configuration")
            .body(Vec::new())
            .unwrap();

        let error = AsyncHttpClient::call(&client, request).await.unwrap_err();
        assert!(matches!(error, OidcHttpError::InsecureEndpoint(_)));
    }
}
