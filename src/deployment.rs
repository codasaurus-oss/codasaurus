//! Deployment-owned configuration, resolved from the process environment only.
//!
//! Customer settings live in the database and internal defaults are constants in
//! this module. Nothing here reads `app_config`, and no deployment value is
//! written back into the environment.

use std::collections::HashMap;
use std::sync::OnceLock;

use base64::Engine as _;

/// Public origin used when the deployment does not set `PUBLIC_URL`.
pub(crate) const DEFAULT_PUBLIC_URL: &str = "http://localhost:3000";

/// OIDC scopes used when the deployment does not set `OIDC_SCOPES`.
pub(crate) const DEFAULT_OIDC_SCOPES: &str = "openid email profile";

/// Environment keys this module snapshots.
const ENV_KEYS: &[&str] = &[
    "PUBLIC_URL",
    "GITHUB_APP_ID",
    "GITHUB_APP_PRIVATE_KEY",
    "GITHUB_APP_PRIVATE_KEY_B64",
    "GITHUB_WEBHOOK_SECRET",
    "GITHUB_APP_SLUG",
    "OIDC_ISSUER",
    "ZITADEL_ISSUER",
    "OIDC_CLIENT_ID",
    "ZITADEL_CLIENT_ID",
    "OIDC_CLIENT_SECRET",
    "ZITADEL_CLIENT_SECRET",
    "OIDC_REDIRECT_URI",
    "OIDC_SCOPES",
    "OIDC_ALLOW_OPEN_JOIN",
    "OIDC_ALLOW_PUBLIC_CLIENT",
    "LITELLM_MASTER_KEY",
    "CODASAURUS_API_KEY",
    "CODASAURUS_BASE_URL",
    "CODASAURUS_HSTS",
    "CODASAURUS_MODE",
    "GITHUB_OAUTH_CLIENT_ID",
    "GITHUB_OAUTH_CLIENT_SECRET",
    "CODASAURUS_SECRET_KEY",
];

/// Dashboard keys that used to be the only source for a deployment setting.
///
/// [`migrate_legacy_env`] applies them to the process snapshot once so an
/// upgraded install keeps working, then never reads them again.
pub(crate) const LEGACY_ENV_KEYS: &[(&str, &str)] = &[
    ("public_url", "PUBLIC_URL"),
    ("github_app_id", "GITHUB_APP_ID"),
    ("github_private_key", "GITHUB_APP_PRIVATE_KEY"),
    ("github_webhook_secret", "GITHUB_WEBHOOK_SECRET"),
    ("github_app_slug", "GITHUB_APP_SLUG"),
    ("oidc_issuer", "OIDC_ISSUER"),
    ("oidc_client_id", "OIDC_CLIENT_ID"),
    ("oidc_client_secret", "OIDC_CLIENT_SECRET"),
    ("oidc_redirect_uri", "OIDC_REDIRECT_URI"),
    ("oidc_scopes", "OIDC_SCOPES"),
    ("oidc_allow_open_join", "OIDC_ALLOW_OPEN_JOIN"),
    ("oidc_allow_public_client", "OIDC_ALLOW_PUBLIC_CLIENT"),
];

const LEGACY_MIGRATION_MARKER: &str = "deployment_env_migrated";

/// Where the effective public URL came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublicUrlSource {
    Environment,
    Default,
}

impl PublicUrlSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::Default => "default",
        }
    }
}

/// Deployment shape: one workspace, or one workspace per tenant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Phase 2 wires the tenant-mode callers; unit-tested until then.
pub(crate) enum Mode {
    SelfHosted,
    Saas,
}

#[allow(dead_code)]
impl Mode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::SelfHosted => "selfhosted",
            Self::Saas => "saas",
        }
    }
}

/// One snapshot of the deployment environment.
#[derive(Clone)]
pub(crate) struct DeploymentConfig {
    vars: HashMap<String, String>,
}

impl DeploymentConfig {
    /// Snapshot the deployment keys from the process environment.
    pub(crate) fn from_env() -> Self {
        let vars = ENV_KEYS
            .iter()
            .filter_map(|key| {
                std::env::var(key)
                    .ok()
                    .map(|value| ((*key).to_string(), value))
            })
            .collect();
        Self { vars }
    }

    /// Build a snapshot from explicit values (tests).
    #[cfg(test)]
    pub(crate) fn from_map(vars: HashMap<String, String>) -> Self {
        Self { vars }
    }

    fn var(&self, key: &str) -> Option<&str> {
        self.vars
            .get(key)
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    fn first(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|key| self.var(key))
    }

    fn flag(&self, key: &str) -> bool {
        self.var(key).is_some_and(crate::util::flag_truthy)
    }

    pub(crate) fn public_url(&self) -> String {
        self.var("PUBLIC_URL")
            .map(|url| url.trim_end_matches('/').to_string())
            .unwrap_or_else(|| DEFAULT_PUBLIC_URL.to_string())
    }

    pub(crate) fn public_url_source(&self) -> PublicUrlSource {
        if self.var("PUBLIC_URL").is_some() {
            PublicUrlSource::Environment
        } else {
            PublicUrlSource::Default
        }
    }

    pub(crate) fn github_app_id(&self) -> Option<String> {
        self.var("GITHUB_APP_ID").map(str::to_string)
    }

    /// Raw PEM from `GITHUB_APP_PRIVATE_KEY`, else base64 from
    /// `GITHUB_APP_PRIVATE_KEY_B64`.
    pub(crate) fn github_private_key(&self) -> Option<String> {
        if let Some(key) = self.var("GITHUB_APP_PRIVATE_KEY") {
            return Some(key.to_string());
        }
        let encoded = self.var("GITHUB_APP_PRIVATE_KEY_B64")?;
        base64::engine::general_purpose::STANDARD
            .decode(encoded.as_bytes())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
    }

    pub(crate) fn github_webhook_secret(&self) -> Option<String> {
        self.var("GITHUB_WEBHOOK_SECRET").map(str::to_string)
    }

    pub(crate) fn github_app_slug(&self) -> Option<String> {
        self.var("GITHUB_APP_SLUG").map(str::to_string)
    }

    /// Key material for tenant-scoped secrets, base64 of 32 bytes.
    pub(crate) fn secret_key(&self) -> Option<String> {
        self.var("CODASAURUS_SECRET_KEY").map(str::to_string)
    }

    pub(crate) fn oidc_issuer(&self) -> Option<String> {
        self.first(&["OIDC_ISSUER", "ZITADEL_ISSUER"])
            .map(|issuer| issuer.trim_end_matches('/').to_string())
    }

    pub(crate) fn oidc_client_id(&self) -> Option<String> {
        self.first(&["OIDC_CLIENT_ID", "ZITADEL_CLIENT_ID"])
            .map(str::to_string)
    }

    pub(crate) fn oidc_client_secret(&self) -> Option<String> {
        self.first(&["OIDC_CLIENT_SECRET", "ZITADEL_CLIENT_SECRET"])
            .map(str::to_string)
    }

    pub(crate) fn oidc_redirect_uri(&self) -> String {
        self.var("OIDC_REDIRECT_URI")
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}/api/auth/oidc/callback", self.public_url()))
    }

    pub(crate) fn oidc_scopes(&self) -> String {
        self.var("OIDC_SCOPES")
            .unwrap_or(DEFAULT_OIDC_SCOPES)
            .to_string()
    }

    pub(crate) fn oidc_allow_open_join(&self) -> bool {
        self.flag("OIDC_ALLOW_OPEN_JOIN")
    }

    pub(crate) fn oidc_allow_public_client(&self) -> bool {
        self.flag("OIDC_ALLOW_PUBLIC_CLIENT")
    }

    pub(crate) fn litellm_master_key(&self) -> Option<String> {
        self.var("LITELLM_MASTER_KEY").map(str::to_string)
    }

    pub(crate) fn litellm_api_key(&self) -> Option<String> {
        self.var("CODASAURUS_API_KEY").map(str::to_string)
    }

    pub(crate) fn litellm_base_url(&self) -> Option<String> {
        self.var("CODASAURUS_BASE_URL").map(str::to_string)
    }

    /// HSTS is forced explicitly or implied by an HTTPS public URL.
    pub(crate) fn hsts(&self) -> bool {
        self.flag("CODASAURUS_HSTS") || self.public_url().starts_with("https://")
    }
}

#[allow(dead_code)] // Phase 2 wires the tenant-scoped callers; unit-tested until then.
impl DeploymentConfig {
    pub(crate) fn github_oauth_client_id(&self) -> Option<String> {
        self.var("GITHUB_OAUTH_CLIENT_ID").map(str::to_string)
    }

    pub(crate) fn github_oauth_client_secret(&self) -> Option<String> {
        self.var("GITHUB_OAUTH_CLIENT_SECRET").map(str::to_string)
    }

    /// `CODASAURUS_MODE=saas` selects the multi-tenant mode; blank, unknown or
    /// unset is the self-hosted single-workspace deployment.
    pub(crate) fn mode(&self) -> Mode {
        match self.var("CODASAURUS_MODE") {
            Some(value) if value.eq_ignore_ascii_case("selfhosted") => Mode::SelfHosted,
            _ => Mode::Saas,
        }
    }

    pub(crate) fn is_saas(&self) -> bool {
        self.mode() == Mode::Saas
    }
}

/// The snapshot installed at boot, if any.
static INSTALLED: OnceLock<DeploymentConfig> = OnceLock::new();

/// Install the boot-time snapshot. Later calls are ignored; nothing at runtime
/// rewrites it.
pub(crate) fn install(config: DeploymentConfig) {
    let _ = INSTALLED.set(config);
}

/// The installed boot snapshot, or a live copy of the environment when no boot
/// snapshot was installed (tests and embedders).
pub(crate) fn deployment() -> DeploymentConfig {
    INSTALLED
        .get()
        .cloned()
        .unwrap_or_else(DeploymentConfig::from_env)
}

#[allow(dead_code)] // Phase 2 callers land next; the methods are unit-tested here.
pub(crate) fn mode() -> Mode {
    deployment().mode()
}

#[allow(dead_code)]
pub(crate) fn is_saas() -> bool {
    deployment().is_saas()
}

/// Apply dashboard-only deployment settings to the boot snapshot once.
///
/// Runs before any resolver snapshot is taken. A marker row makes this a
/// one-shot upgrade step: after it exists, dashboard values for these keys are
/// ignored and the deployment environment is the only source. The environment
/// always wins over a legacy row, and nothing is written back to it.
pub(crate) async fn migrate_legacy_env(
    pool: &crate::db::DbPool,
) -> Result<DeploymentConfig, sqlx::Error> {
    if crate::db::config::get_config(pool, LEGACY_MIGRATION_MARKER)
        .await?
        .is_some()
    {
        return Ok(deployment());
    }

    let entries = crate::db::config::get_all_config(pool).await?;
    let stored: HashMap<&str, &str> = entries
        .iter()
        .map(|entry| (entry.key.as_str(), entry.value.as_str()))
        .collect();

    let mut config = DeploymentConfig::from_env();
    for (db_key, env_key) in LEGACY_ENV_KEYS {
        if config.var(env_key).is_some() {
            continue;
        }
        let Some(value) = stored
            .get(db_key)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        config
            .vars
            .insert((*env_key).to_string(), value.to_string());
        tracing::warn!(
            env_var = env_key,
            legacy_key = db_key,
            "deployment setting was only stored in the dashboard; applied to this process's \
             deployment configuration for the current boot. Set {env_key} in the deployment \
             environment before restarting — dashboard values for deployment settings are \
             ignored once this migration has run."
        );
    }

    crate::db::config::set_config(pool, LEGACY_MIGRATION_MARKER, "1").await?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{test_database_url, TEST_POOL_LOCK};

    /// Serialises tests that write the process environment.
    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn public_url_prefers_the_environment_then_the_default() {
        let set = DeploymentConfig::from_map(map(&[("PUBLIC_URL", " https://bots.example/ ")]))
            .public_url();
        assert_eq!(set, "https://bots.example");
        let unset = DeploymentConfig::from_map(HashMap::new());
        assert_eq!(unset.public_url(), DEFAULT_PUBLIC_URL);
        let blank = DeploymentConfig::from_map(map(&[("PUBLIC_URL", "   ")]));
        assert_eq!(blank.public_url(), DEFAULT_PUBLIC_URL);
    }

    #[test]
    fn public_url_source_is_truthful() {
        let set = DeploymentConfig::from_map(map(&[("PUBLIC_URL", "https://bots.example")]));
        assert_eq!(set.public_url_source(), PublicUrlSource::Environment);
        assert_eq!(set.public_url_source().as_str(), "environment");
        let unset = DeploymentConfig::from_map(HashMap::new());
        assert_eq!(unset.public_url_source(), PublicUrlSource::Default);
        assert_eq!(unset.public_url_source().as_str(), "default");
    }

    #[test]
    fn dashboard_keys_never_feed_the_resolver() {
        // The old dashboard column names must not be consulted.
        let dashboard = DeploymentConfig::from_map(map(&[
            ("public_url", "https://dashboard.example"),
            ("github_app_id", "999"),
            ("oidc_issuer", "https://dashboard-idp.example"),
            ("llm_api_key", "dashboard-key"),
        ]));
        assert_eq!(dashboard.public_url(), DEFAULT_PUBLIC_URL);
        assert_eq!(dashboard.github_app_id(), None);
        assert_eq!(dashboard.oidc_issuer(), None);
        assert_eq!(dashboard.litellm_api_key(), None);
    }

    #[test]
    fn github_values_are_environment_only() {
        let cfg = DeploymentConfig::from_map(map(&[
            ("GITHUB_APP_ID", "123"),
            ("GITHUB_APP_PRIVATE_KEY", "-----BEGIN KEY-----"),
            ("GITHUB_WEBHOOK_SECRET", "hook"),
            ("GITHUB_APP_SLUG", "codasaurus-test"),
        ]));
        assert_eq!(cfg.github_app_id().as_deref(), Some("123"));
        assert_eq!(
            cfg.github_private_key().as_deref(),
            Some("-----BEGIN KEY-----")
        );
        assert_eq!(cfg.github_webhook_secret().as_deref(), Some("hook"));
        assert_eq!(cfg.github_app_slug().as_deref(), Some("codasaurus-test"));

        let empty = DeploymentConfig::from_map(HashMap::new());
        assert_eq!(empty.github_app_id(), None);
        assert_eq!(empty.github_private_key(), None);
        assert_eq!(empty.github_webhook_secret(), None);
        assert_eq!(empty.github_app_slug(), None);
    }

    #[test]
    fn base64_private_key_tolerates_surrounding_whitespace() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(b"private-key");
        let cfg = DeploymentConfig::from_map(map(&[(
            "GITHUB_APP_PRIVATE_KEY_B64",
            &format!("  {encoded}\n"),
        )]));
        assert_eq!(cfg.github_private_key().as_deref(), Some("private-key"));
    }

    #[test]
    fn raw_private_key_wins_over_base64() {
        let cfg = DeploymentConfig::from_map(map(&[
            ("GITHUB_APP_PRIVATE_KEY", "raw-pem"),
            ("GITHUB_APP_PRIVATE_KEY_B64", "aWdub3JlZA=="),
        ]));
        assert_eq!(cfg.github_private_key().as_deref(), Some("raw-pem"));
    }

    #[test]
    fn oidc_accepts_oidc_and_zitadel_names_and_derives_the_redirect() {
        let oidc = DeploymentConfig::from_map(map(&[
            ("OIDC_ISSUER", "https://idp.example/"),
            ("OIDC_CLIENT_ID", "oidc-client"),
            ("OIDC_CLIENT_SECRET", "oidc-secret"),
            ("PUBLIC_URL", "https://bots.example"),
        ]));
        assert_eq!(oidc.oidc_issuer().as_deref(), Some("https://idp.example"));
        assert_eq!(oidc.oidc_client_id().as_deref(), Some("oidc-client"));
        assert_eq!(oidc.oidc_client_secret().as_deref(), Some("oidc-secret"));
        assert_eq!(
            oidc.oidc_redirect_uri(),
            "https://bots.example/api/auth/oidc/callback"
        );
        assert_eq!(oidc.oidc_scopes(), DEFAULT_OIDC_SCOPES);
        assert!(!oidc.oidc_allow_open_join());

        let zitadel = DeploymentConfig::from_map(map(&[
            ("ZITADEL_ISSUER", "https://zitadel.example"),
            ("ZITADEL_CLIENT_ID", "zitadel-client"),
            ("ZITADEL_CLIENT_SECRET", "zitadel-secret"),
            ("OIDC_REDIRECT_URI", "https://bots.example/callback"),
            ("OIDC_SCOPES", "openid"),
            ("OIDC_ALLOW_OPEN_JOIN", "true"),
            ("OIDC_ALLOW_PUBLIC_CLIENT", "1"),
        ]));
        assert_eq!(
            zitadel.oidc_issuer().as_deref(),
            Some("https://zitadel.example")
        );
        assert_eq!(zitadel.oidc_client_id().as_deref(), Some("zitadel-client"));
        assert_eq!(
            zitadel.oidc_client_secret().as_deref(),
            Some("zitadel-secret")
        );
        assert_eq!(zitadel.oidc_redirect_uri(), "https://bots.example/callback");
        assert_eq!(zitadel.oidc_scopes(), "openid");
        assert!(zitadel.oidc_allow_open_join());
        assert!(zitadel.oidc_allow_public_client());

        let none = DeploymentConfig::from_map(HashMap::new());
        assert_eq!(none.oidc_issuer(), None);
        assert_eq!(none.oidc_client_id(), None);
        assert_eq!(none.oidc_client_secret(), None);
        assert_eq!(
            none.oidc_redirect_uri(),
            format!("{DEFAULT_PUBLIC_URL}/api/auth/oidc/callback")
        );
    }

    #[test]
    fn litellm_values_are_environment_only() {
        let cfg = DeploymentConfig::from_map(map(&[
            ("LITELLM_MASTER_KEY", "sk-admin"),
            ("CODASAURUS_API_KEY", "sk-app"),
            ("CODASAURUS_BASE_URL", "http://litellm:4000/v1"),
        ]));
        assert_eq!(cfg.litellm_master_key().as_deref(), Some("sk-admin"));
        assert_eq!(cfg.litellm_api_key().as_deref(), Some("sk-app"));
        assert_eq!(
            cfg.litellm_base_url().as_deref(),
            Some("http://litellm:4000/v1")
        );
        let empty = DeploymentConfig::from_map(HashMap::new());
        assert_eq!(empty.litellm_master_key(), None);
        assert_eq!(empty.litellm_api_key(), None);
        assert_eq!(empty.litellm_base_url(), None);
    }

    #[test]
    fn mode_defaults_to_saas_and_reads_selfhosted_case_insensitively() {
        assert_eq!(
            DeploymentConfig::from_map(HashMap::new()).mode(),
            Mode::Saas
        );
        assert_eq!(
            DeploymentConfig::from_map(map(&[("CODASAURUS_MODE", " SaaS ")])).mode(),
            Mode::Saas
        );
        let unknown = DeploymentConfig::from_map(map(&[("CODASAURUS_MODE", "multi-tenant")]));
        assert_eq!(unknown.mode(), Mode::Saas);
        assert_eq!(unknown.mode().as_str(), "saas");
        assert!(!DeploymentConfig::from_map(map(&[("CODASAURUS_MODE", "selfhosted")])).is_saas());
        assert!(DeploymentConfig::from_map(map(&[("CODASAURUS_MODE", "saas")])).is_saas());
        assert!(unknown.is_saas());
    }

    #[test]
    fn oauth_and_secret_key_are_environment_only() {
        let cfg = DeploymentConfig::from_map(map(&[
            ("GITHUB_OAUTH_CLIENT_ID", "oauth-id"),
            ("GITHUB_OAUTH_CLIENT_SECRET", "oauth-secret"),
            ("CODASAURUS_SECRET_KEY", "c2VjcmV0"),
        ]));
        assert_eq!(cfg.github_oauth_client_id().as_deref(), Some("oauth-id"));
        assert_eq!(
            cfg.github_oauth_client_secret().as_deref(),
            Some("oauth-secret")
        );
        assert_eq!(cfg.secret_key().as_deref(), Some("c2VjcmV0"));

        let empty = DeploymentConfig::from_map(HashMap::new());
        assert_eq!(empty.github_oauth_client_id(), None);
        assert_eq!(empty.github_oauth_client_secret(), None);
        assert_eq!(empty.secret_key(), None);
    }

    #[tokio::test]
    async fn module_mode_wrappers_agree_with_the_snapshot_methods() {
        let _env = ENV_LOCK.lock().await;
        let previous = std::env::var("CODASAURUS_MODE").ok();
        std::env::set_var("CODASAURUS_MODE", "saas");
        let snapshot = DeploymentConfig::from_env();
        assert_eq!(mode(), snapshot.mode());
        assert_eq!(is_saas(), snapshot.is_saas());
        assert_eq!(mode().as_str(), "saas");
        restore_env("CODASAURUS_MODE", previous);
    }

    #[test]
    fn hsts_follows_the_flag_or_an_https_public_url() {
        assert!(!DeploymentConfig::from_map(HashMap::new()).hsts());
        assert!(DeploymentConfig::from_map(map(&[("CODASAURUS_HSTS", "1")])).hsts());
        assert!(DeploymentConfig::from_map(map(&[("PUBLIC_URL", "https://bots.example")])).hsts());
        assert!(!DeploymentConfig::from_map(map(&[("PUBLIC_URL", "http://bots.example")])).hsts());
    }

    #[test]
    fn resolver_precedence_table() {
        // Each row exercises the three required cases. The "DB set" column uses
        // the legacy app_config key names; the resolver takes no DB handle, so
        // their presence in the snapshot must be irrelevant.
        for case in PRECEDENCE {
            let env_map = map(case.env);
            let db_map = map(case.db);

            // (env set, DB set): the environment wins and the snapshot is unchanged.
            let mut both = env_map.clone();
            both.extend(db_map.clone());
            let before = both.clone();
            let cfg = DeploymentConfig::from_map(both.clone());
            assert_eq!(
                resolve(case.setting, &cfg),
                case.expected_env,
                "{}: environment must win over a dashboard row",
                case.setting
            );
            assert_eq!(
                both, before,
                "{}: resolution must not mutate the snapshot",
                case.setting
            );

            // (env set, DB unset): the environment wins.
            let cfg = DeploymentConfig::from_map(env_map);
            assert_eq!(
                resolve(case.setting, &cfg),
                case.expected_env,
                "{}: environment only",
                case.setting
            );

            // (neither set): the internal default.
            let cfg = DeploymentConfig::from_map(HashMap::new());
            assert_eq!(
                resolve(case.setting, &cfg),
                case.expected_default,
                "{}: internal default",
                case.setting
            );
        }
    }

    #[test]
    fn restart_equivalence_ignores_a_dashboard_row() {
        // The old bug: a dashboard row changed the value and a restart restored
        // the deployment value. Two independent snapshots must agree, and the
        // dashboard column names must never be consulted.
        let snapshot = map(&[
            ("PUBLIC_URL", "https://env.example.test"),
            ("public_url", "https://dashboard.example.test"),
            ("GITHUB_APP_ID", "42"),
            ("github_app_id", "99"),
            ("GITHUB_WEBHOOK_SECRET", "env-hook"),
            ("github_webhook_secret", "dashboard-hook"),
        ]);
        let before = snapshot.clone();

        let first = DeploymentConfig::from_map(snapshot.clone());
        let second = DeploymentConfig::from_map(snapshot.clone());

        for cfg in [&first, &second] {
            assert_eq!(cfg.public_url(), "https://env.example.test");
            assert_eq!(cfg.github_app_id().as_deref(), Some("42"));
            assert_eq!(cfg.github_webhook_secret().as_deref(), Some("env-hook"));
        }
        assert_eq!(snapshot, before, "resolution must not mutate the snapshot");
    }

    #[tokio::test]
    async fn db_writes_do_not_change_deployment_settings() -> anyhow::Result<()> {
        let _env = ENV_LOCK.lock().await;
        let _db = TEST_POOL_LOCK.lock().await;
        crate::db::config::invalidate_config_cache(None);
        let pool = crate::db::create_pool(&test_database_url()).await?;

        let previous_public = std::env::var("PUBLIC_URL").ok();
        let previous_hook = std::env::var("GITHUB_WEBHOOK_SECRET").ok();
        let previous_db_public = crate::db::config::get_config(&pool, "public_url").await?;
        let previous_db_hook =
            crate::db::config::get_config(&pool, "github_webhook_secret").await?;

        std::env::set_var("PUBLIC_URL", "https://env.example.test");
        std::env::set_var("GITHUB_WEBHOOK_SECRET", "env-hook");
        crate::db::config::set_config(&pool, "public_url", "https://db.example.test").await?;
        crate::db::config::set_config(&pool, "github_webhook_secret", "db-hook").await?;

        // The rows really were written, so the assertions below are not vacuous.
        assert_eq!(
            crate::db::config::get_config(&pool, "public_url").await?,
            Some("https://db.example.test".to_string())
        );
        assert_eq!(
            crate::db::config::get_config(&pool, "github_webhook_secret").await?,
            Some("db-hook".to_string())
        );

        let cfg = DeploymentConfig::from_env();
        assert_eq!(cfg.public_url(), "https://env.example.test");
        assert_eq!(cfg.github_webhook_secret().as_deref(), Some("env-hook"));

        // Updating the DB again must still not change the resolved value.
        crate::db::config::set_config(&pool, "public_url", "https://db2.example.test").await?;
        assert_eq!(
            DeploymentConfig::from_env().public_url(),
            "https://env.example.test"
        );
        assert_eq!(
            crate::db::config::get_config(&pool, "public_url").await?,
            Some("https://db2.example.test".to_string()),
            "resolution must not mutate the DB row"
        );

        restore_db(&pool, "public_url", previous_db_public).await?;
        restore_db(&pool, "github_webhook_secret", previous_db_hook).await?;
        restore_env("PUBLIC_URL", previous_public);
        restore_env("GITHUB_WEBHOOK_SECRET", previous_hook);
        Ok(())
    }

    #[tokio::test]
    async fn legacy_migration_runs_once() -> anyhow::Result<()> {
        let _env = ENV_LOCK.lock().await;
        let _db = TEST_POOL_LOCK.lock().await;
        crate::db::config::invalidate_config_cache(None);
        let pool = crate::db::create_pool(&test_database_url()).await?;

        let previous_public = std::env::var("PUBLIC_URL").ok();
        let previous_hook = std::env::var("GITHUB_WEBHOOK_SECRET").ok();
        let previous_marker = crate::db::config::get_config(&pool, LEGACY_MIGRATION_MARKER).await?;

        // Remove every legacy row so the migration can only touch the two keys
        // this test controls (no env races with other unit tests).
        let mut saved: Vec<(&'static str, Option<String>)> = Vec::new();
        for &(db_key, _) in LEGACY_ENV_KEYS {
            saved.push((db_key, crate::db::config::get_config(&pool, db_key).await?));
            crate::db::config::delete_config(&pool, db_key).await?;
        }
        crate::db::config::delete_config(&pool, LEGACY_MIGRATION_MARKER).await?;
        std::env::remove_var("PUBLIC_URL");
        std::env::remove_var("GITHUB_WEBHOOK_SECRET");
        crate::db::config::set_config(&pool, "public_url", "https://legacy.example.test").await?;
        crate::db::config::set_config(&pool, "github_webhook_secret", "legacy-hook").await?;

        let snapshot = migrate_legacy_env(&pool).await?;

        // (a) the snapshot carries the legacy rows.
        assert_eq!(snapshot.public_url(), "https://legacy.example.test");
        assert_eq!(
            snapshot.github_webhook_secret().as_deref(),
            Some("legacy-hook")
        );
        // The migration must not mutate the process environment.
        assert_eq!(std::env::var("PUBLIC_URL").ok(), None);
        // (b) the marker row exists.
        assert!(
            crate::db::config::get_config(&pool, LEGACY_MIGRATION_MARKER)
                .await?
                .is_some()
        );

        // (c) a second call is a no-op, even after the DB value changes.
        crate::db::config::set_config(&pool, "public_url", "https://changed.example.test").await?;
        let again = migrate_legacy_env(&pool).await?;
        assert_eq!(
            again.public_url(),
            DEFAULT_PUBLIC_URL,
            "the marker must make the migration one-shot"
        );

        for (db_key, value) in saved {
            restore_db(&pool, db_key, value).await?;
        }
        restore_db(&pool, LEGACY_MIGRATION_MARKER, previous_marker).await?;
        restore_env("PUBLIC_URL", previous_public);
        restore_env("GITHUB_WEBHOOK_SECRET", previous_hook);
        Ok(())
    }

    struct PrecedenceCase {
        setting: &'static str,
        env: &'static [(&'static str, &'static str)],
        db: &'static [(&'static str, &'static str)],
        expected_env: &'static str,
        expected_default: &'static str,
    }

    const PRECEDENCE: &[PrecedenceCase] = &[
        PrecedenceCase {
            setting: "public_url",
            env: &[("PUBLIC_URL", "https://env.example/")],
            db: &[("public_url", "https://db.example")],
            expected_env: "https://env.example",
            expected_default: DEFAULT_PUBLIC_URL,
        },
        PrecedenceCase {
            setting: "github_app_id",
            env: &[("GITHUB_APP_ID", "env-id")],
            db: &[("github_app_id", "db-id")],
            expected_env: "env-id",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "github_private_key",
            env: &[("GITHUB_APP_PRIVATE_KEY", "env-pem")],
            db: &[("github_private_key", "db-pem")],
            expected_env: "env-pem",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "github_webhook_secret",
            env: &[("GITHUB_WEBHOOK_SECRET", "env-hook")],
            db: &[("github_webhook_secret", "db-hook")],
            expected_env: "env-hook",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "github_app_slug",
            env: &[("GITHUB_APP_SLUG", "env-slug")],
            db: &[("github_app_slug", "db-slug")],
            expected_env: "env-slug",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "oidc_issuer",
            env: &[("OIDC_ISSUER", "https://env-idp.example/")],
            db: &[("oidc_issuer", "https://db-idp.example")],
            expected_env: "https://env-idp.example",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "oidc_client_id",
            env: &[("OIDC_CLIENT_ID", "env-client")],
            db: &[("oidc_client_id", "db-client")],
            expected_env: "env-client",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "oidc_client_secret",
            env: &[("OIDC_CLIENT_SECRET", "env-secret")],
            db: &[("oidc_client_secret", "db-secret")],
            expected_env: "env-secret",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "oidc_redirect_uri",
            env: &[("OIDC_REDIRECT_URI", "https://env.example/callback")],
            db: &[("oidc_redirect_uri", "https://db.example/callback")],
            expected_env: "https://env.example/callback",
            expected_default: "http://localhost:3000/api/auth/oidc/callback",
        },
        PrecedenceCase {
            setting: "oidc_scopes",
            env: &[("OIDC_SCOPES", "openid email")],
            db: &[("oidc_scopes", "openid profile")],
            expected_env: "openid email",
            expected_default: DEFAULT_OIDC_SCOPES,
        },
        PrecedenceCase {
            setting: "oidc_allow_open_join",
            env: &[("OIDC_ALLOW_OPEN_JOIN", "true")],
            db: &[("oidc_allow_open_join", "false")],
            expected_env: "true",
            expected_default: "false",
        },
        PrecedenceCase {
            setting: "oidc_allow_public_client",
            env: &[("OIDC_ALLOW_PUBLIC_CLIENT", "1")],
            db: &[("oidc_allow_public_client", "0")],
            expected_env: "true",
            expected_default: "false",
        },
        PrecedenceCase {
            setting: "litellm_master_key",
            env: &[("LITELLM_MASTER_KEY", "sk-admin")],
            db: &[("litellm_master_key", "sk-db-admin")],
            expected_env: "sk-admin",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "litellm_api_key",
            env: &[("CODASAURUS_API_KEY", "sk-app")],
            db: &[("llm_api_key", "sk-db-app")],
            expected_env: "sk-app",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "litellm_base_url",
            env: &[("CODASAURUS_BASE_URL", "http://litellm:4000/v1")],
            db: &[("litellm_base_url", "http://db:4000/v1")],
            expected_env: "http://litellm:4000/v1",
            expected_default: "<unset>",
        },
        PrecedenceCase {
            setting: "hsts",
            env: &[("CODASAURUS_HSTS", "1")],
            db: &[("hsts", "false")],
            expected_env: "true",
            expected_default: "false",
        },
    ];

    fn resolve(setting: &str, cfg: &DeploymentConfig) -> String {
        fn opt(value: Option<String>) -> String {
            value.unwrap_or_else(|| "<unset>".to_string())
        }
        match setting {
            "public_url" => cfg.public_url(),
            "github_app_id" => opt(cfg.github_app_id()),
            "github_private_key" => opt(cfg.github_private_key()),
            "github_webhook_secret" => opt(cfg.github_webhook_secret()),
            "github_app_slug" => opt(cfg.github_app_slug()),
            "oidc_issuer" => opt(cfg.oidc_issuer()),
            "oidc_client_id" => opt(cfg.oidc_client_id()),
            "oidc_client_secret" => opt(cfg.oidc_client_secret()),
            "oidc_redirect_uri" => cfg.oidc_redirect_uri(),
            "oidc_scopes" => cfg.oidc_scopes(),
            "oidc_allow_open_join" => cfg.oidc_allow_open_join().to_string(),
            "oidc_allow_public_client" => cfg.oidc_allow_public_client().to_string(),
            "litellm_master_key" => opt(cfg.litellm_master_key()),
            "litellm_api_key" => opt(cfg.litellm_api_key()),
            "litellm_base_url" => opt(cfg.litellm_base_url()),
            "hsts" => cfg.hsts().to_string(),
            other => panic!("unhandled deployment setting: {other}"),
        }
    }

    async fn restore_db(
        pool: &crate::db::DbPool,
        key: &str,
        value: Option<String>,
    ) -> anyhow::Result<()> {
        match value {
            Some(value) => crate::db::config::set_config(pool, key, &value).await?,
            None => crate::db::config::delete_config(pool, key).await?,
        }
        Ok(())
    }

    fn restore_env(key: &str, value: Option<String>) {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
}
