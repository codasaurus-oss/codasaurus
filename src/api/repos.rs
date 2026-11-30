use axum::extract::{Path, State};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::bot::{github_api_headers, github_post, next_github_link, GITHUB_CLIENT};
use crate::db;
use crate::retry::RetryConfig;

use super::errors::ApiError;
use super::AppState;

#[derive(Deserialize)]
pub struct UpdateRepoBody {
    pub config_json: Option<String>,
    pub active: Option<bool>,
    /// Manual override; GitHub sync no longer overwrites it.
    pub default_branch: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_repos))
        .route("/sync", post(sync_repos))
        .route("/{id}", get(get_repo))
        .route("/{id}", put(update_repo))
        .route("/{id}", delete(delete_repo))
}

/// GET /api/repos
#[utoipa::path(get, path = "/api/repos", tag = "repos", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn list_repos(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access =
        super::rbac::require_organization(&state.pool, &headers, super::rbac::MinRole::Viewer)
            .await?;
    let repos = db::repos::list_repos(&state.pool, &access.organization_id).await?;
    Ok(Json(json!(repos)))
}

/// POST /api/repos/sync — fetch all installations + repos from GitHub and
/// store them in the local database.  Returns the number of repos synced.
#[utoipa::path(post, path = "/api/repos/sync", tag = "repos", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn sync_repos(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access =
        super::rbac::require_organization(&state.pool, &headers, super::rbac::MinRole::Maintainer)
            .await?;
    let (app_id, private_key) = super::github_app_credentials(&state.pool)
        .await
        .ok_or_else(|| ApiError::bad_request("No GitHub App configured"))?;

    let jwt = crate::github_jwt::create_app_jwt(&app_id, &private_key)
        .map_err(|e| ApiError::internal_error(format!("JWT error: {e}")))?;

    let client = GITHUB_CLIENT
        .as_ref()
        .ok_or_else(|| ApiError::internal_error("GitHub API client not available"))?;
    let jwt_auth = format!("Bearer {jwt}");
    let jwt_headers = github_api_headers(&jwt_auth).map_err(ApiError::internal_error)?;

    let sync_started_at = db::repos::sync_started_at(&state.pool).await?;
    let jwt_headers = &jwt_headers;
    let (installations, incomplete) = list_installations(|url| async move {
        github_json_page(client, jwt_headers, &url, "sync_list_installations").await
    })
    .await?;

    let mut total = 0usize;
    let mut reachable_installations = 0;
    let mut unavailable = incomplete;
    let mut repository_conflict = false;
    for installation in &installations {
        if installation.suspended_at.is_some()
            || !db::installations::claim_for_organization(
                &state.pool,
                &access.organization_id,
                installation.id,
            )
            .await?
        {
            unavailable = true;
            continue;
        }
        match installation_repos(client, jwt_headers, installation.id).await {
            Ok(Some((repos, has_more))) => {
                reachable_installations += 1;
                unavailable |= has_more;
                let (synced, conflict) = sync_installation_repos(
                    &state,
                    &access.organization_id,
                    installation.id,
                    &repos,
                    sync_started_at,
                )
                .await?;
                total += synced;
                repository_conflict |= conflict;
            }
            Ok(None) => unavailable = true,
            Err(error) => {
                tracing::warn!(
                    installation_id = installation.id,
                    ?error,
                    "could not sync GitHub installation"
                );
                unavailable = true;
            }
        }
    }

    let reason = if repository_conflict {
        Some("repository_conflict")
    } else if installations.is_empty() {
        Some("no_installations")
    } else if unavailable {
        Some(if reachable_installations == 0 {
            "installations_unavailable"
        } else {
            "partial_sync"
        })
    } else if total == 0 {
        Some("no_repositories")
    } else {
        None
    };
    Ok(Json(
        json!({ "status": "ok", "synced": total, "reason": reason }),
    ))
}

#[derive(Deserialize)]
struct Installation {
    id: i64,
    suspended_at: Option<String>,
}

async fn list_installations<Fut>(
    mut fetch_page: impl FnMut(String) -> Fut,
) -> Result<(Vec<Installation>, bool), ApiError>
where
    Fut: std::future::Future<Output = Result<(Vec<Installation>, Option<String>), ApiError>>,
{
    let mut installations = Vec::new();
    let mut next = Some("https://api.github.com/app/installations?per_page=100".to_owned());
    for _ in 0..10 {
        let Some(url) = next.take() else { break };
        match fetch_page(url).await {
            Ok((page, next_page)) => {
                installations.extend(page);
                next = next_page;
            }
            Err(error) if installations.is_empty() => return Err(error),
            Err(error) => {
                tracing::warn!(?error, "could not read all GitHub installation pages");
                return Ok((installations, true));
            }
        }
    }
    Ok((installations, next.is_some()))
}

async fn sync_installation_repos(
    state: &AppState,
    organization_id: &str,
    inst_id: i64,
    repos: &[serde_json::Value],
    sync_started_at: chrono::DateTime<chrono::Utc>,
) -> Result<(usize, bool), ApiError> {
    let creates: Vec<db::models::RepoCreate> = repos
        .iter()
        .filter_map(|repo| {
            let full_name = repo["full_name"].as_str()?;
            let (owner, name) = full_name.split_once('/')?;
            let github_id = repo["id"].as_i64().filter(|id| *id > 0)?;
            Some(db::models::RepoCreate {
                github_id: Some(github_id),
                full_name: full_name.to_string(),
                owner: owner.to_string(),
                name: name.to_string(),
                default_branch: repo["default_branch"].as_str().map(str::to_string),
                installation_id: inst_id,
                private: repo["private"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    let synced = db::repos::upsert_repos(&state.pool, organization_id, &creates, sync_started_at)
        .await?
        .try_into()
        .unwrap_or(usize::MAX);
    Ok((synced, synced < creates.len()))
}

/// Installation token + paged repo list. `None` when this installation
/// yields no usable token (already logged); the sync moves on.
async fn installation_repos(
    client: &reqwest::Client,
    jwt_headers: &axum::http::HeaderMap,
    inst_id: i64,
) -> Result<Option<(Vec<serde_json::Value>, bool)>, ApiError> {
    let token_resp: serde_json::Value = github_post(
        client,
        jwt_headers,
        &format!("https://api.github.com/app/installations/{inst_id}/access_tokens"),
        None,
        "sync_installation_token",
        &RetryConfig::api_default(),
    )
    .await
    .map_err(|e| ApiError::upstream("Could not obtain a GitHub installation token", e))?;

    let Some(token) = token_resp["token"].as_str() else {
        return Ok(None);
    };
    let token_headers =
        github_api_headers(&format!("Bearer {token}")).map_err(ApiError::internal_error)?;

    let mut all_repos: Vec<serde_json::Value> = Vec::new();
    let mut page_url: Option<String> =
        Some("https://api.github.com/installation/repositories?per_page=100".into());
    let mut pages = 0u32;

    while let Some(url) = page_url.take() {
        pages += 1;
        let (page_data, next_page) = github_json_page::<InstallationRepositories>(
            client,
            &token_headers,
            &url,
            "sync_list_repos",
        )
        .await?;
        page_url = next_page;

        all_repos.extend(page_data.repositories);

        if pages >= 10 || all_repos.len() >= 1000 {
            break;
        }
    }
    Ok(Some((all_repos, page_url.is_some())))
}

#[derive(Deserialize)]
struct InstallationRepositories {
    repositories: Vec<serde_json::Value>,
}

async fn github_json_page<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    headers: &axum::http::HeaderMap,
    url: &str,
    operation: &'static str,
) -> Result<(T, Option<String>), ApiError> {
    let response = crate::retry::github_request(&RetryConfig::api_default(), operation, || {
        client.get(url).headers(headers.clone())
    })
    .await
    .map_err(|error| ApiError::upstream("GitHub request failed", error))?;
    let next = next_github_link(response.headers());
    let data = response
        .json()
        .await
        .map_err(|error| ApiError::upstream("GitHub returned an unexpected response", error))?;
    Ok((data, next))
}

/// GET /api/repos/:id
#[utoipa::path(get, path = "/api/repos/{id}", tag = "repos", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn get_repo(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access =
        super::rbac::require_organization(&state.pool, &headers, super::rbac::MinRole::Viewer)
            .await?;
    let repo = db::repos::get_organization_repo(&state.pool, &access.organization_id, id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("Repo {id} not found")))?;
    let policy = crate::bot::EffectiveReviewPolicy::load(
        Some(&state.pool),
        &access.organization_id,
        Some(&repo),
        Default::default(),
    )
    .await?;
    let mut payload = serde_json::to_value(repo).map_err(|error| {
        tracing::error!(%error, "could not serialize repository");
        ApiError::internal("Could not serialize repository")
    })?;
    payload["effective_policy"] = policy.preview();
    Ok(Json(payload))
}

/// PUT /api/repos/:id
#[utoipa::path(put, path = "/api/repos/{id}", tag = "repos", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn update_repo(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateRepoBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access =
        super::rbac::require_capability(&state, &headers, super::rbac::Capability::RepositoryWrite)
            .await?;
    // Don't persist broken JSON the dashboard could never parse back.
    if body.config_json.as_deref().is_some_and(|raw| {
        !raw.trim().is_empty() && serde_json::from_str::<serde_json::Value>(raw).is_err()
    }) {
        return Err(ApiError::bad_request("config_json must be valid JSON"));
    }
    if body
        .default_branch
        .as_deref()
        .is_some_and(|branch| branch.trim().is_empty())
    {
        return Err(ApiError::bad_request("default_branch must not be empty"));
    }
    if body.config_json.is_none() && body.active.is_none() && body.default_branch.is_none() {
        return Err(ApiError::bad_request(
            "Provide at least one repository setting",
        ));
    }
    if !db::repos::update_repo(
        &state.pool,
        &access.organization_id,
        id,
        body.config_json.as_deref(),
        body.active,
        body.default_branch.as_deref(),
    )
    .await?
    {
        return Err(ApiError::not_found(format!("Repo {id} not found")));
    }
    Ok(Json(json!({ "status": "ok" })))
}

/// DELETE /api/repos/:id
#[utoipa::path(delete, path = "/api/repos/{id}", tag = "repos", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn delete_repo(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let access =
        super::rbac::require_capability(&state, &headers, super::rbac::Capability::RepositoryWrite)
            .await?;
    if !db::repos::delete_repo(&state.pool, &access.organization_id, id).await? {
        return Err(ApiError::not_found(format!("Repo {id} not found")));
    }
    Ok(Json(json!({ "status": "ok" })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn follows_installation_pages_and_keeps_results_when_a_later_page_fails() {
        let mut requested = Vec::new();
        let (installations, incomplete) = list_installations(|url| {
            requested.push(url);
            let page = requested.len();
            async move {
                let (id, next) = match page {
                    1 => (1, "https://api.github.com/app/installations?page=2"),
                    2 => (2, "https://api.github.com/app/installations?page=3"),
                    _ => return Err(ApiError::bad_request("page unavailable")),
                };
                Ok((
                    vec![Installation {
                        id,
                        suspended_at: None,
                    }],
                    Some(next.into()),
                ))
            }
        })
        .await
        .unwrap();

        assert!(incomplete);
        assert_eq!(
            requested,
            [
                "https://api.github.com/app/installations?per_page=100",
                "https://api.github.com/app/installations?page=2",
                "https://api.github.com/app/installations?page=3",
            ]
        );
        assert_eq!(
            installations
                .into_iter()
                .map(|install| install.id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
    }
}
