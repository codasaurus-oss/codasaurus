//! The one authoritative GitHub API base URL.
//!
//! Production always targets `api.github.com`. A runtime-configurable base
//! would be a new outbound-request target, so the override exists only in test
//! builds and is process-wide.

/// Production base. Deliberately not operator-configurable (SSRF stance).
pub(crate) const PRODUCTION_BASE: &str = "https://api.github.com";

#[cfg(test)]
static BASE_OVERRIDE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Test-only override of the single process-wide base. There is deliberately no
/// production equivalent: a user-settable GitHub base is an SSRF foot-gun.
#[cfg(test)]
pub(crate) fn set_base_for_tests(base: &str) {
    BASE_OVERRIDE
        .set(base.to_owned())
        .expect("GitHub API base test override may only be set once");
}

/// Resolve the base used by every GitHub API call in this crate.
pub(crate) fn base() -> &'static str {
    #[cfg(test)]
    {
        if let Some(base) = BASE_OVERRIDE.get() {
            return base.as_str();
        }
    }
    PRODUCTION_BASE
}

/// Join a path onto the resolved base with exactly one separator.
pub(crate) fn url(path: &str) -> String {
    join(base(), path)
}

fn join(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

#[cfg(test)]
mod tests {
    use super::{base, join, url, PRODUCTION_BASE};

    #[test]
    fn production_base_is_pinned() {
        assert_eq!(PRODUCTION_BASE, "https://api.github.com");
    }

    #[test]
    fn github_url_shapes_survive_consolidation() {
        // Publication: create PR review.
        assert_eq!(
            join(PRODUCTION_BASE, "/repos/acme/repo/pulls/7/reviews"),
            "https://api.github.com/repos/acme/repo/pulls/7/reviews"
        );
        // Review listing: paginated query string survives unchanged.
        assert_eq!(
            join(
                PRODUCTION_BASE,
                "/repos/acme/repo/pulls/7/reviews?per_page=100&page=2"
            ),
            "https://api.github.com/repos/acme/repo/pulls/7/reviews?per_page=100&page=2"
        );
        // Installation token exchange.
        assert_eq!(
            join(PRODUCTION_BASE, "/app/installations/99/access_tokens"),
            "https://api.github.com/app/installations/99/access_tokens"
        );
        // PR fetch.
        assert_eq!(
            join(PRODUCTION_BASE, "/repos/acme/repo/pulls/7"),
            "https://api.github.com/repos/acme/repo/pulls/7"
        );
        // File fetch: encoded path plus `ref` query.
        assert_eq!(
            join(
                PRODUCTION_BASE,
                "/repos/acme/repo/contents/src%2Flib.rs?ref=feature"
            ),
            "https://api.github.com/repos/acme/repo/contents/src%2Flib.rs?ref=feature"
        );
        // Trailing base slash and leading path slash never double or drop a separator.
        assert_eq!(
            join("http://127.0.0.1:1/", "/app"),
            "http://127.0.0.1:1/app"
        );
        assert_eq!(join("http://127.0.0.1:1", "app"), "http://127.0.0.1:1/app");
        // url() is backed by the single resolved base, whatever tests set it to.
        assert_eq!(url("/app"), format!("{}/app", base()));
    }
}

/// One loopback GitHub shared by every unit test that needs the base override.
/// The override may be installed only once, so all such tests use this server
/// and differ by repository, installation id or head SHA rather than by base.
#[cfg(test)]
pub(crate) mod test_support {
    use super::set_base_for_tests;
    use serde_json::{json, Value};
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

    pub(crate) struct FakeGitHub {
        pub(crate) log: Arc<Mutex<Vec<(String, String, Value)>>>,
        pub(crate) reviews: Arc<Mutex<Vec<Value>>>,
        pub(crate) fail_next_post: Arc<AtomicBool>,
        pub(crate) fail_next_post_with_500: Arc<AtomicBool>,
        pub(crate) fail_post_without_storing: Arc<AtomicBool>,
        pub(crate) unverified: Arc<Mutex<HashSet<i64>>>,
        pub(crate) pull_request: Arc<Mutex<Option<Value>>>,
        pub(crate) files: Arc<Mutex<Vec<Value>>>,
        next_id: Arc<AtomicI64>,
    }

    static FAKE: std::sync::LazyLock<FakeGitHub> = std::sync::LazyLock::new(|| {
        use axum::{extract::Request, http::StatusCode, response::IntoResponse, Json, Router};

        let fake = FakeGitHub {
            log: Arc::new(Mutex::new(Vec::new())),
            reviews: Arc::new(Mutex::new(Vec::new())),
            fail_next_post: Arc::new(AtomicBool::new(false)),
            fail_next_post_with_500: Arc::new(AtomicBool::new(false)),
            fail_post_without_storing: Arc::new(AtomicBool::new(false)),
            unverified: Arc::new(Mutex::new(HashSet::new())),
            pull_request: Arc::new(Mutex::new(None)),
            files: Arc::new(Mutex::new(Vec::new())),
            next_id: Arc::new(AtomicI64::new(1)),
        };
        let logged = Arc::clone(&fake.log);
        let reviews = Arc::clone(&fake.reviews);
        let fail = Arc::clone(&fake.fail_next_post);
        let fail_with_500 = Arc::clone(&fake.fail_next_post_with_500);
        let fail_without_storing = Arc::clone(&fake.fail_post_without_storing);
        let unverified = Arc::clone(&fake.unverified);
        let pull_request = Arc::clone(&fake.pull_request);
        let files = Arc::clone(&fake.files);
        let next_id = Arc::clone(&fake.next_id);

        let app = Router::new().fallback(move |request: Request| {
            let logged = Arc::clone(&logged);
            let reviews = Arc::clone(&reviews);
            let fail = Arc::clone(&fail);
            let fail_with_500 = Arc::clone(&fail_with_500);
            let fail_without_storing = Arc::clone(&fail_without_storing);
            let unverified = Arc::clone(&unverified);
            let pull_request = Arc::clone(&pull_request);
            let files = Arc::clone(&files);
            let next_id = Arc::clone(&next_id);
            async move {
                let (parts, body) = request.into_parts();
                let method = parts.method.to_string();
                let path = parts.uri.to_string();
                let route = path.split('?').next().unwrap_or(&path).to_string();
                let token_id = parts
                    .headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("Bearer ghs_"))
                    .and_then(|id| id.parse::<i64>().ok());
                let bytes = axum::body::to_bytes(body, 1 << 20)
                    .await
                    .unwrap_or_default();
                let payload: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                logged
                    .lock()
                    .unwrap()
                    .push((method.clone(), path.clone(), payload.clone()));

                if method == "POST"
                    && route.starts_with("/app/installations/")
                    && route.ends_with("/access_tokens")
                {
                    let id = path
                        .trim_start_matches("/app/installations/")
                        .trim_end_matches("/access_tokens")
                        .parse::<i64>()
                        .unwrap_or(0);
                    return Json(json!({ "token": format!("ghs_{id}") })).into_response();
                }
                if method == "GET" && route.starts_with("/app/installations/") {
                    let id = route
                        .trim_start_matches("/app/installations/")
                        .parse::<i64>()
                        .unwrap_or(0);
                    if unverified.lock().unwrap().contains(&id) {
                        return StatusCode::NOT_FOUND.into_response();
                    }
                    return Json(json!({ "id": id, "app_id": 1 })).into_response();
                }
                if method == "GET" && route.starts_with("/installation/repositories") {
                    let id = token_id.unwrap_or(0);
                    return Json(json!({
                        "total_count": 1,
                        "repositories": [{
                            "id": id,
                            "full_name": format!("acme/repo-{id}"),
                            "default_branch": "main",
                            "private": false,
                        }]
                    }))
                    .into_response();
                }
                if method == "GET" && route.contains("/check-runs") {
                    return Json(json!({ "total_count": 0, "check_runs": [] })).into_response();
                }
                if method == "GET" && route.ends_with("/reviews") {
                    return Json(reviews.lock().unwrap().clone()).into_response();
                }
                if method == "POST" && route.ends_with("/reviews") {
                    if fail_without_storing.swap(false, Ordering::SeqCst) {
                        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                    }
                    let mut review = payload;
                    let id = next_id.fetch_add(1, Ordering::SeqCst);
                    review["id"] = json!(id);
                    reviews.lock().unwrap().push(review);
                    if fail_with_500.swap(false, Ordering::SeqCst) {
                        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                    }
                    if fail.swap(false, Ordering::SeqCst) {
                        return StatusCode::BAD_GATEWAY.into_response();
                    }
                    return Json(json!({ "id": id })).into_response();
                }
                if method == "GET" && route.contains("/contents/") {
                    return StatusCode::NOT_FOUND.into_response();
                }
                if method == "GET" && route.contains("/files") {
                    return Json(files.lock().unwrap().clone()).into_response();
                }
                let pull_fetch = route
                    .split("/pulls/")
                    .nth(1)
                    .is_some_and(|tail| tail.parse::<i64>().is_ok());
                if method == "GET" && pull_fetch {
                    if let Some(pr) = pull_request.lock().unwrap().clone() {
                        return Json(pr).into_response();
                    }
                }
                if method == "GET" {
                    return Json(Vec::<Value>::new()).into_response();
                }
                if method == "POST" || method == "PATCH" || method == "PUT" {
                    return Json(json!({ "id": next_id.fetch_add(1, Ordering::SeqCst) }))
                        .into_response();
                }
                StatusCode::NOT_FOUND.into_response()
            }
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("fake GitHub listener");
        listener
            .set_nonblocking(true)
            .expect("fake GitHub listener nonblocking");
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("fake GitHub runtime");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        set_base_for_tests(&base);
        fake
    });

    pub(crate) fn fake() -> &'static FakeGitHub {
        &FAKE
    }

    impl FakeGitHub {
        pub(crate) fn review_posts(&self) -> Vec<Value> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .filter(|(method, path, _)| {
                    method == "POST" && path.split('?').next().unwrap_or(path).ends_with("/reviews")
                })
                .map(|(_, _, body)| body.clone())
                .collect()
        }

        pub(crate) fn reset(&self) {
            self.log.lock().unwrap().clear();
            self.reviews.lock().unwrap().clear();
            self.fail_next_post.store(false, Ordering::SeqCst);
            self.fail_next_post_with_500.store(false, Ordering::SeqCst);
            self.fail_post_without_storing
                .store(false, Ordering::SeqCst);
            *self.pull_request.lock().unwrap() = None;
            self.files.lock().unwrap().clear();
            self.unverified.lock().unwrap().clear();
        }
    }
}
