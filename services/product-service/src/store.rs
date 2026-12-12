use async_trait::async_trait;
use chrono::{DateTime, Utc};
use product_core::{Attribute, AttributeDataType, Product, ProductCategory, ProductLifecycle};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("product not found: {0}")]
    ProductNotFound(Uuid),
    #[error("product code already exists: {0}")]
    ProductCodeExists(String),
    #[error("attribute not found: {0}")]
    AttributeNotFound(Uuid),
    #[error("attribute name already exists: {0}")]
    AttributeNameExists(String),
    #[error("attribute override not found: {0}")]
    AttributeOverrideNotFound(Uuid),
    #[error("attribute override already exists: {0}")]
    AttributeOverrideExists(String),
    #[error("compatibility rule not found: {0}")]
    CompatibilityRuleNotFound(Uuid),
    #[error("compatibility rule already exists: {0}")]
    CompatibilityRuleExists(String),
    #[error("version conflict: expected {expected}, got {actual}")]
    VersionConflict { expected: i64, actual: i64 },
    #[error("invalid lifecycle transition: {0}")]
    InvalidLifecycle(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("internal error: {0}")]
    Internal(String),
}

pub struct ProductRecord {
    pub product: Product,
}

pub struct AttributeRecord {
    pub attribute: Attribute,
}

/// One row of `attribute_overrides` (FR-PRT-09 / DD-03): an attribute value
/// pinned at network, route, or flight scope.
#[derive(Debug, Clone)]
pub struct AttributeOverrideRecord {
    pub id: Uuid,
    pub scope_type: crate::api::OverrideScope,
    pub route_id: Option<String>,
    pub flight_id: Option<Uuid>,
    pub attribute_name: String,
    pub attribute_value: serde_json::Value,
    pub precedence: i32,
    pub is_active: bool,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One row of `attribute_compatibility` (FR-PRT-10 / DD-03): for a fare
/// product carrying (`attribute_name`, `attribute_value`), candidates whose
/// category or code appears in the allow-lists may attach.
#[derive(Debug, Clone)]
pub struct CompatibilityRecord {
    pub id: Uuid,
    pub product_id: Uuid,
    pub attribute_name: String,
    pub attribute_value: serde_json::Value,
    pub allowed_categories: Vec<String>,
    pub allowed_product_codes: Vec<String>,
    pub is_active: bool,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Outcome of a compatibility evaluation (FR-PRT-10).
#[derive(Debug, Clone)]
pub struct CompatibilityVerdict {
    pub allowed: bool,
    pub reason: Option<String>,
    pub matching_rules: Vec<CompatibilityRecord>,
}

/// Category strings as stored in `attribute_compatibility.allowed_categories`
/// (same vocabulary as `products.category`).
pub(crate) fn category_to_str(category: ProductCategory) -> &'static str {
    match category {
        ProductCategory::Fare => "fare",
        ProductCategory::Ancillary => "ancillary",
        ProductCategory::Bundle => "bundle",
        ProductCategory::Service => "service",
    }
}

/// Shared scope-shape validation (mirrors the DB CHECK on
/// `attribute_overrides`): each scope type requires exactly its own reference.
/// Both backends run this before touching storage so an invalid request is a
/// 400 everywhere, not a constraint violation.
pub(crate) fn validate_override_shape(
    scope: crate::api::OverrideScope,
    route_id: &Option<String>,
    flight_id: &Option<Uuid>,
) -> Result<(), StoreError> {
    use crate::api::OverrideScope;
    match scope {
        OverrideScope::Network => {
            if route_id.is_some() || flight_id.is_some() {
                return Err(StoreError::Validation(
                    "network-scope override must not carry route_id or flight_id".to_string(),
                ));
            }
        }
        OverrideScope::Route => {
            if route_id.is_none() || flight_id.is_some() {
                return Err(StoreError::Validation(
                    "route-scope override requires route_id and must not carry flight_id"
                        .to_string(),
                ));
            }
        }
        OverrideScope::Flight => {
            if flight_id.is_none() || route_id.is_some() {
                return Err(StoreError::Validation(
                    "flight-scope override requires flight_id and must not carry route_id"
                        .to_string(),
                ));
            }
        }
    }
    if route_id.as_deref().is_some_and(|r| r.trim().is_empty()) {
        return Err(StoreError::Validation(
            "route_id must not be empty".to_string(),
        ));
    }
    Ok(())
}

/// DD-03 resolution: merge network ← route ← flight overrides. The more
/// specific scope wins per attribute name; within one scope, higher
/// `precedence` wins. Only active rows whose scope reference matches the
/// request context participate (a route-level row needs `route_id`; a
/// flight-level row needs `flight_id`). Shared by both backends so the merge
/// semantics are identical.
///
/// Returns (effective attribute map, per-attribute provenance), both ordered
/// alphabetically by attribute name for deterministic output.
pub(crate) fn merge_override_levels(
    overrides: &[AttributeOverrideRecord],
    route_id: Option<&str>,
    flight_id: Option<Uuid>,
) -> (
    BTreeMap<String, serde_json::Value>,
    Vec<crate::api::ResolvedAttribute>,
) {
    use crate::api::OverrideScope;
    let applies = |o: &AttributeOverrideRecord| match o.scope_type {
        OverrideScope::Network => true,
        OverrideScope::Route => route_id.is_some_and(|r| o.route_id.as_deref() == Some(r)),
        OverrideScope::Flight => flight_id.is_some_and(|f| o.flight_id == Some(f)),
    };
    let mut sorted: Vec<&AttributeOverrideRecord> = overrides
        .iter()
        .filter(|o| o.is_active && applies(o))
        .collect();
    // Specificity ascending, precedence ascending — later writes overwrite
    // earlier ones, so flight beats route beats network and higher precedence
    // beats lower within a scope.
    sorted.sort_by_key(|o| (o.scope_type.specificity(), o.precedence));

    let mut winners: BTreeMap<String, (serde_json::Value, OverrideScope)> = BTreeMap::new();
    for o in sorted {
        winners.insert(
            o.attribute_name.clone(),
            (o.attribute_value.clone(), o.scope_type),
        );
    }
    let attributes = winners
        .iter()
        .map(|(name, (value, _))| (name.clone(), value.clone()))
        .collect();
    let provenance = winners
        .into_iter()
        .map(|(name, (value, scope))| crate::api::ResolvedAttribute {
            attribute_name: name,
            attribute_value: value,
            scope_type: scope,
        })
        .collect();
    (attributes, provenance)
}

/// FR-PRT-10 evaluation: a candidate product may attach to `product` only
/// when EVERY active rule whose (`attribute_name`, `attribute_value`) matches
/// one of the product's own attributes permits the candidate — either its
/// category is in `allowed_categories` or its code is in
/// `allowed_product_codes`. Rules whose attribute is absent from the product,
/// or whose value differs, are inert. A product with no matching rules is
/// unconstrained (open world — the matrix is a constraint, not a whitelist).
///
/// Value comparison is native JSON equality (Q26=A lesson): the string
/// "false" never matches the boolean `false`.
pub(crate) fn evaluate_compatibility(
    product: &Product,
    candidate: &Product,
    rules: &[CompatibilityRecord],
) -> CompatibilityVerdict {
    let matching: Vec<&CompatibilityRecord> = rules
        .iter()
        .filter(|r| r.is_active)
        .filter(|r| {
            product
                .attributes
                .get(&r.attribute_name)
                .is_some_and(|value| value == &r.attribute_value)
        })
        .collect();
    if matching.is_empty() {
        return CompatibilityVerdict {
            allowed: true,
            reason: None,
            matching_rules: Vec::new(),
        };
    }
    let candidate_category = category_to_str(candidate.category);
    for rule in matching.iter().copied() {
        let by_category = rule
            .allowed_categories
            .iter()
            .any(|c| c == candidate_category);
        let by_code = rule
            .allowed_product_codes
            .iter()
            .any(|c| c == &candidate.code);
        if !by_category && !by_code {
            return CompatibilityVerdict {
                allowed: false,
                reason: Some(format!(
                    "candidate '{}' ({}) is not permitted for {}={} (rule {} allows categories {:?}, codes {:?})",
                    candidate.code,
                    candidate_category,
                    rule.attribute_name,
                    rule.attribute_value,
                    rule.id,
                    rule.allowed_categories,
                    rule.allowed_product_codes,
                )),
                matching_rules: matching.into_iter().cloned().collect(),
            };
        }
    }
    CompatibilityVerdict {
        allowed: true,
        reason: None,
        matching_rules: matching.into_iter().cloned().collect(),
    }
}

#[async_trait]
pub trait ProductStore: Send + Sync {
    async fn create_product(
        &self,
        req: crate::api::ProductCreateRequest,
        created_by: Option<Uuid>,
    ) -> Result<ProductRecord, StoreError>;
    async fn get_product(&self, id: Uuid) -> Result<Option<ProductRecord>, StoreError>;
    async fn list_products(
        &self,
        query: crate::api::ProductListQuery,
    ) -> Result<(Vec<ProductRecord>, Option<String>), StoreError>;
    async fn update_product(
        &self,
        id: Uuid,
        req: crate::api::ProductUpdateRequest,
    ) -> Result<ProductRecord, StoreError>;
    async fn delete_product(&self, id: Uuid) -> Result<(), StoreError>;

    async fn create_attribute(
        &self,
        req: crate::api::AttributeCreateRequest,
    ) -> Result<AttributeRecord, StoreError>;
    async fn get_attribute(&self, id: Uuid) -> Result<Option<AttributeRecord>, StoreError>;
    async fn list_attributes(&self) -> Result<Vec<AttributeRecord>, StoreError>;

    // -- N3e: attribute inheritance (FR-PRT-09, DD-03) -----------------------

    /// List active + inactive overrides, optionally filtered by scope.
    async fn list_attribute_overrides(
        &self,
        query: crate::api::AttributeOverrideListQuery,
    ) -> Result<Vec<AttributeOverrideRecord>, StoreError>;
    /// Create an override. The scope shape is validated (network ⇸ refs,
    /// route ⇸ route_id, flight ⇸ flight_id); an active row for the same
    /// (scope, refs, attribute_name) is a conflict (partial unique index).
    async fn create_attribute_override(
        &self,
        req: crate::api::AttributeOverrideCreateRequest,
    ) -> Result<AttributeOverrideRecord, StoreError>;
    /// Update value/precedence/is_active under optimistic locking.
    async fn update_attribute_override(
        &self,
        id: Uuid,
        req: crate::api::AttributeOverrideUpdateRequest,
    ) -> Result<AttributeOverrideRecord, StoreError>;
    async fn delete_attribute_override(&self, id: Uuid) -> Result<(), StoreError>;
    /// DD-03 resolution: flight ← route ← network merge for the given scope
    /// references. At least one reference is required.
    async fn resolve_attribute_overrides(
        &self,
        query: crate::api::OverrideResolveQuery,
    ) -> Result<crate::api::OverrideResolveResponse, StoreError>;

    // -- N3e: attribute compatibility (FR-PRT-10, DD-03) ---------------------

    async fn list_attribute_compatibility(
        &self,
        query: crate::api::CompatibilityListQuery,
    ) -> Result<Vec<CompatibilityRecord>, StoreError>;
    /// Create a rule; the referenced product must exist. An active rule for
    /// the same (product_id, attribute_name, attribute_value) is a conflict.
    async fn create_attribute_compatibility(
        &self,
        req: crate::api::CompatibilityCreateRequest,
    ) -> Result<CompatibilityRecord, StoreError>;
    async fn update_attribute_compatibility(
        &self,
        id: Uuid,
        req: crate::api::CompatibilityUpdateRequest,
    ) -> Result<CompatibilityRecord, StoreError>;
    async fn delete_attribute_compatibility(&self, id: Uuid) -> Result<(), StoreError>;
    /// FR-PRT-10 enforcement point (called by offer assembly, N6): may the
    /// candidate product attach to the fare product? Both products must exist.
    async fn check_compatibility(
        &self,
        req: crate::api::CompatibilityCheckRequest,
    ) -> Result<crate::api::CompatibilityCheckResponse, StoreError>;
}

pub struct MemoryStore {
    products: Mutex<BTreeMap<Uuid, Product>>,
    products_by_code: Mutex<BTreeMap<String, Uuid>>,
    attributes: Mutex<BTreeMap<Uuid, Attribute>>,
    attributes_by_name: Mutex<BTreeMap<String, Uuid>>,
    // N3e (DD-03): attribute inheritance + compatibility.
    attribute_overrides: Mutex<BTreeMap<Uuid, AttributeOverrideRecord>>,
    compatibility_rules: Mutex<BTreeMap<Uuid, CompatibilityRecord>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self {
            products: Mutex::new(BTreeMap::new()),
            products_by_code: Mutex::new(BTreeMap::new()),
            attributes: Mutex::new(BTreeMap::new()),
            attributes_by_name: Mutex::new(BTreeMap::new()),
            attribute_overrides: Mutex::new(BTreeMap::new()),
            compatibility_rules: Mutex::new(BTreeMap::new()),
        }
    }
}

#[async_trait]
impl ProductStore for MemoryStore {
    async fn create_product(
        &self,
        req: crate::api::ProductCreateRequest,
        created_by: Option<Uuid>,
    ) -> Result<ProductRecord, StoreError> {
        let mut products_by_code = self.products_by_code.lock().unwrap();
        if products_by_code.contains_key(&req.code) {
            return Err(StoreError::ProductCodeExists(req.code));
        }

        let product = Product::new(product_core::ProductCreate {
            code: req.code.clone(),
            name: req.name,
            category: req.category,
            description: req.description,
            attributes: req.attributes,
            base_price: req.base_price,
            currency: req.currency,
            capacity_cap: req.capacity_cap,
            created_by,
        })
        .map_err(|e| StoreError::Validation(e.to_string()))?;

        let id = product.id;
        products_by_code.insert(req.code, id);
        drop(products_by_code);

        self.products.lock().unwrap().insert(id, product.clone());
        Ok(ProductRecord { product })
    }

    async fn get_product(&self, id: Uuid) -> Result<Option<ProductRecord>, StoreError> {
        Ok(self
            .products
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .map(|p| ProductRecord { product: p }))
    }

    async fn list_products(
        &self,
        query: crate::api::ProductListQuery,
    ) -> Result<(Vec<ProductRecord>, Option<String>), StoreError> {
        let products = self.products.lock().unwrap();
        let mut filtered: Vec<Product> = products.values().cloned().collect();

        if let Some(category) = query.category {
            filtered.retain(|p| p.category == category);
        }
        if let Some(lifecycle) = query.lifecycle {
            filtered.retain(|p| p.lifecycle == lifecycle);
        }

        // Sort by created_at desc
        filtered.sort_by(|a, b| b.created_at.cmp(&a.created_at));

        let limit = query.limit.unwrap_or(50).min(200) as usize;
        let start = query
            .cursor
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(0);
        let end = (start + limit).min(filtered.len());

        let page: Vec<ProductRecord> = filtered[start..end]
            .iter()
            .map(|p| ProductRecord { product: p.clone() })
            .collect();

        let next_cursor = if end < filtered.len() {
            Some(end.to_string())
        } else {
            None
        };

        Ok((page, next_cursor))
    }

    async fn update_product(
        &self,
        id: Uuid,
        req: crate::api::ProductUpdateRequest,
    ) -> Result<ProductRecord, StoreError> {
        let mut products = self.products.lock().unwrap();
        let product = products
            .get_mut(&id)
            .ok_or(StoreError::ProductNotFound(id))?;

        let update = product_core::ProductUpdate {
            name: req.name,
            description: req.description,
            attributes: req.attributes,
            base_price: req.base_price,
            currency: req.currency,
            capacity_cap: req.capacity_cap,
            lifecycle: req.lifecycle,
            version: req.version,
        };

        product.apply_update(update).map_err(|e| match e {
            product_core::ProductError::VersionConflict { expected, actual } => {
                StoreError::VersionConflict { expected, actual }
            }
            product_core::ProductError::InvalidLifecycle(msg) => StoreError::InvalidLifecycle(msg),
            other => StoreError::Validation(other.to_string()),
        })?;

        Ok(ProductRecord {
            product: product.clone(),
        })
    }

    async fn delete_product(&self, id: Uuid) -> Result<(), StoreError> {
        let mut products = self.products.lock().unwrap();
        let product = products
            .remove(&id)
            .ok_or(StoreError::ProductNotFound(id))?;
        self.products_by_code.lock().unwrap().remove(&product.code);
        Ok(())
    }

    async fn create_attribute(
        &self,
        req: crate::api::AttributeCreateRequest,
    ) -> Result<AttributeRecord, StoreError> {
        let mut attributes_by_name = self.attributes_by_name.lock().unwrap();
        if attributes_by_name.contains_key(&req.name) {
            return Err(StoreError::AttributeNameExists(req.name));
        }

        let attribute = Attribute::new(product_core::AttributeCreate {
            name: req.name.clone(),
            data_type: req.data_type,
            allowed_values: req.allowed_values,
            is_inventory_relevant: req.is_inventory_relevant,
        })
        .map_err(|e| StoreError::Validation(e.to_string()))?;

        let id = attribute.id;
        attributes_by_name.insert(req.name, id);
        drop(attributes_by_name);

        self.attributes
            .lock()
            .unwrap()
            .insert(id, attribute.clone());
        Ok(AttributeRecord { attribute })
    }

    async fn get_attribute(&self, id: Uuid) -> Result<Option<AttributeRecord>, StoreError> {
        Ok(self
            .attributes
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .map(|a| AttributeRecord { attribute: a }))
    }

    async fn list_attributes(&self) -> Result<Vec<AttributeRecord>, StoreError> {
        Ok(self
            .attributes
            .lock()
            .unwrap()
            .values()
            .cloned()
            .map(|a| AttributeRecord { attribute: a })
            .collect())
    }

    // -- N3e: attribute inheritance (FR-PRT-09) ------------------------------

    async fn list_attribute_overrides(
        &self,
        query: crate::api::AttributeOverrideListQuery,
    ) -> Result<Vec<AttributeOverrideRecord>, StoreError> {
        let overrides = self.attribute_overrides.lock().unwrap();
        let mut result: Vec<AttributeOverrideRecord> = overrides
            .values()
            .filter(|o| {
                query.scope_type.map_or(true, |s| o.scope_type == s)
                    && query
                        .route_id
                        .as_deref()
                        .map_or(true, |r| o.route_id.as_deref() == Some(r))
                    && query.flight_id.map_or(true, |f| o.flight_id == Some(f))
            })
            .cloned()
            .collect();
        // Deterministic order: most specific scope first, then attribute name.
        result.sort_by(|a, b| {
            b.scope_type
                .specificity()
                .cmp(&a.scope_type.specificity())
                .then_with(|| a.attribute_name.cmp(&b.attribute_name))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(result)
    }

    async fn create_attribute_override(
        &self,
        req: crate::api::AttributeOverrideCreateRequest,
    ) -> Result<AttributeOverrideRecord, StoreError> {
        if req.attribute_name.trim().is_empty() {
            return Err(StoreError::Validation(
                "attribute_name must not be empty".to_string(),
            ));
        }
        validate_override_shape(req.scope_type, &req.route_id, &req.flight_id)?;

        let mut overrides = self.attribute_overrides.lock().unwrap();
        // Active-duplicate check mirrors the partial unique index.
        if overrides.values().any(|o| {
            o.is_active
                && o.scope_type == req.scope_type
                && o.route_id == req.route_id
                && o.flight_id == req.flight_id
                && o.attribute_name == req.attribute_name
        }) {
            return Err(StoreError::AttributeOverrideExists(format!(
                "{} scope '{}' already has an active override",
                req.scope_type.as_str(),
                req.attribute_name
            )));
        }
        let now = Utc::now();
        let record = AttributeOverrideRecord {
            id: Uuid::new_v4(),
            scope_type: req.scope_type,
            route_id: req.route_id,
            flight_id: req.flight_id,
            attribute_name: req.attribute_name.clone(),
            attribute_value: req.attribute_value,
            precedence: req.precedence.unwrap_or(0),
            is_active: true,
            version: 1,
            created_at: now,
            updated_at: now,
        };
        overrides.insert(record.id, record.clone());
        Ok(record)
    }

    async fn update_attribute_override(
        &self,
        id: Uuid,
        req: crate::api::AttributeOverrideUpdateRequest,
    ) -> Result<AttributeOverrideRecord, StoreError> {
        let mut overrides = self.attribute_overrides.lock().unwrap();
        // Read phase first (the conflict scan below borrows the map immutably
        // while the mutation phase needs it mutably — same lock, two phases).
        let (version, is_active, scope_type, route_id, flight_id, attribute_name) = {
            let o = overrides
                .get(&id)
                .ok_or(StoreError::AttributeOverrideNotFound(id))?;
            (
                o.version,
                o.is_active,
                o.scope_type,
                o.route_id.clone(),
                o.flight_id,
                o.attribute_name.clone(),
            )
        };
        if version != req.version {
            return Err(StoreError::VersionConflict {
                expected: version,
                actual: req.version,
            });
        }
        // Re-activating must not collide with another active row.
        if req.is_active == Some(true) && !is_active {
            let conflict = overrides.values().any(|o| {
                o.id != id
                    && o.is_active
                    && o.scope_type == scope_type
                    && o.route_id == route_id
                    && o.flight_id == flight_id
                    && o.attribute_name == attribute_name
            });
            if conflict {
                return Err(StoreError::AttributeOverrideExists(format!(
                    "{} scope '{}' already has an active override",
                    scope_type.as_str(),
                    attribute_name
                )));
            }
        }
        let existing = overrides.get_mut(&id).expect("checked above");
        if let Some(value) = req.attribute_value {
            existing.attribute_value = value;
        }
        if let Some(precedence) = req.precedence {
            existing.precedence = precedence;
        }
        if let Some(is_active) = req.is_active {
            existing.is_active = is_active;
        }
        existing.version += 1;
        existing.updated_at = Utc::now();
        Ok(existing.clone())
    }

    async fn delete_attribute_override(&self, id: Uuid) -> Result<(), StoreError> {
        let mut overrides = self.attribute_overrides.lock().unwrap();
        overrides
            .remove(&id)
            .ok_or(StoreError::AttributeOverrideNotFound(id))?;
        Ok(())
    }

    async fn resolve_attribute_overrides(
        &self,
        query: crate::api::OverrideResolveQuery,
    ) -> Result<crate::api::OverrideResolveResponse, StoreError> {
        if query.flight_id.is_none() && query.route_id.is_none() {
            return Err(StoreError::Validation(
                "resolve requires at least one of flight_id or route_id".to_string(),
            ));
        }
        // The in-memory backend has no flight catalog: route-level overrides
        // only participate when route_id is passed explicitly (same rule the
        // Postgres backend documents — no implicit flight→route derivation).
        let overrides = self.attribute_overrides.lock().unwrap();
        let all: Vec<AttributeOverrideRecord> = overrides.values().cloned().collect();
        let (attributes, provenance) =
            merge_override_levels(&all, query.route_id.as_deref(), query.flight_id);
        Ok(crate::api::OverrideResolveResponse {
            flight_id: query.flight_id,
            route_id: query.route_id,
            attributes,
            provenance,
        })
    }

    // -- N3e: attribute compatibility (FR-PRT-10) ----------------------------

    async fn list_attribute_compatibility(
        &self,
        query: crate::api::CompatibilityListQuery,
    ) -> Result<Vec<CompatibilityRecord>, StoreError> {
        let rules = self.compatibility_rules.lock().unwrap();
        let mut result: Vec<CompatibilityRecord> = rules
            .values()
            .filter(|r| {
                query.product_id.map_or(true, |p| r.product_id == p)
                    && query
                        .attribute_name
                        .as_deref()
                        .map_or(true, |name| r.attribute_name == name)
            })
            .cloned()
            .collect();
        result.sort_by(|a, b| {
            a.product_id
                .cmp(&b.product_id)
                .then_with(|| a.attribute_name.cmp(&b.attribute_name))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(result)
    }

    async fn create_attribute_compatibility(
        &self,
        req: crate::api::CompatibilityCreateRequest,
    ) -> Result<CompatibilityRecord, StoreError> {
        if req.attribute_name.trim().is_empty() {
            return Err(StoreError::Validation(
                "attribute_name must not be empty".to_string(),
            ));
        }
        // The referenced fare product must exist (DB foreign key equivalent).
        if !self.products.lock().unwrap().contains_key(&req.product_id) {
            return Err(StoreError::ProductNotFound(req.product_id));
        }
        let allowed_categories = req.allowed_categories.unwrap_or_default();
        validate_compatibility_categories(&allowed_categories)?;

        let mut rules = self.compatibility_rules.lock().unwrap();
        // Active-duplicate check mirrors the partial unique index (JSONB text
        // comparison ≈ native Value equality for canonical jsonb).
        if rules.values().any(|r| {
            r.is_active
                && r.product_id == req.product_id
                && r.attribute_name == req.attribute_name
                && r.attribute_value == req.attribute_value
        }) {
            return Err(StoreError::CompatibilityRuleExists(format!(
                "product {} already has an active rule for {}={}",
                req.product_id, req.attribute_name, req.attribute_value
            )));
        }
        let now = Utc::now();
        let record = CompatibilityRecord {
            id: Uuid::new_v4(),
            product_id: req.product_id,
            attribute_name: req.attribute_name.clone(),
            attribute_value: req.attribute_value,
            allowed_categories,
            allowed_product_codes: req.allowed_product_codes.unwrap_or_default(),
            is_active: true,
            version: 1,
            created_at: now,
            updated_at: now,
        };
        rules.insert(record.id, record.clone());
        Ok(record)
    }

    async fn update_attribute_compatibility(
        &self,
        id: Uuid,
        req: crate::api::CompatibilityUpdateRequest,
    ) -> Result<CompatibilityRecord, StoreError> {
        let mut rules = self.compatibility_rules.lock().unwrap();
        // Read phase first (see update_attribute_override — two-phase borrow
        // under the same lock).
        let (version, is_active, product_id, attribute_name, attribute_value) = {
            let r = rules
                .get(&id)
                .ok_or(StoreError::CompatibilityRuleNotFound(id))?;
            (
                r.version,
                r.is_active,
                r.product_id,
                r.attribute_name.clone(),
                r.attribute_value.clone(),
            )
        };
        if version != req.version {
            return Err(StoreError::VersionConflict {
                expected: version,
                actual: req.version,
            });
        }
        if req.is_active == Some(true) && !is_active {
            let conflict = rules.values().any(|r| {
                r.id != id
                    && r.is_active
                    && r.product_id == product_id
                    && r.attribute_name == attribute_name
                    && r.attribute_value == attribute_value
            });
            if conflict {
                return Err(StoreError::CompatibilityRuleExists(format!(
                    "product {} already has an active rule for {}={}",
                    product_id, attribute_name, attribute_value
                )));
            }
        }
        let existing = rules.get_mut(&id).expect("checked above");
        if let Some(categories) = req.allowed_categories {
            validate_compatibility_categories(&categories)?;
            existing.allowed_categories = categories;
        }
        if let Some(codes) = req.allowed_product_codes {
            existing.allowed_product_codes = codes;
        }
        if let Some(is_active) = req.is_active {
            existing.is_active = is_active;
        }
        existing.version += 1;
        existing.updated_at = Utc::now();
        Ok(existing.clone())
    }

    async fn delete_attribute_compatibility(&self, id: Uuid) -> Result<(), StoreError> {
        let mut rules = self.compatibility_rules.lock().unwrap();
        rules
            .remove(&id)
            .ok_or(StoreError::CompatibilityRuleNotFound(id))?;
        Ok(())
    }

    async fn check_compatibility(
        &self,
        req: crate::api::CompatibilityCheckRequest,
    ) -> Result<crate::api::CompatibilityCheckResponse, StoreError> {
        let products = self.products.lock().unwrap();
        let product = products
            .get(&req.product_id)
            .ok_or(StoreError::ProductNotFound(req.product_id))?
            .clone();
        let candidate = products
            .get(&req.candidate_product_id)
            .ok_or(StoreError::ProductNotFound(req.candidate_product_id))?
            .clone();
        drop(products);
        let rules = self.compatibility_rules.lock().unwrap();
        let product_rules: Vec<CompatibilityRecord> = rules
            .values()
            .filter(|r| r.product_id == req.product_id)
            .cloned()
            .collect();
        drop(rules);
        let verdict = evaluate_compatibility(&product, &candidate, &product_rules);
        Ok(crate::api::CompatibilityCheckResponse {
            allowed: verdict.allowed,
            reason: verdict.reason,
            matching_rules: verdict
                .matching_rules
                .iter()
                .map(crate::api::CompatibilityResponse::from_record)
                .collect(),
        })
    }
}

/// `allowed_categories` entries must be product categories — typos would
/// silently never match a candidate.
pub(crate) fn validate_compatibility_categories(categories: &[String]) -> Result<(), StoreError> {
    const VALID: [&str; 4] = ["fare", "ancillary", "bundle", "service"];
    for category in categories {
        if !VALID.contains(&category.as_str()) {
            return Err(StoreError::Validation(format!(
                "unknown product category '{category}' in allowed_categories (expected one of fare/ancillary/bundle/service)"
            )));
        }
    }
    Ok(())
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn ProductStore>,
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
