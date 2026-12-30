//! Every environment variable the server reads is read here, once, at startup.

use actix_web::cookie::Key;
use chrono_tz::Tz;
use std::env;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use crate::middleware::base_path::{base_path, conflict};

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database: DatabaseConfig,
    pub rate_limit: RateLimitConfig,
    pub security: SecurityConfig,
    /// Where events wait for the digest.
    pub ingest_dir: PathBuf,
    /// `INGEST_MAX_PENDING_EVENTS`: ingest answers 503 while this many events
    /// wait in the spool for the digest. 0 turns the check off.
    pub ingest_max_pending_events: i64,
    /// `INGEST_MIN_FREE_DISK_MB`: ingest answers 503 while the spool's
    /// volume has less free space than this. 0 turns the check off.
    pub ingest_min_free_disk_bytes: u64,
    /// The most events one digest transaction writes. Not read from the
    /// environment; at most 1000 (a batch's insert binds 26 values per event).
    pub digest_batch_max_events: usize,
    /// Events read and parsed at once for a batch. Not read from the
    /// environment.
    pub digest_prep_workers: usize,
    /// The spool bytes the digest holds at once, being read, waiting for
    /// their commit or inside one. Not read from the environment.
    pub digest_memory_bytes: u64,
    /// Public-facing URL used to build DSN strings shown to users. Includes
    /// the scheme; trailing slashes are stripped at load time.
    pub public_url: Option<String>,
    /// Directory where assembled source map files are stored on disk (CAS layout).
    pub sourcemap_storage_path: String,
    /// `REPLAY_STORAGE_PATH`: one file per session replay, its recording
    /// segments. State to back up, like the database.
    pub replay_storage_path: PathBuf,
    /// `RUSTRAK_PLUGINS_DIR`: installed plugin packages, their compiled code
    /// and each plugin's own SQLite file. State to back up, like the database.
    pub plugins_dir: PathBuf,
    /// The signed index of published plugins (`RUSTRAK_PLUGIN_REGISTRY`;
    /// `off` turns it off). `https://` or `file://`.
    pub plugin_registry: Option<String>,
    /// Keys an index's signature may be made with (minisign, base64): the
    /// official one, and any in `RUSTRAK_PLUGIN_REGISTRY_KEYS`.
    pub plugin_registry_keys: Vec<String>,
    /// Budget for parsed source maps kept in memory across events, in bytes.
    pub sourcemap_cache_bytes: usize,
    pub max_chunk_size_bytes: usize,
    /// How often the session aggregator flushes in-memory buckets to the DB.
    pub session_flush_interval_secs: u64,
    /// Max distinct (release, environment) pairs tracked per project before folding into <overflow>.
    pub session_cardinality_cap: usize,
    pub dashboard: DashboardConfig,
    pub telemetry: TelemetryConfig,
    /// The Prometheus scrape at `/metrics`. Off unless switched on: anyone who
    /// can reach the port can read it.
    pub metrics_enabled: bool,
    /// `RUSTRAK_ALERTS_ALLOW_PRIVATE_NETWORKS`: alerts may reach loopback and
    /// private addresses. Off, since whoever configures an integration picks
    /// the URL the server calls (#504).
    pub alerts_allow_private_networks: bool,
    /// `RUSTRAK_UPTIME_ALLOW_PRIVATE_NETWORKS`: uptime checks may reach
    /// loopback and private addresses. On, since that is where a self-hosted
    /// install has the services it watches; off for one whose members must
    /// not make the server call its own network.
    pub uptime_allow_private_networks: bool,
    /// `RUSTRAK_SCRUB_IP_ADDRESSES`: no project stores the client's IP
    /// address (Sentry's organization-wide "Prevent Storing of IP
    /// Addresses"). Off, each project decides.
    pub scrub_ip_addresses: bool,
    /// `RUSTRAK_SCRUB_DATA`: every project runs the data scrubber, whatever
    /// its own setting (Sentry's organization-wide "Require Data Scrubber").
    pub scrub_data: bool,
    /// `RUSTRAK_SCRUB_DEFAULTS`: every project uses the default scrubbers
    /// ("Require Using Default Scrubbers").
    pub scrub_defaults: bool,
    /// `RUSTRAK_SENSITIVE_FIELDS`, comma separated: keys every project
    /// filters, besides its own ("Global Sensitive Fields").
    pub sensitive_fields: Vec<String>,
    /// `RUSTRAK_SAFE_FIELDS`, comma separated: keys no project filters
    /// ("Global Safe Fields").
    pub safe_fields: Vec<String>,
    /// `RUSTRAK_PII_CONFIG`: Advanced Data Scrubbing rules every project
    /// runs with its own (an organization's `relayPiiConfig` in Sentry).
    pub pii_config: Option<String>,
    /// The global SMTP server alert and invitation emails go through.
    pub smtp: SmtpSettings,
    /// What makes repeated queries in a transaction an N+1 issue.
    pub n_plus_one: NPlusOneConfig,
    /// `None` when SSO is not configured.
    pub oidc: Option<OidcConfig>,
    /// `RUSTRAK_BOOTSTRAP_TOKEN`: the first API token of an empty install.
    pub bootstrap_token: Option<Secret>,
    /// `RUSTRAK_AUTH_TRUSTED_NETWORKS`: comma-separated addresses or CIDR
    /// networks whose requests act as the owner with no sign-in (#732).
    /// Empty, the default, trusts nothing. See `auth::trusted`.
    pub auth_trusted_networks: Vec<crate::auth::TrustedNetwork>,
    /// `CREATE_SUPERUSER`, `email:password`.
    pub create_superuser: Option<Secret>,
    /// `RUSTRAK_CONFIG`: the path of `rustrak.toml`, the declarative bootstrap
    /// file. None when unset or blank.
    pub config_file: Option<std::path::PathBuf>,
    /// GitHub's REST API, or a GitHub Enterprise Server's.
    pub github_api_url: String,
    /// Exact self-managed HTTPS base URL allowed to resolve to private addresses.
    pub gitlab_private_url: Option<String>,
    /// Exact Gitea or Forgejo base URL allowed to be private, and plain HTTP.
    pub gitea_private_url: Option<String>,
}

/// The anonymous telemetry switches. Whether anything is actually sent is
/// decided in `crate::telemetry`, which also needs to know whether a key was
/// compiled into the binary.
#[derive(Debug, Clone)]
pub struct TelemetryConfig {
    pub enabled: bool,
    /// `DO_NOT_TRACK`, the cross-tool convention from consoledonottrack.com.
    pub do_not_track: bool,
}

#[derive(Debug, Clone)]
pub struct DashboardConfig {
    /// Where the build lives, relative to the working directory or absolute.
    ///
    /// A path, not a switch: the dashboard is mounted when the directory
    /// actually holds an `index.html` and skipped when it does not, so an
    /// image built without one needs no configuration to stay API-only.
    pub dir: String,
    /// Off for the deployment that has a build in the image and runs the
    /// dashboard from another host anyway.
    pub enabled: bool,
    /// Where people open it, when that is not the server's own `PUBLIC_URL`:
    /// a dashboard on its own host. Read through [`Config::dashboard_url`],
    /// which applies the fallbacks.
    pub url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DatabaseConfig {
    pub url: String,
    pub max_connections: u32,
    pub min_connections: u32,
    pub acquire_timeout: Duration,
    pub idle_timeout: Duration,
    pub max_lifetime: Duration,
}

#[derive(Clone)]
pub struct SecurityConfig {
    /// Behind a proxy that terminates TLS: session cookies are `Secure`.
    pub ssl_proxy: bool,
    /// `SESSION_SECRET_KEY` was set, so sessions survive a restart.
    pub session_secret_set: bool,
    /// Signs and encrypts session cookies: built from `SESSION_SECRET_KEY`,
    /// or random for this process when it is unset.
    pub session_key: Key,
}

/// A value from the environment that must not reach a log line through a
/// derived `Debug`: it prints `<redacted>`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Secret {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

impl std::fmt::Debug for SecurityConfig {
    /// Hand-written so the key cannot reach a log line through the derived
    /// `Debug` on `Config`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecurityConfig")
            .field("ssl_proxy", &self.ssl_proxy)
            .field("session_secret_set", &self.session_secret_set)
            .finish_non_exhaustive()
    }
}

/// OpenID Connect configuration. All four required values must be supplied
/// together; leaving OIDC_ISSUER_URL unset disables SSO.
#[derive(Clone)]
pub struct OidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_url: String,
    pub provider_name: String,
    pub scopes: Vec<String>,
    pub allowed_domains: Vec<String>,
    pub auto_provision: bool,
    pub require_email_verified: bool,
    pub link_existing_accounts: bool,
    /// Claim that carries the identity's groups. Operator-configurable because
    /// providers disagree on its name (`groups`, `roles`, `memberOf`, ...).
    pub groups_claim: String,
    /// Groups that grant the global `admin` role on an SSO login. Empty leaves
    /// roles exactly as they are, which keeps SSO from being a role oracle by
    /// accident.
    pub admin_groups: Vec<String>,
    /// Groups that give a role, on one project or on all of them, synced on
    /// every SSO login (`OIDC_GROUP_ROLES`). Empty leaves assignments alone.
    pub group_roles: Vec<GroupRole>,
    /// Audiences an ID token may carry besides the client ID. Empty trusts
    /// none, as OpenID Connect Core 3.1.3.7 requires: a token naming an
    /// audience the client does not trust is rejected.
    pub additional_trusted_audiences: Vec<String>,
    /// Refuse password sign-in so SSO is the only way in. Startup rejects the
    /// switch when SSO is not configured: it would lock everyone out.
    pub disable_password_login: bool,
    /// Skip Rustrak's own two-factor step after an SSO login whose ID token
    /// says the provider asked for several factors (`amr` holds `mfa`,
    /// RFC 8176). Off by default: then an account with two-factor sign-in on
    /// is asked for its code after SSO too.
    pub trust_provider_mfa: bool,
}

/// One `OIDC_GROUP_ROLES` entry: members of `group` hold the role named
/// `role` on the project `project_slug`, or on every project when it is `None`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupRole {
    pub group: String,
    pub role: String,
    pub project_slug: Option<String>,
}

impl GroupRole {
    /// Parse `<group>=<role>[@<project slug>]` entries separated by `;`.
    ///
    /// `;` because group and role names may contain commas. The group ends at
    /// the last `=`, so a DN such as `cn=devs,ou=groups` is one group; the
    /// slug starts at the last `@`, and slugs never contain one.
    pub fn parse_list(value: &str) -> Result<Vec<Self>, ConfigError> {
        value
            .split(';')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let invalid = || ConfigError::InvalidGroupRole(entry.to_string());
                let (group, target) = entry.rsplit_once('=').ok_or_else(invalid)?;
                let (role, project_slug) = match target.rsplit_once('@') {
                    Some((role, slug)) => (role, Some(slug.trim())),
                    None => (target, None),
                };
                let (group, role) = (group.trim(), role.trim());
                if group.is_empty() || role.is_empty() || project_slug == Some("") {
                    return Err(invalid());
                }
                Ok(Self {
                    group: group.to_string(),
                    role: role.to_string(),
                    project_slug: project_slug.map(str::to_string),
                })
            })
            .collect()
    }
}

impl std::fmt::Debug for OidcConfig {
    /// Hand-written so the client secret cannot reach a log line through the
    /// derived `Debug` on `Config`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcConfig")
            .field("issuer_url", &self.issuer_url)
            .field("client_id", &self.client_id)
            .field("client_secret", &"[redacted]")
            .field("redirect_url", &self.redirect_url)
            .field("provider_name", &self.provider_name)
            .field("scopes", &self.scopes)
            .field("allowed_domains", &self.allowed_domains)
            .field("auto_provision", &self.auto_provision)
            .field("require_email_verified", &self.require_email_verified)
            .field("link_existing_accounts", &self.link_existing_accounts)
            .field("groups_claim", &self.groups_claim)
            .field("admin_groups", &self.admin_groups)
            .field("group_roles", &self.group_roles)
            .field(
                "additional_trusted_audiences",
                &self.additional_trusted_audiences,
            )
            .field("disable_password_login", &self.disable_password_login)
            .field("trust_provider_mfa", &self.trust_provider_mfa)
            .finish()
    }
}

/// N+1 query detection (`services::n_plus_one`). The thresholds are
/// Sentry's defaults for its N+1 Query issue type.
#[derive(Debug, Clone, PartialEq)]
pub struct NPlusOneConfig {
    /// `RUSTRAK_N_PLUS_ONE_DETECTION`: off, transactions are stored and nothing is
    /// looked for in them.
    pub enabled: bool,
    /// `RUSTRAK_N_PLUS_ONE_MIN_REPEATS`: how many times in a row one query must run
    /// (Sentry's `n_plus_one_db.count_threshold`).
    pub min_repeats: usize,
    /// `RUSTRAK_N_PLUS_ONE_MIN_CYCLE_REPEATS`: how many times a loop of several
    /// queries must run (Sentry's MN+1 `minimum_occurrences_of_pattern`).
    pub min_cycle_repeats: usize,
    /// `RUSTRAK_N_PLUS_ONE_MIN_DURATION_MS`: the time the repeated spans must take
    /// together (Sentry's `n_plus_one_db.duration_threshold`).
    pub min_duration_ms: f64,
    /// `RUSTRAK_N_PLUS_ONE_MAX_EVENTS_PER_HOUR`: occurrences stored per issue and
    /// hour. Past it the transaction is still stored, the occurrence is not,
    /// so a busy endpoint does not fill the events table.
    pub max_events_per_hour: u32,
}

impl Default for NPlusOneConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_repeats: 5,
            min_cycle_repeats: 3,
            min_duration_ms: 50.0,
            max_events_per_hour: 60,
        }
    }
}

impl NPlusOneConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let defaults = Self::default();
        const MIN_DURATION_MS: &str = "RUSTRAK_N_PLUS_ONE_MIN_DURATION_MS";
        let min_duration_ms = env_number(MIN_DURATION_MS, defaults.min_duration_ms)?;
        // `NaN` and `inf` parse: one would turn the threshold off, the other
        // put it out of reach.
        if !min_duration_ms.is_finite() {
            return Err(ConfigError::InvalidNumber {
                name: MIN_DURATION_MS.to_string(),
                value: min_duration_ms.to_string(),
            });
        }
        Ok(Self {
            enabled: env_bool("RUSTRAK_N_PLUS_ONE_DETECTION", defaults.enabled)?,
            // Below two nothing repeats.
            min_repeats: env_number("RUSTRAK_N_PLUS_ONE_MIN_REPEATS", defaults.min_repeats)?.max(2),
            min_cycle_repeats: env_number(
                "RUSTRAK_N_PLUS_ONE_MIN_CYCLE_REPEATS",
                defaults.min_cycle_repeats,
            )?
            .max(2),
            min_duration_ms: min_duration_ms.max(0.0),
            max_events_per_hour: env_number(
                "RUSTRAK_N_PLUS_ONE_MAX_EVENTS_PER_HOUR",
                defaults.max_events_per_hour,
            )?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitConfig {
    /// Installation-wide.
    pub max_events_per_minute: i64,
    /// Installation-wide.
    pub max_events_per_hour: i64,
    pub max_events_per_project_per_minute: i64,
    pub max_events_per_project_per_hour: i64,
}

/// What the server runs with when the environment sets nothing.
impl Default for Config {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".to_string(),
            port: 8080,
            database: DatabaseConfig::default(),
            rate_limit: RateLimitConfig::default(),
            security: SecurityConfig::default(),
            ingest_dir: PathBuf::from("/tmp/rustrak/ingest"),
            ingest_max_pending_events: 100_000,
            ingest_min_free_disk_bytes: 64 * 1024 * 1024,
            digest_batch_max_events: 256,
            digest_prep_workers: std::thread::available_parallelism()
                .map_or(1, |n| n.get() / 2)
                .clamp(1, 4),
            digest_memory_bytes: 16 * 1024 * 1024,
            public_url: None,
            sourcemap_storage_path: "/data/sourcemaps".to_string(),
            replay_storage_path: PathBuf::from("/data/replays"),
            plugins_dir: PathBuf::from("./plugin-data"),
            plugin_registry: Some(crate::plugins::registry::OFFICIAL_INDEX.to_string()),
            plugin_registry_keys: crate::plugins::registry::OFFICIAL_KEYS
                .iter()
                .map(|k| k.to_string())
                .collect(),
            sourcemap_cache_bytes: DEFAULT_SOURCEMAP_CACHE_BYTES,
            max_chunk_size_bytes: 10 * 1024 * 1024,
            session_flush_interval_secs: 30,
            session_cardinality_cap: 10_000,
            dashboard: DashboardConfig {
                dir: "./static".to_string(),
                enabled: true,
                url: None,
            },
            telemetry: TelemetryConfig {
                enabled: true,
                do_not_track: false,
            },
            metrics_enabled: false,
            alerts_allow_private_networks: false,
            uptime_allow_private_networks: true,
            scrub_ip_addresses: false,
            scrub_data: false,
            scrub_defaults: false,
            sensitive_fields: Vec::new(),
            safe_fields: Vec::new(),
            pii_config: None,
            smtp: SmtpSettings::default(),
            n_plus_one: NPlusOneConfig::default(),
            oidc: None,
            bootstrap_token: None,
            auth_trusted_networks: Vec::new(),
            create_superuser: None,
            config_file: None,
            gitlab_private_url: None,
            gitea_private_url: None,
            github_api_url: "https://api.github.com".to_string(),
        }
    }
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let defaults = Self::default();
        let config = Self {
            host: env::var("HOST").unwrap_or(defaults.host),
            port: match non_empty("PORT") {
                Some(port) => port.trim().parse().map_err(|_| ConfigError::InvalidPort)?,
                None => defaults.port,
            },
            database: DatabaseConfig::from_env()?,
            rate_limit: RateLimitConfig::from_env()?,
            security: SecurityConfig::from_env()?,
            ingest_dir: non_empty("INGEST_DIR")
                .map(PathBuf::from)
                .unwrap_or(defaults.ingest_dir),
            ingest_max_pending_events: env_number(
                "INGEST_MAX_PENDING_EVENTS",
                defaults.ingest_max_pending_events,
            )?,
            ingest_min_free_disk_bytes: env_number(
                "INGEST_MIN_FREE_DISK_MB",
                defaults.ingest_min_free_disk_bytes / (1024 * 1024),
            )?
            .saturating_mul(1024 * 1024),
            digest_batch_max_events: defaults.digest_batch_max_events,
            digest_prep_workers: defaults.digest_prep_workers,
            digest_memory_bytes: defaults.digest_memory_bytes,
            sourcemap_storage_path: env::var("SOURCEMAP_STORAGE_PATH")
                .unwrap_or(defaults.sourcemap_storage_path),
            replay_storage_path: non_empty("REPLAY_STORAGE_PATH")
                .map(PathBuf::from)
                .unwrap_or(defaults.replay_storage_path),
            plugins_dir: non_empty("RUSTRAK_PLUGINS_DIR")
                .map(PathBuf::from)
                .unwrap_or(defaults.plugins_dir),
            plugin_registry: match non_empty("RUSTRAK_PLUGIN_REGISTRY") {
                Some(off) if off.eq_ignore_ascii_case("off") => None,
                Some(url) => Some(url),
                None => defaults.plugin_registry,
            },
            plugin_registry_keys: defaults
                .plugin_registry_keys
                .into_iter()
                .chain(
                    non_empty("RUSTRAK_PLUGIN_REGISTRY_KEYS")
                        .into_iter()
                        .flat_map(|keys| {
                            keys.split(',')
                                .map(|k| k.trim().to_string())
                                .collect::<Vec<_>>()
                        })
                        .filter(|k| !k.is_empty()),
                )
                .collect(),
            sourcemap_cache_bytes: env_number(
                "SOURCEMAP_CACHE_MB",
                defaults.sourcemap_cache_bytes / (1024 * 1024),
            )?
            .saturating_mul(1024 * 1024),
            max_chunk_size_bytes: env_number(
                "MAX_CHUNK_SIZE_BYTES",
                defaults.max_chunk_size_bytes,
            )?,
            public_url: url_from_env("PUBLIC_URL"),
            session_flush_interval_secs: env_number(
                "SESSION_FLUSH_INTERVAL_SECS",
                defaults.session_flush_interval_secs,
            )?,
            session_cardinality_cap: env_number(
                "SESSION_CARDINALITY_CAP",
                defaults.session_cardinality_cap,
            )?,
            dashboard: DashboardConfig::from_env()?,
            telemetry: TelemetryConfig::from_env()?,
            metrics_enabled: env_bool("RUSTRAK_METRICS", false)?,
            alerts_allow_private_networks: env_bool(
                "RUSTRAK_ALERTS_ALLOW_PRIVATE_NETWORKS",
                false,
            )?,
            uptime_allow_private_networks: env_bool("RUSTRAK_UPTIME_ALLOW_PRIVATE_NETWORKS", true)?,
            scrub_ip_addresses: env_bool("RUSTRAK_SCRUB_IP_ADDRESSES", false)?,
            scrub_data: env_bool("RUSTRAK_SCRUB_DATA", false)?,
            scrub_defaults: env_bool("RUSTRAK_SCRUB_DEFAULTS", false)?,
            sensitive_fields: env_fields("RUSTRAK_SENSITIVE_FIELDS"),
            safe_fields: env_fields("RUSTRAK_SAFE_FIELDS"),
            pii_config: non_empty("RUSTRAK_PII_CONFIG")
                .map(|c| {
                    crate::pii::validate_pii_config(&c)
                        .map(|_| c)
                        .map_err(ConfigError::InvalidPiiConfig)
                })
                .transpose()?,
            smtp: SmtpSettings::from_env()?,
            n_plus_one: NPlusOneConfig::from_env()?,
            oidc: OidcConfig::from_env()?,
            bootstrap_token: env::var("RUSTRAK_BOOTSTRAP_TOKEN").ok().map(Secret),
            auth_trusted_networks: non_empty("RUSTRAK_AUTH_TRUSTED_NETWORKS")
                .unwrap_or_default()
                .split(',')
                .filter(|n| !n.trim().is_empty())
                .map(|n| n.parse().map_err(ConfigError::InvalidTrustedNetwork))
                .collect::<Result<_, _>>()?,
            create_superuser: env::var("CREATE_SUPERUSER").ok().map(Secret),
            config_file: non_empty("RUSTRAK_CONFIG").map(std::path::PathBuf::from),
            gitlab_private_url: non_empty("RUSTRAK_GITLAB_PRIVATE_URL"),
            gitea_private_url: non_empty("RUSTRAK_GITEA_PRIVATE_URL"),
            github_api_url: non_empty("GITHUB_API_URL").unwrap_or(defaults.github_api_url),
        };
        let public = config.public_url.as_deref().and_then(base_path);
        let dashboard = config.dashboard.url.as_deref().and_then(base_path);
        if let (Some(public), Some(dashboard)) = (public, dashboard)
            && conflict(&public, &dashboard)
        {
            return Err(ConfigError::ConflictingBasePaths { public, dashboard });
        }
        Ok(config)
    }

    /// The address this server is reached at: `PUBLIC_URL`, else the bind
    /// address. Never a request's `Host`, which the client controls.
    pub fn base_url(&self) -> String {
        self.public_url
            .clone()
            .unwrap_or_else(|| format!("http://{}:{}", self.host, self.port))
    }

    /// Where people open the dashboard, for the links in alert notifications:
    /// `DASHBOARD_URL`, else [`Config::base_url`] (the server serves the
    /// dashboard, so the address SDKs reach is also the one people open).
    pub fn dashboard_url(&self) -> String {
        self.dashboard
            .url
            .clone()
            .unwrap_or_else(|| self.base_url())
    }

    /// [`Config::dashboard_url`] without the bind-address fallback: a link
    /// sent to someone else, like an invitation, needs an address they can
    /// open.
    pub fn public_dashboard_url(&self) -> Option<&str> {
        self.dashboard.url.as_deref().or(self.public_url.as_deref())
    }

    /// The largest artifact bundle sentry-cli may assemble: it uploads at
    /// most 64 chunks per request.
    pub fn max_bundle_size_bytes(&self) -> usize {
        self.max_chunk_size_bytes.saturating_mul(64)
    }
}

/// `RUSTRAK_LOG_TIMEZONE`, the IANA zone log timestamps are shown in.
/// Display-only: event and issue timestamps stay UTC. Read apart from
/// [`Config::from_env`] because the logger starts before the configuration
/// loads. `Err` holds a name that is not an IANA zone.
pub fn log_timezone() -> Result<Option<Tz>, String> {
    match env::var("RUSTRAK_LOG_TIMEZONE") {
        Ok(name) => Tz::from_str(&name).map(Some).map_err(|_| name),
        Err(_) => Ok(None),
    }
}

impl TelemetryConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Ok(Self {
            enabled: env_bool("RUSTRAK_TELEMETRY", true)?,
            // The convention is "set means opt out": a spelling we do not know
            // still opts out rather than stopping the server.
            do_not_track: env_bool("DO_NOT_TRACK", false).unwrap_or(true),
        })
    }
}

/// A brake for a runaway loop that would fill the disk, not a cap on the
/// spikes an ordinary production app sends.
impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            max_events_per_minute: 60_000,
            max_events_per_hour: 1_000_000,
            max_events_per_project_per_minute: 20_000,
            max_events_per_project_per_hour: 300_000,
        }
    }
}

impl RateLimitConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let defaults = Self::default();
        Ok(Self {
            max_events_per_minute: env_number(
                "MAX_EVENTS_PER_MINUTE",
                defaults.max_events_per_minute,
            )?,
            max_events_per_hour: env_number("MAX_EVENTS_PER_HOUR", defaults.max_events_per_hour)?,
            max_events_per_project_per_minute: env_number(
                "MAX_EVENTS_PER_PROJECT_PER_MINUTE",
                defaults.max_events_per_project_per_minute,
            )?,
            max_events_per_project_per_hour: env_number(
                "MAX_EVENTS_PER_PROJECT_PER_HOUR",
                defaults.max_events_per_project_per_hour,
            )?,
        })
    }

    pub fn is_customized(&self) -> bool {
        *self != Self::default()
    }
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: "sqlite:///data/rustrak.db".to_string(),
            // SQLite writes one at a time and each connection keeps its own
            // page cache: four kept the dashboard's read rate in the lab with
            // ~35 MB less at peak than ten. PostgreSQL caches server-side.
            max_connections: if cfg!(feature = "sqlite") { 4 } else { 10 },
            min_connections: 1,
            acquire_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(600),
            max_lifetime: Duration::from_secs(1800),
        }
    }
}

impl DatabaseConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let defaults = Self::default();
        #[cfg(feature = "sqlite")]
        let url = env::var("DATABASE_URL").unwrap_or(defaults.url);
        #[cfg(not(feature = "sqlite"))]
        let url = env::var("DATABASE_URL").map_err(|_| ConfigError::MissingDatabaseUrl)?;
        let secs = |name: &str, default: Duration| {
            env_number(name, default.as_secs()).map(Duration::from_secs)
        };

        let min_connections = env_number("DATABASE_MIN_CONNECTIONS", defaults.min_connections)?;
        Ok(Self {
            url,
            // sqlx would clamp a larger minimum to the default maximum silently.
            max_connections: env_number(
                "DATABASE_MAX_CONNECTIONS",
                defaults.max_connections.max(min_connections),
            )?,
            min_connections,
            acquire_timeout: secs("DATABASE_ACQUIRE_TIMEOUT_SECS", defaults.acquire_timeout)?,
            idle_timeout: secs("DATABASE_IDLE_TIMEOUT_SECS", defaults.idle_timeout)?,
            max_lifetime: secs("DATABASE_MAX_LIFETIME_SECS", defaults.max_lifetime)?,
        })
    }
}

impl DashboardConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Ok(Self {
            dir: non_empty("RUSTRAK_DASHBOARD_DIR")
                .unwrap_or_else(|| Config::default().dashboard.dir),
            // A typo is refused rather than defaulted: one that silently left
            // the dashboard on would expose a UI the operator meant to keep
            // off the box.
            enabled: env_bool("RUSTRAK_DASHBOARD", true)?,
            url: url_from_env("DASHBOARD_URL"),
        })
    }
}

/// Default budget for parsed source maps kept across events (`SOURCEMAP_CACHE_MB`).
pub const DEFAULT_SOURCEMAP_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// The sender used when none is configured or the configured one does not
/// parse.
pub const DEFAULT_FROM: &str = "alerts@rustrak.local";

/// How the connection to the SMTP server is encrypted (`SMTP_TLS`), like
/// Sentry's `mail.use-tls` and `mail.use-ssl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTls {
    /// Upgrade with STARTTLS, and refuse a server that cannot.
    StartTls,
    /// TLS from the first byte (SMTPS).
    Tls,
    /// No encryption: a relay on a trusted network, or a local test server.
    None,
}

impl SmtpTls {
    /// `starttls`, `tls` or `none`, in any case.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "starttls" => Some(Self::StartTls),
            "tls" => Some(Self::Tls),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// The global SMTP configuration, read from `SMTP_HOST`, `SMTP_PORT`,
/// `SMTP_TLS`, `SMTP_USERNAME`, `SMTP_PASSWORD` and `SMTP_FROM`.
#[derive(Clone)]
pub struct SmtpSettings {
    pub host: Option<String>,
    pub port: u16,
    /// `None` picks by port: TLS on 465, STARTTLS elsewhere.
    pub tls: Option<SmtpTls>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub from_address: String,
}

impl std::fmt::Debug for SmtpSettings {
    /// Hand-written so the password cannot reach a log line through the
    /// derived `Debug` on `Config`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("username", &self.username)
            .field("password_set", &self.password.is_some())
            .field("from_address", &self.from_address)
            .finish()
    }
}

impl Default for SmtpSettings {
    fn default() -> Self {
        Self {
            host: None,
            port: 587,
            tls: None,
            username: None,
            password: None,
            from_address: DEFAULT_FROM.to_string(),
        }
    }
}

impl SmtpSettings {
    pub fn from_env() -> Result<Self, ConfigError> {
        let defaults = Self::default();
        Ok(Self {
            host: non_empty("SMTP_HOST"),
            port: env_number("SMTP_PORT", defaults.port)?,
            tls: env::var("SMTP_TLS").ok().and_then(|value| {
                let tls = SmtpTls::parse(&value);
                if tls.is_none() {
                    log::warn!("Ignoring SMTP_TLS={value}: expected starttls, tls or none");
                }
                tls
            }),
            username: env::var("SMTP_USERNAME").ok(),
            password: env::var("SMTP_PASSWORD").ok(),
            from_address: env::var("SMTP_FROM").unwrap_or(defaults.from_address),
        })
    }
}

/// A variable's value, unless it is unset or blank.
fn non_empty(name: &str) -> Option<String> {
    env::var(name).ok().filter(|s| !s.trim().is_empty())
}

/// A number from the environment; unset or blank reads as `default`. A value
/// that does not parse stops startup, like [`env_bool`]: falling back would
/// run a server the operator did not configure.
fn env_number<T: FromStr>(name: &str, default: T) -> Result<T, ConfigError> {
    match non_empty(name) {
        None => Ok(default),
        Some(value) => value
            .trim()
            .parse()
            .map_err(|_| ConfigError::InvalidNumber {
                name: name.to_string(),
                value: value.trim().to_string(),
            }),
    }
}

/// An address from the environment: unset or blank is `None`, surrounding
/// whitespace and trailing slashes go, and the scheme is lowercased (RFC 3986:
/// it is case-insensitive).
fn url_from_env(var: &str) -> Option<String> {
    non_empty(var).map(|s| {
        let trimmed = s.trim().trim_end_matches('/');
        if let Some(pos) = trimmed.find("://") {
            format!("{}{}", trimmed[..pos].to_lowercase(), &trimmed[pos..])
        } else {
            trimmed.to_string()
        }
    })
}

#[derive(Debug)]
pub enum ConfigError {
    InvalidPort,
    MissingDatabaseUrl,
    MissingSessionSecret,
    SessionSecretTooShort { len: usize },
    IncompleteOidcConfig(String),
    InvalidBoolean { name: String, value: String },
    InvalidNumber { name: String, value: String },
    PasswordLoginDisabledWithoutSso,
    InvalidGroupRole(String),
    InvalidTrustedNetwork(String),
    InvalidPiiConfig(String),
    ConflictingBasePaths { public: String, dashboard: String },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::InvalidPort => write!(f, "PORT must be a valid number"),
            ConfigError::InvalidGroupRole(entry) => write!(
                f,
                "OIDC_GROUP_ROLES entry {entry:?} must be <group>=<role>[@<project slug>]"
            ),
            ConfigError::MissingDatabaseUrl => {
                write!(f, "DATABASE_URL environment variable is required")
            }
            ConfigError::MissingSessionSecret => {
                write!(
                    f,
                    "SESSION_SECRET_KEY is required when SSL_PROXY is enabled"
                )
            }
            ConfigError::SessionSecretTooShort { len } => {
                write!(
                    f,
                    "SESSION_SECRET_KEY is {len} bytes, but at least {min} are required. \
                     Generate one with: openssl rand -hex 32",
                    min = SecurityConfig::MIN_SECRET_LEN
                )
            }
            ConfigError::IncompleteOidcConfig(name) => {
                write!(f, "{name} is required when OIDC_ISSUER_URL is configured")
            }
            ConfigError::InvalidBoolean { name, value } => write!(
                f,
                "{name} must be on or off (also accepted: true/false, 1/0, yes/no), got \"{value}\""
            ),
            ConfigError::InvalidNumber { name, value } => {
                write!(f, "{name} must be a number, got \"{value}\"")
            }
            ConfigError::InvalidPiiConfig(reason) => {
                write!(f, "RUSTRAK_PII_CONFIG: {reason}")
            }
            ConfigError::InvalidTrustedNetwork(reason) => {
                write!(f, "RUSTRAK_AUTH_TRUSTED_NETWORKS: {reason}")
            }
            ConfigError::PasswordLoginDisabledWithoutSso => write!(
                f,
                "OIDC_DISABLE_PASSWORD_LOGIN is on, but SSO is not configured (OIDC_ISSUER_URL is unset). \
                 That would leave no way to sign in"
            ),
            ConfigError::ConflictingBasePaths { public, dashboard } => write!(
                f,
                "PUBLIC_URL is under {public} and DASHBOARD_URL under {dashboard}: one is the other \
                 plus a path Rustrak uses itself. Leave that path out of both, since SDKs and the \
                 dashboard add it themselves"
            ),
        }
    }
}

/// Parse a boolean environment variable.
///
/// Unset or empty yields `default`, the same "empty means unset" rule
/// `OIDC_ISSUER_URL` follows. An unrecognized value stops startup instead of
/// falling back, so a typo in a security switch never picks a value the
/// operator did not write.
impl Config {
    /// What every project scrubs, whatever its own settings.
    pub fn data_scrubbing(&self) -> crate::pii::DataScrubbing {
        crate::pii::DataScrubbing {
            scrub_data: self.scrub_data,
            scrub_defaults: self.scrub_defaults,
            scrub_ip_addresses: self.scrub_ip_addresses,
            sensitive_fields: self.sensitive_fields.clone(),
            safe_fields: self.safe_fields.clone(),
            instance_pii_config: self.pii_config.clone(),
            pii_config: None,
        }
    }
}

/// A comma separated list of field names, without blanks.
fn env_fields(key: &str) -> Vec<String> {
    non_empty(key)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_string)
        .collect()
}

fn env_bool(name: &str, default: bool) -> Result<bool, ConfigError> {
    let Ok(value) = env::var(name) else {
        return Ok(default);
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "" => Ok(default),
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::InvalidBoolean {
            name: name.to_string(),
            value: value.trim().to_string(),
        }),
    }
}

impl OidcConfig {
    /// Whether anyone with an account at the provider can create one here.
    pub fn admits_any_provider_account(&self) -> bool {
        self.auto_provision && self.allowed_domains.is_empty()
    }

    /// Load OIDC settings from the environment, or `None` when SSO is not
    /// configured. The four connection settings are all-or-nothing: setting
    /// `OIDC_ISSUER_URL` without the rest is a startup error, not a silently
    /// disabled provider.
    pub fn from_env() -> Result<Option<Self>, ConfigError> {
        // Read before the early return: the switch is meaningless without SSO,
        // and silently ignoring it would let an operator believe password
        // login is off while it still works.
        let disable_password_login = env_bool("OIDC_DISABLE_PASSWORD_LOGIN", false)?;
        let Some(issuer_url) = non_empty("OIDC_ISSUER_URL") else {
            if disable_password_login {
                return Err(ConfigError::PasswordLoginDisabledWithoutSso);
            }
            return Ok(None);
        };

        let required = |name: &str| {
            non_empty(name).ok_or_else(|| ConfigError::IncompleteOidcConfig(name.to_string()))
        };
        let list = |name: &str| -> Vec<String> {
            env::var(name)
                .unwrap_or_default()
                .split(',')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect()
        };

        Ok(Some(Self {
            issuer_url: issuer_url.trim().to_string(),
            client_id: required("OIDC_CLIENT_ID")?,
            client_secret: required("OIDC_CLIENT_SECRET")?,
            redirect_url: required("OIDC_REDIRECT_URL")?,
            provider_name: non_empty("OIDC_PROVIDER_NAME").unwrap_or_else(|| "SSO".to_string()),
            scopes: env::var("OIDC_SCOPES")
                .unwrap_or_else(|_| "openid email profile".to_string())
                .split_whitespace()
                .map(str::to_string)
                .collect(),
            allowed_domains: list("OIDC_ALLOWED_DOMAINS")
                .into_iter()
                .map(|domain| domain.to_ascii_lowercase())
                .collect(),
            auto_provision: env_bool("OIDC_AUTO_PROVISION", false)?,
            require_email_verified: env_bool("OIDC_REQUIRE_EMAIL_VERIFIED", true)?,
            link_existing_accounts: env_bool("OIDC_LINK_EXISTING_ACCOUNTS", false)?,
            groups_claim: non_empty("OIDC_GROUPS_CLAIM")
                .map(|value| value.trim().to_string())
                .unwrap_or_else(|| "groups".to_string()),
            admin_groups: list("OIDC_ADMIN_GROUPS"),
            group_roles: GroupRole::parse_list(&env::var("OIDC_GROUP_ROLES").unwrap_or_default())?,
            additional_trusted_audiences: list("OIDC_ADDITIONAL_TRUSTED_AUDIENCES"),
            disable_password_login,
            trust_provider_mfa: env_bool("OIDC_TRUST_PROVIDER_MFA", false)?,
        }))
    }
}

impl std::error::Error for ConfigError {}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            ssl_proxy: false,
            session_secret_set: false,
            session_key: Key::generate(),
        }
    }
}

impl SecurityConfig {
    /// Required length of `SESSION_SECRET_KEY`, in bytes: the cookie master key
    /// is a 256-bit signing key followed by a 256-bit encryption key.
    pub const MIN_SECRET_LEN: usize = 64;

    /// Builds the key here so an unusable secret stops the process before it
    /// opens the database, runs migrations and starts the workers.
    pub fn from_env() -> Result<Self, ConfigError> {
        let secret = env::var("SESSION_SECRET_KEY").ok();
        let ssl_proxy = env_bool("SSL_PROXY", false)?;
        if ssl_proxy && secret.is_none() {
            return Err(ConfigError::MissingSessionSecret);
        }
        let session_key = match &secret {
            Some(secret) if secret.len() < Self::MIN_SECRET_LEN => {
                return Err(ConfigError::SessionSecretTooShort { len: secret.len() });
            }
            Some(secret) => Key::from(secret.as_bytes()),
            None => Key::generate(),
        };
        Ok(Self {
            ssl_proxy,
            session_secret_set: secret.is_some(),
            session_key,
        })
    }
}

#[cfg(test)]
mod tests {
    /// Like `SecurityConfig`'s key, the secrets `Config` carries must not
    /// reach a log line through its derived `Debug`.
    #[test]
    fn debug_does_not_show_the_bootstrap_token_or_the_superuser_password() {
        let config = Config {
            bootstrap_token: Some("0123456789abcdef0123456789abcdef01234567".into()),
            create_superuser: Some("admin@example.com:hunter2-secret".into()),
            ..Config::default()
        };
        let mut config = config;
        config.smtp.password = Some("smtp-secret-pass".into());
        let shown = format!("{config:?}");
        assert!(!shown.contains("0123456789abcdef"), "{shown}");
        assert!(!shown.contains("hunter2-secret"), "{shown}");
        assert!(!shown.contains("smtp-secret-pass"), "{shown}");
    }

    use super::*;

    #[test]
    fn events_wait_for_the_digest_under_tmp_by_default() {
        assert_eq!(
            Config::default().ingest_dir,
            PathBuf::from("/tmp/rustrak/ingest")
        );
    }

    #[test]
    fn smtp_tls_parses_the_three_modes_and_nothing_else() {
        assert_eq!(SmtpTls::parse("starttls"), Some(SmtpTls::StartTls));
        assert_eq!(SmtpTls::parse(" TLS "), Some(SmtpTls::Tls));
        assert_eq!(SmtpTls::parse("none"), Some(SmtpTls::None));
        assert_eq!(SmtpTls::parse("ssl"), None);
    }

    #[test]
    fn base_url_is_the_public_url_when_set() {
        let config = Config {
            public_url: Some("https://api.example.com".to_string()),
            ..Config::default()
        };
        assert_eq!(config.base_url(), "https://api.example.com");
    }

    #[test]
    fn base_url_falls_back_to_the_bind_address() {
        let config = Config {
            host: "127.0.0.1".to_string(),
            port: 9090,
            ..Config::default()
        };
        assert_eq!(config.base_url(), "http://127.0.0.1:9090");
    }
}
