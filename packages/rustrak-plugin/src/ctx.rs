use crate::__private::bindings::Request;
use crate::__private::bindings::rustrak::plugin::{jobs, settings};
use crate::db::Db;
use crate::http::Error;

/// Everything a handler can reach: the request, the plugin's database and
/// its settings. A scheduled task gets one too, with an empty request.
pub struct Ctx {
    pub(crate) request: Request,
    pub(crate) scheduled_at: Option<i64>,
    /// In an `#[on_event]` handler, the event's id.
    pub(crate) event_id: Option<String>,
}

impl Ctx {
    /// The plugin's own SQLite database.
    pub fn db(&self) -> Db {
        Db
    }

    /// A request to one of the hosts the plugin allows
    /// (`network.allowedHosts` in rustrak.config.ts):
    /// `ctx.fetch("GET", "https://api.github.com/zen").send()?`.
    pub fn fetch(&self, method: &str, url: &str) -> crate::Fetch {
        crate::Fetch::new(method, url)
    }

    /// Rustrak's issues, in the projects the plugin is active in, with the
    /// permissions `rustrak.config.ts` declares under `core`:
    /// `ctx.issues().resolve(&id)?`.
    pub fn issues(&self) -> crate::issues::Issues {
        crate::issues::Issues
    }

    /// The projects the plugin is active in.
    pub fn projects(&self) -> crate::projects::Projects {
        crate::projects::Projects
    }

    /// The Slack integration setting `key`: `{ type: 'integration', kind:
    /// 'slack' }` under `settings` in rustrak.config.ts.
    pub fn slack(&self, key: &str) -> crate::integrations::Slack {
        crate::integrations::Slack(key.into())
    }

    /// The email integration setting `key` (`kind: 'email'`).
    pub fn email(&self, key: &str) -> crate::integrations::Email {
        crate::integrations::Email(key.into())
    }

    /// The webhook integration setting `key` (`kind: 'webhook'`).
    pub fn webhook(&self, key: &str) -> crate::integrations::Webhook {
        crate::integrations::Webhook(key.into())
    }

    /// The custom webhook integration setting `key` (`kind: 'custom_webhook'`).
    pub fn custom_webhook(&self, key: &str) -> crate::integrations::CustomWebhook {
        crate::integrations::CustomWebhook(key.into())
    }

    /// The integrations the owner shares with it, with `integrations: {
    /// direct: [...] }` in rustrak.config.ts.
    pub fn direct(&self) -> crate::integrations::Direct {
        crate::integrations::Direct
    }

    /// GitLab repositories in active projects, with the gitlab capability.
    pub fn gitlab(&self) -> crate::integrations::GitLab {
        crate::integrations::GitLab
    }

    /// The GitHub App connected to Rustrak, with `github: true` in
    /// rustrak.config.ts.
    pub fn github(&self) -> crate::integrations::GitHub {
        crate::integrations::GitHub
    }

    /// In a scheduled task, the slot it runs for (unix seconds, UTC): the
    /// same for every attempt at that slot, so a task can stay idempotent.
    pub fn scheduled_at(&self) -> Option<i64> {
        self.scheduled_at
    }

    /// In an `#[on_event]` handler, the event's id: the same for every
    /// delivery of one event, so a handler that must not act twice keys on
    /// it.
    pub fn event_id(&self) -> Option<&str> {
        self.event_id.as_deref()
    }

    /// Queues the job `name`, a `#[job]` function, with `payload`, to run
    /// after this call, in its project. Rustrak stores it first, so it
    /// survives a restart.
    pub fn enqueue<T: serde::Serialize>(&self, name: &str, payload: &T) -> Result<(), Error> {
        self.enqueue_after(std::time::Duration::ZERO, name, payload)
    }

    /// [`Ctx::enqueue`], to run `delay` from now (whole seconds, 30 days at
    /// most) or soon after.
    pub fn enqueue_after<T: serde::Serialize>(
        &self,
        delay: std::time::Duration,
        name: &str,
        payload: &T,
    ) -> Result<(), Error> {
        let payload = serde_json::to_string(payload)
            .map_err(|e| Error::Internal(format!("job {name}: {e}")))?;
        let delay = u32::try_from(delay.as_secs()).unwrap_or(u32::MAX);
        jobs::enqueue(name, &payload, delay).map_err(Error::Internal)
    }

    /// The project the request is for, on project routes: the id
    /// [`crate::events::Project`] and `ctx.projects()` carry.
    pub fn project_id(&self) -> Option<i64> {
        // Rustrak's project ids are i32: one always fits.
        self.request.project_id.map(|id| id as i64)
    }

    /// The project the request is for; not found outside one.
    pub fn project(&self) -> Result<i64, Error> {
        self.project_id().ok_or(Error::NotFound)
    }

    /// The client's address as Rustrak saw it.
    pub fn client_ip(&self) -> Option<&str> {
        self.request.client_ip.as_deref()
    }

    /// A request header, case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The plugin's settings, typed: `Settings::get(ctx)` from
    /// `rustrak_plugin::config!()` calls this. On a project route, the
    /// project's values, then the instance's, then the defaults.
    pub fn settings<T: serde::de::DeserializeOwned>(&self) -> Result<T, Error> {
        let json = match self.project_id() {
            Some(id) => settings::project(id as u64),
            None => settings::instance(),
        };
        serde_json::from_str(&json)
            .map_err(|e| Error::Unavailable(format!("the plugin is not configured: {e}")))
    }
}
