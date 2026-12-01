use std::future::Future;

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use reqwest::Client;
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};

use crate::{
    bot::{
        github_api_headers, github_post, next_github_link, EffectiveReviewPolicy, GITHUB_CLIENT,
    },
    db, github_api, github_jwt,
    retry::{self, RetryConfig},
};

use super::{
    errors::ApiError,
    github_app_credentials,
    rbac::{self, Capability, MinRole},
    AppState,
};

const MAX_SYNC_PAGES: usize = 10;
const MAX_SYNC_REPOSITORIES: usize = 1_000;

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
        .route("/{id}", get(get_repo).put(update_repo).delete(delete_repo))
}

/// GET /api/repos
#[utoipa::path(
    get,
    path = "/api/repos",
    tag = "repos",
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn list_repos(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Viewer).await?;
    let repos = db::repos::list_repos(&state.pool, &access.organization_id).await?;
    Ok(Json(json!(repos)))
}

/// POST /api/repos/sync — fetch all installations + repos from GitHub and
/// store them in the local database.  Returns the number of repos synced.
#[utoipa::path(
    post,
    path = "/api/repos/sync",
    tag = "repos",
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn sync_repos(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Maintainer).await?;
    let (app_id, private_key) = github_app_credentials()
        .ok_or_else(|| ApiError::bad_request("No GitHub App configured"))?;

    let jwt = github_jwt::create_app_jwt(&app_id, &private_key)
        .map_err(|e| ApiError::internal_error(format!("JWT error: {e}")))?;

    let client = GITHUB_CLIENT
        .as_ref()
        .ok_or_else(|| ApiError::internal_error("GitHub API client not available"))?;
    let jwt_headers =
        github_api_headers(&format!("Bearer {jwt}")).map_err(ApiError::internal_error)?;

    let sync_started_at = db::repos::sync_started_at(&state.pool).await?;
    let jwt_headers = &jwt_headers;
    let (installations, incomplete) = list_installations(|url| async move {
        github_json_page(client, jwt_headers, &url, "sync_list_installations").await
    })
    .await?;

    let mut total = 0usize;
    let mut has_reachable_installation = false;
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
                has_reachable_installation = true;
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
        Some(if !has_reachable_installation {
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
    Fut: Future<Output = Result<(Vec<Installation>, Option<String>), ApiError>>,
{
    let mut installations = Vec::new();
    let mut next = Some(github_api::url("/app/installations?per_page=100"));
    for _ in 0..MAX_SYNC_PAGES {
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
    repos: &[Value],
    sync_started_at: DateTime<Utc>,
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

/// Fetches an installation token and its paginated repository list.
/// A missing token returns `None`; a failed page aborts this installation.
async fn installation_repos(
    client: &Client,
    jwt_headers: &HeaderMap,
    inst_id: i64,
) -> Result<Option<(Vec<Value>, bool)>, ApiError> {
    let token_resp: Value = github_post(
        client,
        jwt_headers,
        &github_api::url(&format!("/app/installations/{inst_id}/access_tokens")),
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

    let mut all_repos = Vec::new();
    let mut page_url = Some(github_api::url("/installation/repositories?per_page=100"));

    for _ in 0..MAX_SYNC_PAGES {
        let Some(url) = page_url.take() else { break };
        let (page_data, next_page) = github_json_page::<InstallationRepositories>(
            client,
            &token_headers,
            &url,
            "sync_list_repos",
        )
        .await?;
        page_url = next_page;

        all_repos.extend(page_data.repositories);

        if all_repos.len() >= MAX_SYNC_REPOSITORIES {
            break;
        }
    }
    Ok(Some((all_repos, page_url.is_some())))
}

#[derive(Deserialize)]
struct InstallationRepositories {
    repositories: Vec<Value>,
}

async fn github_json_page<T: DeserializeOwned>(
    client: &Client,
    headers: &HeaderMap,
    url: &str,
    operation: &'static str,
) -> Result<(T, Option<String>), ApiError> {
    let response = retry::github_request(&RetryConfig::api_default(), operation, || {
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
#[utoipa::path(
    get,
    path = "/api/repos/{id}",
    tag = "repos",
    params(("id" = i64, Path, description = "Resource id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn get_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Viewer).await?;
    let repo = db::repos::get_organization_repo(&state.pool, &access.organization_id, id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("Repo {id} not found")))?;
    let policy = EffectiveReviewPolicy::load(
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
#[utoipa::path(
    put,
    path = "/api/repos/{id}",
    tag = "repos",
    params(("id" = i64, Path, description = "Resource id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn update_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateRepoBody>,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_capability(&state, &headers, Capability::RepositoryWrite).await?;
    // Don't persist broken JSON the dashboard could never parse back.
    if body
        .config_json
        .as_deref()
        .is_some_and(|raw| !raw.trim().is_empty() && serde_json::from_str::<Value>(raw).is_err())
    {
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
#[utoipa::path(
    delete,
    path = "/api/repos/{id}",
    tag = "repos",
    params(("id" = i64, Path, description = "Resource id")),
    responses(
        (status = 200, description = "OK"),
        (status = 401, description = "Authentication required"),
    ),
)]
pub(crate) async fn delete_repo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_capability(&state, &headers, Capability::RepositoryWrite).await?;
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
                    1 => (1, crate::github_api::url("/app/installations?page=2")),
                    2 => (2, crate::github_api::url("/app/installations?page=3")),
                    _ => return Err(ApiError::bad_request("page unavailable")),
                };
                Ok((
                    vec![Installation {
                        id,
                        suspended_at: None,
                    }],
                    Some(next),
                ))
            }
        })
        .await
        .unwrap();

        assert!(incomplete);
        assert_eq!(
            requested,
            [
                crate::github_api::url("/app/installations?per_page=100"),
                crate::github_api::url("/app/installations?page=2"),
                crate::github_api::url("/app/installations?page=3"),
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

    #[tokio::test]
    async fn installation_listing_stops_at_page_limit() {
        let mut requests = 0i64;
        let (installations, incomplete) = list_installations(|_| {
            requests += 1;
            let id = requests;
            async move {
                Ok((
                    vec![Installation {
                        id,
                        suspended_at: None,
                    }],
                    Some(crate::github_api::url("/app/installations?page=next")),
                ))
            }
        })
        .await
        .unwrap();

        assert_eq!(requests, 10);
        assert_eq!(installations.len(), 10);
        assert!(incomplete);
    }

    #[tokio::test]
    async fn installation_listing_stops_when_no_next_page_exists() {
        let mut requests = 0;
        let (installations, incomplete) = list_installations(|_| {
            requests += 1;
            async { Ok((Vec::new(), None)) }
        })
        .await
        .unwrap();

        assert_eq!(requests, 1);
        assert!(installations.is_empty());
        assert!(!incomplete);
    }

    #[tokio::test]
    async fn installation_listing_propagates_failure_before_any_results() {
        let result =
            list_installations(|_| async { Err(ApiError::bad_request("page unavailable")) }).await;

        assert!(matches!(
            result,
            Err(ApiError::BadRequest(message)) if message == "page unavailable"
        ));
    }
}
