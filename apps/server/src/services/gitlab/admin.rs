//! Administrative edits validate against GitLab before taking the database lock.
//! Never replace the account or an existing project row to rotate credentials.
use super::{Client, Connection, connection, invalid};
use crate::{
    db::{Db, DbPool},
    error::{AppError, AppResult},
    models::gitlab::{ConnectGitLab, GitLabProjectKey, GitLabRepository, UpdateGitLab},
};
use chrono::Utc;
use futures_util::{StreamExt, TryStreamExt, stream};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use uuid::Uuid;

type Conn = <Db as sqlx::Database>::Connection;
const MAX_BATCH: usize = 100;
const MAX_PROJECTS: usize = 1000;

fn stale() -> AppError {
    AppError::Conflict("GitLab settings changed. Refresh and try again.".into())
}

// Self-managed installations can customize the prefix. Let GitLab verify
// the token, but reject whitespace and control characters before sending it.
fn access_token(input: &str) -> AppResult<Option<&str>> {
    let token = input.trim();
    if !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(invalid("Invalid access token"));
    }
    Ok((!token.is_empty()).then_some(token))
}

async fn account(client: &Client) -> AppResult<(i64, String)> {
    let user = client.get("user", &[]).await?;
    match (user["id"].as_i64(), user["username"].as_str()) {
        (Some(id), Some(login)) if id > 0 && !login.is_empty() && user["state"] == "active" => {
            Ok((id, login.to_owned()))
        }
        _ => Err(invalid("Invalid GitLab account")),
    }
}

async fn check_scope(client: &Client, bot: i64) -> AppResult<()> {
    let token = client.get("personal_access_tokens/self", &[]).await?;
    if token["user_id"] != bot
        || token["active"] != true
        || token["revoked"] != false
        || !token["scopes"]
            .as_array()
            .is_some_and(|s| s.iter().any(|v| v == "api"))
    {
        return Err(invalid("GitLab requires an active token with api scope"));
    }
    Ok(())
}

// Keep the result in request order and bound in-flight membership lookups.
async fn verify(client: &Client, bot: i64, ids: Vec<i64>) -> AppResult<Vec<GitLabRepository>> {
    stream::iter(ids)
        .map(|id| client.project(id, bot))
        .buffered(8)
        .try_collect()
        .await
}

fn validate(keys: &[GitLabProjectKey], existing: &[i64]) -> AppResult<()> {
    let mut ids = HashSet::new();
    let mut seen = HashSet::new();
    if keys.len() > MAX_BATCH {
        return Err(invalid("Edit up to 100 projects at a time"));
    }
    for p in keys {
        let key = &p.signing_token;
        if !(1..=9_007_199_254_740_991).contains(&p.project_id)
            || !ids.insert(p.project_id)
            || !(key.trim().is_empty() && existing.contains(&p.project_id)
                || key.len() <= 512
                    && seen.insert(key)
                    && super::webhook::decode_key(key).is_some())
        {
            return Err(invalid("Use unique project IDs and webhook signing tokens"));
        }
    }
    if existing.len() + ids.iter().filter(|id| !existing.contains(id)).count() > MAX_PROJECTS {
        return Err(invalid("Too many authorized GitLab projects"));
    }
    Ok(())
}

fn fingerprint(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

async fn retire(tx: &mut Conn, key: &str) -> AppResult<()> {
    // Signatures tolerate five minutes of skew in either direction.
    sqlx::query(
        "INSERT INTO gitlab_retired_keys(fingerprint, expires_at) VALUES($1,$2)
                 ON CONFLICT(fingerprint) DO UPDATE SET expires_at=$2",
    )
    .bind(fingerprint(key))
    .bind(Utc::now().timestamp() + 600)
    .execute(tx)
    .await?;
    Ok(())
}

async fn apply_projects(
    tx: &mut Conn,
    generation: &str,
    projects: Vec<GitLabProjectKey>,
    repos: Vec<GitLabRepository>,
) -> AppResult<()> {
    sqlx::query("DELETE FROM gitlab_retired_keys WHERE expires_at<$1")
        .bind(Utc::now().timestamp())
        .execute(&mut *tx)
        .await?;
    for p in projects {
        if p.signing_token.is_empty() {
            continue;
        }
        let old: Option<String> = sqlx::query_scalar(
            "SELECT signing_token FROM gitlab_projects WHERE gitlab_project_id=$1",
        )
        .bind(p.project_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(key) = old {
            if key == p.signing_token {
                continue;
            }
            retire(tx, &key).await?;
        }
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM gitlab_retired_keys WHERE fingerprint=$1)
                 OR EXISTS(SELECT 1 FROM gitlab_projects WHERE signing_token=$2)",
        )
        .bind(fingerprint(&p.signing_token))
        .bind(&p.signing_token)
        .fetch_one(&mut *tx)
        .await?
        {
            return Err(invalid("Use a fresh signing token for each GitLab project"));
        }
        sqlx::query(
            "INSERT INTO gitlab_projects (gitlab_project_id, generation, signing_token)
             VALUES ($1, $2, $3) ON CONFLICT(gitlab_project_id)
             DO UPDATE SET signing_token=excluded.signing_token",
        )
        .bind(p.project_id)
        .bind(generation)
        .bind(p.signing_token)
        .execute(&mut *tx)
        .await?;
    }
    for repo in repos {
        sqlx::query(
            "UPDATE gitlab_projects SET full_name=$1, default_branch=$2, is_private=$3
                     WHERE gitlab_project_id=$4 AND generation=$5",
        )
        .bind(repo.full_name)
        .bind(repo.default_branch)
        .bind(repo.private)
        .bind(repo.gitlab_project_id)
        .bind(generation)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

pub(crate) async fn connect(pool: &DbPool, input: ConnectGitLab) -> AppResult<()> {
    let token = access_token(&input.access_token)?
        .filter(|_| !input.projects.is_empty())
        .ok_or_else(|| invalid("Provide a token and at least one GitLab project"))?;
    validate(&input.projects, &[])?;
    let client = Client::new(&input.web_url, token)?;
    let (id, username) = account(&client).await?;
    check_scope(&client, id).await?;
    let repos = verify(
        &client,
        id,
        input.projects.iter().map(|p| p.project_id).collect(),
    )
    .await?;
    let mut tx = crate::db::begin_write(pool).await?;
    let generation = Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO gitlab_connection(id, generation, web_url, access_token, bot_id, username, version)
         VALUES (1, $1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
    )
    .bind(&generation)
    .bind(client.base())
    .bind(token)
    .bind(id)
    .bind(username)
    .bind(Uuid::new_v4().to_string())
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(stale());
    }
    apply_projects(&mut tx, &generation, input.projects, repos).await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn update(pool: &DbPool, mut input: UpdateGitLab) -> AppResult<()> {
    let c = connection(pool).await?;
    if input.version != c.version {
        return Err(stale());
    }
    let token = access_token(input.access_token.as_deref().unwrap_or_default())?;
    let mut ids = c.ids(pool).await?;
    validate(&input.projects, &ids)?;
    input
        .projects
        .retain(|p| !p.signing_token.trim().is_empty());
    let mut username = c.username.clone();
    let mut repos = vec![];
    if let Some(id) = input.remove_project_id {
        if token.is_some() || !input.projects.is_empty() || !ids.contains(&id) {
            return Err(invalid("Remove one authorized GitLab project at a time"));
        }
    } else if token.is_some() || !input.projects.is_empty() {
        let client = Client::new(&c.web_url, token.unwrap_or(&c.access_token))?;
        let (bot, login) = account(&client).await?;
        if bot != c.bot_id {
            return Err(invalid("GitLab account changed"));
        }
        username = login;
        if token.is_some() {
            check_scope(&client, bot).await?;
        } else {
            ids.clear();
        }
        for p in &input.projects {
            if !ids.contains(&p.project_id) {
                ids.push(p.project_id);
            }
        }
        repos = verify(&client, bot, ids).await?;
    } else {
        return Ok(());
    }
    let mut tx = crate::db::begin_write(pool).await?;
    let updated = sqlx::query(
        "UPDATE gitlab_connection
         SET version=$1, access_token=COALESCE($2,access_token), username=$3
         WHERE generation=$4 AND version=$5",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(token)
    .bind(username)
    .bind(&c.generation)
    .bind(c.version)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(stale());
    }
    if let Some(id) = input.remove_project_id {
        let key: String = sqlx::query_scalar(
            "DELETE FROM gitlab_projects WHERE gitlab_project_id=$1 RETURNING signing_token",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        retire(&mut tx, &key).await?;
    } else {
        apply_projects(&mut tx, &c.generation, input.projects, repos).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn disconnect(pool: &DbPool) -> AppResult<()> {
    let mut tx = crate::db::begin_write(pool).await?;
    // Lock the connection before its projects, as update and webhook delivery do.
    #[cfg(feature = "postgres")]
    const SELECT: &str = "SELECT generation FROM gitlab_connection WHERE id=1 FOR UPDATE";
    #[cfg(feature = "sqlite")]
    const SELECT: &str = "SELECT generation FROM gitlab_connection WHERE id=1";
    let Some(generation) = sqlx::query_scalar::<_, String>(SELECT)
        .fetch_optional(&mut *tx)
        .await?
    else {
        // An empty FOR UPDATE locks nothing. A later statement could see a new connection.
        return Ok(());
    };
    let keys = sqlx::query_scalar::<_, String>(
        "DELETE FROM gitlab_projects WHERE generation=$1 RETURNING signing_token",
    )
    .bind(&generation)
    .fetch_all(&mut *tx)
    .await?;
    for key in keys {
        retire(&mut tx, &key).await?;
    }
    let deleted = sqlx::query("DELETE FROM gitlab_connection WHERE generation=$1")
        .bind(generation)
        .execute(&mut *tx)
        .await?;
    if deleted.rows_affected() == 1 {
        sqlx::query("UPDATE users SET gitlab_login=NULL WHERE gitlab_login IS NOT NULL")
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn refresh(pool: &DbPool, c: &Connection) -> AppResult<Vec<GitLabRepository>> {
    let client = c.client()?;
    if account(&client).await?.0 != c.bot_id {
        return Err(invalid("GitLab account changed"));
    }
    check_scope(&client, c.bot_id).await?;
    let repos = verify(&client, c.bot_id, c.ids(pool).await?).await?;
    let mut tx = crate::db::begin_write(pool).await?;
    for r in &repos {
        let updated = sqlx::query(
            "UPDATE gitlab_projects SET full_name=$1, default_branch=$2, is_private=$3
             WHERE gitlab_project_id=$4
             AND EXISTS (SELECT 1 FROM gitlab_connection WHERE version=$5)",
        )
        .bind(&r.full_name)
        .bind(&r.default_branch)
        .bind(r.private)
        .bind(r.gitlab_project_id)
        .bind(&c.version)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(stale());
        }
    }
    tx.commit().await?;
    Ok(repos)
}

pub(crate) async fn test_connection(pool: &DbPool) -> AppResult<()> {
    refresh(pool, &connection(pool).await?).await?;
    Ok(())
}

pub(crate) async fn repositories(pool: &DbPool) -> AppResult<Vec<GitLabRepository>> {
    let c = connection(pool).await?;
    let rows: Vec<(i64, String, String, bool)> = sqlx::query_as(
        "SELECT gitlab_project_id, full_name, default_branch, is_private FROM gitlab_projects
         WHERE generation=$1 ORDER BY gitlab_project_id",
    )
    .bind(&c.generation)
    .fetch_all(pool)
    .await?;
    if rows.iter().any(|r| r.2.is_empty()) {
        return refresh(pool, &c).await;
    }
    Ok(rows
        .into_iter()
        .map(
            |(gitlab_project_id, full_name, default_branch, private)| GitLabRepository {
                gitlab_project_id,
                html_url: format!("{}/{}", c.web_url, full_name),
                full_name,
                default_branch,
                private,
            },
        )
        .collect())
}
