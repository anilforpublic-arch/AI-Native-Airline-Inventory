//! Offer Service store layer
//! PRD §3.3, §5.2.6
//!
//! Schema contract: `offers` table from migrations/0002_phase_a_entities.sql;
//! `seat_holds` / `seat_hold_legs` from migrations/0001_inventory_init.sql.
//!
//! TODO(N6): accept_offer must call inventory-service hold API (FR-HLD-02..06)
//! and populate seat_hold_legs with real (flight_id, inventory_record_id) rows.
//! Iteration 0 persists a schema-valid seat_holds row only.

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use inventory_core::AttributeCombination;
use num_traits::cast::ToPrimitive;
use offer_core::{Offer, OfferComponent, OfferError, OfferStatus, Result};
use rules_engine::{Action, EvaluationContext, Rule, RuleDomain, RuleEvaluator};
use sqlx::types::{BigDecimal, Json};
use sqlx::{FromRow, PgPool};
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

/// Offer record with metadata
#[derive(Debug, Clone)]
pub struct OfferRecord {
    pub offer: Offer,
    pub created_by: Option<Uuid>,
}

/// Offer hold TTL (Q13 decision: 20-minute offer TTL)
pub const HOLD_TTL: TimeDelta = TimeDelta::minutes(20);

/// Serialize OfferStatus to its lowercase DB/JSON string via serde
pub fn status_to_db(status: OfferStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "draft".to_string())
}

/// Deserialize OfferStatus from its DB string; unknown values map to Draft
pub fn status_from_db(s: &str) -> OfferStatus {
    serde_json::from_value::<OfferStatus>(serde_json::Value::String(s.to_string()))
        .unwrap_or(OfferStatus::Draft)
}

/// f64 -> BigDecimal for NUMERIC columns
fn to_bigdecimal(v: f64) -> Result<BigDecimal> {
    BigDecimal::from_str(&format!("{v}"))
        .map_err(|e| OfferError::Internal(format!("numeric conversion failed: {e}")))
}

fn apply_bounds(
    p: &rules_engine::PricingAction,
    min_bound: &mut Option<f64>,
    max_bound: &mut Option<f64>,
) {
    if let Some(min) = p.min_price {
        *min_bound = Some(min_bound.map_or(min, |cur| cur.max(min)));
    }
    if let Some(max) = p.max_price {
        *max_bound = Some(max_bound.map_or(max, |cur| cur.min(max)));
    }
}
/// Evaluate Pricing-domain rules against each offer component and produce
/// adjusted component prices, applied modifiers, applied rules, and a total.
/// priority order (highest first, as returned by `evaluate_all`).
fn price_components(
    rules: &[Rule],
    offer: &Offer,
    req: &crate::api::OfferPriceRequest,
) -> (
    Vec<crate::api::ComponentPrice>,
    Vec<crate::api::AppliedRule>,
    f64,
) {
    let evaluator = RuleEvaluator::new();
    let pricing_rules: Vec<Rule> = rules
        .iter()
        .filter(|r| r.domain == RuleDomain::Pricing)
        .cloned()
        .collect();

    let now = Utc::now();
    let corporate_id = req.corporate_contract_id.map(|c| c.to_string());

    let mut component_prices = Vec::new();
    let mut applied_rules = Vec::new();
    let mut total = 0.0;

    for component in &offer.components {
        let base_price = component.price;
        let mut adjusted_price = base_price;
        let mut modifiers: Vec<crate::api::PriceModifier> = Vec::new();
        let mut min_bound: Option<f64> = None;
        let mut max_bound: Option<f64> = None;

        let attribute_combination = AttributeCombination(component.attributes.clone());
        let context = EvaluationContext::new(now)
            .with_customer(
                None,
                req.channel.clone(),
                req.loyalty_tier.clone(),
                corporate_id.clone(),
            )
            .with_product(
                component.product_code.clone(),
                attribute_combination,
                component.price,
            );

        let results = evaluator
            .evaluate_all(&pricing_rules, &context)
            .unwrap_or_default();

        for result in &results {
            applied_rules.push(crate::api::AppliedRule {
                rule_id: result.rule_id,
                rule_name: result.rule_name.clone(),
                domain: RuleDomain::Pricing,
                priority: result.priority,
            });

            let component_product_code = &component.product_code;

            for action in &result.actions_triggered {
                match action {
                    Action::SetBasePrice(p) => {
                        if p.product_code.is_none()
                            || p.product_code
                                .as_ref()
                                .map_or(false, |pc| pc == component_product_code)
                        {
                            if let Some(amount) = p.modifier_amount {
                                adjusted_price = amount;
                                modifiers.push(crate::api::PriceModifier {
                                    rule_id: result.rule_id,
                                    rule_name: result.rule_name.clone(),
                                    modifier_type: "set_base_price".to_string(),
                                    value: amount,
                                });
                            }
                        }
                        apply_bounds(p, &mut min_bound, &mut max_bound);
                    }
                    Action::SetPriceModifier(p) => {
                        // Record-only: does not mutate the running price;
                        // only logs the modifier entry.
                        if let Some(pct) = p.modifier_pct {
                            if p.product_code.is_none()
                                || p.product_code
                                    .as_ref()
                                    .map_or(false, |pc| pc == component_product_code)
                            {
                                modifiers.push(crate::api::PriceModifier {
                                    rule_id: result.rule_id,
                                    rule_name: result.rule_name.clone(),
                                    modifier_type: "set_price_modifier".to_string(),
                                    value: pct as f64,
                                });
                            }
                        }
                        if let Some(amount) = p.modifier_amount {
                            if p.product_code.is_none()
                                || p.product_code
                                    .as_ref()
                                    .map_or(false, |pc| pc == component_product_code)
                            {
                                modifiers.push(crate::api::PriceModifier {
                                    rule_id: result.rule_id,
                                    rule_name: result.rule_name.clone(),
                                    modifier_type: "set_price_modifier".to_string(),
                                    value: amount,
                                });
                            }
                        }
                        apply_bounds(p, &mut min_bound, &mut max_bound);
                    }
                    Action::ApplyDiscount(p) => {
                        if p.product_code.is_none()
                            || p.product_code
                                .as_ref()
                                .map_or(false, |pc| pc == component_product_code)
                        {
                            if let Some(pct) = p.modifier_pct {
                                adjusted_price *= 1.0 - pct.abs() as f64 / 100.0;
                                modifiers.push(crate::api::PriceModifier {
                                    rule_id: result.rule_id,
                                    rule_name: result.rule_name.clone(),
                                    modifier_type: "apply_discount".to_string(),
                                    value: pct.abs() as f64,
                                });
                            }
                        }
                        apply_bounds(p, &mut min_bound, &mut max_bound);
                    }
                    Action::ApplySurcharge(p) => {
                        if p.product_code.is_none()
                            || p.product_code
                                .as_ref()
                                .map_or(false, |pc| pc == component_product_code)
                        {
                            if let Some(pct) = p.modifier_pct {
                                adjusted_price *= 1.0 + pct as f64 / 100.0;
                                modifiers.push(crate::api::PriceModifier {
                                    rule_id: result.rule_id,
                                    rule_name: result.rule_name.clone(),
                                    modifier_type: "apply_surcharge".to_string(),
                                    value: pct as f64,
                                });
                            }
                        }
                        apply_bounds(p, &mut min_bound, &mut max_bound);
                    }
                    _ => {}
                }
            }
        }

        // Clamp to the intersection of all min/max bounds from fired rules.
        if let Some(min) = min_bound {
            adjusted_price = adjusted_price.max(min);
        }
        if let Some(max) = max_bound {
            adjusted_price = adjusted_price.min(max);
        }

        total += adjusted_price;

        component_prices.push(crate::api::ComponentPrice {
            component_id: component.id,
            product_code: component.product_code.clone(),
            base_price: component.price,
            adjusted_price,
            currency: component.currency.clone(),
            modifiers,
        });
    }

    (component_prices, applied_rules, total)
}

/// Offer store trait
#[async_trait]
pub trait OfferStore: Send + Sync {
    async fn create_offer(
        &self,
        req: offer_core::OfferCreate,
        created_by: Option<Uuid>,
    ) -> Result<OfferRecord>;
    async fn get_offer(&self, id: Uuid) -> Result<Option<OfferRecord>>;
    async fn get_offer_by_offer_id(&self, offer_id: &str) -> Result<Option<OfferRecord>>;
    async fn list_offers(
        &self,
        query: crate::api::OfferListQuery,
    ) -> Result<(Vec<OfferRecord>, Option<String>)>;
    async fn update_offer(
        &self,
        id: Uuid,
        req: crate::api::OfferUpdateRequest,
    ) -> Result<OfferRecord>;
    async fn delete_offer(&self, id: Uuid) -> Result<()>;

    // Pricing
    async fn price_offer(
        &self,
        offer_id: Uuid,
        req: crate::api::OfferPriceRequest,
    ) -> Result<crate::api::OfferPriceResponse>;

    // Acceptance
    async fn accept_offer(
        &self,
        offer_id: Uuid,
        req: crate::api::OfferAcceptRequest,
    ) -> Result<crate::api::OfferAcceptResponse>;
}

/// In-memory store implementation
pub struct MemoryStore {
    offers: tokio::sync::RwLock<std::collections::BTreeMap<Uuid, OfferRecord>>,
    offer_ids: tokio::sync::RwLock<std::collections::BTreeMap<String, Uuid>>,
    pricing_rules: tokio::sync::RwLock<Vec<Rule>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self {
            offers: tokio::sync::RwLock::new(std::collections::BTreeMap::new()),
            offer_ids: tokio::sync::RwLock::new(std::collections::BTreeMap::new()),
            pricing_rules: tokio::sync::RwLock::new(Vec::new()),
        }
    }

    /// Inject pricing rules for test use. Rules are evaluated against each
    /// component when `price_offer` is called.
    pub async fn set_pricing_rules(&self, rules: Vec<Rule>) {
        let mut rules_guard = self.pricing_rules.write().await;
        *rules_guard = rules;
    }

    /// Shared construction logic used by both stores' create paths.
    fn build_offer(req: &offer_core::OfferCreate) -> Result<Offer> {
        let mut offer = Offer::new(
            req.offer_id.clone(),
            req.customer_id,
            req.shopping_session_id,
            req.currency.clone(),
            req.validity_expires_at,
        );

        for comp_req in &req.components {
            // TODO(N6): look up product via product-service for real price/name;
            // iteration 0 uses product_code as placeholder name and zero price.
            let component = OfferComponent {
                id: Uuid::new_v4(),
                component_type: comp_req.component_type,
                product_code: comp_req.product_code.clone(),
                product_name: comp_req.product_code.clone(),
                quantity: comp_req.quantity,
                price: 0.0,
                currency: offer.currency.clone(),
                attributes: comp_req.attributes.clone().unwrap_or_default(),
                created_at: Utc::now(),
            };
            offer.add_component(component);
        }

        offer.recalculate_total();
        offer.transition_status(OfferStatus::Active)?;
        Ok(offer)
    }
}

#[async_trait]
impl OfferStore for MemoryStore {
    async fn create_offer(
        &self,
        req: offer_core::OfferCreate,
        created_by: Option<Uuid>,
    ) -> Result<OfferRecord> {
        // Validate offer_id uniqueness before constructing
        {
            let mut offer_ids = self.offer_ids.write().await;
            if offer_ids.contains_key(&req.offer_id) {
                return Err(OfferError::DuplicateOfferId(req.offer_id));
            }
        }

        let offer = Self::build_offer(&req)?;

        {
            let mut offer_ids = self.offer_ids.write().await;
            offer_ids.insert(offer.offer_id.clone(), offer.id);
        }

        let record = OfferRecord {
            offer: offer.clone(),
            created_by,
        };
        let mut offers = self.offers.write().await;
        offers.insert(offer.id, record.clone());

        Ok(record)
    }

    async fn get_offer(&self, id: Uuid) -> Result<Option<OfferRecord>> {
        let offers = self.offers.read().await;
        Ok(offers.get(&id).cloned())
    }

    async fn get_offer_by_offer_id(&self, offer_id: &str) -> Result<Option<OfferRecord>> {
        let offer_ids = self.offer_ids.read().await;
        if let Some(id) = offer_ids.get(offer_id) {
            let offers = self.offers.read().await;
            Ok(offers.get(id).cloned())
        } else {
            Ok(None)
        }
    }

    async fn list_offers(
        &self,
        query: crate::api::OfferListQuery,
    ) -> Result<(Vec<OfferRecord>, Option<String>)> {
        let offers = self.offers.read().await;
        let mut filtered: Vec<OfferRecord> = offers.values().cloned().collect();

        if let Some(customer_id) = query.customer_id {
            filtered.retain(|o| o.offer.customer_id == Some(customer_id));
        }
        if let Some(status) = query.status {
            filtered.retain(|o| o.offer.status == status);
        }
        if let Some(session_id) = query.shopping_session_id {
            filtered.retain(|o| o.offer.shopping_session_id == Some(session_id));
        }

        filtered.sort_by(|a, b| b.offer.created_at.cmp(&a.offer.created_at));

        let limit = query.limit.unwrap_or(50).min(200) as usize;
        let start = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(0);
        if start >= filtered.len() {
            return Ok((Vec::new(), None));
        }
        let end = (start + limit).min(filtered.len());

        let page = filtered[start..end].to_vec();
        let next_cursor = if end < filtered.len() {
            Some(end.to_string())
        } else {
            None
        };

        Ok((page, next_cursor))
    }

    async fn update_offer(
        &self,
        id: Uuid,
        req: crate::api::OfferUpdateRequest,
    ) -> Result<OfferRecord> {
        let mut offers = self.offers.write().await;
        let record = offers.get_mut(&id).ok_or(OfferError::NotFound(id))?;

        if record.offer.version != req.version {
            return Err(OfferError::Validation(format!(
                "Version conflict: expected {}, got {}",
                record.offer.version, req.version
            )));
        }

        if let Some(status) = req.status {
            record.offer.transition_status(status)?;
        }
        if let Some(score) = req.ai_personalization_score {
            record.offer.ai_personalization_score = Some(score);
        }

        record.offer.updated_at = Utc::now();
        record.offer.version += 1;

        Ok(record.clone())
    }

    async fn delete_offer(&self, id: Uuid) -> Result<()> {
        let mut offers = self.offers.write().await;
        if let Some(record) = offers.remove(&id) {
            let mut offer_ids = self.offer_ids.write().await;
            offer_ids.remove(&record.offer.offer_id);
        }
        Ok(())
    }

    async fn price_offer(
        &self,
        offer_id: Uuid,
        req: crate::api::OfferPriceRequest,
    ) -> Result<crate::api::OfferPriceResponse> {
        let offers = self.offers.read().await;
        let record = offers
            .get(&offer_id)
            .ok_or(OfferError::NotFound(offer_id))?;
        let rules = self.pricing_rules.read().await;

        let (component_prices, applied_rules, total) =
            price_components(&rules, &record.offer, &req);

        Ok(crate::api::OfferPriceResponse {
            offer_id,
            total_price: total,
            currency: record.offer.currency.clone(),
            component_prices,
            applied_rules,
            valid_until: record.offer.validity_expires_at,
        })
    }

    async fn accept_offer(
        &self,
        offer_id: Uuid,
        _req: crate::api::OfferAcceptRequest,
    ) -> Result<crate::api::OfferAcceptResponse> {
        let mut offers = self.offers.write().await;
        let record = offers
            .get_mut(&offer_id)
            .ok_or(OfferError::NotFound(offer_id))?;

        if !record.offer.is_valid() {
            return Err(OfferError::InvalidState(record.offer.status));
        }

        record.offer.transition_status(OfferStatus::Accepted)?;

        // TODO(N6): create a real hold via inventory-service (FR-HLD) and store
        // seat_hold_legs. Iteration 0 returns a placeholder hold id.
        let hold_id = Uuid::new_v4();
        let expires_at = Utc::now() + HOLD_TTL;

        Ok(crate::api::OfferAcceptResponse {
            hold_id,
            offer_id,
            expires_at,
            status: "active".to_string(),
        })
    }
}

/// PostgreSQL store implementation
pub struct PostgresStore {
    pool: PgPool,
    pricing_rules: tokio::sync::RwLock<Vec<Rule>>,
}

impl PostgresStore {
    /// Connect and return the store. Migrations are applied externally via
    /// sqlx-cli / sqlx::migrate! (DD-08, iteration N1) — not from service code.
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = PgPool::connect(url)
            .await
            .map_err(|e| OfferError::Internal(format!("connect failed: {e}")))?;
        Ok(Self {
            pool,
            pricing_rules: tokio::sync::RwLock::new(Vec::new()),
        })
    }

    /// Inject pricing rules for test use. Rules are evaluated against each
    /// component when `price_offer` is called.
    pub async fn set_pricing_rules(&self, rules: Vec<Rule>) {
        let mut rules_guard = self.pricing_rules.write().await;
        *rules_guard = rules;
    }

    /// Map a sqlx error, translating unique-violation (23505) on offers.offer_id
    /// into DuplicateOfferId.
    fn map_sqlx_err(e: sqlx::Error, offer_id: Option<&str>) -> OfferError {
        match &e {
            sqlx::Error::Database(db)
                if db.code().as_deref() == Some("23505") && offer_id.is_some() =>
            {
                OfferError::DuplicateOfferId(offer_id.unwrap().to_string())
            }
            other => OfferError::Internal(other.to_string()),
        }
    }

    fn row_to_offer(row: OfferRow) -> Result<Offer> {
        let components: Vec<OfferComponent> = serde_json::from_value(row.components.0)
            .map_err(|e| OfferError::Internal(format!("components deserialization failed: {e}")))?;

        Ok(Offer {
            id: row.id,
            offer_id: row.offer_id,
            customer_id: row.customer_id,
            shopping_session_id: row.shopping_session_id,
            total_price: row.total_price.to_f64().unwrap_or(0.0),
            currency: row.currency,
            components,
            validity_expires_at: row.validity_expires_at,
            status: status_from_db(&row.status),
            ai_personalization_score: row
                .ai_personalization_score
                .map(|v| v.to_f64().unwrap_or(0.0)),
            version: row.version,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

#[derive(Debug, FromRow)]
struct OfferRow {
    id: Uuid,
    offer_id: String,
    customer_id: Option<Uuid>,
    shopping_session_id: Option<Uuid>,
    total_price: BigDecimal,
    currency: String,
    components: Json<serde_json::Value>,
    validity_expires_at: DateTime<Utc>,
    status: String,
    ai_personalization_score: Option<BigDecimal>,
    version: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[async_trait]
impl OfferStore for PostgresStore {
    async fn create_offer(
        &self,
        req: offer_core::OfferCreate,
        created_by: Option<Uuid>,
    ) -> Result<OfferRecord> {
        let offer = MemoryStore::build_offer(&req)?;

        let components_json = Json(
            serde_json::to_value(&offer.components)
                .map_err(|e| OfferError::Internal(e.to_string()))?,
        );
        let total_price = to_bigdecimal(offer.total_price)?;

        sqlx::query(
            r#"
            INSERT INTO offers (id, offer_id, customer_id, shopping_session_id, total_price, currency,
                                components, validity_expires_at, status, ai_personalization_score,
                                version, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
            "#,
        )
        .bind(offer.id)
        .bind(&offer.offer_id)
        .bind(offer.customer_id)
        .bind(offer.shopping_session_id)
        .bind(total_price)
        .bind(&offer.currency)
        .bind(components_json)
        .bind(offer.validity_expires_at)
        .bind(status_to_db(offer.status))
        .bind(None::<BigDecimal>)
        .bind(offer.version)
        .bind(offer.created_at)
        .bind(offer.updated_at)
        .execute(&self.pool)
        .await
        .map_err(|e| Self::map_sqlx_err(e, Some(&offer.offer_id)))?;

        Ok(OfferRecord { offer, created_by })
    }

    async fn get_offer(&self, id: Uuid) -> Result<Option<OfferRecord>> {
        let row: Option<OfferRow> = sqlx::query_as("SELECT * FROM offers WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        Ok(row
            .map(Self::row_to_offer)
            .transpose()?
            .map(|offer| OfferRecord {
                offer,
                created_by: None,
            }))
    }

    async fn get_offer_by_offer_id(&self, offer_id: &str) -> Result<Option<OfferRecord>> {
        let row: Option<OfferRow> = sqlx::query_as("SELECT * FROM offers WHERE offer_id = $1")
            .bind(offer_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        Ok(row
            .map(Self::row_to_offer)
            .transpose()?
            .map(|offer| OfferRecord {
                offer,
                created_by: None,
            }))
    }

    async fn list_offers(
        &self,
        query: crate::api::OfferListQuery,
    ) -> Result<(Vec<OfferRecord>, Option<String>)> {
        // Fixed-slot query: every filter is always bound (NULL means "no filter").
        // Avoids the dynamic-placeholder/unbound-params bug of the previous version.
        let limit = query.limit.unwrap_or(50).min(200) as i64;
        let start: i64 = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let status = query.status.map(status_to_db);

        let rows: Vec<OfferRow> = sqlx::query_as(
            r#"
            SELECT * FROM offers
            WHERE ($1::uuid IS NULL OR customer_id = $1)
              AND ($2::text IS NULL OR status = $2)
              AND ($3::uuid IS NULL OR shopping_session_id = $3)
            ORDER BY created_at DESC, id DESC
            LIMIT $4 OFFSET $5
            "#,
        )
        .bind(query.customer_id)
        .bind(status)
        .bind(query.shopping_session_id)
        .bind(limit + 1)
        .bind(start)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        let mut offers: Vec<OfferRecord> = rows
            .into_iter()
            .map(Self::row_to_offer)
            .map(|o| {
                o.map(|offer| OfferRecord {
                    offer,
                    created_by: None,
                })
            })
            .collect::<std::result::Result<_, OfferError>>()?;

        let next_cursor = if offers.len() as i64 > limit {
            offers.truncate(limit as usize);
            Some((start + limit).to_string())
        } else {
            None
        };

        Ok((offers, next_cursor))
    }

    async fn update_offer(
        &self,
        id: Uuid,
        req: crate::api::OfferUpdateRequest,
    ) -> Result<OfferRecord> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let row: Option<OfferRow> = sqlx::query_as("SELECT * FROM offers WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let mut offer = row
            .map(Self::row_to_offer)
            .transpose()?
            .ok_or(OfferError::NotFound(id))?;

        if offer.version != req.version {
            return Err(OfferError::Validation(format!(
                "Version conflict: expected {}, got {}",
                offer.version, req.version
            )));
        }

        if let Some(status) = req.status {
            offer.transition_status(status)?;
        }
        if let Some(score) = req.ai_personalization_score {
            offer.ai_personalization_score = Some(score);
        }

        offer.updated_at = Utc::now();
        offer.version += 1;

        let components_json = Json(
            serde_json::to_value(&offer.components)
                .map_err(|e| OfferError::Internal(e.to_string()))?,
        );
        let total_price = to_bigdecimal(offer.total_price)?;
        let ai_score = offer
            .ai_personalization_score
            .map(to_bigdecimal)
            .transpose()?;

        let result = sqlx::query(
            "UPDATE offers SET total_price = $2, currency = $3, components = $4, validity_expires_at = $5,
             status = $6, ai_personalization_score = $7, version = $8, updated_at = $9
             WHERE id = $1 AND version = $10",
        )
        .bind(offer.id)
        .bind(total_price)
        .bind(&offer.currency)
        .bind(components_json)
        .bind(offer.validity_expires_at)
        .bind(status_to_db(offer.status))
        .bind(ai_score)
        .bind(offer.version)
        .bind(offer.updated_at)
        .bind(req.version)
        .execute(&mut *tx)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        if result.rows_affected() == 0 {
            return Err(OfferError::Validation(format!(
                "Version conflict: concurrent update after version {} check",
                req.version
            )));
        }

        tx.commit().await.map_err(|e| Self::map_sqlx_err(e, None))?;

        Ok(OfferRecord {
            offer,
            created_by: None,
        })
    }

    async fn delete_offer(&self, id: Uuid) -> Result<()> {
        sqlx::query("DELETE FROM offers WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;
        Ok(())
    }

    async fn price_offer(
        &self,
        offer_id: Uuid,
        req: crate::api::OfferPriceRequest,
    ) -> Result<crate::api::OfferPriceResponse> {
        let record = self
            .get_offer(offer_id)
            .await?
            .ok_or(OfferError::NotFound(offer_id))?;
        let rules = self.pricing_rules.read().await;

        let (component_prices, applied_rules, total) =
            price_components(&rules, &record.offer, &req);

        Ok(crate::api::OfferPriceResponse {
            offer_id,
            total_price: total,
            currency: record.offer.currency.clone(),
            component_prices,
            applied_rules,
            valid_until: record.offer.validity_expires_at,
        })
    }

    async fn accept_offer(
        &self,
        offer_id: Uuid,
        req: crate::api::OfferAcceptRequest,
    ) -> Result<crate::api::OfferAcceptResponse> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let row: Option<OfferRow> = sqlx::query_as("SELECT * FROM offers WHERE id = $1 FOR UPDATE")
            .bind(offer_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let mut offer = row
            .map(Self::row_to_offer)
            .transpose()?
            .ok_or(OfferError::NotFound(offer_id))?;

        if !offer.is_valid() {
            return Err(OfferError::InvalidState(offer.status));
        }

        offer.transition_status(OfferStatus::Accepted)?;

        let hold_id = Uuid::new_v4();
        let expires_at = Utc::now() + HOLD_TTL;

        let components_json = Json(
            serde_json::to_value(&offer.components)
                .map_err(|e| OfferError::Internal(e.to_string()))?,
        );
        let total_price = to_bigdecimal(offer.total_price)?;

        sqlx::query(
            "UPDATE offers SET total_price = $2, currency = $3, components = $4, validity_expires_at = $5,
             status = $6, ai_personalization_score = $7, version = $8, updated_at = $9
             WHERE id = $1 AND version = $10",
        )
        .bind(offer.id)
        .bind(total_price)
        .bind(&offer.currency)
        .bind(components_json)
        .bind(offer.validity_expires_at)
        .bind(status_to_db(offer.status))
        .bind(offer.ai_personalization_score.map(to_bigdecimal).transpose()?)
        .bind(offer.version)
        .bind(offer.updated_at)
        .bind(offer.version - 1)
        .execute(&mut *tx)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        // Persist a schema-valid seat_holds row (migration 0001:
        // seat_holds(id, seats, status, expires_at, created_by_order, created_at)).
        // TODO(N6): call inventory-service to actually decrement/hold seats and
        // write seat_hold_legs(hold_id, flight_id, cabin, inventory_record_id, seats).
        let seats = i32::try_from(req.passenger_details.len())
            .unwrap_or(1)
            .max(1);
        sqlx::query(
            r#"
            INSERT INTO seat_holds (id, seats, status, expires_at, created_by_order)
            VALUES ($1, $2, $3, $4, $5)
            "#,
        )
        .bind(hold_id)
        .bind(seats)
        .bind("active")
        .bind(expires_at)
        .bind(None::<Uuid>)
        .execute(&mut *tx)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        tx.commit().await.map_err(|e| Self::map_sqlx_err(e, None))?;

        Ok(crate::api::OfferAcceptResponse {
            hold_id,
            offer_id,
            expires_at,
            status: "active".to_string(),
        })
    }
}

/// Application state
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn OfferStore>,
}

impl AppState {
    pub fn memory() -> Self {
        Self {
            store: Arc::new(MemoryStore::new()),
        }
    }

    pub async fn postgres(url: &str) -> Result<Self> {
        Ok(Self {
            store: Arc::new(PostgresStore::connect(url).await?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::OfferPriceRequest;
    use chrono::Utc;
    use offer_core::OfferComponentType;
    use rules_engine::{
        Action, AdvancePurchase, Condition, ConditionField, ConditionOperator, ConditionValue,
        PricingAction, Rule, RuleDomain, RuleScope,
    };
    use std::collections::BTreeMap;

    fn test_offer() -> Offer {
        let now = Utc::now();
        let mut offer = Offer::new(
            "OFFER-1".to_string(),
            None,
            None,
            "USD".to_string(),
            now + chrono::Duration::days(1),
        );
        offer.transition_status(OfferStatus::Active).unwrap();
        offer.add_component(OfferComponent {
            id: Uuid::new_v4(),
            component_type: OfferComponentType::Flight,
            product_code: "ECON-FLEX".to_string(),
            product_name: "Economy Flex".to_string(),
            quantity: 1,
            price: 100.0,
            currency: "USD".to_string(),
            attributes: BTreeMap::new(),
            created_at: now,
        });
        offer
    }

    fn pricing_request() -> OfferPriceRequest {
        OfferPriceRequest {
            customer_id: None,
            loyalty_tier: None,
            corporate_contract_id: None,
            channel: Some("ndc".to_string()),
        }
    }

    fn channel_rule(priority: i32) -> Rule {
        Rule::new(
            RuleDomain::Pricing,
            "NDC Channel Discount".to_string(),
            priority,
            vec![Condition::new(
                ConditionField::Channel {
                    value: "ndc".to_string(),
                },
                ConditionOperator::Eq,
                ConditionValue::String("ndc".to_string()),
            )],
            vec![Action::ApplyDiscount(PricingAction::discount(
                Some("ECON-FLEX".to_string()),
                15,
            ))],
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        )
    }

    #[tokio::test]
    async fn memory_price_no_rules_passthrough() {
        let store = MemoryStore::new();
        let offer = test_offer();
        let id = offer.id;
        store.set_pricing_rules(vec![]).await;

        let record = OfferRecord {
            offer,
            created_by: None,
        };
        store.offers.write().await.insert(id, record.clone());

        let resp = store.price_offer(id, pricing_request()).await.unwrap();
        assert_eq!(resp.component_prices.len(), 1);
        let cp = &resp.component_prices[0];
        assert_eq!(cp.base_price, 100.0);
        assert_eq!(cp.adjusted_price, 100.0);
        assert!(cp.modifiers.is_empty());
        assert!(resp.applied_rules.is_empty());
        assert_eq!(resp.total_price, 100.0);
    }

    #[tokio::test]
    async fn memory_price_discount_rule() {
        let store = MemoryStore::new();
        let offer = test_offer();
        let id = offer.id;
        store.set_pricing_rules(vec![channel_rule(100)]).await;

        let record = OfferRecord {
            offer,
            created_by: None,
        };
        store.offers.write().await.insert(id, record.clone());

        let resp = store.price_offer(id, pricing_request()).await.unwrap();
        let cp = &resp.component_prices[0];
        assert!(
            (cp.adjusted_price - 85.0).abs() < f64::EPSILON,
            "expected 85.0, got {}",
            cp.adjusted_price
        );
        assert_eq!(resp.applied_rules.len(), 1);
        assert_eq!(resp.applied_rules[0].domain, RuleDomain::Pricing);
        assert_eq!(resp.applied_rules[0].priority, 100);
        assert_eq!(cp.modifiers[0].modifier_type, "apply_discount");
    }

    #[tokio::test]
    async fn memory_price_surcharge_rule() {
        let store = MemoryStore::new();
        let mut offer = test_offer();
        let id = offer.id;
        let rule = Rule::new(
            RuleDomain::Pricing,
            "NDC Surcharge".to_string(),
            100,
            vec![Condition::new(
                ConditionField::Channel {
                    value: "ndc".to_string(),
                },
                ConditionOperator::Eq,
                ConditionValue::String("ndc".to_string()),
            )],
            vec![Action::ApplySurcharge(PricingAction::surcharge(
                Some("ECON-FLEX".to_string()),
                20,
            ))],
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );
        store.set_pricing_rules(vec![rule]).await;

        let record = OfferRecord {
            offer,
            created_by: None,
        };
        store.offers.write().await.insert(id, record.clone());

        let resp = store.price_offer(id, pricing_request()).await.unwrap();
        let cp = &resp.component_prices[0];
        assert!(
            (cp.adjusted_price - 120.0).abs() < f64::EPSILON,
            "expected 120.0, got {}",
            cp.adjusted_price
        );
        assert_eq!(cp.modifiers[0].modifier_type, "apply_surcharge");
    }

    #[tokio::test]
    async fn memory_price_set_base_price() {
        let store = MemoryStore::new();
        let offer = test_offer();
        let id = offer.id;
        let rule = Rule::new(
            RuleDomain::Pricing,
            "Set Base Price".to_string(),
            100,
            vec![],
            vec![Action::SetBasePrice(PricingAction::set_base_price(
                "ECON-FLEX".to_string(),
                199.00,
                "USD".to_string(),
            ))],
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );
        store.set_pricing_rules(vec![rule]).await;

        let record = OfferRecord {
            offer,
            created_by: None,
        };
        store.offers.write().await.insert(id, record.clone());

        let resp = store.price_offer(id, pricing_request()).await.unwrap();
        let cp = &resp.component_prices[0];
        assert!((cp.adjusted_price - 199.00).abs() < f64::EPSILON);
    }

    #[tokio::test]
    async fn memory_price_min_max_bounds() {
        // Surcharge that would exceed max -> clamped to max
        let store = MemoryStore::new();
        let offer = test_offer();
        let id = offer.id;
        let surcharge_rule = Rule::new(
            RuleDomain::Pricing,
            "High Surcharge".to_string(),
            100,
            vec![],
            vec![Action::ApplySurcharge({
                let mut p = PricingAction::surcharge(Some("ECON-FLEX".to_string()), 500);
                p.max_price = Some(500.0);
                p
            })],
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );
        store.set_pricing_rules(vec![surcharge_rule]).await;

        let record = OfferRecord {
            offer,
            created_by: None,
        };
        store.offers.write().await.insert(id, record.clone());

        let resp = store.price_offer(id, pricing_request()).await.unwrap();
        assert!(
            (resp.component_prices[0].adjusted_price - 500.0).abs() < f64::EPSILON,
            "expected clamped to 500, got {}",
            resp.component_prices[0].adjusted_price
        );

        // Discount that would go below min -> clamped to min
        let store = MemoryStore::new();
        let offer = test_offer();
        let id = offer.id;
        let discount_rule = Rule::new(
            RuleDomain::Pricing,
            "Deep Discount".to_string(),
            100,
            vec![],
            vec![Action::ApplyDiscount({
                let mut p = PricingAction::discount(Some("ECON-FLEX".to_string()), 90);
                p.min_price = Some(50.0);
                p
            })],
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );
        store.set_pricing_rules(vec![discount_rule]).await;

        let record = OfferRecord {
            offer,
            created_by: None,
        };
        store.offers.write().await.insert(id, record.clone());

        let resp = store.price_offer(id, pricing_request()).await.unwrap();
        assert!(
            (resp.component_prices[0].adjusted_price - 50.0).abs() < f64::EPSILON,
            "expected clamped to 50, got {}",
            resp.component_prices[0].adjusted_price
        );
    }

    #[tokio::test]
    async fn memory_price_multiple_rules_priority_order() {
        let store = MemoryStore::new();
        let offer = test_offer();
        let id = offer.id;

        // Low priority discount (5%)
        let low = Rule::new(
            RuleDomain::Pricing,
            "Low Discount".to_string(),
            10,
            vec![],
            vec![Action::ApplyDiscount(PricingAction::discount(
                Some("ECON-FLEX".to_string()),
                5,
            ))],
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );
        // High priority surcharge (10%)
        let high = Rule::new(
            RuleDomain::Pricing,
            "High Surcharge".to_string(),
            1000,
            vec![],
            vec![Action::ApplySurcharge(PricingAction::surcharge(
                Some("ECON-FLEX".to_string()),
                10,
            ))],
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );

        store.set_pricing_rules(vec![low, high]).await;

        let record = OfferRecord {
            offer,
            created_by: None,
        };
        store.offers.write().await.insert(id, record.clone());

        let resp = store.price_offer(id, pricing_request()).await.unwrap();
        let cp = &resp.component_prices[0];
        // 100 * 1.10 = 110, then * 0.95 = 104.5
        assert!(
            (cp.adjusted_price - 104.5).abs() < 1e-6,
            "got {}",
            cp.adjusted_price
        );
        assert_eq!(resp.applied_rules.len(), 2);
        assert_eq!(resp.applied_rules[0].priority, 1000);
        assert_eq!(resp.applied_rules[1].priority, 10);
    }

    #[tokio::test]
    async fn memory_price_no_matching_rule_passthrough() {
        let store = MemoryStore::new();
        let offer = test_offer();
        let id = offer.id;
        // No departure_date in context -> AdvancePurchase yields -1, which is
        // not > 30, so the rule does not match.
        let rule = Rule::new(
            RuleDomain::Pricing,
            "Advance Purchase Discount".to_string(),
            100,
            vec![Condition::new(
                ConditionField::AdvancePurchase {
                    ap: AdvancePurchase {
                        operator: ConditionOperator::Gt,
                        days: 30,
                    },
                },
                ConditionOperator::Gt,
                ConditionValue::Integer(30),
            )],
            vec![Action::ApplyDiscount(PricingAction::discount(
                Some("ECON-FLEX".to_string()),
                15,
            ))],
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );
        store.set_pricing_rules(vec![rule]).await;

        let record = OfferRecord {
            offer,
            created_by: None,
        };
        store.offers.write().await.insert(id, record.clone());

        let resp = store.price_offer(id, pricing_request()).await.unwrap();
        let cp = &resp.component_prices[0];
        assert_eq!(cp.adjusted_price, 100.0);
        assert!(cp.modifiers.is_empty());
        assert!(resp.applied_rules.is_empty());
    }

    #[tokio::test]
    async fn postgres_conformance_price_offer() {
        match std::env::var("DATABASE_URL") {
            Ok(url) => {
                let store = PostgresStore::connect(&url).await.unwrap();
                store.set_pricing_rules(vec![channel_rule(100)]).await;

                // Insert via the OfferStore trait create path (component price
                // is 0.0 there). SetBasePrice replaces it entirely, so the
                // starting price doesn't matter for this assertion.
                let rule = Rule::new(
                    RuleDomain::Pricing,
                    "Set Base Price".to_string(),
                    100,
                    vec![],
                    vec![Action::SetBasePrice(PricingAction::set_base_price(
                        "ECON-FLEX".to_string(),
                        199.00,
                        "USD".to_string(),
                    ))],
                    RuleScope::Network,
                    Utc::now() - chrono::Duration::days(1),
                    None,
                    None,
                );
                store.set_pricing_rules(vec![rule]).await;

                let req = offer_core::OfferCreate {
                    offer_id: "OFFER-TEST".to_string(),
                    customer_id: None,
                    shopping_session_id: None,
                    currency: "USD".to_string(),
                    validity_expires_at: Utc::now() + chrono::Duration::days(1),
                    components: vec![offer_core::OfferComponentCreate {
                        component_type: OfferComponentType::Flight,
                        product_code: "ECON-FLEX".to_string(),
                        quantity: 1,
                        attributes: None,
                    }],
                };
                let record = store.create_offer(req, None).await.unwrap();

                let resp = store
                    .price_offer(record.offer.id, pricing_request())
                    .await
                    .unwrap();
                let cp = &resp.component_prices[0];
                assert!(
                    (cp.adjusted_price - 199.00).abs() < f64::EPSILON,
                    "expected 199.00, got {}",
                    cp.adjusted_price
                );
            }
            Err(_) => {
                eprintln!("postgres_conformance skipped: DATABASE_URL not set");
            }
        }
    }
}
