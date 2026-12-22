use slug::slugify;

use crate::db::DbPool;
use crate::db::dialect::like_pattern;
use crate::error::{AppError, AppResult, FieldErrorCode};
use crate::models::{
    CreateProject, MAX_RESOLVE_AGE_HOURS, Product, Project, QuotaWindows, SELECTABLE_PLATFORMS,
    UpdateProject, VALID_PLATFORMS,
};
use crate::pagination::{ProjectSort, SortOrder};

/// Whether a project had an issue seen inside a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProjectActivity {
    /// An issue was seen inside the window
    Active,
    /// No issue was seen inside the window, never-seen projects included
    Inactive,
}

/// What narrows the projects list, beyond the caller's own access.
#[derive(Debug, Default)]
pub struct ProjectFilters<'a> {
    /// Matches the name or slug, case-insensitively
    pub query: Option<&'a str>,
    /// Kept or dropped by whether an issue was seen since the instant
    pub activity: Option<(ProjectActivity, chrono::DateTime<chrono::Utc>)>,
    /// Keeps the projects on one of these platforms; empty keeps them all
    pub platforms: Vec<&'a str>,
}

/// Whether [`ProjectService::update_inner`] runs the slug availability
/// pre-check before the UPDATE.
///
/// `Skip` is only ever constructed by the test seam
/// [`ProjectService::update_with_raced_slug`], so a release build has no way
/// to reach it.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "test-seams"), allow(dead_code))]
enum SlugPrecheck {
    Run,
    Skip,
}

pub struct ProjectService;

/// A project's new name and slug, for [`ProjectService::rename_many`].
pub struct ProjectRename {
    pub id: i32,
    pub name: String,
    pub slug: String,
}

impl ProjectService {
    pub async fn list(pool: &DbPool) -> AppResult<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>(
            r#"
            SELECT id, name, slug, sentry_key, stored_event_count,
                   digested_event_count, created_at, updated_at, platform,
                   quota_exceeded_until, quota_exceeded_reason, next_quota_check,
                   quota_minute_window, quota_minute_count, quota_hour_window, quota_hour_count,
                   rate_limited_event_count, rate_limit_per_minute, rate_limit_per_hour,
                   disabled_products, product_order, resolve_age, forward_dsn, forward_enabled, scrub_ip_addresses,
                   replay_rage_click_issues, replay_hydration_error_issues,
                   scrub_data, scrub_defaults, sensitive_fields, safe_fields, relay_pii_config
            FROM projects
            WHERE deleted_at IS NULL
            ORDER BY created_at DESC
            "#,
        )
        .fetch_all(pool)
        .await?;

        Ok(projects)
    }

    /// Every project's slug by id, for a list across projects to name each
    /// row's project.
    pub async fn slugs(pool: &DbPool) -> AppResult<std::collections::HashMap<i32, String>> {
        let rows: Vec<(i32, String)> =
            sqlx::query_as("SELECT id, slug FROM projects WHERE deleted_at IS NULL")
                .fetch_all(pool)
                .await?;
        Ok(rows.into_iter().collect())
    }

    /// Lists projects with offset-based pagination.
    ///
    /// `ids` restricts the list to those projects (a member's); `None` is
    /// every project. `query` matches the name or slug, case-insensitively.
    pub async fn list_offset(
        pool: &DbPool,
        ids: Option<&[i32]>,
        sort: ProjectSort,
        order: SortOrder,
        filters: &ProjectFilters<'_>,
        page: i64,
        per_page: i64,
    ) -> AppResult<(Vec<Project>, i64)> {
        if ids.is_some_and(|ids| ids.is_empty()) {
            return Ok((Vec::new(), 0));
        }
        let offset = crate::pagination::offset(page, per_page);
        let ids = ids.unwrap_or_default();
        let pattern = like_pattern(filters.query);

        // Binds: the ids ($1..$n), the pattern, the activity instant, the
        // platforms, then LIMIT and OFFSET.
        let mut filter = String::from("deleted_at IS NULL");
        if !ids.is_empty() {
            let list: Vec<String> = (1..=ids.len()).map(|i| format!("${i}")).collect();
            filter += &format!(" AND id IN ({})", list.join(", "));
        }
        let mut n = ids.len();
        if pattern.is_some() {
            n += 1;
            filter += &format!(
                " AND (LOWER(name) LIKE ${n} ESCAPE '\\' OR LOWER(slug) LIKE ${n} ESCAPE '\\')"
            );
        }
        if let Some((activity, _)) = filters.activity {
            n += 1;
            let not = match activity {
                ProjectActivity::Active => "",
                ProjectActivity::Inactive => "NOT ",
            };
            filter += &format!(
                " AND {not}EXISTS (SELECT 1 FROM issues i \
                 WHERE i.project_id = projects.id AND i.last_seen >= ${n})"
            );
        }
        let since = filters.activity.map(|(_, since)| since);
        if !filters.platforms.is_empty() {
            let list: Vec<String> = (n + 1..=n + filters.platforms.len())
                .map(|i| format!("${i}"))
                .collect();
            n += filters.platforms.len();
            filter += &format!(" AND platform IN ({})", list.join(", "));
        }

        let dir = order.as_str();
        // A project with no issue has nothing to be recent about: last either way.
        let order_clause = match sort {
            ProjectSort::Created => format!("created_at {dir}, id {dir}"),
            ProjectSort::Name => format!("LOWER(name) {dir}, id {dir}"),
            ProjectSort::LastSeen => format!(
                "(SELECT MAX(i.last_seen) FROM issues i WHERE i.project_id = projects.id) \
                 {dir} NULLS LAST, id {dir}"
            ),
        };

        let count_sql = format!("SELECT COUNT(*) FROM projects WHERE {filter}");
        let mut count_q = sqlx::query_as::<_, (i64,)>(sqlx::AssertSqlSafe(&*count_sql));
        for id in ids {
            count_q = count_q.bind(id);
        }
        if let Some(pattern) = &pattern {
            count_q = count_q.bind(pattern);
        }
        if let Some(since) = since {
            count_q = count_q.bind(since);
        }
        for platform in &filters.platforms {
            count_q = count_q.bind(platform);
        }
        let total_count = count_q.fetch_one(pool).await?.0;

        let sql = format!(
            r#"
            SELECT id, name, slug, sentry_key, stored_event_count,
                   digested_event_count, created_at, updated_at, platform,
                   quota_exceeded_until, quota_exceeded_reason, next_quota_check,
                   quota_minute_window, quota_minute_count, quota_hour_window, quota_hour_count,
                   rate_limited_event_count, rate_limit_per_minute, rate_limit_per_hour,
                   disabled_products, product_order, resolve_age, forward_dsn, forward_enabled, scrub_ip_addresses,
                   replay_rage_click_issues, replay_hydration_error_issues,
                   scrub_data, scrub_defaults, sensitive_fields, safe_fields, relay_pii_config
            FROM projects
            WHERE {filter}
            ORDER BY {order_clause}
            LIMIT ${} OFFSET ${}
            "#,
            n + 1,
            n + 2
        );
        let mut q = sqlx::query_as::<_, Project>(sqlx::AssertSqlSafe(&*sql));
        for id in ids {
            q = q.bind(id);
        }
        if let Some(pattern) = &pattern {
            q = q.bind(pattern);
        }
        if let Some(since) = since {
            q = q.bind(since);
        }
        for platform in &filters.platforms {
            q = q.bind(platform);
        }
        let projects = q.bind(per_page).bind(offset).fetch_all(pool).await?;

        Ok((projects, total_count))
    }

    pub async fn get_by_id(pool: &DbPool, id: i32) -> AppResult<Project> {
        let project = sqlx::query_as::<_, Project>(
            r#"
            SELECT id, name, slug, sentry_key, stored_event_count,
                   digested_event_count, created_at, updated_at, platform,
                   quota_exceeded_until, quota_exceeded_reason, next_quota_check,
                   quota_minute_window, quota_minute_count, quota_hour_window, quota_hour_count,
                   rate_limited_event_count, rate_limit_per_minute, rate_limit_per_hour,
                   disabled_products, product_order, resolve_age, forward_dsn, forward_enabled, scrub_ip_addresses,
                   replay_rage_click_issues, replay_hydration_error_issues,
                   scrub_data, scrub_defaults, sensitive_fields, safe_fields, relay_pii_config
            FROM projects
            WHERE id = $1 AND deleted_at IS NULL
            "#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Project with id {} not found", id)))?;

        Ok(project)
    }

    /// [`Self::get_by_id`] together with the installation's quota windows, in
    /// one round trip: what ingest and the digest read before an event's
    /// quota check.
    pub async fn get_with_installation_quota(
        pool: &DbPool,
        id: i32,
    ) -> AppResult<(Project, QuotaWindows)> {
        #[derive(sqlx::FromRow)]
        struct Row {
            #[sqlx(flatten)]
            project: Project,
            installation_minute_window: i64,
            installation_minute_count: i64,
            installation_hour_window: i64,
            installation_hour_count: i64,
        }
        let row = sqlx::query_as::<_, Row>(
            r#"
            SELECT p.id, p.name, p.slug, p.sentry_key, p.stored_event_count,
                   p.digested_event_count, p.created_at, p.updated_at, p.platform,
                   p.quota_exceeded_until, p.quota_exceeded_reason, p.next_quota_check,
                   p.quota_minute_window, p.quota_minute_count, p.quota_hour_window, p.quota_hour_count,
                   p.rate_limited_event_count, p.rate_limit_per_minute, p.rate_limit_per_hour,
                   p.disabled_products, p.product_order, p.resolve_age, p.forward_dsn, p.forward_enabled, p.scrub_ip_addresses,
                   p.replay_rage_click_issues, p.replay_hydration_error_issues,
                   p.scrub_data, p.scrub_defaults, p.sensitive_fields, p.safe_fields, p.relay_pii_config,
                   i.quota_minute_window AS installation_minute_window,
                   i.quota_minute_count AS installation_minute_count,
                   i.quota_hour_window AS installation_hour_window,
                   i.quota_hour_count AS installation_hour_count
            FROM projects p CROSS JOIN installation i
            WHERE p.id = $1 AND p.deleted_at IS NULL AND i.id = 1
            "#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Project with id {} not found", id)))?;

        Ok((
            row.project,
            QuotaWindows {
                quota_minute_window: row.installation_minute_window,
                quota_minute_count: row.installation_minute_count,
                quota_hour_window: row.installation_hour_window,
                quota_hour_count: row.installation_hour_count,
            },
        ))
    }

    /// The id of the project a sentry-cli style path names: by slug first,
    /// then by numeric id (sentry-cli may send either).
    pub async fn id_by_slug_or_id(pool: &DbPool, project_ref: &str) -> AppResult<Option<i32>> {
        let by_slug: Option<i32> = sqlx::query_scalar("SELECT id FROM projects WHERE slug = $1")
            .bind(project_ref)
            .fetch_optional(pool)
            .await?;
        if by_slug.is_some() {
            return Ok(by_slug);
        }
        let Ok(numeric_id) = project_ref.parse::<i32>() else {
            return Ok(None);
        };
        Ok(
            sqlx::query_scalar("SELECT id FROM projects WHERE id = $1 AND deleted_at IS NULL")
                .bind(numeric_id)
                .fetch_optional(pool)
                .await?,
        )
    }

    pub async fn create(pool: &DbPool, input: CreateProject) -> AppResult<Project> {
        // Generate sentry_key in application (for cross-DB compatibility)
        Self::create_inner(pool, input, None, uuid::Uuid::new_v4()).await
    }

    /// [`Self::create`] with the id and the sentry key chosen by the caller,
    /// which together fix the DSN: what `rustrak.toml` declares. The caller
    /// checks that neither is taken; a collision is still refused, never
    /// renumbered.
    ///
    /// The id sequence is not moved: call [`Self::sync_id_sequence`] before
    /// anything creates a project without an id.
    pub async fn create_with_identity(
        pool: &DbPool,
        input: CreateProject,
        id: i32,
        sentry_key: uuid::Uuid,
    ) -> AppResult<Project> {
        Self::create_inner(pool, input, Some(id), sentry_key).await
    }

    async fn create_inner(
        pool: &DbPool,
        input: CreateProject,
        id: Option<i32>,
        sentry_key: uuid::Uuid,
    ) -> AppResult<Project> {
        // Validate name
        let name = input.name.trim();
        if name.is_empty() {
            return Err(AppError::Validation("Name cannot be empty".to_string()));
        }
        if name.len() > 255 {
            return Err(AppError::Validation(
                "Name cannot exceed 255 characters".to_string(),
            ));
        }

        let platform = Self::validate_platform(input.platform.as_deref())?;

        // A slug the user typed and a slug derived from the name get opposite
        // treatment on collision, for the same reason `update` returns a
        // Conflict: when the user chose the value, storing a de-duplicated
        // variant of it silently is wrong. When we derived it from the name
        // the user never chose anything, so appending `-1` is helpful.
        let (slug, slug_is_user_chosen) = match input.slug.as_deref().map(str::trim) {
            Some(typed) if !typed.is_empty() => {
                let slugified = slugify(typed);
                if slugified.is_empty() {
                    return Err(AppError::Validation(
                        "Cannot generate valid slug from input".to_string(),
                    ));
                }
                check_slug_len(&slugified)?;
                // Pre-check so the ordinary case is a clean Conflict. The
                // insert below still has to handle the TOCTOU race.
                let taken: Option<i32> =
                    sqlx::query_scalar("SELECT id FROM projects WHERE slug = $1")
                        .bind(&slugified)
                        .fetch_optional(pool)
                        .await?;
                if taken.is_some() {
                    return Err(AppError::Conflict(format!(
                        "Project with slug '{}' already exists",
                        slugified
                    ))
                    .with_field("slug", FieldErrorCode::AlreadyExists));
                }
                (slugified, true)
            }
            _ => (Self::generate_unique_slug(pool, name).await?, false),
        };

        let project = Self::try_insert_with_retry(
            pool,
            id,
            name,
            &slug,
            sentry_key,
            platform,
            slug_is_user_chosen,
        )
        .await?;

        Ok(project)
    }

    /// Validates a user-supplied platform id against [`SELECTABLE_PLATFORMS`].
    ///
    /// Shared by [`Self::create`] and [`Self::update`] so the two can never
    /// drift. Deliberately *not* used by
    /// [`Self::infer_platform_from_event`], which filters on the narrower
    /// [`VALID_PLATFORMS`]: an event's platform and a project's platform are
    /// different domains with different valid-value lists.
    fn validate_platform(platform: Option<&str>) -> AppResult<Option<&str>> {
        match platform {
            Some(p) => {
                if !SELECTABLE_PLATFORMS.contains(&p) {
                    return Err(AppError::Validation(format!(
                        "'{}' is not a valid platform",
                        p
                    )));
                }
                Ok(Some(p))
            }
            None => Ok(None),
        }
    }

    pub async fn update(pool: &DbPool, id: i32, input: UpdateProject) -> AppResult<Project> {
        Self::update_inner(pool, id, input, SlugPrecheck::Run).await
    }

    /// [`Self::update`] with the slug availability pre-check skipped, which is
    /// the only way a test can reach the unique-violation mapping below:
    /// production reaches it only by losing a TOCTOU race. Mirrors
    /// [`Self::create_with_stale_slug`] on the update path.
    ///
    /// **Test seam**, and not merely `#[doc(hidden)]`: hiding it from rustdoc
    /// left it in the binary and callable, and this one reads like a
    /// legitimate variant of `update` while silently skipping the slug
    /// pre-check. It does not exist in the shipped binary.
    ///
    /// `Cargo.toml` enables `test-seams` through a self dev-dependency, which
    /// reaches test targets and never `cargo build --release`.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub async fn update_with_raced_slug(
        pool: &DbPool,
        id: i32,
        input: UpdateProject,
    ) -> AppResult<Project> {
        Self::update_inner(pool, id, input, SlugPrecheck::Skip).await
    }

    async fn update_inner(
        pool: &DbPool,
        id: i32,
        input: UpdateProject,
        slug_precheck: SlugPrecheck,
    ) -> AppResult<Project> {
        Self::get_by_id(pool, id).await?;

        if input
            .disabled_products
            .as_ref()
            .is_some_and(|off| off.contains(&Product::Issues))
        {
            return Err(AppError::Validation(
                "issues cannot be disabled: a project always keeps its errors".to_string(),
            ));
        }

        let relay_pii_config = validate_scrubbing(&input)?;

        let name = match input.name {
            Some(ref name) => {
                let name = name.trim();
                if name.is_empty() {
                    return Err(AppError::Validation("Name cannot be empty".to_string()));
                }
                if name.len() > 255 {
                    return Err(AppError::Validation(
                        "Name cannot exceed 255 characters".to_string(),
                    ));
                }
                Some(name)
            }
            None => None,
        };

        let platform = Self::validate_platform(input.platform.as_deref())?;
        for (field, limit) in [
            ("rate_limit_per_minute", input.rate_limit_per_minute),
            ("rate_limit_per_hour", input.rate_limit_per_hour),
        ] {
            if matches!(limit, Some(Some(value)) if value < 1) {
                return Err(AppError::Validation(format!("{field} must be at least 1"))
                    .with_field(field, FieldErrorCode::Invalid));
            }
        }
        if matches!(input.resolve_age, Some(Some(hours)) if !(1..=MAX_RESOLVE_AGE_HOURS).contains(&hours))
        {
            return Err(AppError::Validation(format!(
                "resolve_age must be between 1 and {MAX_RESOLVE_AGE_HOURS} hours"
            ))
            .with_field("resolve_age", FieldErrorCode::Invalid));
        }
        let forward_dsn = input
            .forward_dsn
            .map(|dsn| dsn.map(|d| d.trim().to_string()).filter(|d| !d.is_empty()));
        if matches!(&forward_dsn, Some(Some(dsn)) if crate::ingest::forward::parse_dsn(dsn).is_none())
        {
            return Err(AppError::Validation(
                "forward_dsn must be a Sentry DSN, like https://<key>@sentry.io/<project_id>"
                    .to_string(),
            )
            .with_field("forward_dsn", FieldErrorCode::Invalid));
        }

        let slug = match input.slug {
            Some(ref slug) => {
                let slugified = slugify(slug.trim());
                if slugified.is_empty() {
                    return Err(AppError::Validation(
                        "Cannot generate valid slug from input".to_string(),
                    ));
                }
                check_slug_len(&slugified)?;
                // Explicit availability check so the normal path returns a
                // clear Conflict rather than a raw unique violation. This is
                // TOCTOU-racy on its own, so the unique-violation mapping
                // below still has to cover the slug case.
                let taken: Option<i32> = match slug_precheck {
                    SlugPrecheck::Run => {
                        sqlx::query_scalar("SELECT id FROM projects WHERE slug = $1 AND id != $2")
                            .bind(&slugified)
                            .bind(id)
                            .fetch_optional(pool)
                            .await?
                    }
                    SlugPrecheck::Skip => None,
                };
                if taken.is_some() {
                    return Err(AppError::Conflict(format!(
                        "Project with slug '{}' already exists",
                        slugified
                    ))
                    .with_field("slug", FieldErrorCode::AlreadyExists));
                }
                Some(slugified)
            }
            None => None,
        };

        if name.is_none()
            && platform.is_none()
            && slug.is_none()
            && input.rate_limit_per_minute.is_none()
            && input.rate_limit_per_hour.is_none()
            && input.disabled_products.is_none()
            && input.product_order.is_none()
            && input.resolve_age.is_none()
            && forward_dsn.is_none()
            && input.forward_enabled.is_none()
            && input.scrub_ip_addresses.is_none()
            && input.replay_rage_click_issues.is_none()
            && input.replay_hydration_error_issues.is_none()
            && input.scrub_data.is_none()
            && input.scrub_defaults.is_none()
            && input.sensitive_fields.is_none()
            && input.safe_fields.is_none()
            && input.relay_pii_config.is_none()
        {
            // If no fields to update, return project unchanged
            return Self::get_by_id(pool, id).await;
        }

        // COALESCE keeps whichever field wasn't provided at its current value,
        // so a single query handles name-only, platform-only, or both together.
        let project = sqlx::query_as::<_, Project>(
            r#"
            UPDATE projects
            SET name = COALESCE($1, name),
                platform = COALESCE($2, platform),
                slug = COALESCE($3, slug),
                rate_limit_per_minute = CASE WHEN $5 THEN $6 ELSE rate_limit_per_minute END,
                rate_limit_per_hour = CASE WHEN $7 THEN $8 ELSE rate_limit_per_hour END,
                disabled_products = CASE WHEN $9 THEN $10 ELSE disabled_products END,
                product_order = CASE WHEN $11 THEN $12 ELSE product_order END,
                resolve_age = CASE WHEN $13 THEN $14 ELSE resolve_age END,
                forward_dsn = CASE WHEN $15 THEN $16 ELSE forward_dsn END,
                forward_enabled = COALESCE($17, forward_enabled),
                scrub_ip_addresses = COALESCE($18, scrub_ip_addresses),
                replay_rage_click_issues = COALESCE($19, replay_rage_click_issues),
                replay_hydration_error_issues =
                    COALESCE($20, replay_hydration_error_issues),
                scrub_data = COALESCE($21, scrub_data),
                scrub_defaults = COALESCE($22, scrub_defaults),
                sensitive_fields = CASE WHEN $23 THEN $24 ELSE sensitive_fields END,
                safe_fields = CASE WHEN $25 THEN $26 ELSE safe_fields END,
                relay_pii_config = CASE WHEN $27 THEN $28 ELSE relay_pii_config END,
                updated_at = CURRENT_TIMESTAMP
            WHERE id = $4
            RETURNING id, name, slug, sentry_key, stored_event_count,
                      digested_event_count, created_at, updated_at, platform,
                      quota_exceeded_until, quota_exceeded_reason, next_quota_check,
                   quota_minute_window, quota_minute_count, quota_hour_window, quota_hour_count,
                   rate_limited_event_count, rate_limit_per_minute, rate_limit_per_hour,
                   disabled_products, product_order, resolve_age, forward_dsn, forward_enabled, scrub_ip_addresses,
                   replay_rage_click_issues, replay_hydration_error_issues,
                   scrub_data, scrub_defaults, sensitive_fields, safe_fields, relay_pii_config
            "#,
        )
        .bind(name)
        .bind(platform)
        .bind(slug.as_deref())
        .bind(id)
        .bind(input.rate_limit_per_minute.is_some())
        .bind(input.rate_limit_per_minute.flatten())
        .bind(input.rate_limit_per_hour.is_some())
        .bind(input.rate_limit_per_hour.flatten())
        .bind(input.disabled_products.is_some())
        .bind(sqlx::types::Json(
            input.disabled_products.unwrap_or_default(),
        ))
        .bind(input.product_order.is_some())
        .bind(sqlx::types::Json(input.product_order.unwrap_or_default()))
        .bind(input.resolve_age.is_some())
        .bind(input.resolve_age.flatten())
        .bind(forward_dsn.is_some())
        .bind(forward_dsn.flatten())
        .bind(input.forward_enabled)
        .bind(input.scrub_ip_addresses)
        .bind(input.replay_rage_click_issues)
        .bind(input.replay_hydration_error_issues)
        .bind(input.scrub_data)
        .bind(input.scrub_defaults)
        .bind(input.sensitive_fields.is_some())
        .bind(sqlx::types::Json(fields(input.sensitive_fields)))
        .bind(input.safe_fields.is_some())
        .bind(sqlx::types::Json(fields(input.safe_fields)))
        .bind(input.relay_pii_config.is_some())
        .bind(relay_pii_config)
        .fetch_one(pool)
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(ref db_err) = e
                && db_err.is_unique_violation()
            {
                // The availability check above is TOCTOU-racy: a concurrent
                // update can take the slug between the SELECT and this
                // UPDATE. Without this arm a slug-only update loses the
                // race as a 500 instead of a 409. Both dialects name the
                // column in the message (Postgres `projects_slug_key`,
                // SQLite `projects.slug`), which is what distinguishes it
                // from the name constraint.
                if db_err.message().contains("slug")
                    && let Some(ref slug) = slug
                {
                    return AppError::Conflict(format!(
                        "Project with slug '{}' already exists",
                        slug
                    ))
                    .with_field("slug", FieldErrorCode::AlreadyExists);
                }
                if let Some(name) = name {
                    return AppError::Conflict(format!(
                        "Project with name '{}' already exists",
                        name
                    ))
                    .with_field("name", FieldErrorCode::AlreadyExists);
                }
            }
            AppError::Database(e)
        })?;

        Ok(project)
    }

    /// Auto-detects the project's platform from an ingested event, mirroring
    /// Sentry's `_set_project_platform_if_needed` (event_manager.py): only
    /// writes if the project has no platform yet, and only if
    /// `event_platform` is one of Relay's [`VALID_PLATFORMS`]. No-op
    /// otherwise. Never overwrites a platform once set.
    pub async fn infer_platform_from_event(
        pool: &DbPool,
        project_id: i32,
        event_platform: &str,
    ) -> AppResult<()> {
        if !VALID_PLATFORMS.contains(&event_platform) {
            return Ok(());
        }

        sqlx::query("UPDATE projects SET platform = $1 WHERE id = $2 AND platform IS NULL")
            .bind(event_platform)
            .bind(project_id)
            .execute(pool)
            .await?;

        Ok(())
    }

    /// Marks a project deleted: from here on every reader treats it as
    /// absent, and [`ProjectDeletions`](crate::services::ProjectDeletions)
    /// removes its rows and, last, the project itself.
    ///
    /// Deleting it outright ran in the request, cascading through every
    /// table of the project: 144 s for 6M spans on a small server, with the
    /// project still listed and a second attempt refused meanwhile. Sentry's
    /// request does the same as this one (`PENDING_DELETION`).
    ///
    /// The name and slug, both unique, are given up at once, as Sentry gives
    /// up the slug, so a project of the same name can be created right away.
    /// `NotFound` when there is no such project, or it is already deleted.
    pub async fn delete(pool: &DbPool, id: i32) -> AppResult<()> {
        let released = format!("deleted-{}", uuid::Uuid::new_v4().simple());
        let result = sqlx::query(
            "UPDATE projects SET deleted_at = $1, name = $2, slug = $2 \
             WHERE id = $3 AND deleted_at IS NULL",
        )
        .bind(chrono::Utc::now())
        .bind(released)
        .bind(id)
        .execute(pool)
        .await?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "Project with id {} not found",
                id
            )));
        }

        Ok(())
    }

    /// Generates a unique slug based on the name.
    ///
    /// De-duplication is only ever correct for a *derived* slug. A slug the
    /// user typed is handled in [`Self::create`] and conflicts instead.
    async fn generate_unique_slug(pool: &DbPool, name: &str) -> AppResult<String> {
        let full = slugify(name);
        let base_slug = fit(&full, SLUG_MAX_LEN);

        if base_slug.is_empty() {
            return Err(AppError::Validation(
                "Cannot generate valid slug from name".to_string(),
            ));
        }

        // Find similar slugs, by a prefix short enough to also match the
        // candidates below, which shorten the base to make room for `-1000`.
        let similar_slugs: Vec<String> =
            sqlx::query_scalar("SELECT slug FROM projects WHERE slug LIKE $1 || '%'")
                .bind(fit(base_slug, SLUG_MAX_LEN - 5))
                .fetch_all(pool)
                .await?;

        if !similar_slugs.iter().any(|s| s == base_slug) {
            return Ok(base_slug.to_string());
        }

        // Find the next available number
        let mut counter = 1;
        loop {
            let suffix = format!("-{counter}");
            let candidate = format!("{}{suffix}", fit(base_slug, SLUG_MAX_LEN - suffix.len()));
            if !similar_slugs.contains(&candidate) {
                return Ok(candidate);
            }
            counter += 1;
            if counter > 1000 {
                return Err(AppError::Internal(
                    "Could not generate unique slug".to_string(),
                ));
            }
        }
    }

    /// Bypass slug generation and directly try INSERT with a pre-computed
    /// (possibly stale) slug. Used in integration tests to simulate TOCTOU.
    ///
    /// **Test seam**, gated like [`Self::update_with_raced_slug`]: it is absent
    /// from the shipped binary.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub async fn create_with_stale_slug(
        pool: &DbPool,
        name: &str,
        stale_slug: &str,
        platform: Option<&str>,
    ) -> AppResult<Project> {
        let sentry_key = uuid::Uuid::new_v4();
        // `false`: this helper exists to exercise the derived-slug retry path.
        Self::try_insert_with_retry(pool, None, name, stale_slug, sentry_key, platform, false).await
    }

    /// The user-chosen half of [`Self::create_with_stale_slug`]: skips the
    /// availability pre-check in [`Self::create`] and goes straight to the
    /// INSERT with a slug the caller typed.
    ///
    /// Exists because the branch it reaches is otherwise reachable only by
    /// losing a real TOCTOU race, which no test can lose on purpose.
    ///
    /// **Test seam**, gated like [`Self::update_with_raced_slug`]: it is absent
    /// from the shipped binary.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub async fn create_with_raced_user_slug(
        pool: &DbPool,
        name: &str,
        slug: &str,
        platform: Option<&str>,
    ) -> AppResult<Project> {
        let sentry_key = uuid::Uuid::new_v4();
        Self::try_insert_with_retry(pool, None, name, slug, sentry_key, platform, true).await
    }

    async fn try_insert_with_retry(
        pool: &DbPool,
        id: Option<i32>,
        name: &str,
        slug: &str,
        sentry_key: uuid::Uuid,
        platform: Option<&str>,
        slug_is_user_chosen: bool,
    ) -> AppResult<Project> {
        const RETURNING: &str = r#"
            RETURNING id, name, slug, sentry_key, stored_event_count,
                      digested_event_count, created_at, updated_at, platform,
                      quota_exceeded_until, quota_exceeded_reason, next_quota_check,
                   quota_minute_window, quota_minute_count, quota_hour_window, quota_hour_count,
                   rate_limited_event_count, rate_limit_per_minute, rate_limit_per_hour,
                   disabled_products, product_order, resolve_age, forward_dsn, forward_enabled, scrub_ip_addresses,
                   replay_rage_click_issues, replay_hydration_error_issues,
                   scrub_data, scrub_defaults, sensitive_fields, safe_fields, relay_pii_config
        "#;
        // An id the caller chose goes in as `$5`; otherwise the database picks one.
        let insert_sql = match id {
            Some(_) => format!(
                "INSERT INTO projects (name, slug, sentry_key, platform, id) \
                 VALUES ($1, $2, $3, $4, $5) {RETURNING}"
            ),
            None => format!(
                "INSERT INTO projects (name, slug, sentry_key, platform) \
                 VALUES ($1, $2, $3, $4) {RETURNING}"
            ),
        };
        let insert = |slug: &str| {
            let mut q = sqlx::query_as::<_, Project>(sqlx::AssertSqlSafe(insert_sql.clone()))
                .bind(name)
                .bind(slug.to_string())
                .bind(sentry_key)
                .bind(platform);
            if let Some(id) = id {
                q = q.bind(id);
            }
            q.fetch_one(pool)
        };

        let result = insert(slug).await;

        match result {
            Ok(p) => Ok(p),
            Err(sqlx::Error::Database(ref db_err)) if db_err.is_unique_violation() => {
                if slug_is_user_chosen {
                    // Lost the TOCTOU race on a slug the user typed. Retrying
                    // under a renamed slug would store something they never
                    // asked for, so report whichever column actually collided.
                    let slug_taken: Option<i32> =
                        sqlx::query_scalar("SELECT id FROM projects WHERE slug = $1")
                            .bind(slug)
                            .fetch_optional(pool)
                            .await?;
                    // The field annotation belongs inside the branch, not on
                    // the `return`: the two arms blame two different inputs,
                    // so one annotation for both would mislabel one of them.
                    return Err(if slug_taken.is_some() {
                        AppError::Conflict(format!("Project with slug '{}' already exists", slug))
                            .with_field("slug", FieldErrorCode::AlreadyExists)
                    } else {
                        AppError::Conflict(format!("Project with name '{}' already exists", name))
                            .with_field("name", FieldErrorCode::AlreadyExists)
                    });
                }

                // The slug may have been taken by a concurrent request (TOCTOU).
                // Re-query to get the next available slug and retry once.
                let new_slug = Self::generate_unique_slug(pool, name).await?;
                if new_slug == slug {
                    // Slug is still available → the collision was on name, not slug.
                    return Err(AppError::Conflict(format!(
                        "Project with name '{}' already exists",
                        name
                    ))
                    .with_field("name", FieldErrorCode::AlreadyExists));
                }
                insert(&new_slug).await.map_err(|e| {
                    if let sqlx::Error::Database(ref db_err) = e
                        && db_err.is_unique_violation()
                    {
                        return AppError::Conflict(format!(
                            "Project with name '{}' already exists",
                            name
                        ))
                        .with_field("name", FieldErrorCode::AlreadyExists);
                    }
                    AppError::Database(e)
                })
            }
            Err(e) => Err(AppError::Database(e)),
        }
    }

    /// Gives each project its new name and slug, in one transaction. Every
    /// one is first parked on a placeholder, so projects may exchange names
    /// and slugs; a final value another project holds refuses the lot and
    /// changes nothing. `slug` is stored as given: slugify it first.
    pub async fn rename_many(pool: &DbPool, renames: &[ProjectRename]) -> AppResult<()> {
        if renames.is_empty() {
            return Ok(());
        }
        let mut tx = pool.begin().await?;
        for r in renames {
            let parked = format!("renaming-{}", uuid::Uuid::new_v4().simple());
            sqlx::query("UPDATE projects SET name = $1, slug = $1 WHERE id = $2")
                .bind(parked)
                .bind(r.id)
                .execute(&mut *tx)
                .await?;
        }
        for r in renames {
            let result = sqlx::query(
                "UPDATE projects SET name = $1, slug = $2, updated_at = CURRENT_TIMESTAMP \
                 WHERE id = $3",
            )
            .bind(&r.name)
            .bind(&r.slug)
            .bind(r.id)
            .execute(&mut *tx)
            .await;
            match result {
                Ok(_) => {}
                Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                    return Err(AppError::Conflict(format!(
                        "project {}: name {:?} or slug {:?} is already another project's",
                        r.id, r.name, r.slug
                    )));
                }
                Err(e) => return Err(e.into()),
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// Moves PostgreSQL's id sequence past every id in use, so a project
    /// created without an id never collides with one created by
    /// [`Self::create_with_identity`], which does not move it. Idempotent;
    /// SQLite's AUTOINCREMENT already follows the largest id.
    pub async fn sync_id_sequence(pool: &DbPool) -> AppResult<()> {
        #[cfg(feature = "postgres")]
        sqlx::query(
            "SELECT setval(pg_get_serial_sequence('projects', 'id'), \
             (SELECT COALESCE(MAX(id), 1) FROM projects))",
        )
        .execute(pool)
        .await?;
        #[cfg(not(feature = "postgres"))]
        let _ = pool;
        Ok(())
    }
}

/// `projects.slug` is `VARCHAR(100)` on PostgreSQL.
pub const SLUG_MAX_LEN: usize = 100;

/// A slug the user typed that the column cannot hold.
fn check_slug_len(slug: &str) -> AppResult<()> {
    if slug.len() > SLUG_MAX_LEN {
        return Err(
            AppError::Validation(format!("Slug cannot exceed {SLUG_MAX_LEN} characters"))
                .with_field("slug", FieldErrorCode::Invalid),
        );
    }
    Ok(())
}

/// At most `max` bytes of a slug, without a trailing dash. `slugify` only
/// produces ASCII, so any byte offset is a char boundary.
fn fit(slug: &str, max: usize) -> &str {
    slug[..slug.len().min(max)].trim_end_matches('-')
}

/// Field names as a person typed them, without blanks.
fn fields(fields: Option<Vec<String>>) -> Vec<String> {
    fields
        .unwrap_or_default()
        .into_iter()
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect()
}

/// Longest a project's sensitive fields may be, all together, as in Sentry.
const MAX_SENSITIVE_FIELD_CHARS: usize = 4000;

/// Refuses what Sentry refuses: advanced rules Relay could not run, safe
/// fields that are not selectors, too long a list of sensitive fields.
/// The advanced rules to store, `None` for none.
fn validate_scrubbing(input: &UpdateProject) -> AppResult<Option<String>> {
    let invalid = |field: &str, message: String| {
        AppError::Validation(message).with_field(field, FieldErrorCode::Invalid)
    };
    if let Some(fields) = &input.sensitive_fields
        && fields.iter().map(|f| f.chars().count()).sum::<usize>() > MAX_SENSITIVE_FIELD_CHARS
    {
        return Err(
            AppError::Validation("List of sensitive fields is too long.".into())
                .with_field("sensitive_fields", FieldErrorCode::TooLong),
        );
    }
    if let Some(fields) = &input.safe_fields {
        let errors: Vec<String> = fields
            .iter()
            .map(|field| field.trim())
            .enumerate()
            .filter(|(_, field)| !field.is_empty())
            .filter_map(|(line, field)| {
                crate::pii::validate_selector(field)
                    .err()
                    .map(|e| format!("{e} (line {})", line + 1))
            })
            .collect();
        if !errors.is_empty() {
            return Err(invalid("safe_fields", errors.join(",\n")));
        }
    }
    let config = input
        .relay_pii_config
        .as_deref()
        .map(str::trim)
        .filter(|config| !config.is_empty());
    if let Some(config) = config {
        crate::pii::validate_pii_config(config).map_err(|e| invalid("relay_pii_config", e))?;
    }
    Ok(config.map(str::to_string))
}
