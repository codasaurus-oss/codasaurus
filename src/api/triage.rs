use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::{
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::errors::ApiError;
use super::rbac::{require_organization, role_rank, MinRole};
use super::AppState;
use crate::bot::{
    exchange_installation_token, github_api_headers, github_get, github_post, GITHUB_CLIENT,
};
use crate::db::reviews::{list_triage, TriageReview, TriageState};
use crate::db::{self, models::Review};
use crate::retry::RetryConfig;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct TriageParams {
    repo_id: Option<i64>,
    state: Option<TriageState>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct TriagePage {
    reviews: Vec<TriageReview>,
    has_more: bool,
}

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(triage))
        .route("/{id}/github", get(github_state))
        .route("/{id}/reviewers", post(request_reviewer))
}

/// Latest recorded review per pull request for the last 30 days.
#[utoipa::path(get, path = "/api/triage", tag = "reviews", params(TriageParams),
    responses((status = 200, description = "Workspace review triage", body = TriagePage),
              (status = 401, description = "Authentication required")))]
pub(crate) async fn triage(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<TriageParams>,
) -> Result<Json<TriagePage>, ApiError> {
    let access = require_organization(&state.pool, &headers, MinRole::Viewer).await?;
    let limit = params.limit.unwrap_or(25).clamp(1, 100);
    let offset = params.offset.unwrap_or(0).max(0);
    let mut reviews = list_triage(
        &state.pool,
        &access.organization_id,
        params.repo_id,
        params.state,
        limit + 1,
        offset,
    )
    .await?;
    let has_more = reviews.len() > limit as usize;
    reviews.truncate(limit as usize);
    Ok(Json(TriagePage { reviews, has_more }))
}

#[derive(Deserialize)]
struct GithubPullRequest {
    state: String,
    merged: bool,
    draft: bool,
    mergeable: Option<bool>,
    head: GithubHead,
    base: GithubBase,
    user: Option<GithubUser>,
    requested_reviewers: Vec<GithubUser>,
}

impl GithubPullRequest {
    fn accepts_reviewers(&self) -> bool {
        self.state == "open" && !self.draft && !self.merged
    }

    fn should_request_reviewer(&self, login: &str, head_sha: &str) -> Result<bool, ApiError> {
        if !self.accepts_reviewers() {
            return Err(ApiError::bad_request(
                "Reviewers can only be requested on open pull requests that are ready for review",
            ));
        }
        if self.head.sha != head_sha {
            return Err(ApiError::bad_request(
                "The pull request changed. Refresh its GitHub status and try again",
            ));
        }
        if self
            .user
            .as_ref()
            .is_some_and(|user| user.login.eq_ignore_ascii_case(login))
        {
            return Err(ApiError::bad_request(
                "The pull request author cannot review their own changes",
            ));
        }
        Ok(!self
            .requested_reviewers
            .iter()
            .any(|user| user.login.eq_ignore_ascii_case(login)))
    }
}

#[derive(Deserialize)]
struct GithubHead {
    sha: String,
}

#[derive(Deserialize)]
struct GithubBase {
    repo: GithubRepository,
}

#[derive(Deserialize)]
struct GithubRepository {
    id: i64,
}

#[derive(Deserialize)]
struct GithubUser {
    login: String,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct GithubTriageState {
    state: String,
    draft: bool,
    mergeable: Option<bool>,
    head_sha: String,
    review_matches_head: Option<bool>,
    requested_reviewers: Vec<String>,
    can_request_reviewer: bool,
}

struct GithubReview {
    review: Review,
    url: reqwest::Url,
    client: &'static reqwest::Client,
    headers: HeaderMap,
    pull: GithubPullRequest,
}

async fn github_review(
    state: &AppState,
    organization_id: &str,
    id: i64,
    write: bool,
) -> Result<GithubReview, ApiError> {
    let review = db::reviews::get_review_with_repo(&state.pool, organization_id, id)
        .await?
        .ok_or_else(|| ApiError::not_found("Review not found"))?
        .review;
    let repo = db::repos::get_organization_repo(&state.pool, organization_id, review.repo_id)
        .await?
        .ok_or_else(|| ApiError::not_found("Repository not found"))?;
    let github_id = repo.github_id.filter(|id| *id > 0).ok_or_else(|| {
        ApiError::bad_request("Sync this repository to verify its GitHub identity")
    })?;
    if repo.installation_status.as_deref() != Some("active") || repo.installation_id <= 0 {
        return Err(ApiError::bad_request(
            "This repository has no active GitHub App installation",
        ));
    }

    let (app_id, key) = super::github_app_credentials(&state.pool)
        .await
        .ok_or_else(|| ApiError::bad_request("GitHub App is not configured"))?;
    let scope = serde_json::json!({
        "repository_ids": [github_id],
        "permissions": { "pull_requests": if write { "write" } else { "read" } }
    });
    let token = exchange_installation_token(&app_id, &key, repo.installation_id, Some(&scope))
        .await
        .map_err(github_error)?;
    let headers = github_api_headers(&format!("Bearer {token}")).map_err(github_error)?;
    let client = GITHUB_CLIENT
        .as_ref()
        .ok_or_else(|| ApiError::internal("GitHub client unavailable"))?;
    let mut url =
        reqwest::Url::parse(&crate::github_api::url("/")).map_err(ApiError::internal_error)?;
    url.path_segments_mut()
        .map_err(|()| ApiError::internal("Invalid GitHub API URL"))?
        .extend([
            "repos",
            &repo.owner,
            &repo.name,
            "pulls",
            &review.pr_number.to_string(),
        ]);
    let pull: GithubPullRequest = github_get(
        client,
        &headers,
        url.as_str(),
        "triage_github_state",
        &RetryConfig::quick(),
    )
    .await
    .map_err(github_error)?;
    if pull.base.repo.id != github_id {
        return Err(ApiError::bad_request(
            "GitHub returned a different repository. Sync repositories and try again.",
        ));
    }
    Ok(GithubReview {
        review,
        url,
        client,
        headers,
        pull,
    })
}

fn github_error(err: impl std::fmt::Display) -> ApiError {
    tracing::warn!(error = %err, "triage GitHub request failed");
    ApiError::internal("GitHub request failed. Check the installation permissions and try again.")
}

#[utoipa::path(get, path = "/api/triage/{id}/github", tag = "reviews",
    params(("id" = i64, Path, description = "Codasaurus review ID")),
    responses((status = 200, description = "Current GitHub PR state", body = GithubTriageState)))]
pub(crate) async fn github_state(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<GithubTriageState>, ApiError> {
    let access = require_organization(&state.pool, &headers, MinRole::Viewer).await?;
    let context = github_review(&state, &access.organization_id, id, false).await?;
    let pull = context.pull;
    let can_request_reviewer =
        role_rank(&access.user.role) >= role_rank("maintainer") && pull.accepts_reviewers();
    Ok(Json(GithubTriageState {
        state: if pull.merged {
            "merged".into()
        } else {
            pull.state
        },
        draft: pull.draft,
        mergeable: pull.mergeable,
        review_matches_head: context
            .review
            .pr_head_sha
            .as_deref()
            .filter(|sha| !sha.is_empty())
            .map(|sha| sha == pull.head.sha),
        head_sha: pull.head.sha,
        requested_reviewers: pull
            .requested_reviewers
            .into_iter()
            .map(|user| user.login)
            .collect(),
        can_request_reviewer,
    }))
}

#[derive(Deserialize, ToSchema)]
pub(crate) struct RequestReviewer {
    login: String,
    head_sha: String,
}

fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[utoipa::path(post, path = "/api/triage/{id}/reviewers", tag = "reviews",
    params(("id" = i64, Path, description = "Codasaurus review ID")),
    request_body = RequestReviewer,
    responses((status = 204, description = "Reviewer requested")))]
pub(crate) async fn request_reviewer(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<RequestReviewer>,
) -> Result<axum::http::StatusCode, ApiError> {
    let access = require_organization(&state.pool, &headers, MinRole::Maintainer).await?;
    let login = body.login.trim();
    if !valid_login(login) {
        return Err(ApiError::bad_request("Enter a GitHub username"));
    }
    let mut context = github_review(&state, &access.organization_id, id, true).await?;
    if !context
        .pull
        .should_request_reviewer(login, &body.head_sha)?
    {
        return Ok(axum::http::StatusCode::NO_CONTENT);
    }

    context
        .url
        .path_segments_mut()
        .map_err(|()| ApiError::internal("Invalid GitHub API URL"))?
        .push("requested_reviewers");
    let _: serde_json::Value = github_post(
        context.client,
        &context.headers,
        context.url.as_str(),
        Some(&serde_json::json!({ "reviewers": [login] })),
        "triage_request_reviewer",
        &RetryConfig {
            max_retries: 0,
            base_delay_ms: 0,
        },
    )
    .await
    .map_err(|err| {
        if err
            .downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::status)
            == Some(reqwest::StatusCode::UNPROCESSABLE_ENTITY)
        {
            ApiError::bad_request(
                "GitHub could not request that reviewer. Check their repository access.",
            )
        } else {
            github_error(err)
        }
    })?;
    db::audit::log_organization_event(
        &state.pool,
        &access.organization_id,
        "review.reviewer_requested",
        &access.user.email,
        "review",
        Some(id),
    )
    .await;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewer_requests_require_current_open_head_and_skip_existing_requests() {
        let mut pull: GithubPullRequest = serde_json::from_value(serde_json::json!({
            "state": "open",
            "draft": false,
            "merged": false,
            "mergeable": null,
            "head": { "sha": "current" },
            "base": { "repo": { "id": 42 } },
            "user": { "login": "Author" },
            "requested_reviewers": [{ "login": "Reviewer" }]
        }))
        .unwrap();

        assert!(pull
            .should_request_reviewer("new-reviewer", "current")
            .unwrap());
        assert!(!pull.should_request_reviewer("reviewer", "current").unwrap());
        assert!(pull.should_request_reviewer("author", "current").is_err());
        assert!(pull.should_request_reviewer("new-reviewer", "old").is_err());
        pull.draft = true;
        assert!(pull
            .should_request_reviewer("new-reviewer", "current")
            .is_err());
        pull.draft = false;
        pull.state = "closed".into();
        assert!(pull
            .should_request_reviewer("new-reviewer", "current")
            .is_err());
    }
}
