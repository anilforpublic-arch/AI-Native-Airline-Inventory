use chrono::{DateTime, Utc};
use product_core::{Attribute, AttributeDataType, Product, ProductCategory, ProductLifecycle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct ProductCreateRequest {
    pub code: String,
    pub name: String,
    pub category: ProductCategory,
    pub description: Option<String>,
    pub attributes: BTreeMap<String, serde_json::Value>,
    pub base_price: f64,
    pub currency: String,
    pub capacity_cap: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct ProductUpdateRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub attributes: Option<BTreeMap<String, serde_json::Value>>,
    pub base_price: Option<f64>,
    pub currency: Option<String>,
    pub capacity_cap: Option<u32>,
    pub lifecycle: Option<ProductLifecycle>,
    pub version: i64,
}

#[derive(Debug, Serialize)]
pub struct ProductResponse {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub category: ProductCategory,
    pub description: Option<String>,
    pub attributes: BTreeMap<String, serde_json::Value>,
    pub base_price: f64,
    pub currency: String,
    pub capacity_cap: Option<u32>,
    pub lifecycle: ProductLifecycle,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
}

impl ProductResponse {
    pub fn from_product(product: &Product) -> Self {
        Self {
            id: product.id,
            code: product.code.clone(),
            name: product.name.clone(),
            category: product.category,
            description: product.description.clone(),
            attributes: product.attributes.clone(),
            base_price: product.base_price,
            currency: product.currency.clone(),
            capacity_cap: product.capacity_cap,
            lifecycle: product.lifecycle,
            version: product.version,
            created_at: product.created_at,
            updated_at: product.updated_at,
            created_by: product.created_by,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ProductPage {
    pub items: Vec<ProductResponse>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ProductListQuery {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub category: Option<ProductCategory>,
    pub lifecycle: Option<ProductLifecycle>,
}

#[derive(Debug, Deserialize)]
pub struct AttributeCreateRequest {
    pub name: String,
    pub data_type: AttributeDataType,
    pub allowed_values: Option<BTreeMap<String, serde_json::Value>>,
    pub is_inventory_relevant: bool,
}

#[derive(Debug, Serialize)]
pub struct AttributeResponse {
    pub id: Uuid,
    pub name: String,
    pub data_type: AttributeDataType,
    pub allowed_values: Option<BTreeMap<String, serde_json::Value>>,
    pub is_inventory_relevant: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl AttributeResponse {
    pub fn from_attribute(attr: &Attribute) -> Self {
        Self {
            id: attr.id,
            name: attr.name.clone(),
            data_type: attr.data_type,
            allowed_values: attr.allowed_values.clone(),
            is_inventory_relevant: attr.is_inventory_relevant,
            created_at: attr.created_at,
            updated_at: attr.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

// ---------------------------------------------------------------------------
// N3e — attribute inheritance (FR-PRT-09) + compatibility (FR-PRT-10), DD-03.
//
// attribute_overrides: network-level defaults overridden by route-level, then
// flight-level (PRD §3.1.2). Resolution = flight ← route ← network merge; the
// more specific scope wins per attribute name.
// attribute_compatibility: matrix of which ancillary/service products may
// attach to which fare brands (product × attribute/value → allowed
// categories/codes).
// ---------------------------------------------------------------------------

/// Scope of an attribute override. Serialized lowercase to match the DB
/// `scope_type` CHECK ('network' | 'route' | 'flight').
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverrideScope {
    Network,
    Route,
    Flight,
}

impl OverrideScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            OverrideScope::Network => "network",
            OverrideScope::Route => "route",
            OverrideScope::Flight => "flight",
        }
    }

    /// Specificity rank for the DD-03 merge: flight (2) beats route (1) beats
    /// network (0).
    pub fn specificity(&self) -> u8 {
        match self {
            OverrideScope::Network => 0,
            OverrideScope::Route => 1,
            OverrideScope::Flight => 2,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "network" => Some(OverrideScope::Network),
            "route" => Some(OverrideScope::Route),
            "flight" => Some(OverrideScope::Flight),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct AttributeOverrideCreateRequest {
    pub scope_type: OverrideScope,
    /// Required for `route` scope, forbidden elsewhere. Free-form route
    /// identifier (e.g. origin-destination "DXB-BKK"); product-service does
    /// not own flight/route records, so callers pass it explicitly.
    pub route_id: Option<String>,
    /// Required for `flight` scope, forbidden elsewhere. Must reference an
    /// existing flight (DB foreign key).
    pub flight_id: Option<Uuid>,
    pub attribute_name: String,
    /// Typed JSON value (Q26=A lesson: booleans stay booleans — the string
    /// "false" is never equal to false).
    pub attribute_value: serde_json::Value,
    /// Tie-break within one scope; higher wins. Defaults to 0.
    pub precedence: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct AttributeOverrideUpdateRequest {
    pub attribute_value: Option<serde_json::Value>,
    pub precedence: Option<i32>,
    /// Setting back to true re-runs the active-duplicate check.
    pub is_active: Option<bool>,
    /// Optimistic lock (required).
    pub version: i64,
}

#[derive(Debug, Serialize)]
pub struct AttributeOverrideResponse {
    pub id: Uuid,
    pub scope_type: OverrideScope,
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

#[derive(Debug, Deserialize)]
pub struct AttributeOverrideListQuery {
    pub scope_type: Option<OverrideScope>,
    pub route_id: Option<String>,
    pub flight_id: Option<Uuid>,
}

/// Resolve request: merge the override levels for this flight/route context.
/// At least one scope reference is required; route-level overrides only apply
/// when `route_id` is given (the in-memory backend has no flight catalog, so
/// derivation of a route from a flight is never implicit).
#[derive(Debug, Deserialize)]
pub struct OverrideResolveQuery {
    pub flight_id: Option<Uuid>,
    pub route_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ResolvedAttribute {
    pub attribute_name: String,
    pub attribute_value: serde_json::Value,
    /// Scope that supplied the winning value (for the FR-PRT-13 inheritance
    /// display: network-level → route-level → flight-level).
    pub scope_type: OverrideScope,
}

#[derive(Debug, Serialize)]
pub struct OverrideResolveResponse {
    pub flight_id: Option<Uuid>,
    pub route_id: Option<String>,
    /// Effective attribute map after the flight ← route ← network merge.
    pub attributes: BTreeMap<String, serde_json::Value>,
    /// Per-attribute provenance, alphabetical by attribute name.
    pub provenance: Vec<ResolvedAttribute>,
}

impl AttributeOverrideResponse {
    pub fn from_record(record: &crate::store::AttributeOverrideRecord) -> Self {
        Self {
            id: record.id,
            scope_type: record.scope_type,
            route_id: record.route_id.clone(),
            flight_id: record.flight_id,
            attribute_name: record.attribute_name.clone(),
            attribute_value: record.attribute_value.clone(),
            precedence: record.precedence,
            is_active: record.is_active,
            version: record.version,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CompatibilityCreateRequest {
    /// The fare product the rule constrains (FK to products).
    pub product_id: Uuid,
    pub attribute_name: String,
    /// Typed JSON value; the rule fires only when the product carries this
    /// exact attribute value (native comparison, Q26=A).
    pub attribute_value: serde_json::Value,
    /// Candidate categories permitted to attach (subset of
    /// fare/ancillary/bundle/service). Default: empty.
    pub allowed_categories: Option<Vec<String>>,
    /// Candidate product codes permitted to attach. Default: empty.
    pub allowed_product_codes: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct CompatibilityUpdateRequest {
    pub allowed_categories: Option<Vec<String>>,
    pub allowed_product_codes: Option<Vec<String>>,
    pub is_active: Option<bool>,
    /// Optimistic lock (required).
    pub version: i64,
}

#[derive(Debug, Deserialize)]
pub struct CompatibilityListQuery {
    pub product_id: Option<Uuid>,
    pub attribute_name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CompatibilityResponse {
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

impl CompatibilityResponse {
    pub fn from_record(record: &crate::store::CompatibilityRecord) -> Self {
        Self {
            id: record.id,
            product_id: record.product_id,
            attribute_name: record.attribute_name.clone(),
            attribute_value: record.attribute_value.clone(),
            allowed_categories: record.allowed_categories.clone(),
            allowed_product_codes: record.allowed_product_codes.clone(),
            is_active: record.is_active,
            version: record.version,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CompatibilityCheckRequest {
    /// The fare product whose attributes select the applicable rules.
    pub product_id: Uuid,
    /// The candidate ancillary/service product to attach.
    pub candidate_product_id: Uuid,
}

#[derive(Debug, Serialize)]
pub struct CompatibilityCheckResponse {
    pub allowed: bool,
    /// Why the candidate was rejected (first violating rule), when denied.
    pub reason: Option<String>,
    /// Rules whose (attribute_name, attribute_value) matched the product's
    /// own attributes — empty means "unconstrained" (open world).
    pub matching_rules: Vec<CompatibilityResponse>,
}
