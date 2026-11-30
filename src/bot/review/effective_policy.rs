use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

use super::ReviewOptions;
use crate::bot::{offline, policy::PolicyPack, strictness, title_fix};
use crate::config::{Config, RepoBotFlags};
use crate::db::{
    models::{AppConfig, Repo},
    review_defaults::{self, ReviewDefaults},
    DbPool,
};
use crate::gates::{resolve_repository_gate, GateOverrides, QualityGate};

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum PolicySource {
    DeploymentDefaults,
    OrganizationDefaults,
    Repository,
}

pub(crate) struct EffectiveReviewPolicy {
    pub(super) config: Config,
    pub(super) options: ReviewOptions,
    pub(super) flags: RepoBotFlags,
    pub(super) pack: PolicyPack,
    pub(super) gate: QualityGate,
    pub(super) block_on_gate_failure: bool,
    pub(super) strictness: strictness::ReviewStrictness,
    pub(super) offline: bool,
    pub(super) llm_enabled: bool,
    strictness_source: PolicySource,
    gate_conditions_source: PolicySource,
    gate_enforcement_source: PolicySource,
    organization_revision: Option<i64>,
}

impl EffectiveReviewPolicy {
    pub(crate) async fn load(
        pool: Option<&DbPool>,
        organization_id: &str,
        repo: Option<&Repo>,
        options: ReviewOptions,
    ) -> Result<Self, sqlx::Error> {
        let (entries, defaults) = match (pool, repo) {
            (Some(pool), Some(repo)) => tokio::try_join!(
                crate::db::config::get_all_config(pool),
                review_defaults::for_repository(pool, organization_id, repo.id)
            )?,
            (Some(pool), None) => (crate::db::config::get_all_config(pool).await?, None),
            (None, _) => (Vec::new(), None),
        };
        let repository = repo
            .and_then(|repo| repo.config_json.as_deref())
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        Ok(Self::resolve(
            Config::load_deployment_defaults(),
            &entries,
            &repository,
            defaults.as_ref(),
            options,
        ))
    }

    fn resolve(
        mut config: Config,
        entries: &[AppConfig],
        repository: &Value,
        defaults: Option<&ReviewDefaults>,
        mut options: ReviewOptions,
    ) -> Self {
        let settings: HashMap<_, _> = entries
            .iter()
            .map(|entry| (entry.key.as_str(), entry.value.as_str()))
            .collect();
        let deployment_strictness = strictness::deployment_default(&config.behavior);
        config.apply_instance_settings(entries);
        let mut flags = config.overlay_repo_config(repository);
        let mut pack = PolicyPack::resolve(
            &settings,
            repository,
            config.pre_merge.max_blocking,
            config.pre_merge.max_warnings,
        );
        let (strictness, strictness_source) = if let Some(value) = pack.review_strictness.as_deref()
        {
            (
                strictness::ReviewStrictness::parse(value),
                PolicySource::Repository,
            )
        } else if let Some(value) = defaults.and_then(|defaults| defaults.strictness.as_deref()) {
            (
                strictness::ReviewStrictness::parse(value),
                PolicySource::OrganizationDefaults,
            )
        } else {
            (deployment_strictness, PolicySource::DeploymentDefaults)
        };
        strictness.apply_to_pack(&mut pack);

        if settings.get("auto_labels_enabled").is_some_and(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "false" | "0" | "no" | "off"
            )
        }) {
            flags.auto_labels = false;
        }
        flags.auto_approve |= settings
            .get("auto_approve")
            .is_some_and(|value| crate::util::flag_truthy(value));
        flags.pr_title_fix = title_fix::resolve_mode(
            flags.pr_title_fix,
            settings.get("pr_title_fix").copied(),
            repository.get("pr_title_fix").is_some(),
        );

        let offline = offline::offline_mode_from_env_and_db(settings.get("offline_mode").copied());
        let llm_enabled = flags.llm_enabled
            && !offline
            && !settings
                .get("llm_provider")
                .is_some_and(|value| value.eq_ignore_ascii_case("disabled"));
        options.auto_describe &= flags.auto_describe;
        options.auto_review_diff &= flags.auto_review_diff && !offline;

        let overrides: GateOverrides = repository
            .get("quality_gate")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let gate_config = resolve_repository_gate(&config.quality_gate, &overrides);
        let block_on_gate_failure = gate_config.block_on_fail;
        let gate = QualityGate::from(gate_config);

        Self {
            config,
            options,
            flags,
            pack,
            gate,
            block_on_gate_failure,
            strictness,
            offline,
            llm_enabled,
            strictness_source,
            gate_conditions_source: repository_or_deployment(overrides.conditions.is_some()),
            gate_enforcement_source: repository_or_deployment(overrides.block_on_fail.is_some()),
            organization_revision: defaults.map(|defaults| defaults.revision),
        }
    }

    /// An allowlisted record shared by review history and repository settings.
    pub(crate) fn snapshot(&self) -> Value {
        let checks = json!(&self.config.checks);
        let check_toggles: BTreeMap<_, _> = checks
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| value.as_bool().map(|enabled| (key, enabled)))
            .collect();
        json!({
            "version": 1,
            "checks": check_toggles,
            "quality_gate": {
                "conditions": self.gate.conditions,
                "block_on_fail": self.block_on_gate_failure,
            },
            "strictness": self.strictness.as_str(),
            "severity_floor": self.pack.min_severity,
            "max_blocking": self.pack.max_blocking,
            "max_warnings": self.pack.max_warnings,
            "create_check_run": self.pack.create_check_run,
            "request_reviewers": self.pack.request_reviewers,
            "auto_labels": self.flags.auto_labels,
            "auto_approve": self.flags.auto_approve,
            "pr_title_fix": self.flags.pr_title_fix.as_str(),
            "auto_describe": self.options.auto_describe,
            "auto_review_diff": self.options.auto_review_diff,
            "llm_enabled": self.llm_enabled,
            "offline": self.offline,
        })
    }

    pub(crate) fn preview(&self) -> Value {
        json!({
            "policy": self.snapshot(),
            "organization_revision": self.organization_revision,
            "sources": {
                "strictness": self.strictness_source,
                "quality_gate_conditions": self.gate_conditions_source,
                "quality_gate_enforcement": self.gate_enforcement_source,
            },
        })
    }
}

fn repository_or_deployment(configured: bool) -> PolicySource {
    if configured {
        PolicySource::Repository
    } else {
        PolicySource::DeploymentDefaults
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_enforcement_override_keeps_custom_rules_and_reports_each_source() {
        let mut config = Config::default();
        config.quality_gate.conditions[0].threshold = 42.0;
        config.checks.exclude_patterns = vec!["private/pattern".into()];
        let defaults = ReviewDefaults {
            strictness: Some("lenient".into()),
            revision: 4,
        };
        let repo = json!({"quality_gate": {"block_on_fail": false}});
        let effective =
            EffectiveReviewPolicy::resolve(config, &[], &repo, Some(&defaults), Default::default());
        let preview = effective.preview();

        assert_eq!(
            preview["policy"]["quality_gate"]["conditions"][0]["threshold"],
            42.0
        );
        assert_eq!(preview["policy"]["quality_gate"]["block_on_fail"], false);
        assert_eq!(preview["policy"]["strictness"], "lenient");
        assert_eq!(preview["sources"]["strictness"], "organization_defaults");
        assert_eq!(preview["organization_revision"], 4);
        assert_eq!(
            preview["sources"]["quality_gate_conditions"],
            "deployment_defaults"
        );
        assert_eq!(preview["sources"]["quality_gate_enforcement"], "repository");
        assert!(!preview.to_string().contains("private/pattern"));
    }
}
