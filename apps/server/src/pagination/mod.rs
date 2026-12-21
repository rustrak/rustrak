pub mod cursor;

pub use cursor::EventCursor;

use serde::{Deserialize, Serialize};

/// The page size of a list that names no other.
pub const PAGE_SIZE: i64 = 20;

/// The largest page any list serves.
pub const MAX_PER_PAGE: i64 = 100;

/// The most rows a list over `spans` or `transactions` counts. Sentry's
/// `MAX_HITS_LIMIT` (`sentry/api/paginator.py`): past it the total reads
/// "1000+", because an exact count reads every matching row.
pub const MAX_HITS: i64 = 1000;

/// A requested page size, refused outside 1..=[`MAX_PER_PAGE`] with Sentry's
/// own message (`clamp_pagination_per_page`, `utils/pagination_factory.py`):
/// a page silently smaller than asked for reads as the end of the list.
pub fn per_page(requested: i64) -> crate::error::AppResult<i64> {
    if (1..=MAX_PER_PAGE).contains(&requested) {
        Ok(requested)
    } else {
        Err(crate::error::AppError::Validation(format!(
            "Invalid per_page value. Must be between 1 and {MAX_PER_PAGE}."
        )))
    }
}

/// A requested 1-indexed page, refused below 1.
pub fn page(requested: i64) -> crate::error::AppResult<i64> {
    if requested >= 1 {
        Ok(requested)
    } else {
        Err(crate::error::AppError::Validation(format!(
            "page must be >= 1, got {requested}"
        )))
    }
}

/// The rows before a 1-indexed `page`. `page` comes from the query string, so
/// a page below 1 is the first and one past any offset saturates: an empty
/// page rather than an overflow or a negative `OFFSET`.
pub fn offset(page: i64, per_page: i64) -> i64 {
    page.max(1)
        .saturating_sub(1)
        .saturating_mul(per_page.max(0))
}

/// Paginated response wrapper (cursor-based)
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(bound = "T: utoipa::ToSchema"))]
pub struct PaginatedResponse<T> {
    pub items: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

impl<T> PaginatedResponse<T> {
    pub fn new(items: Vec<T>, next_cursor: Option<String>, has_more: bool) -> Self {
        Self {
            items,
            next_cursor,
            has_more,
        }
    }
}

/// Offset-based paginated response wrapper
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(bound = "T: utoipa::ToSchema"))]
pub struct OffsetPaginatedResponse<T> {
    pub items: Vec<T>,
    pub total_count: i64,
    pub page: i64,
    pub per_page: i64,
    pub total_pages: i64,
}

impl<T> OffsetPaginatedResponse<T> {
    pub fn new(items: Vec<T>, total_count: i64, page: i64, per_page: i64) -> Self {
        let per_page = per_page.max(1);
        let total_pages = total_count.saturating_add(per_page - 1) / per_page;
        Self {
            items,
            total_count,
            page,
            per_page,
            total_pages,
        }
    }
}

/// A page of a list over a table too large to count: [`OffsetPaginatedResponse`]
/// whose total stops at [`MAX_HITS`].
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(bound = "T: utoipa::ToSchema"))]
pub struct CappedPaginatedResponse<T> {
    pub items: Vec<T>,
    /// How many rows match, counted no further than 1000.
    pub total_count: i64,
    /// More rows match than `total_count` says, on pages past `total_pages`.
    /// To read them all, ask for pages until one comes back short.
    pub total_capped: bool,
    pub page: i64,
    pub per_page: i64,
    pub total_pages: i64,
}

impl<T> CappedPaginatedResponse<T> {
    /// The page of a list that counted `hits` rows and stopped one past
    /// [`MAX_HITS`].
    pub fn new(items: Vec<T>, hits: i64, page: i64, per_page: i64) -> Self {
        let page_of = OffsetPaginatedResponse::new(items, hits.min(MAX_HITS), page, per_page);
        Self {
            items: page_of.items,
            total_count: page_of.total_count,
            total_capped: hits > MAX_HITS,
            page: page_of.page,
            per_page: page_of.per_page,
            total_pages: page_of.total_pages,
        }
    }
}

/// Sort mode for issues listing
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum IssueSort {
    /// Sort by digest_order (stable, unique per project)
    #[default]
    DigestOrder,
    /// Sort by last_seen (activity-based, may reorder)
    LastSeen,
    /// Sort by digested_event_count (most/least frequent issues)
    EventCount,
    /// Sort by first_seen (newest or oldest issues)
    FirstSeen,
    /// Sort by priority: high, then medium, then low
    Priority,
}

impl IssueSort {
    pub fn as_str(&self) -> &'static str {
        match self {
            IssueSort::DigestOrder => "digest_order",
            IssueSort::LastSeen => "last_seen",
            IssueSort::EventCount => "event_count",
            IssueSort::FirstSeen => "first_seen",
            IssueSort::Priority => "priority",
        }
    }
}

impl std::fmt::Display for IssueSort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Sort mode for the projects list
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProjectSort {
    /// When the project was created
    #[default]
    Created,
    /// When its most recent issue was last seen; projects with none come last
    LastSeen,
    /// Its name, case-insensitively
    Name,
}

/// What a replay list sorts by: the figures it shows
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReplaySort {
    /// When it started
    #[default]
    StartedAt,
    /// How long it ran
    Duration,
    /// Its browser's name
    Browser,
    /// Its operating system's name
    Os,
    /// Clicks nothing answered
    CountDeadClicks,
    /// Clicks nothing answered, clicked 5 times or more
    CountRageClicks,
    /// Errors sent while it recorded
    CountErrors,
    /// Its errors and the pages it went through, as Sentry weighs them
    Activity,
}

/// Sort order direction
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum SortOrder {
    Asc,
    #[default]
    Desc,
}

impl SortOrder {
    pub fn as_str(&self) -> &'static str {
        match self {
            SortOrder::Asc => "asc",
            SortOrder::Desc => "desc",
        }
    }
}

impl std::fmt::Display for SortOrder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Serde default of a `page` query field.
pub fn default_page() -> i64 {
    1
}

/// Serde default of a `per_page` query field.
pub fn default_per_page() -> i64 {
    PAGE_SIZE
}

/// Filter for issues listing
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum IssueFilter {
    /// Only open issues (not resolved and not muted)
    #[default]
    Open,
    /// Only resolved issues
    Resolved,
    /// Only muted issues
    Muted,
    /// All issues
    All,
}

/// Which kind of issue a list shows. Feedback is kept out of the default
/// list, as Sentry's `FeedbackGroup` is (`in_default_search=False`).
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum IssueCategory {
    /// Issues grouped from error events
    #[default]
    Error,
    /// User feedback, one issue per submission
    Feedback,
    /// Performance issues found in transactions: N+1 queries
    Performance,
    /// Issues found in session replays: rage clicks and hydration errors
    Frontend,
}

impl IssueCategory {
    /// The `issues.issue_category` value; also trusted SQL.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Feedback => "feedback",
            Self::Performance => "performance",
            Self::Frontend => "frontend",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::offset;

    #[test]
    fn offset_skips_the_pages_before() {
        assert_eq!(offset(1, 25), 0);
        assert_eq!(offset(3, 25), 50);
    }

    #[test]
    fn offset_never_goes_negative_or_overflows() {
        assert_eq!(offset(0, 25), 0);
        assert_eq!(offset(-5, 25), 0);
        assert_eq!(offset(i64::MAX, 100), i64::MAX);
    }
}
