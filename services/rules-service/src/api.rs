use chrono::{DateTime, Utc};
use rules_engine::{Action, Condition, RuleDomain, RuleScope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug, Deserialize, Serialize)]
pub struct RuleCreateRequest {
    pub domain: RuleDomain,
    pub name: String,
    pub priority: i32,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
    pub scope: RuleScope,
    pub effective_from: DateTime<Utc>,
    pub effective_to: Option<DateTime<Utc>>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct RuleUpdateRequest {
    pub name: Option<String>,
    pub priority: Option<i32>,
    pub conditions: Option<Vec<Condition>>,
    pub actions: Option<Vec<Action>>,
    pub scope: Option<RuleScope>,
    pub effective_from: Option<DateTime<Utc>>,
    pub effective_to: Option<DateTime<Utc>>,
    pub is_active: Option<bool>,
    pub version: i64,
}

#[derive(Debug, Serialize)]
pub struct RuleResponse {
    pub id: Uuid,
    pub domain: RuleDomain,
    pub name: String,
    pub priority: i32,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
    pub scope: RuleScope,
    pub effective_from: DateTime<Utc>,
    pub effective_to: Option<DateTime<Utc>>,
    pub is_active: bool,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
}

impl RuleResponse {
    pub fn from_rule(rule: &crate::store::RuleRecord) -> Self {
        Self {
            id: rule.rule.id,
            domain: rule.rule.domain,
            name: rule.rule.name.clone(),
            priority: rule.rule.priority,
            conditions: rule.rule.conditions.clone(),
            actions: rule.rule.actions.clone(),
            scope: rule.rule.scope,
            effective_from: rule.rule.effective_from,
            effective_to: rule.rule.effective_to,
            is_active: rule.rule.is_active,
            version: rule.rule.version,
            created_at: rule.rule.created_at,
            updated_at: rule.rule.updated_at,
            created_by: rule.rule.created_by,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RulePage {
    pub items: Vec<RuleResponse>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RuleListQuery {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub domain: Option<RuleDomain>,
    pub scope: Option<RuleScope>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct RulePreviewRequest {
    pub domain: RuleDomain,
    pub name: String,
    pub priority: i32,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
    pub scope: RuleScope,
    pub effective_from: DateTime<Utc>,
    pub effective_to: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct RulePreviewResponse {
    pub rule_id: Uuid,
    pub rule_name: String,
    pub domain: RuleDomain,
    pub affected_flights: Vec<crate::store::AffectedFlightPreview>,
    pub affected_od_pairs: Vec<crate::store::AffectedOdPairPreview>,
    pub estimated_impact: crate::store::ImpactEstimate,
}

#[derive(Debug, Deserialize)]
pub struct RuleValidateRequest {
    pub domain: RuleDomain,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
}

#[derive(Debug, Serialize)]
pub struct RuleValidateResponse {
    pub valid: bool,
    pub errors: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}
