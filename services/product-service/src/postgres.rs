//! Product Service — PostgreSQL store.
//!
//! Iteration-0 repairs (see analysis/decision_log.md):
//! - `products.lifecycle`: migration 0005 replaces the legacy `is_active`
//!   boolean with the four stored lifecycle states (decision Q19). ProductRow
//!   and all INSERT/UPDATE statements now match the real schema.
//! - `list_products` uses the fixed-slot parameter pattern (NULL filter means
//!   "no filter"). The previous dynamic `$n` SQL built placeholders for the
//!   category/lifecycle filters but never bound their values.
//! - Migrations run through `sqlx::migrate!` with advisory locking (DD-08),
//!   replacing the `split(';')` runner that corrupted 0002's plpgsql bodies.
//! - Writes check `rows_affected` for optimistic-lock races and map SQLSTATE
//!   23505 to domain conflict errors instead of generic internal errors.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use product_core::{Attribute, AttributeDataType, Product, ProductCategory, ProductLifecycle};
use sqlx::types::{BigDecimal, Json};
use sqlx::{FromRow, PgPool};
use std::collections::BTreeMap;
use std::str::FromStr;
use uuid::Uuid;

use crate::api::{
    AttributeCreateRequest, ProductCreateRequest, ProductListQuery, ProductUpdateRequest,
};
use crate::store::{
    AttributeOverrideRecord, AttributeRecord, CompatibilityRecord, ProductRecord, ProductStore,
    StoreError,
};

/// Migrations embedded at compile time and executed with advisory locking (DD-08).
/// Path is relative to this crate's Cargo.toml.
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

const PRODUCT_COLS: &str = "id, code, name, category, description, attributes, base_price, currency, capacity_cap, lifecycle, version, created_at, updated_at, created_by";
const ATTRIBUTE_COLS: &str =
    "id, name, data_type, allowed_values, is_inventory_relevant, created_at, updated_at";

#[derive(Debug, FromRow)]
struct ProductRow {
    id: Uuid,
    code: String,
    name: String,
    category: String,
    description: Option<String>,
    attributes: Json<BTreeMap<String, serde_json::Value>>,
    base_price: BigDecimal,
    currency: String,
    capacity_cap: Option<i32>,
    lifecycle: String,
    version: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    created_by: Option<Uuid>,
}

#[derive(Debug, FromRow)]
struct AttributeRow {
    id: Uuid,
    name: String,
    data_type: String,
    allowed_values: Option<Json<BTreeMap<String, serde_json::Value>>>,
    is_inventory_relevant: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

const OVERRIDE_COLS: &str =
    "id, scope_type, route_id, flight_id, attribute_name, attribute_value, precedence, is_active, version, created_at, updated_at";
const COMPAT_COLS: &str = "id, product_id, attribute_name, attribute_value, allowed_categories, allowed_product_codes, is_active, version, created_at, updated_at";

/// N3e / DD-03: one `attribute_overrides` row.
#[derive(Debug, FromRow)]
struct AttributeOverrideRow {
    id: Uuid,
    scope_type: String,
    route_id: Option<String>,
    flight_id: Option<Uuid>,
    attribute_name: String,
    attribute_value: Json<serde_json::Value>,
    precedence: i32,
    is_active: bool,
    version: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// N3e / DD-03: one `attribute_compatibility` row.
#[derive(Debug, FromRow)]
struct CompatibilityRow {
    id: Uuid,
    product_id: Uuid,
    attribute_name: String,
    attribute_value: Json<serde_json::Value>,
    allowed_categories: Json<Vec<String>>,
    allowed_product_codes: Json<Vec<String>>,
    is_active: bool,
    version: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("23505"))
}

fn is_foreign_key_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("23503"))
}

fn category_to_str(category: ProductCategory) -> &'static str {
    match category {
        ProductCategory::Fare => "fare",
        ProductCategory::Ancillary => "ancillary",
        ProductCategory::Bundle => "bundle",
        ProductCategory::Service => "service",
    }
}

fn lifecycle_to_str(lifecycle: ProductLifecycle) -> &'static str {
    match lifecycle {
        ProductLifecycle::Draft => "draft",
        ProductLifecycle::Active => "active",
        ProductLifecycle::Deprecated => "deprecated",
        ProductLifecycle::Retired => "retired",
    }
}

fn data_type_to_str(data_type: AttributeDataType) -> &'static str {
    match data_type {
        AttributeDataType::String => "string",
        AttributeDataType::Integer => "integer",
        AttributeDataType::Decimal => "decimal",
        AttributeDataType::Boolean => "boolean",
        AttributeDataType::Enum => "enum",
    }
}

fn to_bigdecimal(value: f64) -> Result<BigDecimal, StoreError> {
    // NUMERIC(12,2): round at the boundary so f64 artifacts never reach the DB.
    BigDecimal::from_str(&format!("{value:.2}"))
        .map_err(|e| StoreError::Internal(format!("invalid price {value}: {e}")))
}

fn parse_category(value: &str) -> Result<ProductCategory, StoreError> {
    match value {
        "fare" => Ok(ProductCategory::Fare),
        "ancillary" => Ok(ProductCategory::Ancillary),
        "bundle" => Ok(ProductCategory::Bundle),
        "service" => Ok(ProductCategory::Service),
        other => Err(StoreError::Internal(format!(
            "unknown category '{other}'"
        ))),
    }
}

fn parse_lifecycle(value: &str) -> Result<ProductLifecycle, StoreError> {
    match value {
        "draft" => Ok(ProductLifecycle::Draft),
        "active" => Ok(ProductLifecycle::Active),
        "deprecated" => Ok(ProductLifecycle::Deprecated),
        "retired" => Ok(ProductLifecycle::Retired),
        other => Err(StoreError::Internal(format!(
            "unknown lifecycle '{other}'"
        ))),
    }
}

fn parse_data_type(value: &str) -> Result<AttributeDataType, StoreError> {
    match value {
        "string" => Ok(AttributeDataType::String),
        "integer" => Ok(AttributeDataType::Integer),
        "decimal" => Ok(AttributeDataType::Decimal),
        "boolean" => Ok(AttributeDataType::Boolean),
        "enum" => Ok(AttributeDataType::Enum),
        other => Err(StoreError::Internal(format!(
            "unknown data_type '{other}'"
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

    fn row_to_product(row: ProductRow) -> Result<Product, StoreError> {
        Ok(Product {
            id: row.id,
            code: row.code,
            name: row.name,
            category: parse_category(&row.category)?,
            description: row.description,
            attributes: row.attributes.0,
            base_price: row
                .base_price
                .to_string()
                .parse::<f64>()
                .map_err(|_| StoreError::Internal("invalid base_price".to_string()))?,
            currency: row.currency,
            capacity_cap: row.capacity_cap.map(|c| c as u32),
            lifecycle: parse_lifecycle(&row.lifecycle)?,
            version: row.version,
            created_at: row.created_at,
            updated_at: row.updated_at,
            created_by: row.created_by,
        })
    }

    fn row_to_attribute(row: AttributeRow) -> Result<Attribute, StoreError> {
        Ok(Attribute {
            id: row.id,
            name: row.name,
            data_type: parse_data_type(&row.data_type)?,
            allowed_values: row.allowed_values.map(|j| j.0),
            is_inventory_relevant: row.is_inventory_relevant,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }

    fn row_to_override(row: AttributeOverrideRow) -> Result<AttributeOverrideRecord, StoreError> {
        let scope_type = crate::api::OverrideScope::parse(&row.scope_type).ok_or_else(|| {
            StoreError::Internal(format!("unknown scope_type '{}'", row.scope_type))
        })?;
        Ok(AttributeOverrideRecord {
            id: row.id,
            scope_type,
            route_id: row.route_id,
            flight_id: row.flight_id,
            attribute_name: row.attribute_name,
            attribute_value: row.attribute_value.0,
            precedence: row.precedence,
            is_active: row.is_active,
            version: row.version,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }

    fn row_to_compatibility(row: CompatibilityRow) -> Result<CompatibilityRecord, StoreError> {
        Ok(CompatibilityRecord {
            id: row.id,
            product_id: row.product_id,
            attribute_name: row.attribute_name,
            attribute_value: row.attribute_value.0,
            allowed_categories: row.allowed_categories.0,
            allowed_product_codes: row.allowed_product_codes.0,
            is_active: row.is_active,
            version: row.version,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

#[async_trait]
impl ProductStore for PostgresStore {
    async fn create_product(
        &self,
        req: ProductCreateRequest,
        created_by: Option<Uuid>,
    ) -> Result<ProductRecord, StoreError> {
        // Product::new validates the request and starts every product in
        // 'draft' (Q19 workflow gates: draft -> active -> deprecated/retired).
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

        let result = sqlx::query(
            "INSERT INTO products (id, code, name, category, description, attributes, base_price, currency, capacity_cap, lifecycle, version, created_at, updated_at, created_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        )
        .bind(product.id)
        .bind(&product.code)
        .bind(&product.name)
        .bind(category_to_str(product.category))
        .bind(&product.description)
        .bind(Json(product.attributes.clone()))
        .bind(to_bigdecimal(product.base_price)?)
        .bind(&product.currency)
        .bind(product.capacity_cap.map(|c| c as i32))
        .bind(lifecycle_to_str(product.lifecycle))
        .bind(product.version)
        .bind(product.created_at)
        .bind(product.updated_at)
        .bind(product.created_by)
        .execute(&self.pool)
        .await;

        match result {
            Ok(_) => Ok(ProductRecord { product }),
            // The UNIQUE index on code is the race-proof duplicate check.
            Err(err) if is_unique_violation(&err) => {
                Err(StoreError::ProductCodeExists(product.code))
            }
            Err(err) => Err(StoreError::Internal(err.to_string())),
        }
    }

    async fn get_product(&self, id: Uuid) -> Result<Option<ProductRecord>, StoreError> {
        let sql = format!("SELECT {PRODUCT_COLS} FROM products WHERE id = $1");
        let row: Option<ProductRow> = sqlx::query_as(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        Ok(row.map(Self::row_to_product).transpose()?.map(|product| ProductRecord { product }))
    }

    async fn list_products(
        &self,
        query: ProductListQuery,
    ) -> Result<(Vec<ProductRecord>, Option<String>), StoreError> {
        // Fixed-slot pattern: a NULL filter parameter means "no filter".
        let category_filter = query.category.map(category_to_str);
        let lifecycle_filter = query.lifecycle.map(lifecycle_to_str);
        let limit = i64::from(query.limit.unwrap_or(50).min(200));
        let offset = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse::<i64>().ok())
            .unwrap_or(0)
            .max(0);

        let sql = format!(
            "SELECT {PRODUCT_COLS} FROM products
             WHERE ($1::text IS NULL OR category = $1)
               AND ($2::text IS NULL OR lifecycle = $2)
             ORDER BY created_at DESC, id DESC
             LIMIT $3 OFFSET $4"
        );

        let mut rows: Vec<ProductRow> = sqlx::query_as(&sql)
            .bind(category_filter)
            .bind(lifecycle_filter)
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

        let products = rows
            .into_iter()
            .map(Self::row_to_product)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|product| ProductRecord { product })
            .collect();

        Ok((products, next_cursor))
    }

    async fn update_product(
        &self,
        id: Uuid,
        req: ProductUpdateRequest,
    ) -> Result<ProductRecord, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let sql = format!("SELECT {PRODUCT_COLS} FROM products WHERE id = $1 FOR UPDATE");
        let row: Option<ProductRow> = sqlx::query_as(&sql)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut product = row
            .map(Self::row_to_product)
            .transpose()?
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
        let expected_version = update.version;

        // Validates lifecycle transitions and optimistic-lock version, then
        // bumps product.version and updated_at.
        product.apply_update(update).map_err(|e| match e {
            product_core::ProductError::VersionConflict { expected, actual } => {
                StoreError::VersionConflict { expected, actual }
            }
            product_core::ProductError::InvalidLifecycle(msg) => StoreError::InvalidLifecycle(msg),
            other => StoreError::Validation(other.to_string()),
        })?;

        let result = sqlx::query(
            "UPDATE products SET name = $2, description = $3, attributes = $4, base_price = $5, currency = $6, capacity_cap = $7, lifecycle = $8, version = $9, updated_at = $10
             WHERE id = $1 AND version = $11",
        )
        .bind(product.id)
        .bind(&product.name)
        .bind(&product.description)
        .bind(Json(product.attributes.clone()))
        .bind(to_bigdecimal(product.base_price)?)
        .bind(&product.currency)
        .bind(product.capacity_cap.map(|c| c as i32))
        .bind(lifecycle_to_str(product.lifecycle))
        .bind(product.version)
        .bind(product.updated_at)
        .bind(expected_version)
        .execute(&mut *tx)
        .await;

        match result {
            Ok(res) if res.rows_affected() == 1 => {
                tx.commit()
                    .await
                    .map_err(|e| StoreError::Internal(e.to_string()))?;
                Ok(ProductRecord { product })
            }
            Ok(_) => {
                // Lost a race against a concurrent writer; report the live version.
                let current: Option<i64> =
                    sqlx::query_scalar("SELECT version FROM products WHERE id = $1")
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(|e| StoreError::Internal(e.to_string()))?;
                let _ = tx.rollback().await;
                Err(StoreError::VersionConflict {
                    expected: expected_version,
                    actual: current.unwrap_or(expected_version),
                })
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(StoreError::Internal(err.to_string()))
            }
        }
    }

    async fn delete_product(&self, id: Uuid) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM products WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() == 0 {
            return Err(StoreError::ProductNotFound(id));
        }
        Ok(())
    }

    async fn create_attribute(
        &self,
        req: AttributeCreateRequest,
    ) -> Result<AttributeRecord, StoreError> {
        let attribute = Attribute::new(product_core::AttributeCreate {
            name: req.name.clone(),
            data_type: req.data_type,
            allowed_values: req.allowed_values,
            is_inventory_relevant: req.is_inventory_relevant,
        })
        .map_err(|e| StoreError::Validation(e.to_string()))?;

        let result = sqlx::query(
            "INSERT INTO attributes (id, name, data_type, allowed_values, is_inventory_relevant, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(attribute.id)
        .bind(&attribute.name)
        .bind(data_type_to_str(attribute.data_type))
        .bind(attribute.allowed_values.as_ref().map(Json))
        .bind(attribute.is_inventory_relevant)
        .bind(attribute.created_at)
        .bind(attribute.updated_at)
        .execute(&self.pool)
        .await;

        match result {
            Ok(_) => Ok(AttributeRecord { attribute }),
            Err(err) if is_unique_violation(&err) => {
                Err(StoreError::AttributeNameExists(attribute.name))
            }
            Err(err) => Err(StoreError::Internal(err.to_string())),
        }
    }

    async fn get_attribute(&self, id: Uuid) -> Result<Option<AttributeRecord>, StoreError> {
        let sql = format!("SELECT {ATTRIBUTE_COLS} FROM attributes WHERE id = $1");
        let row: Option<AttributeRow> = sqlx::query_as(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        Ok(row
            .map(Self::row_to_attribute)
            .transpose()?
            .map(|attribute| AttributeRecord { attribute }))
    }

    async fn list_attributes(&self) -> Result<Vec<AttributeRecord>, StoreError> {
        let sql = format!("SELECT {ATTRIBUTE_COLS} FROM attributes ORDER BY name");
        let rows: Vec<AttributeRow> = sqlx::query_as(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        rows.into_iter()
            .map(Self::row_to_attribute)
            .map(|result| result.map(|attribute| AttributeRecord { attribute }))
            .collect()
    }

    // -- N3e: attribute inheritance (FR-PRT-09) ------------------------------

    async fn list_attribute_overrides(
        &self,
        query: crate::api::AttributeOverrideListQuery,
    ) -> Result<Vec<AttributeOverrideRecord>, StoreError> {
        // Fixed-slot pattern: a NULL filter parameter means "no filter".
        let scope_filter = query.scope_type.map(|s| s.as_str().to_string());
        let sql = format!(
            "SELECT {OVERRIDE_COLS} FROM attribute_overrides
             WHERE ($1::text IS NULL OR scope_type = $1)
               AND ($2::text IS NULL OR route_id = $2)
               AND ($3::uuid IS NULL OR flight_id = $3)
             ORDER BY created_at, id"
        );
        let rows: Vec<AttributeOverrideRow> = sqlx::query_as(&sql)
            .bind(scope_filter)
            .bind(query.route_id)
            .bind(query.flight_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        rows.into_iter().map(Self::row_to_override).collect()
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
        // Same shape validation the DB CHECK enforces — fail with a 400, not
        // a constraint violation, on both backends.
        crate::store::validate_override_shape(req.scope_type, &req.route_id, &req.flight_id)?;

        let now = Utc::now();
        let id = Uuid::new_v4();
        let result = sqlx::query(
            "INSERT INTO attribute_overrides (id, scope_type, route_id, flight_id, attribute_name, attribute_value, precedence, is_active, version, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, true, 1, $8, $8)",
        )
        .bind(id)
        .bind(req.scope_type.as_str())
        .bind(req.route_id.as_deref())
        .bind(req.flight_id)
        .bind(&req.attribute_name)
        .bind(Json(req.attribute_value))
        .bind(req.precedence.unwrap_or(0))
        .bind(now)
        .execute(&self.pool)
        .await;

        match result {
            Ok(_) => {}
            // The partial unique index (active rows, scope+refs+attribute) is
            // the race-proof duplicate check.
            Err(err) if is_unique_violation(&err) => {
                return Err(StoreError::AttributeOverrideExists(format!(
                    "{} scope '{}' already has an active override",
                    req.scope_type.as_str(),
                    req.attribute_name
                )));
            }
            // Flight-scope rows carry a FK to flights(id): surface it as a
            // validation problem, not an internal error.
            Err(err) if is_foreign_key_violation(&err) => {
                return Err(StoreError::Validation(format!(
                    "flight {} does not exist (attribute_overrides.flight_id references flights)",
                    req.flight_id
                        .map(|f| f.to_string())
                        .unwrap_or_default()
                )));
            }
            Err(err) => return Err(StoreError::Internal(err.to_string())),
        }

        let row: Option<AttributeOverrideRow> =
            sqlx::query_as(&format!("SELECT {OVERRIDE_COLS} FROM attribute_overrides WHERE id = $1"))
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?;
        row.map(Self::row_to_override)
            .transpose()?
            .ok_or(StoreError::Internal("override vanished after insert".into()))
    }

    async fn update_attribute_override(
        &self,
        id: Uuid,
        req: crate::api::AttributeOverrideUpdateRequest,
    ) -> Result<AttributeOverrideRecord, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let row: Option<AttributeOverrideRow> = sqlx::query_as(&format!(
            "SELECT {OVERRIDE_COLS} FROM attribute_overrides WHERE id = $1 FOR UPDATE"
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let mut existing = row
            .map(Self::row_to_override)
            .transpose()?
            .ok_or(StoreError::AttributeOverrideNotFound(id))?;

        if existing.version != req.version {
            return Err(StoreError::VersionConflict {
                expected: existing.version,
                actual: req.version,
            });
        }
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

        let result = sqlx::query(
            "UPDATE attribute_overrides
             SET attribute_value = $2, precedence = $3, is_active = $4, version = $5, updated_at = now()
             WHERE id = $1",
        )
        .bind(id)
        .bind(Json(existing.attribute_value.clone()))
        .bind(existing.precedence)
        .bind(existing.is_active)
        .bind(existing.version)
        .execute(&mut *tx)
        .await;

        match result {
            Ok(_) => {}
            // Re-activating into a slot another active row holds -> conflict.
            Err(err) if is_unique_violation(&err) => {
                return Err(StoreError::AttributeOverrideExists(format!(
                    "{} scope '{}' already has an active override",
                    existing.scope_type.as_str(),
                    existing.attribute_name
                )));
            }
            Err(err) => return Err(StoreError::Internal(err.to_string())),
        }
        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        Ok(existing)
    }

    async fn delete_attribute_override(&self, id: Uuid) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM attribute_overrides WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() == 0 {
            return Err(StoreError::AttributeOverrideNotFound(id));
        }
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
        // Only the scope levels relevant to the request context participate.
        // No implicit flight→route derivation: product-service does not own
        // flight/route records, so route_id is passed explicitly (identical
        // contract on the in-memory backend).
        let rows: Vec<AttributeOverrideRow> = sqlx::query_as(&format!(
            "SELECT {OVERRIDE_COLS} FROM attribute_overrides
             WHERE is_active
               AND (scope_type = 'network'
                    OR (scope_type = 'route' AND $1::text IS NOT NULL AND route_id = $1)
                    OR (scope_type = 'flight' AND $2::uuid IS NOT NULL AND flight_id = $2))"
        ))
        .bind(query.route_id.as_deref())
        .bind(query.flight_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let records: Vec<AttributeOverrideRecord> = rows
            .into_iter()
            .map(Self::row_to_override)
            .collect::<Result<Vec<_>, _>>()?;
        let (attributes, provenance) = crate::store::merge_override_levels(
            &records,
            query.route_id.as_deref(),
            query.flight_id,
        );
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
        let sql = format!(
            "SELECT {COMPAT_COLS} FROM attribute_compatibility
             WHERE ($1::uuid IS NULL OR product_id = $1)
               AND ($2::text IS NULL OR attribute_name = $2)
             ORDER BY product_id, attribute_name, id"
        );
        let rows: Vec<CompatibilityRow> = sqlx::query_as(&sql)
            .bind(query.product_id)
            .bind(query.attribute_name)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        rows.into_iter().map(Self::row_to_compatibility).collect()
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
        // The referenced fare product must exist (DB FK enforced anyway —
        // surface it as a clean 404 before the insert).
        let product_exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM products WHERE id = $1")
            .bind(req.product_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        if product_exists.is_none() {
            return Err(StoreError::ProductNotFound(req.product_id));
        }
        let allowed_categories = req.allowed_categories.unwrap_or_default();
        crate::store::validate_compatibility_categories(&allowed_categories)?;

        let now = Utc::now();
        let id = Uuid::new_v4();
        let result = sqlx::query(
            "INSERT INTO attribute_compatibility (id, product_id, attribute_name, attribute_value, allowed_categories, allowed_product_codes, is_active, version, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, true, 1, $7, $7)",
        )
        .bind(id)
        .bind(req.product_id)
        .bind(&req.attribute_name)
        .bind(Json(req.attribute_value.clone()))
        .bind(Json(allowed_categories))
        .bind(Json(req.allowed_product_codes.unwrap_or_default()))
        .bind(now)
        .execute(&self.pool)
        .await;

        match result {
            Ok(_) => {}
            // Partial unique index (product × attribute × value, active only).
            Err(err) if is_unique_violation(&err) => {
                return Err(StoreError::CompatibilityRuleExists(format!(
                    "product {} already has an active rule for {}={}",
                    req.product_id, req.attribute_name, req.attribute_value
                )));
            }
            Err(err) => return Err(StoreError::Internal(err.to_string())),
        }

        let row: Option<CompatibilityRow> =
            sqlx::query_as(&format!("SELECT {COMPAT_COLS} FROM attribute_compatibility WHERE id = $1"))
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?;
        row.map(Self::row_to_compatibility)
            .transpose()?
            .ok_or(StoreError::Internal("compatibility rule vanished after insert".into()))
    }

    async fn update_attribute_compatibility(
        &self,
        id: Uuid,
        req: crate::api::CompatibilityUpdateRequest,
    ) -> Result<CompatibilityRecord, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let row: Option<CompatibilityRow> = sqlx::query_as(&format!(
            "SELECT {COMPAT_COLS} FROM attribute_compatibility WHERE id = $1 FOR UPDATE"
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let mut existing = row
            .map(Self::row_to_compatibility)
            .transpose()?
            .ok_or(StoreError::CompatibilityRuleNotFound(id))?;

        if existing.version != req.version {
            return Err(StoreError::VersionConflict {
                expected: existing.version,
                actual: req.version,
            });
        }
        if let Some(categories) = req.allowed_categories {
            crate::store::validate_compatibility_categories(&categories)?;
            existing.allowed_categories = categories;
        }
        if let Some(codes) = req.allowed_product_codes {
            existing.allowed_product_codes = codes;
        }
        if let Some(is_active) = req.is_active {
            existing.is_active = is_active;
        }
        existing.version += 1;

        let result = sqlx::query(
            "UPDATE attribute_compatibility
             SET allowed_categories = $2, allowed_product_codes = $3, is_active = $4, version = $5, updated_at = now()
             WHERE id = $1",
        )
        .bind(id)
        .bind(Json(existing.allowed_categories.clone()))
        .bind(Json(existing.allowed_product_codes.clone()))
        .bind(existing.is_active)
        .bind(existing.version)
        .execute(&mut *tx)
        .await;

        match result {
            Ok(_) => {}
            Err(err) if is_unique_violation(&err) => {
                return Err(StoreError::CompatibilityRuleExists(format!(
                    "product {} already has an active rule for {}={}",
                    existing.product_id, existing.attribute_name, existing.attribute_value
                )));
            }
            Err(err) => return Err(StoreError::Internal(err.to_string())),
        }
        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        Ok(existing)
    }

    async fn delete_attribute_compatibility(&self, id: Uuid) -> Result<(), StoreError> {
        let result = sqlx::query("DELETE FROM attribute_compatibility WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() == 0 {
            return Err(StoreError::CompatibilityRuleNotFound(id));
        }
        Ok(())
    }

    async fn check_compatibility(
        &self,
        req: crate::api::CompatibilityCheckRequest,
    ) -> Result<crate::api::CompatibilityCheckResponse, StoreError> {
        // Both products must exist (clean 404s before evaluation).
        for product_id in [req.product_id, req.candidate_product_id] {
            let exists: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM products WHERE id = $1")
                    .bind(product_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|e| StoreError::Internal(e.to_string()))?;
            if exists.is_none() {
                return Err(StoreError::ProductNotFound(product_id));
            }
        }
        let product = self
            .get_product(req.product_id)
            .await?
            .ok_or(StoreError::ProductNotFound(req.product_id))?
            .product;
        let candidate = self
            .get_product(req.candidate_product_id)
            .await?
            .ok_or(StoreError::ProductNotFound(req.candidate_product_id))?
            .product;

        let rows: Vec<CompatibilityRow> = sqlx::query_as(&format!(
            "SELECT {COMPAT_COLS} FROM attribute_compatibility
             WHERE product_id = $1 AND is_active
             ORDER BY id"
        ))
        .bind(req.product_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let rules: Vec<CompatibilityRecord> = rows
            .into_iter()
            .map(Self::row_to_compatibility)
            .collect::<Result<Vec<_>, _>>()?;

        let verdict = crate::store::evaluate_compatibility(&product, &candidate, &rules);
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