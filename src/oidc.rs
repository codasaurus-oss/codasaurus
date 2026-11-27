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
    /// Load from env. Returns None if issuer/client_id missing (OIDC disabled).
    pub fn from_env() -> Option<Self> {
        let issuer = std::env::var("OIDC_ISSUER")
            .or_else(|_| std::env::var("ZITADEL_ISSUER"))
            .ok()?
            .trim_end_matches('/')
            .to_string();
        let client_id = std::env::var("OIDC_CLIENT_ID")
            .or_else(|_| std::env::var("ZITADEL_CLIENT_ID"))
            .ok()?;
        if issuer.is_empty() || client_id.is_empty() {
            return None;
        }
        let client_secret = std::env::var("OIDC_CLIENT_SECRET")
            .or_else(|_| std::env::var("ZITADEL_CLIENT_SECRET"))
            .unwrap_or_default();
        let redirect_uri = std::env::var("OIDC_REDIRECT_URI").unwrap_or_else(|_| {
            let base =
                std::env::var("PUBLIC_URL").unwrap_or_else(|_| "http://localhost:3000".into());
            format!("{}/api/auth/oidc/callback", base.trim_end_matches('/'))
        });
        let scopes = std::env::var("OIDC_SCOPES").unwrap_or_else(|_| "openid email profile".into());
        Some(Self {
            issuer,
            client_id,
            client_secret,
            redirect_uri,
            scopes,
        })
    }

    pub fn enabled() -> bool {
        Self::from_env().is_some()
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
    pub verified_email: Option<String>,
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
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);

    let data = decode::<IdClaims>(token, &key, &validation).context("JWT signature verify")?;
    identity_from_claims(cfg, data.claims)
}

fn identity_from_claims(cfg: &OidcConfig, claims: IdClaims) -> Result<VerifiedIdentity> {
    if claims.sub.trim().is_empty() || claims.sub.len() > 255 {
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
}
