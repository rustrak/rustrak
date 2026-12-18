//! The issues the server raises itself, from what it found in a transaction
//! or a replay rather than from an error an SDK sent. Each is an event with
//! an `occurrence`, written to the spool like any other: the error digest
//! groups it by its fingerprint and fires the alert rules. Ingest takes
//! `occurrence` out of an SDK's event, so only the server writes one.

use serde_json::Value;

/// One kind of issue, as Sentry's `GroupType`s define them.
#[derive(Debug, PartialEq)]
pub struct Kind {
    /// The `issues.issue_type` value.
    pub issue_type: &'static str,
    /// The `issues.issue_category` value.
    pub category: &'static str,
    pub title: &'static str,
    /// The `events.event_type` value, never `error`: the error counts and
    /// charts leave these out.
    pub event_type: &'static str,
    /// What a new issue starts at, whatever its level.
    pub priority: &'static str,
    /// Whether an event of it takes from the project's quota.
    pub counted: bool,
}

/// Its transaction did not count either, and the hourly cap of
/// [`crate::digest::performance`] bounds it.
pub static N_PLUS_ONE: Kind = Kind {
    issue_type: "n_plus_one_db",
    category: "performance",
    title: "N+1 Query",
    event_type: "transaction",
    priority: "low",
    counted: false,
};

/// Counted, unlike in Sentry: a replay is not, so anyone with the DSN could
/// otherwise store events without limit.
pub static RAGE_CLICK: Kind = Kind {
    issue_type: "replay_click_rage",
    category: "frontend",
    title: "Rage Click",
    event_type: "generic",
    priority: "medium",
    counted: true,
};

/// Counted for the same reason.
pub static HYDRATION_ERROR: Kind = Kind {
    issue_type: "replay_hydration_error",
    category: "frontend",
    title: "Hydration Error",
    event_type: "generic",
    priority: "medium",
    counted: true,
};

impl Kind {
    /// The grouping key of the issue `fingerprint` leads to.
    pub fn grouping_key(&self, fingerprint: &str) -> String {
        format!("{}:{fingerprint}", self.issue_type)
    }
}

/// What the digest reads of an occurrence event.
pub struct Occurrence {
    pub kind: &'static Kind,
    pub grouping_key: String,
    pub subtitle: String,
}

impl Occurrence {
    /// The occurrence `event` carries, if it is one.
    pub fn from_event(event: &Value) -> Option<Self> {
        let occurrence = event.get("occurrence")?;
        let issue_type = occurrence.get("type")?.as_str()?;
        let kind = [&N_PLUS_ONE, &RAGE_CLICK, &HYDRATION_ERROR]
            .into_iter()
            .find(|kind| kind.issue_type == issue_type)?;
        let fingerprint = occurrence.get("fingerprint")?.get(0)?.as_str()?;
        Some(Self {
            kind,
            grouping_key: kind.grouping_key(fingerprint),
            subtitle: occurrence.get("subtitle")?.as_str()?.to_string(),
        })
    }
}
