//! Generic OIDC (Authorization Code + PKCE) for dashboard SSO.
//!
//! Env: `OIDC_ISSUER`/`ZITADEL_ISSUER`, `OIDC_CLIENT_ID`/`ZITADEL_CLIENT_ID`,
//! `OIDC_CLIENT_SECRET`/`ZITADEL_CLIENT_SECRET`, optional
//! `OIDC_REDIRECT_URI` / `OIDC_SCOPES` / `PUBLIC_URL`.
//!
//! Optional: `OIDC_ALLOW_PUBLIC_CLIENT=1` for an empty client secret.
//!
//! Account identity comes from a verified ID token. Enrollment requires a verified email.

use anyhow::{bail, Context, Result};
use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::Engine;
use jsonwebtoken::{decode, decode_header, DecodingKey, Validation};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::time::Duration;
use uuid::Uuid;

use crate::redis::StateStore;

#[derive(Clone)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub scopes: String,
}

impl fmt::Debug for OidcConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OidcConfig")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("client_secret", &"[REDACTED]")
            .field("redirect_uri", &self.redirect_uri)
            .field("scopes", &self.scopes)
            .finish()
    }
}

impl OidcConfig {
    /// Resolve runtime OIDC settings through the same DB-first authority as the
    /// dashboard. Returns None if issuer/client_id are missing (OIDC disabled).
    pub async fn from_config(pool: &crate::db::DbPool) -> Option<Self> {
        use crate::db::config::config_or_env;
        let issuer = config_or_env(pool, "oidc_issuer", "OIDC_ISSUER")
            .await
            .or_else(|| std::env::var("ZITADEL_ISSUER").ok())?
            .trim_end_matches('/')
            .to_string();
        let client_id = config_or_env(pool, "oidc_client_id", "OIDC_CLIENT_ID")
            .await
            .or_else(|| std::env::var("ZITADEL_CLIENT_ID").ok())?;
        if issuer.is_empty() || client_id.is_empty() {
            return None;
        }
        let client_secret = config_or_env(pool, "oidc_client_secret", "OIDC_CLIENT_SECRET")
            .await
            .or_else(|| std::env::var("ZITADEL_CLIENT_SECRET").ok())
            .unwrap_or_default();
        let redirect_uri = match config_or_env(pool, "oidc_redirect_uri", "OIDC_REDIRECT_URI").await
        {
            Some(uri) => uri,
            None => {
                let base = config_or_env(pool, "public_url", "PUBLIC_URL")
                    .await
                    .unwrap_or_else(|| "http://localhost:3000".into());
                format!("{}/api/auth/oidc/callback", base.trim_end_matches('/'))
            }
        };
        let scopes = config_or_env(pool, "oidc_scopes", "OIDC_SCOPES")
            .await
            .unwrap_or_else(|| "openid email profile".into());
        Some(Self {
            issuer,
            client_id,
            client_secret,
            redirect_uri,
            scopes,
        })
    }

    pub async fn enabled(pool: &crate::db::DbPool) -> bool {
        Self::from_config(pool).await.is_some()
    }

    fn require_client_secret(&self) -> Result<()> {
        if self.client_secret.is_empty() && !crate::util::env_flag("OIDC_ALLOW_PUBLIC_CLIENT") {
            bail!(
                "OIDC_CLIENT_SECRET is required unless OIDC_ALLOW_PUBLIC_CLIENT=1 (or true/yes/on)"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct Discovery {
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    jwks_uri: Option<String>,
    userinfo_endpoint: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: Option<String>,
    access_token: Option<String>,
}

fn id_token_from_response(response: &TokenResponse) -> Result<&str> {
    response
        .id_token
        .as_deref()
        .filter(|token| !token.is_empty())
        .context("OIDC token response missing id_token")
}

#[derive(Debug, Deserialize)]
struct IdClaims {
    sub: String,
    sid: Option<String>,
    iat: i64,
    aud: serde_json::Value,
    azp: Option<String>,
    email: Option<String>,
    email_verified: Option<bool>,
}

#[derive(Deserialize)]
struct UserInfoClaims {
    sub: String,
    email: Option<String>,
    email_verified: Option<bool>,
}

pub(crate) struct VerifiedIdentity {
    pub issuer: String,
    pub subject: String,
    pub session_id: Option<String>,
    pub issued_at: i64,
    pub verified_email: Option<String>,
}

pub(crate) const MAX_SIGN_IN_TOKEN_AGE_SECS: i64 = 900;
const LOGOUT_EVENT: &str = "http://schemas.openid.net/event/backchannel-logout";

pub(crate) struct VerifiedLogout {
    pub subject: Option<String>,
    pub session_id: Option<String>,
    pub issued_at: i64,
}

fn generate_pkce() -> (String, String) {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

pub async fn store_pending(store: &StateStore, state: &str, verifier: &str) -> Result<()> {
    store
        .set_ex(
            &format!("oidc:state:{state}"),
            verifier,
            Duration::from_secs(600),
        )
        .await
        .context("store pending OIDC state")?;
    Ok(())
}

pub async fn authorization_url(cfg: &OidcConfig, store: &StateStore) -> Result<(String, String)> {
    cfg.require_client_secret()?;
    let disc = discover(cfg).await?;
    let state = Uuid::new_v4().to_string();
    let (verifier, challenge) = generate_pkce();
    store_pending(store, &state, &verifier).await?;
    let url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        disc.authorization_endpoint,
        crate::util::url_encode(&cfg.client_id),
        crate::util::url_encode(&cfg.redirect_uri),
        crate::util::url_encode(&cfg.scopes),
        crate::util::url_encode(&state),
        crate::util::url_encode(&challenge),
    );
    Ok((url, state))
}

/// Take pending OIDC state and return the associated PKCE `code_verifier`.
pub async fn take_pending(store: &StateStore, state: &str) -> Option<String> {
    store
        .getdel(&format!("oidc:state:{state}"))
        .await
        .ok()
        .flatten()
}

pub(crate) async fn exchange_code(
    cfg: &OidcConfig,
    code: &str,
    code_verifier: &str,
) -> Result<VerifiedIdentity> {
    cfg.require_client_secret()?;
    let disc = discover(cfg).await?;
    let jwks_uri = disc
        .jwks_uri
        .as_deref()
        .context("OIDC discovery missing jwks_uri; cannot verify ID token")?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()?;
    let mut form = HashMap::new();
    form.insert("grant_type", "authorization_code");
    form.insert("code", code);
    form.insert("redirect_uri", cfg.redirect_uri.as_str());
    form.insert("client_id", cfg.client_id.as_str());
    form.insert("code_verifier", code_verifier);
    if !cfg.client_secret.is_empty() {
        form.insert("client_secret", cfg.client_secret.as_str());
    }
    let resp = client
        .post(&disc.token_endpoint)
        .form(&form)
        .send()
        .await?
        .error_for_status()?
        .json::<TokenResponse>()
        .await?;
    let id_token = id_token_from_response(&resp)?;
    let mut identity = identity_from_verified_jwt(cfg, id_token, jwks_uri).await?;
    if identity.verified_email.is_none() {
        if let (Some(endpoint), Some(access_token)) = (&disc.userinfo_endpoint, &resp.access_token)
        {
            let userinfo = client
                .get(endpoint)
                .bearer_auth(access_token)
                .send()
                .await?
                .error_for_status()?
                .json::<UserInfoClaims>()
                .await?;
            if userinfo.sub != identity.subject {
                bail!("OIDC UserInfo subject does not match the ID token");
            }
            identity.verified_email = verified_email(userinfo.email, userinfo.email_verified);
        }
    }
    Ok(identity)
}

async fn discover(cfg: &OidcConfig) -> Result<Discovery> {
    let url = format!(
        "{}/.well-known/openid-configuration",
        cfg.issuer.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    let disc = client
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .json::<Discovery>()
        .await?;
    Ok(disc)
}

async fn identity_from_verified_jwt(
    cfg: &OidcConfig,
    token: &str,
    jwks_uri: &str,
) -> Result<VerifiedIdentity> {
    let claims = verify_provider_jwt(cfg, token, jwks_uri).await?;
    if claims.get("events").is_some() {
        bail!("OIDC security event token cannot be used for sign-in");
    }
    identity_from_claims(cfg, serde_json::from_value(claims)?)
}

pub(crate) async fn verify_logout_token(cfg: &OidcConfig, token: &str) -> Result<VerifiedLogout> {
    if decode_header(token)?.alg != jsonwebtoken::Algorithm::RS256 {
        bail!("unsupported OIDC logout signing algorithm");
    }
    let discovery = discover(cfg).await?;
    let jwks_uri = discovery
        .jwks_uri
        .as_deref()
        .context("OIDC discovery missing jwks_uri")?;
    let claims = verify_provider_jwt(cfg, token, jwks_uri).await?;
    logout_from_claims(&claims, chrono::Utc::now().timestamp())
}

async fn verify_provider_jwt(
    cfg: &OidcConfig,
    token: &str,
    jwks_uri: &str,
) -> Result<serde_json::Value> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?;
    let jwks: jsonwebtoken::jwk::JwkSet = client
        .get(jwks_uri)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("fetch JWKS")?;

    let header = decode_header(token).context("JWT header")?;
    let kid = header.kid.as_deref();
    let jwk = match kid {
        Some(kid) => jwks.find(kid).context("no JWKS key matching kid")?,
        None => jwks.keys.first().context("JWKS empty")?,
    };
    let key = DecodingKey::from_jwk(jwk).context("DecodingKey from JWK")?;

    let alg = jsonwebtoken::Algorithm::RS256;
    let mut validation = Validation::new(alg);
    validation.set_issuer(std::slice::from_ref(&cfg.issuer));
    validation.set_audience(std::slice::from_ref(&cfg.client_id));
    validation.set_required_spec_claims(&["exp", "iss", "aud"]);

    let data =
        decode::<serde_json::Value>(token, &key, &validation).context("JWT signature verify")?;
    Ok(data.claims)
}

fn logout_from_claims(claims: &serde_json::Value, now: i64) -> Result<VerifiedLogout> {
    if claims.get("nonce").is_some()
        || !claims["events"][LOGOUT_EVENT].is_object()
        || !claims["jti"].as_str().is_some_and(valid_identifier)
    {
        bail!("invalid OIDC logout claims");
    }
    let issued_at = claims["iat"]
        .as_i64()
        .context("OIDC logout is missing its issuance time")?;
    validate_issuance_time(issued_at, now)?;
    let subject = optional_identifier(claims, "sub")?;
    let session_id = optional_identifier(claims, "sid")?;
    if subject.is_none() && session_id.is_none() {
        bail!("OIDC logout requires sub or sid");
    }
    Ok(VerifiedLogout {
        subject,
        session_id,
        issued_at,
    })
}

fn optional_identifier(claims: &serde_json::Value, key: &str) -> Result<Option<String>> {
    claims
        .get(key)
        .map(|value| {
            value
                .as_str()
                .filter(|value| valid_identifier(value))
                .map(str::to_owned)
                .context("invalid OIDC identifier")
        })
        .transpose()
}

fn valid_identifier(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 255
}

fn validate_issuance_time(issued_at: i64, now: i64) -> Result<()> {
    if issued_at <= 0
        || issued_at > now.saturating_add(60)
        || issued_at < now.saturating_sub(MAX_SIGN_IN_TOKEN_AGE_SECS)
    {
        bail!("invalid OIDC token issuance time");
    }
    Ok(())
}

fn identity_from_claims(cfg: &OidcConfig, claims: IdClaims) -> Result<VerifiedIdentity> {
    validate_issuance_time(claims.iat, chrono::Utc::now().timestamp())?;
    if !valid_identifier(&claims.sub)
        || claims
            .sid
            .as_deref()
            .is_some_and(|sid| !valid_identifier(sid))
    {
        bail!("invalid OIDC subject");
    }
    let multiple_audiences = claims.aud.as_array().is_some_and(|values| values.len() > 1);
    if claims
        .azp
        .as_deref()
        .is_some_and(|azp| azp != cfg.client_id)
        || (multiple_audiences && claims.azp.is_none())
    {
        bail!("OIDC authorized party does not match the client");
    }
    Ok(VerifiedIdentity {
        issuer: cfg.issuer.clone(),
        subject: claims.sub,
        session_id: claims.sid,
        issued_at: claims.iat,
        verified_email: verified_email(claims.email, claims.email_verified),
    })
}

fn verified_email(email: Option<String>, verified: Option<bool>) -> Option<String> {
    email
        .filter(|_| verified == Some(true))
        .map(|email| email.trim().to_lowercase())
        .filter(|email| email.contains('@') && email.len() <= 254)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> OidcConfig {
        OidcConfig {
            issuer: "https://id.example.test".into(),
            client_id: "client".into(),
            client_secret: "super-secret".into(),
            redirect_uri: "https://app.example.test/callback".into(),
            scopes: "openid email".into(),
        }
    }

    #[test]
    fn debug_output_redacts_client_secret() {
        let debug = format!("{:?}", config());

        assert!(!debug.contains("super-secret"), "{debug}");
        assert!(debug.contains("[REDACTED]"), "{debug}");
    }

    #[test]
    fn token_exchange_requires_an_id_token() {
        let response: TokenResponse =
            serde_json::from_str(r#"{"access_token":"access-only"}"#).unwrap();
        let error = id_token_from_response(&response).unwrap_err();

        assert!(error.to_string().contains("id_token"), "{error}");
    }

    #[test]
    fn token_exchange_prefers_the_id_token() {
        let response: TokenResponse =
            serde_json::from_str(r#"{"id_token":"id-token","access_token":"access-token"}"#)
                .unwrap();
        let token = id_token_from_response(&response).unwrap();

        assert_eq!(token, "id-token");
    }

    #[test]
    fn subject_is_required_and_enrollment_email_must_be_verified() {
        let claims = |sub: &str, email_verified| IdClaims {
            sub: sub.into(),
            sid: None,
            iat: chrono::Utc::now().timestamp(),
            aud: serde_json::json!(["client", "project"]),
            azp: Some("client".into()),
            email: Some("Member@Example.Test".into()),
            email_verified,
        };
        assert!(identity_from_claims(&config(), claims("", Some(true))).is_err());
        let existing = identity_from_claims(&config(), claims("subject", Some(false))).unwrap();
        assert_eq!(existing.subject, "subject");
        assert!(existing.verified_email.is_none());
        let enrolment = identity_from_claims(&config(), claims("subject", Some(true))).unwrap();
        assert_eq!(
            enrolment.verified_email.as_deref(),
            Some("member@example.test")
        );
        let mut wrong_client = claims("subject", Some(true));
        wrong_client.azp = None;
        assert!(identity_from_claims(&config(), wrong_client).is_err());
    }

    #[test]
    fn logout_claims_require_event_purpose_freshness_and_session_or_subject() {
        let now = 1800000000;
        let mut claims = serde_json::json!({
            "sid": "provider-session", "iat": now, "jti": "event-id",
            "events": { (LOGOUT_EVENT): {} }
        });
        let logout = logout_from_claims(&claims, now).unwrap();
        assert_eq!(logout.session_id.as_deref(), Some("provider-session"));
        assert!(logout.subject.is_none());
        assert!(logout_from_claims(&claims, now + MAX_SIGN_IN_TOKEN_AGE_SECS + 1).is_err());
        claims["nonce"] = serde_json::Value::Null;
        assert!(logout_from_claims(&claims, now).is_err());
        claims.as_object_mut().unwrap().remove("nonce");
        claims.as_object_mut().unwrap().remove("sid");
        assert!(logout_from_claims(&claims, now).is_err());
        claims["sub"] = serde_json::json!("provider-account");
        assert!(logout_from_claims(&claims, now).is_ok());
        claims["events"][LOGOUT_EVENT] = serde_json::json!(true);
        assert!(logout_from_claims(&claims, now).is_err());
    }

    #[tokio::test]
    async fn logout_token_verifies_signature_issuer_and_audience() -> anyhow::Result<()> {
        use axum::{routing::get, Json, Router};
        use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
        use rsa::{
            pkcs1::{EncodeRsaPrivateKey, LineEnding},
            traits::PublicKeyParts,
        };

        let mut rng = rand10::rngs::SysRng;
        let key = rsa::PrivateKey::new(&mut rng, 2048)?;
        let pem = key.to_pkcs1_pem(LineEnding::LF)?;
        let encoder = EncodingKey::from_rsa_pem(pem.as_bytes())?;
        let base64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let keyset = serde_json::json!({"keys": [{
            "kty": "RSA", "kid": "logout-fixture", "alg": "RS256",
            "n": base64.encode(key.n().to_be_bytes_trimmed_vartime()), "e": base64.encode(key.e().to_be_bytes_trimmed_vartime())
        }]});
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let issuer = format!("http://{}", listener.local_addr()?);
        let metadata = serde_json::json!({
            "authorization_endpoint": format!("{issuer}/authorize"),
            "token_endpoint": format!("{issuer}/token"),
            "jwks_uri": format!("{issuer}/keys"),
        });
        let server = tokio::spawn(async move {
            let router = Router::new()
                .route(
                    "/.well-known/openid-configuration",
                    get(move || {
                        let metadata = metadata.clone();
                        async move { Json(metadata) }
                    }),
                )
                .route(
                    "/keys",
                    get(move || {
                        let keyset = keyset.clone();
                        async move { Json(keyset) }
                    }),
                );
            axum::serve(listener, router).await
        });

        let mut cfg = config();
        cfg.issuer = issuer.clone();
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("logout-fixture".into());
        let now = chrono::Utc::now().timestamp();
        let mut claims = serde_json::json!({
            "iss": issuer, "aud": cfg.client_id, "iat": now, "exp": now + 300,
            "jti": "logout-event", "sid": "one-session", "events": { (LOGOUT_EVENT): {} },
        });
        let valid = encode(&header, &claims, &encoder)?;
        let verified = verify_logout_token(&cfg, &valid).await?;
        assert_eq!(verified.session_id.as_deref(), Some("one-session"));
        let wrong_signature = encode(
            &header,
            &claims,
            &EncodingKey::from_rsa_pem(
                rsa::PrivateKey::new(&mut rng, 2048)?
                    .to_pkcs1_pem(LineEnding::LF)?
                    .as_bytes(),
            )?,
        )?;
        assert!(verify_logout_token(&cfg, &wrong_signature).await.is_err());
        claims["iss"] = serde_json::json!("https://unrelated.example.test");
        assert!(
            verify_logout_token(&cfg, &encode(&header, &claims, &encoder)?)
                .await
                .is_err()
        );
        claims["iss"] = serde_json::json!(issuer);
        claims["aud"] = serde_json::json!("another-client");
        assert!(
            verify_logout_token(&cfg, &encode(&header, &claims, &encoder)?)
                .await
                .is_err()
        );
        server.abort();
        Ok(())
    }

    static OIDC_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn oidc_test_pool() -> anyhow::Result<crate::db::DbPool> {
        Ok(crate::db::create_pool(&crate::db::test_database_url()).await?)
    }

    #[tokio::test]
    async fn runtime_issuer_uses_db_value_when_env_differs() -> anyhow::Result<()> {
        let _env = OIDC_ENV_LOCK.lock().await;
        let _db = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = oidc_test_pool().await?;
        let previous = [
            ("OIDC_ISSUER", std::env::var("OIDC_ISSUER").ok()),
            ("OIDC_CLIENT_ID", std::env::var("OIDC_CLIENT_ID").ok()),
        ];
        let env_issuer = "https://env.example.test";
        let db_issuer = "https://db.example.test";
        std::env::set_var("OIDC_ISSUER", env_issuer);
        std::env::set_var("OIDC_CLIENT_ID", "fixture-client");
        crate::db::config::set_config(&pool, "oidc_issuer", db_issuer).await?;

        let resolved = OidcConfig::from_config(&pool)
            .await
            .expect("OIDC configured");
        assert_eq!(
            resolved.issuer, db_issuer,
            "DB setting must be the runtime authority"
        );
        let dashboard = crate::db::config::config_or_env(&pool, "oidc_issuer", "OIDC_ISSUER")
            .await
            .expect("dashboard resolver");
        assert_eq!(
            resolved.issuer, dashboard,
            "one authority for both consumers"
        );

        crate::db::config::delete_config(&pool, "oidc_issuer").await?;
        for (key, value) in previous {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn runtime_issuer_falls_back_to_env_without_a_db_row() -> anyhow::Result<()> {
        let _env = OIDC_ENV_LOCK.lock().await;
        let _db = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = oidc_test_pool().await?;
        let previous_issuer = std::env::var("OIDC_ISSUER").ok();
        let previous_client = std::env::var("OIDC_CLIENT_ID").ok();
        crate::db::config::delete_config(&pool, "oidc_issuer").await?;
        let env_issuer = "https://env-only.example.test";
        std::env::set_var("OIDC_ISSUER", env_issuer);
        std::env::set_var("OIDC_CLIENT_ID", "fixture-client");

        let resolved = OidcConfig::from_config(&pool)
            .await
            .expect("OIDC configured");
        assert_eq!(
            resolved.issuer, env_issuer,
            "env is the fallback without a DB row"
        );

        match previous_issuer {
            Some(value) => std::env::set_var("OIDC_ISSUER", value),
            None => std::env::remove_var("OIDC_ISSUER"),
        }
        match previous_client {
            Some(value) => std::env::set_var("OIDC_CLIENT_ID", value),
            None => std::env::remove_var("OIDC_CLIENT_ID"),
        }
        Ok(())
    }
}
