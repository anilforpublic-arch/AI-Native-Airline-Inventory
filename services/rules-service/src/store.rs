use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rules_engine::{
    get_validator, Action, Condition, Rule, RuleDomain, RuleScope, RulesEngineError,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use crate::api::{RulePreviewResponse, RuleValidateResponse};

impl From<RulesEngineError> for StoreError {
    fn from(err: RulesEngineError) -> Self {
        StoreError::SchemaValidation(err.to_string())
    }
}

/// Guard for `Rule::new`'s internal assert: every action must belong to the
/// rule's domain. Returns `schema_validation_failed` (HTTP 422) instead of
/// panicking the worker. Until N5 converts `Rule::new`'s assert into a Result,
/// every call site (memory + postgres, create/update/preview) must go through
/// this guard.
pub(crate) fn guard_action_domains(
    domain: RuleDomain,
    actions: &[Action],
) -> Result<(), StoreError> {
    for action in actions {
        if action.domain() != domain {
            return Err(StoreError::SchemaValidation(format!(
                "action domain {:?} does not match rule domain {:?}",
                action.domain(),
                domain
            )));
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("rule not found: {0}")]
    RuleNotFound(Uuid),
    #[error("version conflict: expected {expected}, got {actual}")]
    VersionConflict { expected: i64, actual: i64 },
    #[error("schema validation failed: {0}")]
    SchemaValidation(String),
    #[error("preview error: {0}")]
    PreviewError(String),
    #[error("internal error: {0}")]
    Internal(String),
}

#[derive(Debug, Clone)]
pub struct RuleRecord {
    pub rule: Rule,
    pub created_by: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffectedFlightPreview {
    pub flight_id: Uuid,
    pub flight_number: String,
    pub departure_date: DateTime<Utc>,
    pub cabins_affected: Vec<CabinImpactPreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CabinImpactPreview {
    pub cabin: String,
    pub current_allocation: u32,
    pub new_allocation: u32,
    pub change_pct: f64,
    pub attribute_combinations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffectedOdPairPreview {
    pub od_pair_id: Uuid,
    pub origin: String,
    pub destination: String,
    pub legs_affected: Vec<LegImpactPreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegImpactPreview {
    pub leg_id: Uuid,
    pub cabin: String,
    pub current_limit: u32,
    pub new_limit: u32,
    pub change_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactEstimate {
    pub total_seats_affected: i32,
    pub revenue_impact_estimate: Option<f64>,
    pub flights_count: usize,
    pub od_pairs_count: usize,
}

#[async_trait]
pub trait RuleStore: Send + Sync {
    async fn create_rule(
        &self,
        req: crate::api::RuleCreateRequest,
        created_by: Option<Uuid>,
    ) -> Result<RuleRecord, StoreError>;
    async fn get_rule(&self, id: Uuid) -> Result<Option<RuleRecord>, StoreError>;
    async fn list_rules(
        &self,
        query: crate::api::RuleListQuery,
    ) -> Result<(Vec<RuleRecord>, Option<String>), StoreError>;
    async fn update_rule(
        &self,
        id: Uuid,
        req: crate::api::RuleUpdateRequest,
    ) -> Result<RuleRecord, StoreError>;
    async fn delete_rule(&self, id: Uuid) -> Result<(), StoreError>;
    async fn preview_rule(
        &self,
        req: crate::api::RulePreviewRequest,
    ) -> Result<RulePreviewResponse, StoreError>;
    async fn validate_rule(
        &self,
        req: crate::api::RuleValidateRequest,
    ) -> Result<RuleValidateResponse, StoreError>;
}

pub struct MemoryStore {
    rules: Mutex<BTreeMap<Uuid, RuleRecord>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self {
            rules: Mutex::new(BTreeMap::new()),
        }
    }
}

#[async_trait]
impl RuleStore for MemoryStore {
    async fn create_rule(
        &self,
        req: crate::api::RuleCreateRequest,
        created_by: Option<Uuid>,
    ) -> Result<RuleRecord, StoreError> {
        let actions = req.actions.clone();
        let conditions = req.conditions.clone();
        guard_action_domains(req.domain, &actions)?;

        // TODO(N5): nested-vs-flat JSON-schema shape mismatch can reject
        // well-formed rules until schema.rs is unified with serde tagged shapes.
        let validator = get_validator();
        let rule_json =
            serde_json::to_value(&req).map_err(|e| StoreError::Internal(e.to_string()))?;
        validator.validate(&req.domain, &rule_json)?;

        let rule = Rule::new(
            req.domain,
            req.name,
            req.priority,
            conditions,
            actions,
            req.scope,
            req.effective_from,
            req.effective_to,
            created_by,
        );

        let mut rule = rule;
        rule.is_active = req.is_active.unwrap_or(true);

        let id = rule.id;
        self.rules.lock().unwrap().insert(
            id,
            RuleRecord {
                rule: rule.clone(),
                created_by,
            },
        );
        Ok(RuleRecord { rule, created_by })
    }

    async fn get_rule(&self, id: Uuid) -> Result<Option<RuleRecord>, StoreError> {
        Ok(self.rules.lock().unwrap().get(&id).cloned())
    }

    async fn list_rules(
        &self,
        query: crate::api::RuleListQuery,
    ) -> Result<(Vec<RuleRecord>, Option<String>), StoreError> {
        let rules = self.rules.lock().unwrap();
        let mut filtered: Vec<RuleRecord> = rules.values().cloned().collect();

        if let Some(domain) = query.domain {
            filtered.retain(|r| r.rule.domain == domain);
        }
        if let Some(scope) = query.scope {
            filtered.retain(|r| r.rule.scope == scope);
        }
        if let Some(is_active) = query.is_active {
            filtered.retain(|r| r.rule.is_active == is_active);
        }

        filtered.sort_by(|a, b| {
            b.rule
                .priority
                .cmp(&a.rule.priority)
                .then_with(|| b.rule.created_at.cmp(&a.rule.created_at))
        });

        let limit = query.limit.unwrap_or(50).min(200) as usize;
        let start = query
            .cursor
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(0);
        let end = (start + limit).min(filtered.len());

        let page = filtered[start..end].to_vec();
        let next_cursor = if end < filtered.len() {
            Some(end.to_string())
        } else {
            None
        };

        Ok((page, next_cursor))
    }

    async fn update_rule(
        &self,
        id: Uuid,
        req: crate::api::RuleUpdateRequest,
    ) -> Result<RuleRecord, StoreError> {
        let mut rules = self.rules.lock().unwrap();
        let record = rules.get_mut(&id).ok_or(StoreError::RuleNotFound(id))?;

        if record.rule.version != req.version {
            return Err(StoreError::VersionConflict {
                expected: record.rule.version,
                actual: req.version,
            });
        }

        if let Some(name) = req.name {
            record.rule.name = name;
        }
        if let Some(priority) = req.priority {
            record.rule.priority = priority;
        }
        if let Some(ref conditions) = req.conditions {
            record.rule.conditions = conditions.clone();
        }
        if let Some(ref actions) = req.actions {
            guard_action_domains(record.rule.domain, actions)?;
            record.rule.actions = actions.clone();
        }
        if let Some(scope) = req.scope {
            record.rule.scope = scope;
        }
        if let Some(effective_from) = req.effective_from {
            record.rule.effective_from = effective_from;
        }
        if let Some(effective_to) = req.effective_to {
            record.rule.effective_to = Some(effective_to);
        }
        if let Some(is_active) = req.is_active {
            record.rule.is_active = is_active;
        }

        // Validate if conditions or actions changed
        if req.conditions.is_some() || req.actions.is_some() {
            let validator = get_validator();
            let rule_json = serde_json::to_value(&record.rule)
                .map_err(|e| StoreError::Internal(e.to_string()))?;
            validator.validate(&record.rule.domain, &rule_json)?;
        }

        record.rule.version += 1;
        record.rule.updated_at = Utc::now();

        Ok(record.clone())
    }

    async fn delete_rule(&self, id: Uuid) -> Result<(), StoreError> {
        self.rules.lock().unwrap().remove(&id);
        Ok(())
    }

    async fn preview_rule(
        &self,
        req: crate::api::RulePreviewRequest,
    ) -> Result<RulePreviewResponse, StoreError> {
        let actions = req.actions.clone();
        let conditions = req.conditions.clone();
        guard_action_domains(req.domain, &actions)?;

        // For memory store, return mock preview
        let rule = Rule::new(
            req.domain,
            req.name.clone(),
            req.priority,
            conditions,
            actions,
            req.scope,
            req.effective_from,
            req.effective_to,
            None,
        );

        Ok(RulePreviewResponse {
            rule_id: rule.id,
            rule_name: req.name,
            domain: req.domain,
            affected_flights: vec![],
            affected_od_pairs: vec![],
            estimated_impact: ImpactEstimate {
                total_seats_affected: 0,
                revenue_impact_estimate: None,
                flights_count: 0,
                od_pairs_count: 0,
            },
        })
    }

    async fn validate_rule(
        &self,
        req: crate::api::RuleValidateRequest,
    ) -> Result<RuleValidateResponse, StoreError> {
        let validator = get_validator();
        let mut errors = Vec::new();

        for condition in &req.conditions {
            let cond_json =
                serde_json::to_value(condition).map_err(|e| StoreError::Internal(e.to_string()))?;
            if let Err(e) = validator.validate_condition(&req.domain, &cond_json) {
                errors.push(e.to_string());
            }
        }

        for action in &req.actions {
            let action_json =
                serde_json::to_value(action).map_err(|e| StoreError::Internal(e.to_string()))?;
            if let Err(e) = validator.validate_action(&req.domain, &action_json) {
                errors.push(e.to_string());
            }
        }

        Ok(RuleValidateResponse {
            valid: errors.is_empty(),
            errors,
        })
    }
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn RuleStore>,
}

impl AppState {
    pub fn memory() -> Self {
        Self {
            store: Arc::new(MemoryStore::new()),
        }
    }

    pub async fn postgres(url: &str) -> Result<Self, StoreError> {
        let store = crate::postgres::PostgresStore::connect(url).await?;
        Ok(Self {
            store: Arc::new(store),
        })
    }
}
