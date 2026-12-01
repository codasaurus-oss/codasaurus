use std::collections::{BTreeMap, BTreeSet};

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::Response,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{db, learning::store::LearningStore};

use super::{
    errors::ApiError,
    rbac::{self, Capability, MinRole},
    AppState,
};

#[derive(Deserialize, Default)]
pub struct ListReviewsParams {
    pub repo_id: Option<i64>,
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Deserialize)]
pub struct DismissBody {
    pub fingerprint: String,
    pub detector: Option<String>,
    pub file: Option<String>,
    pub message: Option<String>,
    pub pr_number: Option<i64>,
    pub repo: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_reviews))
        .route("/{id}", get(get_review))
        .route("/{id}/findings", get(get_review_findings))
        .route("/{id}/sarif", get(get_review_sarif))
        .route("/dismiss", post(dismiss_finding))
}

/// GET /api/reviews
#[utoipa::path(get, path = "/api/reviews", tag = "reviews", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn list_reviews(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<ListReviewsParams>,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_organization(&state.pool, &headers, MinRole::Viewer).await?;

    let limit = params.limit.unwrap_or(20).clamp(1, 200);
    let offset = params.offset.unwrap_or(0).max(0);
    let repo_id = params.repo_id;
    let status = params.status.as_deref();

    let (reviews, total) = tokio::join!(
        db::reviews::list_reviews(
            &state.pool,
            &access.organization_id,
            repo_id,
            status,
            limit,
            offset
        ),
        db::reviews::count_reviews(&state.pool, &access.organization_id, repo_id, status),
    );
    let reviews = reviews?;
    let total = total?;
    let total_pages = total / limit + i64::from(total % limit != 0);

    let enriched = reviews
        .into_iter()
        .map(|row| {
            let mut review = serde_json::to_value(row.review).unwrap_or_default();
            if let Some(object) = review.as_object_mut() {
                let repo_name = json!(row.repo_full_name);
                object.insert("repo_name".into(), repo_name.clone());
                object.insert("repo_full_name".into(), repo_name);
            }
            review
        })
        .collect();

    Ok(Json(Value::Object(Map::from_iter([
        ("reviews".into(), Value::Array(enriched)),
        ("total".into(), json!(total)),
        ("total_pages".into(), json!(total_pages)),
        ("limit".into(), json!(limit)),
        ("offset".into(), json!(offset)),
    ]))))
}

/// GET /api/reviews/:id
#[utoipa::path(get, path = "/api/reviews/{id}", tag = "reviews", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn get_review(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let (access, detail) = rbac::require_review_read(&state, &headers, id).await?;
    let findings = read_findings_for_response(&state.pool, &access.organization_id, id).await?;
    let review = detail.review;
    let effective_policy = match review.policy_revision.as_deref() {
        Some(revision) => Some(
            db::reviews::get_policy_revision(&state.pool, &access.organization_id, revision)
                .await?,
        ),
        None => None,
    };

    let mut by_severity: BTreeMap<&str, i64> = BTreeMap::new();
    let mut by_detector: BTreeMap<&str, i64> = BTreeMap::new();
    let mut files = BTreeSet::new();

    for finding in &findings {
        files.insert(finding.file_path.as_str());
        *by_severity.entry(finding.severity.as_str()).or_default() += 1;
        *by_detector.entry(finding.detector.as_str()).or_default() += 1;
    }

    let duration_secs = match (review.started_at, review.completed_at) {
        (Some(started), Some(completed)) => Some((completed - started).num_seconds().max(0)),
        _ => None,
    };

    let summary = Map::from_iter([
        ("finding_count".into(), json!(findings.len())),
        ("file_count".into(), json!(files.len())),
        ("by_severity".into(), json!(by_severity)),
        ("by_detector".into(), json!(by_detector)),
        ("duration_secs".into(), json!(duration_secs)),
    ]);

    let mut review_value = serde_json::to_value(&review).unwrap_or_default();
    if let Some(object) = review_value.as_object_mut() {
        object.insert(
            "repo_full_name".into(),
            Value::String(detail.repo_full_name),
        );
        object.extend(summary.clone());
    }

    Ok(Json(Value::Object(Map::from_iter([
        ("review".into(), review_value),
        ("effective_policy".into(), json!(effective_policy)),
        ("findings".into(), json!(findings)),
        ("summary".into(), Value::Object(summary)),
    ]))))
}

/// GET /api/reviews/:id/findings
#[utoipa::path(get, path = "/api/reviews/{id}/findings", tag = "reviews", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn get_review_findings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let (access, _) = rbac::require_review_read(&state, &headers, id).await?;

    let findings = read_findings_for_response(&state.pool, &access.organization_id, id).await?;

    let total_findings = findings.len();
    let mut grouped: BTreeMap<String, Vec<db::Finding>> = BTreeMap::new();

    for finding in findings {
        grouped
            .entry(finding.file_path.clone())
            .or_default()
            .push(finding);
    }

    Ok(Json(json!({
        "review_id": id,
        "findings_by_file": grouped,
        "total_findings": total_findings,
    })))
}

/// GET /api/reviews/:id/sarif — SARIF 2.1.0 export for external tooling (e.g. GitHub code scanning).
#[utoipa::path(get, path = "/api/reviews/{id}/sarif", tag = "reviews", params(("id" = i64, Path, description = "Resource id")), responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn get_review_sarif(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let (access, detail) = rbac::require_review_read(&state, &headers, id).await?;
    let findings = read_findings_for_response(&state.pool, &access.organization_id, id).await?;
    let review = detail.review;
    let repo_full_name = detail.repo_full_name;

    let commit_sha = review.pr_head_sha.unwrap_or_default();
    let sarif =
        crate::detectors::sarif::db_findings_to_sarif(&findings, &repo_full_name, &commit_sha);

    Response::builder()
        .header("content-type", "application/sarif+json")
        .body(Body::from(serde_json::to_vec(&sarif).unwrap_or_default()))
        .map_err(ApiError::internal_error)
}

async fn read_findings_for_response(
    pool: &db::DbPool,
    organization_id: &str,
    review_id: i64,
) -> Result<Vec<db::Finding>, ApiError> {
    let mut findings =
        db::reviews::get_organization_findings(pool, organization_id, review_id).await?;
    for finding in &mut findings {
        // Older review rows may contain model output saved before write-time redaction.
        if let Some(rationale) = finding.judge_rationale.as_mut() {
            *rationale = crate::bot::markdown::redact_secrets(rationale);
        }
    }
    Ok(findings)
}

/// POST /api/reviews/dismiss — dismiss a finding into the learning store
#[utoipa::path(post, path = "/api/reviews/dismiss", tag = "reviews", responses((status = 200, description = "OK"), (status = 401, description = "Authentication required")))]
pub(crate) async fn dismiss_finding(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<DismissBody>,
) -> Result<Json<Value>, ApiError> {
    let access = rbac::require_capability(&state, &headers, Capability::ReviewWrite).await?;

    let stored_fingerprint = body.fingerprint.trim();
    let fp = stored_fingerprint
        .rsplit_once(':')
        .map_or(stored_fingerprint, |(_, suffix)| suffix);
    if fp.len() < 8 {
        return Err(ApiError::bad_request("fingerprint too short"));
    }

    let delegated_finding = if access.user.role == "viewer" {
        let repo = body
            .repo
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("A repository is required"))?;
        let finding = crate::db::db_fetch_optional!(
            &state.pool,
            (String, String, i64),
            "SELECT f.detector, f.file_path, r.pr_number
             FROM findings f
             JOIN reviews r ON r.organization_id = f.organization_id AND r.id = f.review_id
             JOIN repos p ON p.organization_id = r.organization_id AND p.id = r.repo_id
             WHERE f.organization_id = ?::text::uuid AND p.full_name = ? AND f.fingerprint = ?
             ORDER BY r.id DESC LIMIT 1",
            &access.organization_id,
            repo,
            stored_fingerprint
        )?;
        Some(finding.ok_or_else(|| ApiError::not_found("Finding not found"))?)
    } else {
        None
    };

    let (detector, file, pr_number) = if let Some((detector, file, pr)) = &delegated_finding {
        (detector.as_str(), file.as_str(), Some(*pr))
    } else {
        (
            body.detector.as_deref().unwrap_or("manual"),
            body.file.as_deref().unwrap_or(""),
            body.pr_number,
        )
    };

    let store = LearningStore::for_organization(&state.pool, &access.organization_id);
    store
        .dismiss_fingerprint_for_repo(
            fp,
            detector,
            file,
            body.message.as_deref().unwrap_or("dismissed via dashboard"),
            body.repo.as_deref(),
            pr_number,
            Some(access.user.email.as_str()),
            true, // dashboard dismissal is a trusted moderation action
        )
        .await
        .map_err(ApiError::internal_error)?;
    Ok(Json(json!({ "status": "ok", "fingerprint": fp })))
}
