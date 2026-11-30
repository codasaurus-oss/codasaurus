//! Signed ZITADEL Actions v2 account lifecycle events.

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;

use super::{errors::ApiError, AppState};
use crate::db::{
    identities::{record_provider_account_status, ProviderAccountStatus},
    DbPool,
};

const SIGNATURE_WINDOW_SECS: u64 = 300;

#[derive(Deserialize)]
struct AccountEvent {
    #[serde(rename = "aggregateID")]
    subject: String,
    #[serde(rename = "aggregateType")]
    aggregate_type: String,
    event_type: String,
    sequence: i64,
}

#[utoipa::path(post, path = "/api/auth/zitadel/events", tag = "auth",
    responses((status = 204, description = "Signed provider event accepted"),
              (status = 401, description = "Invalid signature")))]
pub(super) async fn receive_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let key = std::env::var("CODASAURUS_ZITADEL_EVENT_KEY")
        .ok()
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| ApiError::not_found("ZITADEL events are unavailable"))?;
    let config = crate::oidc::OidcConfig::from_config(&state.pool)
        .await
        .ok_or_else(|| ApiError::not_found("ZITADEL events are unavailable"))?;
    apply_event(
        &state.pool,
        &config.issuer,
        &key,
        &headers,
        &body,
        chrono::Utc::now().timestamp(),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn apply_event(
    pool: &DbPool,
    issuer: &str,
    key: &str,
    headers: &HeaderMap,
    body: &[u8],
    now: i64,
) -> Result<(), ApiError> {
    let signature = headers
        .get("zitadel-signature")
        .and_then(|header| header.to_str().ok());
    if !signature.is_some_and(|signature| verify_signature(key, signature, body, now)) {
        return Err(ApiError::unauthorized("Invalid ZITADEL signature"));
    }
    let event: AccountEvent =
        serde_json::from_slice(body).map_err(|_| ApiError::bad_request("Invalid ZITADEL event"))?;
    let status = match (event.aggregate_type.as_str(), event.event_type.as_str()) {
        ("user", "user.deactivated") => ProviderAccountStatus::Inactive,
        ("user", "user.reactivated") => ProviderAccountStatus::Active,
        ("user", "user.removed") => ProviderAccountStatus::Removed,
        _ => return Ok(()),
    };
    if event.sequence <= 0 || event.subject.trim().is_empty() || event.subject.len() > 255 {
        return Err(ApiError::bad_request("Invalid ZITADEL account event"));
    }
    record_provider_account_status(pool, issuer, &event.subject, event.sequence, status).await?;
    Ok(())
}

fn verify_signature(key: &str, header: &str, body: &[u8], now: i64) -> bool {
    let fields = header
        .split(',')
        .filter_map(|field| field.trim().split_once('='));
    let mut timestamps = fields
        .clone()
        .filter_map(|(name, value)| (name == "t").then_some(value));
    let Some(timestamp) = timestamps
        .next()
        .and_then(|value| value.parse::<i64>().ok())
    else {
        return false;
    };
    if timestamps.next().is_some() || timestamp.abs_diff(now) > SIGNATURE_WINDOW_SECS {
        return false;
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key.as_bytes()) else {
        return false;
    };
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    fields
        .filter_map(|(name, value)| (name == "v1" && value.len() == 64).then_some(value))
        .filter_map(|value| hex::decode(value).ok())
        .any(|signature| mac.clone().verify_slice(&signature).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{self, identities::resolve_oidc_sign_in, sessions};

    fn event(subject: &str, name: &str, sequence: i64, timestamp: i64) -> (HeaderMap, Vec<u8>) {
        let body = serde_json::to_vec(&serde_json::json!({
            "aggregateID": subject, "aggregateType": "user",
            "event_type": name, "sequence": sequence,
        }))
        .unwrap();
        let mut mac = Hmac::<Sha256>::new_from_slice(b"fixture-key").unwrap();
        mac.update(format!("{timestamp}.").as_bytes());
        mac.update(&body);
        let mut headers = HeaderMap::new();
        headers.insert(
            "zitadel-signature",
            format!(
                "t={timestamp},v1={}",
                hex::encode(mac.finalize().into_bytes())
            )
            .parse()
            .unwrap(),
        );
        (headers, body)
    }

    #[tokio::test]
    async fn signed_lifecycle_events_revoke_only_the_linked_identity_and_ignore_replays(
    ) -> anyhow::Result<()> {
        let pool = db::create_pool(&db::test_database_url()).await?;
        let subject = uuid::Uuid::new_v4().to_string();
        let issuer = "https://issuer.example.test";
        let other_issuer = "https://other.example.test";
        let email = format!("{subject}@example.test");
        let other_email = format!("other-{subject}@example.test");
        for (issuer, email) in [(issuer, &email), (other_issuer, &other_email)] {
            assert_eq!(
                resolve_oidc_sign_in(&pool, issuer, &subject, Some(email), true).await?,
                Some(email.clone())
            );
        }
        let first_session =
            sessions::create_oidc_session(&pool, &email, issuer, &subject, None, 1800000000)
                .await?;
        let unattributed_session = sessions::create_session(&pool, &email).await?;
        let other_session = sessions::create_oidc_session(
            &pool,
            &other_email,
            other_issuer,
            &subject,
            None,
            1800000000,
        )
        .await?;
        let now = 1800000000;
        let send = async |name: &str, sequence, timestamp| {
            let (headers, body) = event(&subject, name, sequence, timestamp);
            apply_event(&pool, issuer, "fixture-key", &headers, &body, now).await
        };
        let (headers, mut body) = event(&subject, "user.deactivated", 2, now);
        body.push(b' ');
        assert!(matches!(
            apply_event(&pool, issuer, "fixture-key", &headers, &body, now).await,
            Err(ApiError::Unauthorized(_))
        ));
        assert!(send("user.deactivated", 2, now - 301).await.is_err());
        assert!(send("user.deactivated", 2, now + 301).await.is_err());
        assert_eq!(
            sessions::get_session(&pool, &first_session).await?,
            Some(email.clone())
        );

        assert!(send("user.deactivated", 2, now).await.is_ok());
        assert_eq!(sessions::get_session(&pool, &first_session).await?, None);
        assert_eq!(
            sessions::get_session(&pool, &unattributed_session).await?,
            None
        );
        assert_eq!(
            sessions::get_session(&pool, &other_session).await?,
            Some(other_email)
        );
        assert!(send("user.reactivated", 1, now).await.is_ok());
        assert_eq!(
            resolve_oidc_sign_in(&pool, issuer, &subject, Some(&email), true).await?,
            None
        );
        assert!(
            sessions::create_oidc_session(&pool, &email, issuer, &subject, None, 1800000000)
                .await
                .is_err()
        );

        assert!(send("user.reactivated", 3, now).await.is_ok());
        let new_session =
            sessions::create_oidc_session(&pool, &email, issuer, &subject, None, 1800000000)
                .await?;
        assert!(send("user.deactivated", 2, now).await.is_ok());
        assert_eq!(
            sessions::get_session(&pool, &new_session).await?,
            Some(email.clone())
        );
        assert!(send("user.removed", 4, now).await.is_ok());
        assert!(send("user.reactivated", 5, now).await.is_ok());
        assert_eq!(sessions::get_session(&pool, &new_session).await?, None);
        assert!(
            sessions::create_oidc_session(&pool, &email, issuer, &subject, None, 1800000000)
                .await
                .is_err()
        );
        Ok(())
    }
}
