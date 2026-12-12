//! Order Service store layer
//! PRD §3.4, §5.2.7
//!
//! Schema contract: `orders` + `passengers` tables from
//! migrations/0002_phase_a_entities.sql.
//!
//! TODO(N1): migration 0002's orders.status CHECK lacks 'expired' and 'failed'
//! (canonical Q11 state union). Migration 0005 must widen the CHECK constraint.
//! TODO(N7): full servicing operations (change/rebooking, add-ancillary) and
//! inventory hold->confirm integration with inventory-service (FR-ORD, FR-HLD).

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use num_traits::cast::ToPrimitive;
use order_core::{
    Order, OrderError, OrderItem, OrderOffer, OrderPaymentStatus, OrderStatus, Passenger,
    PassengerDocumentType, PaymentGateway, Result,
};
use sqlx::types::{BigDecimal, Json};
use sqlx::{FromRow, PgPool};
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

/// Order record (order + its passengers are fetched together for responses)
#[derive(Debug, Clone)]
pub struct OrderRecord {
    pub order: Order,
}

/// Passenger record alias — api.rs renders these directly
pub type PassengerRecord = Passenger;

/// Hold/payment window (Q13: 20-minute offer TTL governs holds)
pub const PAYMENT_WINDOW: TimeDelta = TimeDelta::minutes(20);

/// Serialize OrderStatus / OrderPaymentStatus to DB strings via serde
pub fn order_status_to_db(status: OrderStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "created".to_string())
}

pub fn order_status_from_db(s: &str) -> OrderStatus {
    serde_json::from_value::<OrderStatus>(serde_json::Value::String(s.to_string()))
        .unwrap_or(OrderStatus::Created)
}

pub fn payment_status_to_db(status: OrderPaymentStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "pending".to_string())
}

pub fn payment_status_from_db(s: &str) -> OrderPaymentStatus {
    serde_json::from_value::<OrderPaymentStatus>(serde_json::Value::String(s.to_string()))
        .unwrap_or(OrderPaymentStatus::Pending)
}

/// Parse a passenger document_type string into the enum; invalid -> Validation error
pub fn parse_document_type(s: &str) -> Result<PassengerDocumentType> {
    serde_json::from_value::<PassengerDocumentType>(serde_json::Value::String(s.to_string()))
        .map_err(|_| {
            OrderError::Validation(format!(
                "invalid document_type '{s}': expected passport | national_id | other"
            ))
        })
}

fn to_bigdecimal(v: f64) -> Result<BigDecimal> {
    BigDecimal::from_str(&format!("{v}"))
        .map_err(|e| OrderError::Internal(format!("numeric conversion failed: {e}")))
}

/// Order store trait
#[async_trait]
pub trait OrderStore: Send + Sync {
    async fn create_order(
        &self,
        req: crate::api::OrderCreateRequest,
        created_by: Option<Uuid>,
    ) -> Result<(OrderRecord, Vec<PassengerRecord>)>;

    async fn get_order(&self, id: Uuid) -> Result<Option<(OrderRecord, Vec<PassengerRecord>)>>;

    async fn get_order_by_order_id(
        &self,
        order_id: &str,
    ) -> Result<Option<(OrderRecord, Vec<PassengerRecord>)>>;

    async fn list_orders(
        &self,
        query: crate::api::OrderListQuery,
    ) -> Result<(Vec<(OrderRecord, Vec<PassengerRecord>)>, Option<String>)>;

    async fn update_order(
        &self,
        id: Uuid,
        req: crate::api::OrderUpdateRequest,
    ) -> Result<OrderRecord>;

    /// Mock payment authorization (FR-ORD-04..06, PRD §3.4.1)
    async fn authorize_payment(
        &self,
        req: crate::api::MockPaymentAuthorizeRequest,
    ) -> Result<(OrderRecord, order_core::MockPaymentResponse)>;

    /// Cancel an order (FR-ORD servicing). Caller must own the order.
    async fn cancel_order(
        &self,
        req: crate::api::OrderCancelRequest,
        caller_id: Uuid,
    ) -> Result<OrderRecord>;

    /// Refund an order (FR-ORD servicing). Caller must own the order.
    async fn refund_order(
        &self,
        req: crate::api::OrderRefundRequest,
        caller_id: Uuid,
    ) -> Result<OrderRecord>;
}

/// Shared construction of itinerary legs from a create/change request.
pub fn build_legs(req_legs: &[order_core::ItineraryLegCreate]) -> Vec<order_core::ItineraryLeg> {
    req_legs
        .iter()
        .map(|l| order_core::ItineraryLeg {
            flight_id: l.flight_id,
            flight_number: l.flight_number.clone(),
            departure_date: l.departure_date,
            origin: l.origin.clone(),
            destination: l.destination.clone(),
            cabin: l.cabin.clone(),
            attribute_combination: l.attribute_combination.clone(),
            seat_hold_id: l.seat_hold_id,
        })
        .collect()
}

/// Shared construction of passengers from a create request.
pub fn build_passengers(
    order_id: Uuid,
    req_passengers: &[order_core::PassengerCreate],
) -> Result<Vec<PassengerRecord>> {
    req_passengers
        .iter()
        .map(|p| {
            let doc_type = match &p.document_type {
                Some(s) => Some(parse_document_type(s)?),
                None => None,
            };
            Ok(Passenger::new(
                order_id,
                p.first_name.clone(),
                p.last_name.clone(),
                p.date_of_birth,
                doc_type,
                p.document_number.clone(),
                p.nationality.clone(),
                p.loyalty_number.clone(),
                p.loyalty_tier.clone(),
            ))
        })
        .collect()
}

/// Shared construction of order items from a create request.
pub fn build_order_items(
    order_id: Uuid,
    req_items: &[crate::api::OrderItemCreate],
) -> Vec<OrderItem> {
    req_items
        .iter()
        .map(|i| {
            OrderItem::new(
                order_id,
                i.item_type.clone(),
                i.product_id,
                i.description.clone(),
                i.unit_amount,
                i.quantity,
                i.amount,
                i.currency.clone(),
                i.metadata.clone(),
            )
        })
        .collect()
}

/// Shared construction of order offers from a create request.
pub fn build_order_offers(
    order_id: Uuid,
    req_offers: &[crate::api::OrderOfferCreate],
) -> Vec<OrderOffer> {
    req_offers
        .iter()
        .map(|o| OrderOffer::new(order_id, o.offer_id, o.amount, o.currency.clone()))
        .collect()
}

/// Fetch order items for an order (Postgres only; in-memory returns empty).
pub async fn order_items_for(pool: &sqlx::PgPool, order_id: Uuid) -> Result<Vec<OrderItem>> {
    let rows: Vec<OrderItemRow> =
        sqlx::query_as("SELECT * FROM order_items WHERE order_id = $1 ORDER BY created_at")
            .bind(order_id)
            .fetch_all(pool)
            .await
            .map_err(|e| OrderError::Internal(e.to_string()))?;
    Ok(rows.into_iter().map(|r| r.into()).collect())
}

/// Fetch order offers for an order (Postgres only; in-memory returns empty).
pub async fn order_offers_for(pool: &sqlx::PgPool, order_id: Uuid) -> Result<Vec<OrderOffer>> {
    let rows: Vec<OrderOfferRow> =
        sqlx::query_as("SELECT * FROM order_offers WHERE order_id = $1 ORDER BY created_at")
            .bind(order_id)
            .fetch_all(pool)
            .await
            .map_err(|e| OrderError::Internal(e.to_string()))?;
    Ok(rows.into_iter().map(|r| r.into()).collect())
}

/// In-memory store implementation
pub struct MemoryStore {
    orders: tokio::sync::RwLock<std::collections::BTreeMap<Uuid, OrderRecord>>,
    passengers: tokio::sync::RwLock<std::collections::BTreeMap<Uuid, PassengerRecord>>,
    order_ids: tokio::sync::RwLock<std::collections::BTreeMap<String, Uuid>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self {
            orders: tokio::sync::RwLock::new(std::collections::BTreeMap::new()),
            passengers: tokio::sync::RwLock::new(std::collections::BTreeMap::new()),
            order_ids: tokio::sync::RwLock::new(std::collections::BTreeMap::new()),
        }
    }

    async fn passengers_for(&self, order_id: Uuid) -> Vec<PassengerRecord> {
        let passengers = self.passengers.read().await;
        passengers
            .values()
            .filter(|p| p.order_id == order_id)
            .cloned()
            .collect()
    }
}

#[async_trait]
impl OrderStore for MemoryStore {
    async fn create_order(
        &self,
        req: crate::api::OrderCreateRequest,
        _created_by: Option<Uuid>,
    ) -> Result<(OrderRecord, Vec<PassengerRecord>)> {
        {
            let order_ids = self.order_ids.read().await;
            if order_ids.contains_key(&req.order_id) {
                return Err(OrderError::DuplicateOrderId(req.order_id));
            }
        }

        let legs = build_legs(&req.itinerary_legs);

        let mut order = Order::new(
            req.order_id.clone(),
            Some(req.offer_id),
            Some(req.hold_id),
            legs,
            vec![],
            vec![],
            req.customer_id,
            req.total_amount,
            req.currency.clone(),
        );

        order.order_items = build_order_items(order.id, &req.order_items);
        order.order_offers = build_order_offers(order.id, &req.order_offers);

        let passengers = build_passengers(order.id, &req.passengers)?;

        let record = OrderRecord {
            order: order.clone(),
        };

        {
            let mut order_ids = self.order_ids.write().await;
            order_ids.insert(order.order_id.clone(), order.id);
            let mut orders = self.orders.write().await;
            orders.insert(order.id, record.clone());
            let mut passengers_map = self.passengers.write().await;
            for p in &passengers {
                passengers_map.insert(p.id, p.clone());
            }
        }

        Ok((record, passengers))
    }

    async fn get_order(&self, id: Uuid) -> Result<Option<(OrderRecord, Vec<PassengerRecord>)>> {
        let orders = self.orders.read().await;
        match orders.get(&id) {
            Some(record) => {
                let passengers = self.passengers_for(id).await;
                Ok(Some((record.clone(), passengers)))
            }
            None => Ok(None),
        }
    }

    async fn get_order_by_order_id(
        &self,
        order_id: &str,
    ) -> Result<Option<(OrderRecord, Vec<PassengerRecord>)>> {
        let order_ids = self.order_ids.read().await;
        if let Some(id) = order_ids.get(order_id) {
            let id = *id;
            drop(order_ids);
            self.get_order(id).await
        } else {
            Ok(None)
        }
    }

    async fn list_orders(
        &self,
        query: crate::api::OrderListQuery,
    ) -> Result<(Vec<(OrderRecord, Vec<PassengerRecord>)>, Option<String>)> {
        let orders = self.orders.read().await;
        let mut filtered: Vec<OrderRecord> = orders.values().cloned().collect();

        if let Some(customer_id) = query.customer_id {
            filtered.retain(|o| o.order.customer_id == Some(customer_id));
        }
        if let Some(status) = query.status {
            filtered.retain(|o| o.order.status == status);
        }
        if let Some(payment_status) = query.payment_status {
            filtered.retain(|o| o.order.payment_status == payment_status);
        }
        if let Some(offer_id) = query.offer_id {
            filtered.retain(|o| o.order.offer_id == Some(offer_id));
        }
        if let Some(hold_id) = query.hold_id {
            filtered.retain(|o| o.order.hold_id == Some(hold_id));
        }

        filtered.sort_by(|a, b| b.order.created_at.cmp(&a.order.created_at));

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

        let mut page = Vec::with_capacity(end - start);
        for record in &filtered[start..end] {
            let passengers = self.passengers_for(record.order.id).await;
            page.push((record.clone(), passengers));
        }
        let next_cursor = if end < filtered.len() {
            Some(end.to_string())
        } else {
            None
        };

        Ok((page, next_cursor))
    }

    async fn update_order(
        &self,
        id: Uuid,
        req: crate::api::OrderUpdateRequest,
    ) -> Result<OrderRecord> {
        let mut orders = self.orders.write().await;
        let record = orders.get_mut(&id).ok_or(OrderError::NotFound(id))?;

        if record.order.version != req.version {
            return Err(OrderError::Validation(format!(
                "Version conflict: expected {}, got {}",
                record.order.version, req.version
            )));
        }

        if let Some(status) = req.status {
            record.order.transition_status(status)?;
        }
        if let Some(payment_status) = req.payment_status {
            record.order.update_payment_status(payment_status);
        }
        if let Some(ticket_number) = req.ticket_number {
            record.order.set_ticket_number(ticket_number);
        }

        record.order.updated_at = Utc::now();
        record.order.version += 1;

        Ok(record.clone())
    }

    async fn authorize_payment(
        &self,
        req: crate::api::MockPaymentAuthorizeRequest,
    ) -> Result<(OrderRecord, order_core::MockPaymentResponse)> {
        let gateway = order_core::MockPaymentGateway::new();

        // Read current order to build the gateway request
        let (mut record, _) = self
            .get_order(req.order_id)
            .await?
            .ok_or(OrderError::NotFound(req.order_id))?;

        if record.order.status != OrderStatus::Created
            && record.order.status != OrderStatus::PaymentAuthorized
        {
            return Err(OrderError::InvalidState(record.order.status));
        }

        let payment_req = order_core::MockPaymentRequest {
            order_id: record.order.id,
            amount: record.order.total_amount,
            currency: record.order.currency.clone(),
            payment_method: req.payment_method.clone(),
            customer_id: record.order.customer_id,
        };

        let response = gateway.authorize(payment_req).await?;

        record
            .order
            .transition_status(OrderStatus::PaymentAuthorized)?;
        record
            .order
            .update_payment_status(OrderPaymentStatus::Authorized);
        record.order.updated_at = Utc::now();
        record.order.version += 1;

        let mut orders = self.orders.write().await;
        orders.insert(record.order.id, record.clone());

        Ok((record, response))
    }

    async fn cancel_order(
        &self,
        req: crate::api::OrderCancelRequest,
        caller_id: Uuid,
    ) -> Result<OrderRecord> {
        let mut orders = self.orders.write().await;
        let record = orders
            .get_mut(&req.order_id)
            .ok_or(OrderError::NotFound(req.order_id))?;

        if record.order.version != req.version {
            return Err(OrderError::Validation(format!(
                "Version conflict: expected {}, got {}",
                record.order.version, req.version
            )));
        }

        // Ownership check: caller must own the order
        if record.order.customer_id != Some(caller_id) {
            return Err(OrderError::Validation(
                "caller does not own this order".to_string(),
            ));
        }

        record.order.transition_status(OrderStatus::Cancelled)?;
        // Cancel before ticketing refunds any authorized payment
        if record.order.payment_status == OrderPaymentStatus::Authorized {
            record
                .order
                .update_payment_status(OrderPaymentStatus::Refunded);
        }
        record.order.updated_at = Utc::now();
        record.order.version += 1;

        tracing::info!(order_id = %req.order_id, reason = %req.reason, "order cancelled");
        Ok(record.clone())
    }

    async fn refund_order(
        &self,
        req: crate::api::OrderRefundRequest,
        caller_id: Uuid,
    ) -> Result<OrderRecord> {
        let mut orders = self.orders.write().await;
        let record = orders
            .get_mut(&req.order_id)
            .ok_or(OrderError::NotFound(req.order_id))?;

        if record.order.version != req.version {
            return Err(OrderError::Validation(format!(
                "Version conflict: expected {}, got {}",
                record.order.version, req.version
            )));
        }

        // Ownership check: caller must own the order
        if record.order.customer_id != Some(caller_id) {
            return Err(OrderError::Validation(
                "caller does not own this order".to_string(),
            ));
        }

        record.order.transition_status(OrderStatus::Refunded)?;
        record
            .order
            .update_payment_status(OrderPaymentStatus::Refunded);
        record.order.updated_at = Utc::now();
        record.order.version += 1;

        tracing::info!(
            order_id = %req.order_id,
            amount = ?req.amount,
            reason = %req.reason,
            "order refunded"
        );
        Ok(record.clone())
    }
}

/// PostgreSQL store implementation
pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
    /// Connect. Migrations are applied externally via sqlx-cli / sqlx::migrate!
    /// (DD-08, iteration N1) — not from service code.
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = PgPool::connect(url)
            .await
            .map_err(|e| OrderError::Internal(format!("connect failed: {e}")))?;
        Ok(Self { pool })
    }

    fn map_sqlx_err(e: sqlx::Error, order_id: Option<&str>) -> OrderError {
        match &e {
            sqlx::Error::Database(db)
                if db.code().as_deref() == Some("23505") && order_id.is_some() =>
            {
                OrderError::DuplicateOrderId(order_id.unwrap().to_string())
            }
            other => OrderError::Internal(other.to_string()),
        }
    }

    fn row_to_order(
        row: OrderRow,
        order_items: Vec<OrderItem>,
        order_offers: Vec<OrderOffer>,
    ) -> Result<Order> {
        let itinerary_legs: Vec<order_core::ItineraryLeg> =
            serde_json::from_value(row.itinerary_legs.0).map_err(|e| {
                OrderError::Internal(format!("itinerary_legs deserialization failed: {e}"))
            })?;

        Ok(Order {
            id: row.id,
            order_id: row.order_id,
            offer_id: row.offer_id,
            hold_id: row.hold_id,
            itinerary_legs,
            order_items,
            order_offers,
            customer_id: row.customer_id,
            total_amount: row.total_amount.to_f64().unwrap_or(0.0),
            currency: row.currency,
            status: order_status_from_db(&row.status),
            payment_status: payment_status_from_db(&row.payment_status),
            ticket_number: row.ticket_number,
            version: row.version,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }

    fn row_to_passenger(row: PassengerRow) -> PassengerRecord {
        Passenger {
            id: row.id,
            order_id: row.order_id,
            first_name: row.first_name,
            last_name: row.last_name,
            date_of_birth: row.date_of_birth,
            document_type: row.document_type.as_deref().and_then(|s| {
                serde_json::from_value::<PassengerDocumentType>(serde_json::Value::String(
                    s.to_string(),
                ))
                .ok()
            }),
            document_number: row.document_number,
            nationality: row.nationality,
            loyalty_number: row.loyalty_number,
            loyalty_tier: row.loyalty_tier,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Debug, FromRow)]
struct OrderRow {
    id: Uuid,
    order_id: String,
    offer_id: Option<Uuid>,
    hold_id: Option<Uuid>,
    itinerary_legs: Json<serde_json::Value>,
    customer_id: Option<Uuid>,
    total_amount: BigDecimal,
    currency: String,
    status: String,
    payment_status: String,
    ticket_number: Option<String>,
    version: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct PassengerRow {
    id: Uuid,
    order_id: Uuid,
    first_name: String,
    last_name: String,
    date_of_birth: Option<chrono::NaiveDate>,
    document_type: Option<String>,
    document_number: Option<String>,
    nationality: Option<String>,
    loyalty_number: Option<String>,
    loyalty_tier: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct OrderItemRow {
    id: Uuid,
    order_id: Uuid,
    item_type: String,
    product_id: Option<Uuid>,
    description: String,
    unit_amount: BigDecimal,
    quantity: i32,
    amount: BigDecimal,
    currency: String,
    metadata: Json<serde_json::Value>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct OrderOfferRow {
    id: Uuid,
    order_id: Uuid,
    offer_id: Uuid,
    amount: BigDecimal,
    currency: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<OrderItemRow> for OrderItem {
    fn from(r: OrderItemRow) -> Self {
        Self {
            id: r.id,
            order_id: r.order_id,
            item_type: r.item_type,
            product_id: r.product_id,
            description: r.description,
            unit_amount: r.unit_amount.to_f64().unwrap_or(0.0),
            quantity: r.quantity,
            amount: r.amount.to_f64().unwrap_or(0.0),
            currency: r.currency,
            metadata: r.metadata.0,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

impl From<OrderOfferRow> for OrderOffer {
    fn from(r: OrderOfferRow) -> Self {
        Self {
            id: r.id,
            order_id: r.order_id,
            offer_id: r.offer_id,
            amount: r.amount.to_f64().unwrap_or(0.0),
            currency: r.currency,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[async_trait]
impl OrderStore for PostgresStore {
    async fn create_order(
        &self,
        req: crate::api::OrderCreateRequest,
        _created_by: Option<Uuid>,
    ) -> Result<(OrderRecord, Vec<PassengerRecord>)> {
        let mut order = Order::new(
            req.order_id.clone(),
            Some(req.offer_id),
            Some(req.hold_id),
            build_legs(&req.itinerary_legs),
            vec![],
            vec![],
            req.customer_id,
            req.total_amount,
            req.currency.clone(),
        );

        order.order_items = build_order_items(order.id, &req.order_items);
        order.order_offers = build_order_offers(order.id, &req.order_offers);

        let passengers = build_passengers(order.id, &req.passengers)?;

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let total_amount = to_bigdecimal(order.total_amount)?;
        let itinerary_legs_json = Json(serde_json::to_value(&order.itinerary_legs)?);

        sqlx::query(
            r#"
            INSERT INTO orders (id, order_id, offer_id, hold_id, itinerary_legs, customer_id,
                                total_amount, currency, status, payment_status, ticket_number,
                                version, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
            "#,
        )
        .bind(order.id)
        .bind(&order.order_id)
        .bind(order.offer_id)
        .bind(order.hold_id)
        .bind(itinerary_legs_json)
        .bind(order.customer_id)
        .bind(total_amount)
        .bind(&order.currency)
        .bind(order_status_to_db(order.status))
        .bind(payment_status_to_db(order.payment_status))
        .bind(order.ticket_number.as_deref())
        .bind(order.version)
        .bind(order.created_at)
        .bind(order.updated_at)
        .execute(&mut *tx)
        .await
        .map_err(|e| Self::map_sqlx_err(e, Some(&order.order_id)))?;

        for p in &passengers {
            sqlx::query(
                r#"
                INSERT INTO passengers (id, order_id, first_name, last_name, date_of_birth,
                                        document_type, document_number, nationality,
                                        loyalty_number, loyalty_tier, created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                "#,
            )
            .bind(p.id)
            .bind(p.order_id)
            .bind(&p.first_name)
            .bind(&p.last_name)
            .bind(p.date_of_birth)
            .bind(p.document_type.as_ref().map(|d| {
                serde_json::to_value(d)
                    .ok()
                    .and_then(|v| v.as_str().map(String::from))
            }))
            .bind(p.document_number.as_deref())
            .bind(p.nationality.as_deref())
            .bind(p.loyalty_number.as_deref())
            .bind(p.loyalty_tier.as_deref())
            .bind(p.created_at)
            .bind(p.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;
        }

        for item in &order.order_items {
            sqlx::query(
                r#"
                INSERT INTO order_items (id, order_id, item_type, product_id, description,
                                         unit_amount, quantity, amount, currency, metadata,
                                         created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                "#,
            )
            .bind(item.id)
            .bind(item.order_id)
            .bind(&item.item_type)
            .bind(item.product_id)
            .bind(&item.description)
            .bind(to_bigdecimal(item.unit_amount)?)
            .bind(item.quantity)
            .bind(to_bigdecimal(item.amount)?)
            .bind(&item.currency)
            .bind(Json(serde_json::to_value(&item.metadata)?))
            .bind(item.created_at)
            .bind(item.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;
        }

        for offer in &order.order_offers {
            sqlx::query(
                r#"
                INSERT INTO order_offers (id, order_id, offer_id, amount, currency,
                                          created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                "#,
            )
            .bind(offer.id)
            .bind(offer.order_id)
            .bind(offer.offer_id)
            .bind(to_bigdecimal(offer.amount)?)
            .bind(&offer.currency)
            .bind(offer.created_at)
            .bind(offer.updated_at)
            .execute(&mut *tx)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;
        }

        tx.commit().await.map_err(|e| Self::map_sqlx_err(e, None))?;

        Ok((OrderRecord { order }, passengers))
    }

    async fn get_order(&self, id: Uuid) -> Result<Option<(OrderRecord, Vec<PassengerRecord>)>> {
        let row: Option<OrderRow> = sqlx::query_as("SELECT * FROM orders WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let Some(row) = row else { return Ok(None) };
        let order_items = order_items_for(&self.pool, id).await?;
        let order_offers = order_offers_for(&self.pool, id).await?;
        let order = Self::row_to_order(row, order_items, order_offers)?;

        let passenger_rows: Vec<PassengerRow> =
            sqlx::query_as("SELECT * FROM passengers WHERE order_id = $1 ORDER BY created_at")
                .bind(id)
                .fetch_all(&self.pool)
                .await
                .map_err(|e| Self::map_sqlx_err(e, None))?;

        let passengers = passenger_rows
            .into_iter()
            .map(Self::row_to_passenger)
            .collect();
        Ok(Some((OrderRecord { order }, passengers)))
    }

    async fn get_order_by_order_id(
        &self,
        order_id: &str,
    ) -> Result<Option<(OrderRecord, Vec<PassengerRecord>)>> {
        let row: Option<OrderRow> = sqlx::query_as("SELECT * FROM orders WHERE order_id = $1")
            .bind(order_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let Some(row) = row else { return Ok(None) };
        let id = row.id;
        let order_items = order_items_for(&self.pool, id).await?;
        let order_offers = order_offers_for(&self.pool, id).await?;
        let order = Self::row_to_order(row, order_items, order_offers)?;

        let passenger_rows: Vec<PassengerRow> =
            sqlx::query_as("SELECT * FROM passengers WHERE order_id = $1 ORDER BY created_at")
                .bind(id)
                .fetch_all(&self.pool)
                .await
                .map_err(|e| Self::map_sqlx_err(e, None))?;

        let passengers = passenger_rows
            .into_iter()
            .map(Self::row_to_passenger)
            .collect();
        Ok(Some((OrderRecord { order }, passengers)))
    }

    async fn list_orders(
        &self,
        query: crate::api::OrderListQuery,
    ) -> Result<(Vec<(OrderRecord, Vec<PassengerRecord>)>, Option<String>)> {
        // Fixed-slot query: filters always bound; NULL means "no filter".
        let limit = query.limit.unwrap_or(50).min(200) as i64;
        let start: i64 = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let status = query.status.map(order_status_to_db);
        let payment_status = query.payment_status.map(payment_status_to_db);

        let rows: Vec<OrderRow> = sqlx::query_as(
            r#"
            SELECT * FROM orders
            WHERE ($1::uuid IS NULL OR customer_id = $1)
              AND ($2::text IS NULL OR status = $2)
              AND ($3::text IS NULL OR payment_status = $3)
              AND ($4::uuid IS NULL OR offer_id = $4)
              AND ($5::uuid IS NULL OR hold_id = $5)
            ORDER BY created_at DESC, id DESC
            LIMIT $6 OFFSET $7
            "#,
        )
        .bind(query.customer_id)
        .bind(status)
        .bind(payment_status)
        .bind(query.offer_id)
        .bind(query.hold_id)
        .bind(limit + 1)
        .bind(start)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        let mut records: Vec<OrderRecord> = rows
            .into_iter()
            .map(|row| Self::row_to_order(row, vec![], vec![]).map(|order| OrderRecord { order }))
            .collect::<std::result::Result<_, OrderError>>()?;

        // Hydrate line items per order (N+1 acceptable for list pagination; page size capped at 200).
        for record in &mut records {
            let id = record.order.id;
            record.order.order_items = order_items_for(&self.pool, id).await?;
            record.order.order_offers = order_offers_for(&self.pool, id).await?;
        }

        let next_cursor = if records.len() as i64 > limit {
            records.truncate(limit as usize);
            Some((start + limit).to_string())
        } else {
            None
        };

        let mut page = Vec::with_capacity(records.len());
        for record in records {
            let passenger_rows: Vec<PassengerRow> =
                sqlx::query_as("SELECT * FROM passengers WHERE order_id = $1 ORDER BY created_at")
                    .bind(record.order.id)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(|e| Self::map_sqlx_err(e, None))?;
            let passengers = passenger_rows
                .into_iter()
                .map(Self::row_to_passenger)
                .collect();
            page.push((record, passengers));
        }

        Ok((page, next_cursor))
    }

    async fn update_order(
        &self,
        id: Uuid,
        req: crate::api::OrderUpdateRequest,
    ) -> Result<OrderRecord> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let row: Option<OrderRow> = sqlx::query_as("SELECT * FROM orders WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let mut order = row
            .map(|r| Self::row_to_order(r, vec![], vec![]))
            .transpose()?
            .ok_or(OrderError::NotFound(id))?;

        if order.version != req.version {
            return Err(OrderError::Validation(format!(
                "Version conflict: expected {}, got {}",
                order.version, req.version
            )));
        }

        if let Some(status) = req.status {
            order.transition_status(status)?;
        }
        if let Some(payment_status) = req.payment_status {
            order.update_payment_status(payment_status);
        }
        if let Some(ticket_number) = req.ticket_number {
            order.set_ticket_number(ticket_number);
        }

        order.updated_at = Utc::now();
        order.version += 1;

        let total_amount = to_bigdecimal(order.total_amount)?;
        let itinerary_legs_json = Json(serde_json::to_value(&order.itinerary_legs)?);

        let result = sqlx::query(
            r#"
            UPDATE orders SET offer_id = $2, hold_id = $3, itinerary_legs = $4, total_amount = $5,
             currency = $6, status = $7, payment_status = $8, ticket_number = $9,
             version = $10, updated_at = $11
             WHERE id = $1 AND version = $12
            "#,
        )
        .bind(order.id)
        .bind(order.offer_id)
        .bind(order.hold_id)
        .bind(itinerary_legs_json)
        .bind(total_amount)
        .bind(&order.currency)
        .bind(order_status_to_db(order.status))
        .bind(payment_status_to_db(order.payment_status))
        .bind(order.ticket_number.as_deref())
        .bind(order.version)
        .bind(order.updated_at)
        .bind(req.version)
        .execute(&mut *tx)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        if result.rows_affected() == 0 {
            return Err(OrderError::Validation(format!(
                "Version conflict: concurrent update after version {} check",
                req.version
            )));
        }

        tx.commit().await.map_err(|e| Self::map_sqlx_err(e, None))?;
        Ok(OrderRecord { order })
    }

    async fn authorize_payment(
        &self,
        req: crate::api::MockPaymentAuthorizeRequest,
    ) -> Result<(OrderRecord, order_core::MockPaymentResponse)> {
        let gateway = order_core::MockPaymentGateway::new();

        let (mut record, _) = self
            .get_order(req.order_id)
            .await?
            .ok_or(OrderError::NotFound(req.order_id))?;

        if record.order.status != OrderStatus::Created
            && record.order.status != OrderStatus::PaymentAuthorized
        {
            return Err(OrderError::InvalidState(record.order.status));
        }

        let payment_req = order_core::MockPaymentRequest {
            order_id: record.order.id,
            amount: record.order.total_amount,
            currency: record.order.currency.clone(),
            payment_method: req.payment_method.clone(),
            customer_id: record.order.customer_id,
        };

        let response = gateway.authorize(payment_req).await?;

        record
            .order
            .transition_status(OrderStatus::PaymentAuthorized)?;
        record
            .order
            .update_payment_status(OrderPaymentStatus::Authorized);
        record.order.updated_at = Utc::now();

        // expected_version is the version that was loaded from the DB; the two
        // domain increments above (transition_status + update_payment_status) bring
        // the in-memory version to load_version + 2, which is what we write back.
        let expected_version = record.order.version - 2;
        let total_amount = to_bigdecimal(record.order.total_amount)?;
        let itinerary_legs_json = Json(serde_json::to_value(&record.order.itinerary_legs)?);

        // Run the UPDATE inside the same transaction that loaded the row so the
        // optimistic concurrency check compares against the row still held at
        // load_version (mirrors update_order, store.rs:681).
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;
        let result = sqlx::query(
            r#"
            UPDATE orders SET status = $2, payment_status = $3, ticket_number = $4,
             itinerary_legs = $5, total_amount = $6, version = $7, updated_at = $8
             WHERE id = $1 AND version = $9
            "#,
        )
        .bind(record.order.id)
        .bind(order_status_to_db(record.order.status))
        .bind(payment_status_to_db(record.order.payment_status))
        .bind(record.order.ticket_number.as_deref())
        .bind(itinerary_legs_json)
        .bind(total_amount)
        .bind(record.order.version)
        .bind(record.order.updated_at)
        .bind(expected_version)
        .execute(&mut *tx)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        if result.rows_affected() == 0 {
            return Err(OrderError::Validation(
                "Version conflict: concurrent update during payment authorization".to_string(),
            ));
        }

        tx.commit().await.map_err(|e| Self::map_sqlx_err(e, None))?;
        Ok((record, response))
    }

    async fn cancel_order(
        &self,
        req: crate::api::OrderCancelRequest,
        caller_id: Uuid,
    ) -> Result<OrderRecord> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let row: Option<OrderRow> = sqlx::query_as("SELECT * FROM orders WHERE id = $1 FOR UPDATE")
            .bind(req.order_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let mut order = row
            .map(|r| Self::row_to_order(r, vec![], vec![]))
            .transpose()?
            .ok_or(OrderError::NotFound(req.order_id))?;

        if order.version != req.version {
            return Err(OrderError::Validation(format!(
                "Version conflict: expected {}, got {}",
                order.version, req.version
            )));
        }

        // Ownership check: caller must own the order
        if order.customer_id != Some(caller_id) {
            return Err(OrderError::Validation(
                "caller does not own this order".to_string(),
            ));
        }

        order.transition_status(OrderStatus::Cancelled)?;
        if order.payment_status == OrderPaymentStatus::Authorized {
            order.update_payment_status(OrderPaymentStatus::Refunded);
        }
        order.updated_at = Utc::now();
        order.version += 1;

        let total_amount = to_bigdecimal(order.total_amount)?;
        let itinerary_legs_json = Json(serde_json::to_value(&order.itinerary_legs)?);

        sqlx::query(
            r#"
            UPDATE orders SET status = $2, payment_status = $3, itinerary_legs = $4,
             total_amount = $5, version = $6, updated_at = $7
             WHERE id = $1 AND version = $8
            "#,
        )
        .bind(order.id)
        .bind(order_status_to_db(order.status))
        .bind(payment_status_to_db(order.payment_status))
        .bind(itinerary_legs_json)
        .bind(total_amount)
        .bind(order.version)
        .bind(order.updated_at)
        .bind(req.version)
        .execute(&mut *tx)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        tx.commit().await.map_err(|e| Self::map_sqlx_err(e, None))?;

        tracing::info!(order_id = %req.order_id, reason = %req.reason, "order cancelled");
        Ok(OrderRecord { order })
    }

    async fn refund_order(
        &self,
        req: crate::api::OrderRefundRequest,
        caller_id: Uuid,
    ) -> Result<OrderRecord> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let row: Option<OrderRow> = sqlx::query_as("SELECT * FROM orders WHERE id = $1 FOR UPDATE")
            .bind(req.order_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| Self::map_sqlx_err(e, None))?;

        let mut order = row
            .map(|r| Self::row_to_order(r, vec![], vec![]))
            .transpose()?
            .ok_or(OrderError::NotFound(req.order_id))?;

        if order.version != req.version {
            return Err(OrderError::Validation(format!(
                "Version conflict: expected {}, got {}",
                order.version, req.version
            )));
        }

        // Ownership check: caller must own the order
        if order.customer_id != Some(caller_id) {
            return Err(OrderError::Validation(
                "caller does not own this order".to_string(),
            ));
        }

        order.transition_status(OrderStatus::Refunded)?;
        order.update_payment_status(OrderPaymentStatus::Refunded);
        order.updated_at = Utc::now();
        order.version += 1;

        let total_amount = to_bigdecimal(order.total_amount)?;
        let itinerary_legs_json = Json(serde_json::to_value(&order.itinerary_legs)?);

        sqlx::query(
            r#"
            UPDATE orders SET status = $2, payment_status = $3, itinerary_legs = $4,
             total_amount = $5, version = $6, updated_at = $7
             WHERE id = $1 AND version = $8
            "#,
        )
        .bind(order.id)
        .bind(order_status_to_db(order.status))
        .bind(payment_status_to_db(order.payment_status))
        .bind(itinerary_legs_json)
        .bind(total_amount)
        .bind(order.version)
        .bind(order.updated_at)
        .bind(req.version)
        .execute(&mut *tx)
        .await
        .map_err(|e| Self::map_sqlx_err(e, None))?;

        tx.commit().await.map_err(|e| Self::map_sqlx_err(e, None))?;

        tracing::info!(order_id = %req.order_id, amount = ?req.amount, reason = %req.reason, "order refunded");
        Ok(OrderRecord { order })
    }
}

/// Application state
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn OrderStore>,
    pub gateway: Arc<dyn order_core::PaymentGateway>,
}

impl AppState {
    pub fn memory() -> Self {
        Self {
            store: Arc::new(MemoryStore::new()),
            gateway: Arc::new(order_core::MockPaymentGateway::new()),
        }
    }

    pub async fn postgres(url: &str) -> Result<Self> {
        Ok(Self {
            store: Arc::new(PostgresStore::connect(url).await?),
            gateway: Arc::new(order_core::MockPaymentGateway::new()),
        })
    }
}
