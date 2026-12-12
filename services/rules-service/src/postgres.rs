//! Rules Service — PostgreSQL store.
//!
//! Iteration-0 repairs (see analysis/decision_log.md):
//! - `list_rules` uses the fixed-slot parameter pattern (NULL filter means
//!   "no filter"). The previous dynamic `$n` SQL built placeholders for the
//!   domain/scope/is_active filters but never bound their values.
//! - Migrations run through `sqlx::migrate!` with advisory locking (DD-08),
//!   replacing the `split(';')` runner that corrupted 0002's plpgsql bodies.
//! - `Rule::new` asserts action-domain agreement and would panic on a mismatch;
//!   create/update/preview now guard with `guard_action_domains` (shared with
//!   MemoryStore in store.rs) and return `schema_validation_failed` instead.
//!   (N5 converts the assert to a Result.)
//! - Writes check `rows_affected` for optimistic-lock races.
//!
//! TODO(N5): the JSON-schema validator still expects nested condition/action
//! shapes (`{"cabin": {"value": "Y"}}`) while serde uses flat tagged shapes
//! (`{"field": "cabin", "value": "Y"}`). Until schema.rs is unified with the
//! serde representation, `validator.validate` can reject well-formed rules.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rules_engine::get_validator;
use rules_engine::{Action, Condition, Rule, RuleDomain, RuleScope};
use sqlx::types::Json;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::api::{
    RuleCreateRequest, RulePreviewRequest, RulePreviewResponse, RuleUpdateRequest,
    RuleValidateRequest, RuleValidateResponse,
};
use crate::store::{guard_action_domains, ImpactEstimate, RuleRecord, RuleStore, StoreError};

/// Migrations embedded at compile time and executed with advisory locking (DD-08).
/// Path is relative to this crate's Cargo.toml.
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

const RULE_COLS: &str = "id, domain, name, priority, conditions, actions, scope, effective_from, effective_to, is_active, version, created_at, updated_at, created_by";

#[derive(Debug, FromRow)]
struct RuleRow {
    id: Uuid,
    domain: String,
    name: String,
    priority: i32,
    conditions: Json<Vec<Condition>>,
    actions: Json<Vec<Action>>,
    scope: String,
    effective_from: DateTime<Utc>,
    effective_to: Option<DateTime<Utc>>,
    is_active: bool,
    version: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    created_by: Option<Uuid>,
}

fn domain_to_str(domain: RuleDomain) -> &'static str {
    match domain {
        RuleDomain::Inventory => "inventory",
        RuleDomain::Pricing => "pricing",
    }
}

fn scope_to_str(scope: RuleScope) -> &'static str {
    match scope {
        RuleScope::Flight => "flight",
        RuleScope::Route => "route",
        RuleScope::Network => "network",
        RuleScope::OdPair => "od_pair",
        RuleScope::CustomerSegment => "customer_segment",
    }
}

fn parse_domain(value: &str) -> Result<RuleDomain, StoreError> {
    match value {
        "inventory" => Ok(RuleDomain::Inventory),
        "pricing" => Ok(RuleDomain::Pricing),
        other => Err(StoreError::Internal(format!(
            "unknown domain '{other}'"
        ))),
    }
}

fn parse_scope(value: &str) -> Result<RuleScope, StoreError> {
    match value {
        "flight" => Ok(RuleScope::Flight),
        "route" => Ok(RuleScope::Route),
        "network" => Ok(RuleScope::Network),
        "od_pair" => Ok(RuleScope::OdPair),
        "customer_segment" => Ok(RuleScope::CustomerSegment),
        other => Err(StoreError::Internal(format!(
            "unknown scope '{other}'"
        ))),
    }
}

pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        let pool = PgPool::connect(url)
            .await
            .map_err(|e| StoreError::Internal(format!("connect failed: {e}")))?;
        MIGRATOR
            .run(&pool)
            .await
            .map_err(|e| StoreError::Internal(format!("migration failed: {e}")))?;
        Ok(Self { pool })
    }

    fn rule_from_row(row: RuleRow) -> Result<RuleRecord, StoreError> {
        let rule = Rule {
            id: row.id,
            domain: parse_domain(&row.domain)?,
            name: row.name,
            priority: row.priority,
            conditions: row.conditions.0,
            actions: row.actions.0,
            scope: parse_scope(&row.scope)?,
            effective_from: row.effective_from,
            effective_to: row.effective_to,
            is_active: row.is_active,
            version: row.version,
            created_at: row.created_at,
            updated_at: row.updated_at,
            created_by: row.created_by,
        };
        let created_by = rule.created_by;
        Ok(RuleRecord {
            rule,
            created_by,
        })
    }
}

#[async_trait]
impl RuleStore for PostgresStore {
    async fn create_rule(
        &self,
        req: RuleCreateRequest,
        created_by: Option<Uuid>,
    ) -> Result<RuleRecord, StoreError> {
        guard_action_domains(req.domain, &req.actions)?;

        // TODO(N5): nested-vs-flat schema shape mismatch (see module docs).
        let validator = get_validator();
        let rule_json = serde_json::to_value(&req)
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        validator.validate(&req.domain, &rule_json)?;

        let mut rule = Rule::new(
            req.domain,
            req.name,
            req.priority,
            req.conditions,
            req.actions,
            req.scope,
            req.effective_from,
            req.effective_to,
            created_by,
        );
        rule.is_active = req.is_active.unwrap_or(true);

        sqlx::query(
            "INSERT INTO rules (id, domain, name, priority, conditions, actions, scope, effective_from, effective_to, is_active, version, created_at, updated_at, created_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        )
        .bind(rule.id)
        .bind(domain_to_str(rule.domain))
        .bind(&rule.name)
        .bind(rule.priority)
        .bind(Json(rule.conditions.clone()))
        .bind(Json(rule.actions.clone()))
        .bind(scope_to_str(rule.scope))
        .bind(rule.effective_from)
        .bind(rule.effective_to)
        .bind(rule.is_active)
        .bind(rule.version)
        .bind(rule.created_at)
        .bind(rule.updated_at)
        .bind(rule.created_by)
        .execute(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        Ok(RuleRecord {
            rule,
            created_by,
        })
    }

    async fn get_rule(&self, id: Uuid) -> Result<Option<RuleRecord>, StoreError> {
        let sql = format!("SELECT {RULE_COLS} FROM rules WHERE id = $1");
        let row: Option<RuleRow> = sqlx::query_as(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        row.map(Self::rule_from_row).transpose()
    }

    async fn list_rules(
        &self,
        query: crate::api::RuleListQuery,
    ) -> Result<(Vec<RuleRecord>, Option<String>), StoreError> {
        // Fixed-slot pattern: a NULL filter parameter means "no filter".
        let domain_filter = query.domain.map(domain_to_str);
        let scope_filter = query.scope.map(scope_to_str);
        let limit = i64::from(query.limit.unwrap_or(50).min(200));
        let offset = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse::<i64>().ok())
            .unwrap_or(0)
            .max(0);

        let sql = format!(
            "SELECT {RULE_COLS} FROM rules
             WHERE ($1::text IS NULL OR domain = $1)
               AND ($2::text IS NULL OR scope = $2)
               AND ($3::boolean IS NULL OR is_active = $3)
             ORDER BY priority DESC, created_at DESC, id DESC
             LIMIT $4 OFFSET $5"
        );

        let mut rows: Vec<RuleRow> = sqlx::query_as(&sql)
            .bind(domain_filter)
            .bind(scope_filter)
            .bind(query.is_active)
            .bind(limit + 1)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        // Fetch limit+1 to learn whether another page exists.
        let next_cursor = if rows.len() as i64 > limit {
            rows.pop();
            Some((offset + limit).to_string())
        } else {
            None
        };

        let rules = rows
            .into_iter()
            .map(Self::rule_from_row)
            .collect::<Result<Vec<_>, _>>()?;

        Ok((rules, next_cursor))
    }

    async fn update_rule(
        &self,
        id: Uuid,
        req: RuleUpdateRequest,
    ) -> Result<RuleRecord, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let sql = format!("SELECT {RULE_COLS} FROM rules WHERE id = $1 FOR UPDATE");
        let row: Option<RuleRow> = sqlx::query_as(&sql)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let record = row.map(Self::rule_from_row).transpose()?.ok_or(StoreError::RuleNotFound(id))?;
        let mut rule = record.rule;

        if rule.version != req.version {
            let _ = tx.rollback().await;
            return Err(StoreError::VersionConflict {
                expected: rule.version,
                actual: req.version,
            });
        }

        if let Some(name) = req.name {
            rule.name = name;
        }
        if let Some(priority) = req.priority {
            rule.priority = priority;
        }
        if let Some(ref conditions) = req.conditions {
            rule.conditions = conditions.clone();
        }
        if let Some(ref actions) = req.actions {
            guard_action_domains(rule.domain, actions)?;
            rule.actions = actions.clone();
        }
        if let Some(scope) = req.scope {
            rule.scope = scope;
        }
        if let Some(effective_from) = req.effective_from {
            rule.effective_from = effective_from;
        }
        if let Some(effective_to) = req.effective_to {
            rule.effective_to = Some(effective_to);
        }
        // NOTE: RuleUpdateRequest uses Option<DateTime> rather than
        // Option<Option<DateTime>>, so "clear the end date" is not yet
        // expressible over the API — revisit with N7 servicing semantics.
        if let Some(is_active) = req.is_active {
            rule.is_active = is_active;
        }

        // Re-validate schema when conditions or actions changed.
        // TODO(N5): nested-vs-flat schema shape mismatch (see module docs).
        if req.conditions.is_some() || req.actions.is_some() {
            let validator = get_validator();
            let rule_json =
                serde_json::to_value(&rule).map_err(|e| StoreError::Internal(e.to_string()))?;
            validator.validate(&rule.domain, &rule_json)?;
        }

        rule.version += 1;
        rule.updated_at = Utc::now();

        let result = sqlx::query(
            "UPDATE rules SET name = $2, priority = $3, conditions = $4, actions = $5, scope = $6, effective_from = $7, effective_to = $8, is_active = $9, version = $10, updated_at = $11
             WHERE id = $1 AND version = $12",
        )
        .bind(rule.id)
        .bind(&rule.name)
        .bind(rule.priority)
        .bind(Json(rule.conditions.clone()))
        .bind(Json(rule.actions.clone()))
        .bind(scope_to_str(rule.scope))
        .bind(rule.effective_from)
        .bind(rule.effective_to)
        .bind(rule.is_active)
        .bind(rule.version)
        .bind(rule.updated_at)
        .bind(req.version)
        .execute(&mut *tx)
        .await;

        match result {
            Ok(res) if res.rows_affected() == 1 => {
                tx.commit()
                    .await
                    .map_err(|e| StoreError::Internal(e.to_string()))?;
                Ok(RuleRecord {
                    rule,
                    created_by: record.created_by,
                })
            }
            Ok(_) => {
                let current: Option<i64> =
                    sqlx::query_scalar("SELECT version FROM rules WHERE id = $1")
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(|e| StoreError::Internal(e.to_string()))?;
                let _ = tx.rollback().await;
                Err(StoreError::VersionConflict {
                    expected: req.version,
                    actual: current.unwrap_or(req.version),
                })
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(StoreError::Internal(err.to_string()))
            }
        }
    }

    async fn delete_rule(&self, id: Uuid) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM rules WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() == 0 {
            return Err(StoreError::RuleNotFound(id));
        }
        Ok(())
    }

    async fn preview_rule(
        &self,
        req: RulePreviewRequest,
    ) -> Result<RulePreviewResponse, StoreError> {
        guard_action_domains(req.domain, &req.actions)?;

        let rule = Rule::new(
            req.domain,
            req.name.clone(),
            req.priority,
            req.conditions,
            req.actions,
            req.scope,
            req.effective_from,
            req.effective_to,
            None,
        );

        // Full preview (affected flights / OD pairs) lands with N4/N5 once the
        // evaluator and O&D layer are correct; the shape is contract-stable.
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
        req: RuleValidateRequest,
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