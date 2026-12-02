//! Generic OIDC (Authorization Code + PKCE) for dashboard SSO.
//!
//! Env: `OIDC_ISSUER`/`ZITADEL_ISSUER`, `OIDC_CLIENT_ID`/`ZITADEL_CLIENT_ID`,
//! `OIDC_CLIENT_SECRET`/`ZITADEL_CLIENT_SECRET`, optional
//! `OIDC_REDIRECT_URI` / `OIDC_SCOPES` / `PUBLIC_URL`.
//!
//! Optional: `OIDC_ALLOW_PUBLIC_CLIENT=1` for an empty client secret.
//!
//! Account identity comes from a verified ID token. Enrollment requires a verified email.
//!
//! ZITADEL issuers additionally request `urn:zitadel:iam:org:project:roles` and take the role
//! from that claim (`owner` > `maintainer` > `viewer`). An optional `idp_id` selects a provider.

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
    /// Resolve runtime OIDC settings from the deployment environment.
    /// Returns None if issuer/client_id are missing (OIDC disabled).
    pub fn from_env() -> Option<Self> {
        let deployment = crate::deployment::deployment();
        let issuer = deployment.oidc_issuer()?;
        let client_id = deployment.oidc_client_id()?;
        if issuer.is_empty() || client_id.is_empty() {
            return None;
        }
        Some(Self {
            issuer,
            client_id,
            client_secret: deployment.oidc_client_secret().unwrap_or_default(),
            redirect_uri: deployment.oidc_redirect_uri(),
            scopes: deployment.oidc_scopes(),
        })
    }

    pub fn enabled() -> bool {
        Self::from_env().is_some()
    }

    /// Resolve runtime OIDC settings: environment first, per field, then the
    /// dashboard bootstrap values. Returns None if neither configures OIDC.
    pub async fn resolve(pool: &crate::db::DbPool) -> Result<Option<Self>> {
        fn env_first(keys: &[&str]) -> Option<String> {
            keys.iter().find_map(|key| {
                std::env::var(key)
                    .ok()
                    .filter(|value| !value.trim().is_empty())
            })
        }

        let issuer = env_first(&["OIDC_ISSUER", "ZITADEL_ISSUER"]);
        let client_id = env_first(&["OIDC_CLIENT_ID", "ZITADEL_CLIENT_ID"]);
        let client_secret = env_first(&["OIDC_CLIENT_SECRET", "ZITADEL_CLIENT_SECRET"]);
        let redirect_uri = env_first(&["OIDC_REDIRECT_URI"]);
        let scopes = env_first(&["OIDC_SCOPES"]);
        let stored = if issuer.is_some()
            && client_id.is_some()
            && client_secret.is_some()
            && redirect_uri.is_some()
            && scopes.is_some()
        {
            None
        } else {
            crate::db::config::get_oidc_bootstrap(pool).await?
        };
        let pick = |env: Option<String>, stored: Option<String>| env.or(stored);

        let issuer =
            pick(issuer, stored.as_ref().map(|cfg| cfg.issuer.clone())).unwrap_or_default();
        let issuer = issuer.trim_end_matches('/');
        let client_id =
            pick(client_id, stored.as_ref().map(|cfg| cfg.client_id.clone())).unwrap_or_default();
        if issuer.is_empty() || client_id.is_empty() {
            return Ok(None);
        }
        let deployment = crate::deployment::deployment();
        Ok(Some(Self {
            issuer: issuer.to_owned(),
            client_id,
            client_secret: pick(
                client_secret,
                stored.as_ref().map(|cfg| cfg.client_secret.clone()),
            )
            .unwrap_or_default(),
            redirect_uri: pick(
                redirect_uri,
                stored.as_ref().and_then(|cfg| cfg.redirect_uri.clone()),
            )
            .unwrap_or_else(|| deployment.oidc_redirect_uri()),
            scopes: pick(scopes, stored.as_ref().and_then(|cfg| cfg.scopes.clone()))
                .unwrap_or_else(|| deployment.oidc_scopes()),
        }))
    }

    fn require_client_secret(&self) -> Result<()> {
        if self.client_secret.is_empty()
            && !crate::deployment::deployment().oidc_allow_public_client()
        {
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
    #[serde(rename = "urn:zitadel:iam:org:project:roles")]
    project_roles: Option<serde_json::Value>,
}

pub(crate) struct VerifiedIdentity {
    pub issuer: String,
    pub subject: String,
    pub session_id: Option<String>,
    pub issued_at: i64,
    pub verified_email: Option<String>,
    pub role: String,
}

pub(crate) const MAX_SIGN_IN_TOKEN_AGE_SECS: i64 = 900;
const ZITADEL_PROJECT_ROLES: &str = "urn:zitadel:iam:org:project:roles";
const DEFAULT_ROLE: &str = "viewer";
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

fn zitadel_issuer(cfg: &OidcConfig) -> bool {
    std::env::var("ZITADEL_ISSUER")
        .is_ok_and(|issuer| issuer.trim_end_matches('/') == cfg.issuer.trim_end_matches('/'))
        || std::env::var("CODASAURUS_AUTH_MODE")
            .is_ok_and(|mode| mode.eq_ignore_ascii_case("zitadel"))
}

/// Requested scopes, plus the ZITADEL project roles scope for ZITADEL issuers.
fn requested_scopes(cfg: &OidcConfig) -> String {
    let scopes = cfg.scopes.trim();
    if !zitadel_issuer(cfg)
        || scopes
            .split_whitespace()
            .any(|scope| scope == ZITADEL_PROJECT_ROLES)
    {
        return cfg.scopes.clone();
    }
    if scopes.is_empty() {
        return ZITADEL_PROJECT_ROLES.to_owned();
    }
    format!("{scopes} {ZITADEL_PROJECT_ROLES}")
}

fn validate_idp(idp: &str) -> Result<()> {
    if idp.is_empty()
        || idp.len() > 255
        || !idp
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        bail!("invalid OIDC identity provider identifier");
    }
    Ok(())
}

/// Resolve a requested provider to the value ZITADEL expects in `idp_id`.
/// `github` is a local alias for the configured numeric provider id; other
/// validated names pass through unchanged.
pub(crate) async fn resolve_idp(
    pool: &crate::db::DbPool,
    idp: Option<&str>,
) -> Result<Option<String>> {
    match idp {
        Some("github") => Ok(crate::db::config::get_oidc_github_idp_id(pool).await?),
        Some(name) => Ok(Some(name.to_owned())),
        None => Ok(None),
    }
}

fn append_idp_id(url: &mut String, idp: Option<&str>) {
    if let Some(idp) = idp {
        url.push_str(&format!("&idp_id={}", crate::util::url_encode(idp)));
    }
}

pub async fn authorization_url(
    cfg: &OidcConfig,
    store: &StateStore,
    idp: Option<&str>,
) -> Result<(String, String)> {
    cfg.require_client_secret()?;
    let idp = idp.filter(|idp| !idp.is_empty());
    if let Some(idp) = idp {
        validate_idp(idp)?;
    }
    let disc = discover(cfg).await?;
    let state = Uuid::new_v4().to_string();
    let (verifier, challenge) = generate_pkce();
    store_pending(store, &state, &verifier).await?;
    // ZITADEL v4 selects an external IdP through a custom scope, not idp_id.
    let scopes = match idp {
        Some(id) => format!(
            "{} urn:zitadel:iam:org:idp:id:{}",
            requested_scopes(cfg),
            id
        ),
        None => requested_scopes(cfg),
    };
    let mut url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        disc.authorization_endpoint,
        crate::util::url_encode(&cfg.client_id),
        crate::util::url_encode(&cfg.redirect_uri),
        crate::util::url_encode(&scopes),
        crate::util::url_encode(&state),
        crate::util::url_encode(&challenge),
    );
    append_idp_id(&mut url, idp);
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
    let (mut identity, id_claims) = identity_from_verified_jwt(cfg, id_token, jwks_uri).await?;
    let needs_userinfo_role =
        zitadel_issuer(cfg) && role_from_roles(id_claims.get(ZITADEL_PROJECT_ROLES)).is_none();
    if identity.verified_email.is_none() || needs_userinfo_role {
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
            if identity.verified_email.is_none() {
                identity.verified_email = verified_email(userinfo.email, userinfo.email_verified);
            }
            if needs_userinfo_role {
                identity.role = role_from_roles(userinfo.project_roles.as_ref())
                    .unwrap_or(DEFAULT_ROLE)
                    .to_owned();
            }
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
) -> Result<(VerifiedIdentity, serde_json::Value)> {
    let claims = verify_provider_jwt(cfg, token, jwks_uri).await?;
    if claims.get("events").is_some() {
        bail!("OIDC security event token cannot be used for sign-in");
    }
    let identity = identity_from_claims(
        cfg,
        IdClaims::deserialize(&claims)?,
        role_from_claims(&claims),
    )?;
    Ok((identity, claims))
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

/// ZITADEL project roles claim: the keys are role names, highest privilege first.
fn role_from_roles(roles: Option<&serde_json::Value>) -> Option<&'static str> {
    let roles = roles?.as_object()?;
    ["owner", "maintainer", "viewer"]
        .into_iter()
        .find(|role| roles.contains_key(*role))
}

pub(crate) fn role_from_claims(claims: &serde_json::Value) -> &'static str {
    role_from_roles(claims.get(ZITADEL_PROJECT_ROLES)).unwrap_or(DEFAULT_ROLE)
}

fn identity_from_claims(
    cfg: &OidcConfig,
    claims: IdClaims,
    role: &'static str,
) -> Result<VerifiedIdentity> {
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
        role: role.to_owned(),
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
        assert!(identity_from_claims(&config(), claims("", Some(true)), DEFAULT_ROLE).is_err());
        let existing =
            identity_from_claims(&config(), claims("subject", Some(false)), DEFAULT_ROLE).unwrap();
        assert_eq!(existing.subject, "subject");
        assert!(existing.verified_email.is_none());
        let enrolment =
            identity_from_claims(&config(), claims("subject", Some(true)), DEFAULT_ROLE).unwrap();
        assert_eq!(
            enrolment.verified_email.as_deref(),
            Some("member@example.test")
        );
        let mut wrong_client = claims("subject", Some(true));
        wrong_client.azp = None;
        assert!(identity_from_claims(&config(), wrong_client, DEFAULT_ROLE).is_err());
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
    async fn runtime_issuer_comes_from_the_environment_and_ignores_the_dashboard(
    ) -> anyhow::Result<()> {
        let _env = OIDC_ENV_LOCK.lock().await;
        let _db = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = oidc_test_pool().await?;
        let keys = [
            "OIDC_ISSUER",
            "OIDC_CLIENT_ID",
            "OIDC_CLIENT_SECRET",
            "ZITADEL_ISSUER",
            "ZITADEL_CLIENT_ID",
            "ZITADEL_CLIENT_SECRET",
        ];
        let previous: Vec<(&str, Option<String>)> = keys
            .iter()
            .map(|key| (*key, std::env::var(key).ok()))
            .collect();
        for key in keys {
            std::env::remove_var(key);
        }

        crate::db::config::set_config(&pool, "oidc_issuer", "https://db.example.test").await?;
        crate::db::config::set_config(&pool, "oidc_client_id", "db-client").await?;

        // A dashboard row alone must not enable OIDC.
        assert!(
            OidcConfig::from_env().is_none(),
            "dashboard values must not configure OIDC"
        );

        std::env::set_var("OIDC_ISSUER", "https://env.example.test/");
        std::env::set_var("OIDC_CLIENT_ID", "env-client");
        let resolved = OidcConfig::from_env().expect("environment configures OIDC");
        assert_eq!(resolved.issuer, "https://env.example.test");
        assert_eq!(resolved.client_id, "env-client");
        assert_ne!(
            resolved.issuer, "https://db.example.test",
            "the deployment environment is the only authority"
        );

        crate::db::config::delete_config(&pool, "oidc_issuer").await?;
        crate::db::config::delete_config(&pool, "oidc_client_id").await?;
        for (key, value) in previous {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn resolve_prefers_the_environment_then_stored_bootstrap() -> anyhow::Result<()> {
        async fn clear(pool: &crate::db::DbPool) -> anyhow::Result<()> {
            crate::db::config::delete_configs(
                pool,
                &[
                    "oidc_bootstrap_issuer",
                    "oidc_bootstrap_client_id",
                    "oidc_bootstrap_redirect_uri",
                    "oidc_bootstrap_scopes",
                ],
            )
            .await?;
            crate::db::organization_secrets::delete_secret(
                pool,
                crate::db::DEFAULT_ORGANIZATION_ID,
                "oidc_client_secret",
            )
            .await
        }

        let _env = OIDC_ENV_LOCK.lock().await;
        let _db = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = oidc_test_pool().await?;
        let keys = [
            "OIDC_ISSUER",
            "ZITADEL_ISSUER",
            "OIDC_CLIENT_ID",
            "ZITADEL_CLIENT_ID",
            "OIDC_CLIENT_SECRET",
            "ZITADEL_CLIENT_SECRET",
            "OIDC_REDIRECT_URI",
            "OIDC_SCOPES",
        ];
        let previous: Vec<(&str, Option<String>)> = keys
            .iter()
            .map(|key| (*key, std::env::var(key).ok()))
            .collect();
        for key in keys {
            std::env::remove_var(key);
        }

        clear(&pool).await?;
        assert!(OidcConfig::resolve(&pool).await?.is_none());

        crate::db::config::set_oidc_bootstrap(
            &pool,
            &crate::db::config::StoredOidcConfig {
                issuer: "https://stored.example.test".into(),
                client_id: "stored-client".into(),
                client_secret: "stored-secret".into(),
                redirect_uri: None,
                scopes: None,
            },
        )
        .await?;
        let stored = OidcConfig::resolve(&pool)
            .await?
            .expect("stored bootstrap configures OIDC");
        assert_eq!(stored.issuer, "https://stored.example.test");
        assert_eq!(stored.client_id, "stored-client");

        std::env::set_var("OIDC_ISSUER", "https://env.example.test/");
        let mixed = OidcConfig::resolve(&pool).await?.unwrap();
        assert_eq!(mixed.issuer, "https://env.example.test");
        assert_eq!(mixed.client_id, "stored-client");

        clear(&pool).await?;
        for (key, value) in previous {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        Ok(())
    }

    #[test]
    fn project_roles_prefer_owner_then_maintainer_and_fall_back_to_viewer() {
        let role = |roles: serde_json::Value| {
            role_from_claims(&serde_json::json!({"urn:zitadel:iam:org:project:roles": roles}))
        };

        assert_eq!(role(serde_json::json!({"owner": {"123": {}}})), "owner");
        assert_eq!(
            role(serde_json::json!({"maintainer": {"123": {}}})),
            "maintainer"
        );
        assert_eq!(role(serde_json::json!({"viewer": {"123": {}}})), "viewer");
        assert_eq!(
            role_from_claims(&serde_json::json!({"sub": "account"})),
            "viewer"
        );
        assert_eq!(
            role(serde_json::json!({"administrator": {"1": {}}})),
            "viewer"
        );
        assert_eq!(role(serde_json::json!("owner")), "viewer");
        assert_eq!(role(serde_json::json!({})), "viewer");
    }

    #[test]
    fn identity_provider_identifiers_are_restricted() {
        assert!(validate_idp("github").is_ok());
        assert!(validate_idp("google-oauth_2").is_ok());
        assert!(validate_idp(&"a".repeat(255)).is_ok());
        assert!(validate_idp("github<script>").is_err());
        assert!(validate_idp("github.example").is_err());
        assert!(validate_idp("").is_err());
        assert!(validate_idp(&"a".repeat(256)).is_err());
    }

    #[test]
    fn append_idp_id_adds_the_provider_only_when_requested() {
        let base = "https://idp.example.test/authorize?state=s";
        let mut with_id = base.to_owned();
        append_idp_id(&mut with_id, Some("123456789"));
        assert_eq!(with_id, format!("{base}&idp_id=123456789"));

        let mut without_id = base.to_owned();
        append_idp_id(&mut without_id, None);
        assert_eq!(without_id, base);
    }

    #[tokio::test]
    async fn resolve_idp_maps_github_to_the_stored_numeric_id() -> anyhow::Result<()> {
        let _db = crate::db::TEST_POOL_LOCK.lock().await;
        let pool = oidc_test_pool().await?;
        let org = crate::db::DEFAULT_ORGANIZATION_ID;
        let key = "oidc_github_idp_id";
        crate::db::organization_secrets::delete_secret(&pool, org, key).await?;

        assert_eq!(resolve_idp(&pool, None).await?, None);
        assert_eq!(resolve_idp(&pool, Some("github")).await?, None);
        assert_eq!(
            resolve_idp(&pool, Some("google-oauth_2")).await?.as_deref(),
            Some("google-oauth_2")
        );

        crate::db::config::set_oidc_github_idp_id(&pool, "123456789").await?;
        assert_eq!(
            resolve_idp(&pool, Some("github")).await?.as_deref(),
            Some("123456789")
        );
        crate::db::organization_secrets::delete_secret(&pool, org, key).await?;
        assert_eq!(resolve_idp(&pool, Some("github")).await?, None);
        Ok(())
    }

    #[tokio::test]
    async fn zitadel_issuers_request_the_project_roles_scope() {
        let _env = OIDC_ENV_LOCK.lock().await;
        let keys = ["ZITADEL_ISSUER", "CODASAURUS_AUTH_MODE"];
        let previous: Vec<(&str, Option<String>)> = keys
            .iter()
            .map(|key| (*key, std::env::var(key).ok()))
            .collect();
        for key in keys {
            std::env::remove_var(key);
        }
        let cfg = config();

        assert_eq!(requested_scopes(&cfg), "openid email");

        std::env::set_var("ZITADEL_ISSUER", "https://id.example.test/");
        assert_eq!(
            requested_scopes(&cfg),
            "openid email urn:zitadel:iam:org:project:roles"
        );

        std::env::remove_var("ZITADEL_ISSUER");
        std::env::set_var("CODASAURUS_AUTH_MODE", "ZiTaDeL");
        assert_eq!(
            requested_scopes(&cfg),
            "openid email urn:zitadel:iam:org:project:roles"
        );

        std::env::remove_var("CODASAURUS_AUTH_MODE");
        std::env::set_var("ZITADEL_ISSUER", "https://unrelated.example.test");
        assert_eq!(requested_scopes(&cfg), "openid email");

        for (key, value) in previous {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}
