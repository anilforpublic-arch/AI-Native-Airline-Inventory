use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::flights::FlightData;
use crate::store::{HoldRecord, RecordData};

#[derive(Debug, Deserialize)]
pub struct AvailabilityRequest {
    pub itinerary: Vec<LegQuery>,
    #[serde(default)]
    pub include_holds: bool,
}

#[derive(Debug, Deserialize)]
pub struct LegQuery {
    pub flight_id: Uuid,
    pub cabin: Option<String>,
    /// Typed attribute values (N3b): booleans arrive as JSON booleans, enums as
    /// strings — matching is native, so `"refundable": false` matches the
    /// bucket stored with a real boolean.
    #[serde(default)]
    pub attributes: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Serialize)]
pub struct AvailabilityResponse {
    pub legs: Vec<LegAvailability>,
    pub itinerary_available: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct LegAvailability {
    pub flight_id: Uuid,
    pub records: Vec<RecordView>,
    pub od_constrained_available: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct RecordView {
    pub cabin: String,
    pub id: Uuid,
    pub record_type: &'static str,
    /// Typed attribute values (N3b), serialized exactly as stored.
    pub combination: Option<BTreeMap<String, serde_json::Value>>,
    pub total_capacity: u32,
    pub available_seats: u32,
    pub hold_seats: u32,
    pub blocked_seats: u32,
    pub confirmed_seats: u32,
    pub version: u64,
}

impl RecordView {
    pub fn from_data(data: &RecordData) -> Self {
        Self {
            cabin: data.cabin.clone(),
            id: data.id,
            record_type: match data.record_type {
                inventory_core::RecordType::Bucket => "bucket",
                inventory_core::RecordType::Pool => "pool",
            },
            combination: data.combination.clone(),
            total_capacity: data.total_capacity,
            available_seats: data.available_seats,
            hold_seats: data.hold_seats,
            blocked_seats: data.blocked_seats,
            confirmed_seats: data.confirmed_seats,
            version: data.version,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct HoldCreateRequest {
    pub legs: Vec<HoldLegQuery>,
    pub seats: u32,
    #[serde(default)]
    pub ttl_minutes: Option<i64>,
    pub offer_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct HoldLegQuery {
    pub flight_id: Uuid,
    pub cabin: String,
    /// Typed attribute values for hierarchical matching (N3b / Q26=A).
    #[serde(default)]
    pub attributes: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Serialize)]
pub struct SeatHoldView {
    pub id: Uuid,
    pub legs: Vec<HoldLegView>,
    pub seats: u32,
    pub status: &'static str,
    pub expires_at: DateTime<Utc>,
    pub created_by_order: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct HoldLegView {
    pub flight_id: Uuid,
    pub cabin: String,
    pub record_id: Uuid,
    pub seats: u32,
}

impl SeatHoldView {
    pub fn from_hold_record(hold: &HoldRecord) -> Self {
        Self {
            id: hold.id,
            legs: hold
                .legs
                .iter()
                .map(|l| HoldLegView {
                    flight_id: l.flight_id,
                    cabin: l.cabin.clone(),
                    record_id: l.record_id,
                    seats: l.seats,
                })
                .collect(),
            seats: hold.seats,
            status: hold.status.as_str(),
            expires_at: hold.expires_at,
            created_by_order: hold.created_by_order,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct HoldListQuery {
    pub status: Option<String>,
}

/// N3c: body for `POST /v1/holds/{hold_id}/confirm`. `order_id` is linked for
/// traceability when the confirming order is known (N7); it does not change the
/// seat math. Absent/`null` is accepted (confirms without a link).
#[derive(Debug, Deserialize)]
pub struct ConfirmHoldRequest {
    pub order_id: Option<Uuid>,
}

/// N3d: body for ancillary cap consume/restore.
#[derive(Debug, Deserialize)]
pub struct AncillaryConsumeRequest {
    pub flight_id: Uuid,
    pub cabin: String,
    pub product_id: Uuid,
    pub units: u32,
}

/// N3d: view of a per-cabin ancillary count cap (Q27=A / DD-02).
#[derive(Debug, Serialize)]
pub struct AncillaryCapView {
    pub flight_id: Uuid,
    pub cabin: String,
    pub product_id: Uuid,
    pub product_code: String,
    pub total_capacity: u32,
    pub available_units: u32,
    pub held_units: u32,
    pub sold_units: u32,
    pub blocked_units: u32,
    pub version: u64,
}

impl AncillaryCapView {
    pub fn from_data(data: &crate::store::AncillaryCapData) -> Self {
        Self {
            flight_id: data.flight_id,
            cabin: data.cabin.clone(),
            product_id: data.product_id,
            product_code: data.product_code.clone(),
            total_capacity: data.total_capacity,
            available_units: data.available_units,
            held_units: data.held_units,
            sold_units: data.sold_units,
            blocked_units: data.blocked_units,
            version: data.version,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

// -- N2: flight management (OpenAPI Flight / FlightCreate / FlightPage /
//    EquipmentSwapRequest / EquipmentSwapResult) ----------------------------

/// Dates and times arrive as strings and are parsed in the handler so every
/// failure returns the DD-07 `{code, message}` shape instead of an axum
/// rejection body. `departure_date` is `YYYY-MM-DD`; times accept `HH:MM` or
/// `HH:MM:SS`.
#[derive(Debug, Deserialize)]
pub struct FlightCreateRequest {
    pub flight_number: String,
    pub departure_date: String,
    pub departure_airport: String,
    pub arrival_airport: String,
    pub departure_time: String,
    pub arrival_time: String,
    pub aircraft_type: String,
    pub total_seats: BTreeMap<String, u32>,
}

#[derive(Debug, Deserialize)]
pub struct FlightListQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    pub status: Option<String>,
    pub origin: Option<String>,
    pub destination: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct EquipmentSwapRequest {
    pub aircraft_type: String,
    pub total_seats: BTreeMap<String, u32>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct FlightView {
    pub id: Uuid,
    pub flight_number: String,
    pub departure_date: NaiveDate,
    pub departure_airport: String,
    pub arrival_airport: String,
    pub departure_time: NaiveTime,
    pub arrival_time: NaiveTime,
    pub aircraft_type: String,
    pub total_seats: BTreeMap<String, u32>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl FlightView {
    pub fn from_data(data: &FlightData) -> Self {
        Self {
            id: data.id,
            flight_number: data.flight_number.clone(),
            departure_date: data.departure_date,
            departure_airport: data.departure_airport.clone(),
            arrival_airport: data.arrival_airport.clone(),
            departure_time: data.departure_time,
            arrival_time: data.arrival_time,
            aircraft_type: data.aircraft_type.clone(),
            total_seats: data.total_seats.clone(),
            status: data.status.clone(),
            created_at: data.created_at,
            updated_at: data.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct FlightPageView {
    pub items: Vec<FlightView>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ViolationView {
    pub cabin: String,
    pub bucket_sum_plus_pool: u32,
    pub new_cabin_total: u32,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct EquipmentSwapResultView {
    pub applied: bool,
    pub invariant_violations: Vec<ViolationView>,
    pub recalculated_flights: u32,
}

// -- Baseline forecasts (OpenAPI Forecast / ForecastPage / ODForecast /
//    ODForecastPage) ----------------------------------------------------------

/// Query params for `GET /v1/forecasts`. Dates and `flight_id` arrive as
/// strings and are parsed in the handler so failures return the DD-07
/// `{code, message}` shape (400 `invalid_request`), like `list_flights`.
#[derive(Debug, Deserialize)]
pub struct ForecastListQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
    pub flight_id: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
}

/// Query params for `GET /v1/od-forecasts` (same parsing convention).
#[derive(Debug, Deserialize)]
pub struct OdForecastListQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
    pub origin: Option<String>,
    pub destination: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ForecastView {
    pub id: Uuid,
    pub flight_id: Uuid,
    pub forecast_date: NaiveDate,
    pub cabin: String,
    pub predicted_bookings: u32,
    pub predicted_load_factor: f64,
    pub confidence_lower: f64,
    pub confidence_upper: f64,
    pub model_version: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ForecastView {
    pub fn from_data(data: &crate::forecasts::ForecastData) -> Self {
        Self {
            id: data.id,
            flight_id: data.flight_id,
            forecast_date: data.forecast_date,
            cabin: data.cabin.clone(),
            predicted_bookings: data.predicted_bookings,
            predicted_load_factor: data.predicted_load_factor,
            confidence_lower: data.confidence_lower,
            confidence_upper: data.confidence_upper,
            model_version: data.model_version.clone(),
            created_at: data.created_at,
            updated_at: data.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ForecastPageView {
    pub items: Vec<ForecastView>,
    pub next_cursor: Option<String>,
}

/// O&D view exposes `origin`/`destination` (contract schema); the stored
/// `od_pair_id` never leaks.
#[derive(Debug, Serialize)]
pub struct OdForecastView {
    pub id: Uuid,
    pub origin: String,
    pub destination: String,
    pub departure_date: NaiveDate,
    pub cabin: String,
    pub predicted_pax: u32,
    pub confidence_lower: f64,
    pub confidence_upper: f64,
    pub model_version: String,
}

impl OdForecastView {
    pub fn from_data(data: &crate::forecasts::OdForecastData) -> Self {
        Self {
            id: data.id,
            origin: data.origin.clone(),
            destination: data.destination.clone(),
            departure_date: data.departure_date,
            cabin: data.cabin.clone(),
            predicted_pax: data.predicted_pax,
            confidence_lower: data.confidence_lower,
            confidence_upper: data.confidence_upper,
            model_version: data.model_version.clone(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct OdForecastPageView {
    pub items: Vec<OdForecastView>,
    pub next_cursor: Option<String>,
}

// -- AI Recommendations (PRD §3.6, §5.2.14) ----------------------------------

#[derive(Debug, Deserialize)]
pub struct AIRecommendationRequest {
    pub flight_id: Uuid,
    pub cabin: String,
    pub record_id: Uuid,
    pub delta: i32,
    #[serde(default)]
    pub model_version: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AIRecommendationResponse {
    pub id: Uuid,
    pub scope: serde_json::Value,
    pub proposed_change: serde_json::Value,
    pub before_state: serde_json::Value,
    pub after_state: serde_json::Value,
    pub status: crate::recommendations::RecommendationStatus,
    pub guardrail_checks: Vec<crate::recommendations::GuardrailCheck>,
    pub model_version: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub applied_at: Option<DateTime<Utc>>,
    pub applied_by: Option<Uuid>,
}

impl AIRecommendationResponse {
    pub fn from_recommendation(rec: &crate::recommendations::AIRecommendation) -> Self {
        Self {
            id: rec.id,
            scope: rec.scope.clone(),
            proposed_change: rec.proposed_change.clone(),
            before_state: rec.before_state.clone(),
            after_state: rec.after_state.clone(),
            status: rec.status,
            guardrail_checks: rec.guardrail_checks.clone(),
            model_version: rec.model_version.clone(),
            created_at: rec.created_at,
            updated_at: rec.updated_at,
            applied_at: rec.applied_at,
            applied_by: rec.applied_by,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AIRecommendationPageResponse {
    pub items: Vec<AIRecommendationResponse>,
    pub next_cursor: Option<String>,
}
