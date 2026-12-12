use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};

use crate::api::{
    AncillaryCapView, AncillaryConsumeRequest, AvailabilityRequest, AvailabilityResponse,
    ConfirmHoldRequest, EquipmentSwapRequest, EquipmentSwapResultView, ErrorBody,
    FlightCreateRequest, FlightListQuery, FlightPageView, FlightView, HoldCreateRequest,
    HoldListQuery, LegAvailability, OdAllocationCreateRequest, OdAllocationListQueryRequest,
    OdAllocationPageView, OdAllocationUpdateRequest, OdAllocationView, RecordView, SeatHoldView,
    ViolationView,
};
use crate::flights::{EquipmentSwapData, FlightCreateData};
use crate::store::{
    AncillaryConsumeRequest as StoreAncillaryConsumeRequest, AppState, AvailabilityLegSpec,
    GuardrailRecord, HoldLegSpec, HoldRequest, OdAllocationCreateData, OdAllocationListQuery,
    OdAllocationUpdateData, StoreError,
};

fn error_response(status: StatusCode, code: &str, message: impl std::fmt::Display) -> Response {
    (
        status,
        Json(ErrorBody {
            code: code.to_string(),
            message: message.to_string(),
        }),
    )
        .into_response()
}

fn map_store_error(err: StoreError) -> Response {
    match err {
        StoreError::FlightNotFound(_) => {
            error_response(StatusCode::NOT_FOUND, "flight_not_found", err)
        }
        StoreError::HoldNotFound(_) => error_response(StatusCode::NOT_FOUND, "hold_not_found", err),
        StoreError::AllocationNotFound(_) => {
            error_response(StatusCode::NOT_FOUND, "allocation_not_found", err)
        }
        StoreError::OdPairNotFound(_) => {
            error_response(StatusCode::BAD_REQUEST, "unknown_od_pair", err)
        }
        StoreError::CabinNotFound { .. } => {
            error_response(StatusCode::BAD_REQUEST, "unknown_cabin", err)
        }
        StoreError::InsufficientAvailability { .. }
        | StoreError::HoldNotActive { .. }
        | StoreError::Conflict(_) => error_response(StatusCode::CONFLICT, "conflict", err),
        StoreError::Invalid(_) => error_response(StatusCode::BAD_REQUEST, "invalid_request", err),
        StoreError::Internal(_) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", err)
        }
    }
}

pub async fn availability(
    State(state): State<AppState>,
    Json(req): Json<AvailabilityRequest>,
) -> Response {
    if req.itinerary.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "empty_itinerary",
            "itinerary must not be empty",
        );
    }
    let specs: Vec<AvailabilityLegSpec> = req
        .itinerary
        .iter()
        .map(|query| AvailabilityLegSpec {
            flight_id: query.flight_id,
            cabin: query.cabin.clone(),
            od_pair_id: query.od_pair_id,
        })
        .collect();
    match state.store.availability(&specs).await {
        Ok(result) => {
            let legs = result
                .legs
                .into_iter()
                .map(|leg| LegAvailability {
                    flight_id: leg.flight_id,
                    records: leg.records.iter().map(RecordView::from_data).collect(),
                    od_constrained_available: leg.od_constrained_available,
                })
                .collect();
            Json(AvailabilityResponse {
                legs,
                itinerary_available: Some(result.itinerary_available),
            })
            .into_response()
        }
        Err(err) => map_store_error(err),
    }
}

pub async fn create_hold(
    State(state): State<AppState>,
    Json(req): Json<HoldCreateRequest>,
) -> Response {
    if req.legs.is_empty() || req.seats == 0 {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_hold",
            "legs and seats must be positive",
        );
    }
    let hold_request = HoldRequest {
        legs: req
            .legs
            .iter()
            .map(|leg| HoldLegSpec {
                flight_id: leg.flight_id,
                cabin: leg.cabin.clone(),
                attributes: leg.attributes.clone(),
            })
            .collect(),
        seats: req.seats,
        ttl_minutes: req.ttl_minutes.unwrap_or(20),
        offer_id: req.offer_id,
    };
    match state.store.create_hold(hold_request).await {
        Ok(hold) => (
            StatusCode::CREATED,
            Json(SeatHoldView::from_hold_record(&hold)),
        )
            .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn get_hold(State(state): State<AppState>, Path(hold_id): Path<uuid::Uuid>) -> Response {
    match state.store.get_hold(hold_id).await {
        Ok(Some(hold)) => Json(SeatHoldView::from_hold_record(&hold)).into_response(),
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "hold_not_found",
            format!("unknown hold {hold_id}"),
        ),
        Err(err) => map_store_error(err),
    }
}

pub async fn list_holds(
    State(state): State<AppState>,
    Query(query): Query<HoldListQuery>,
) -> Response {
    match state.store.list_holds(query.status.as_deref()).await {
        Ok(holds) => Json(serde_json::json!({
            "items": holds.iter().map(SeatHoldView::from_hold_record).collect::<Vec<_>>(),
            "next_cursor": null
        }))
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

/// POST /v1/holds/{hold_id}/confirm — promote an active hold to confirmed
/// seats (FR-HLD-07 / AC-07). 409 `conflict` when the hold is not active
/// (expired / released / already confirmed) — the clean-failure path for EC-14.
pub async fn confirm_hold(
    State(state): State<AppState>,
    Path(hold_id): Path<uuid::Uuid>,
    Json(req): Json<ConfirmHoldRequest>,
) -> Response {
    match state.store.confirm_hold(hold_id, req.order_id).await {
        Ok(hold) => Json(SeatHoldView::from_hold_record(&hold)).into_response(),
        Err(err) => map_store_error(err),
    }
}

/// POST /v1/holds/{hold_id}/release — return an active hold's seats to
/// sellable inventory (FR-HLD-07 / EC-03). 409 `conflict` when not active.
pub async fn release_hold(
    State(state): State<AppState>,
    Path(hold_id): Path<uuid::Uuid>,
) -> Response {
    match state.store.release_hold(hold_id).await {
        Ok(hold) => Json(SeatHoldView::from_hold_record(&hold)).into_response(),
        Err(err) => map_store_error(err),
    }
}

// -- N3d: ancillary count-based cap handlers (DD-02) -------------------------

/// GET /v1/flights/{flight_id}/ancillary-caps — per-cabin ancillary count
/// caps with remaining availability (FR-PRT-03 / FR-INV-12).
pub async fn list_ancillary_caps(
    State(state): State<AppState>,
    Path(flight_id): Path<uuid::Uuid>,
) -> Response {
    match state.store.list_ancillary_caps(flight_id).await {
        Ok(caps) => Json(serde_json::json!({
            "items": caps.iter().map(AncillaryCapView::from_data).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

/// POST /v1/inventory/ancillary-caps/consume — decrement an ancillary cap when
/// units are sold (FR-INV-12). 409 `conflict` when the remaining cap is too
/// small; upserts the cap record if missing (Q27=A).
pub async fn consume_ancillary(
    State(state): State<AppState>,
    Json(req): Json<AncillaryConsumeRequest>,
) -> Response {
    let store_req = StoreAncillaryConsumeRequest {
        flight_id: req.flight_id,
        cabin: req.cabin.clone(),
        product_id: req.product_id,
        units: req.units,
    };
    match state.store.consume_ancillary(store_req).await {
        Ok(cap) => Json(AncillaryCapView::from_data(&cap)).into_response(),
        Err(err) => map_store_error(err),
    }
}

/// POST /v1/inventory/ancillary-caps/restore — return units to an ancillary cap
/// (cancellation path, N7). Saturates at zero.
pub async fn restore_ancillary(
    State(state): State<AppState>,
    Json(req): Json<AncillaryConsumeRequest>,
) -> Response {
    let store_req = StoreAncillaryConsumeRequest {
        flight_id: req.flight_id,
        cabin: req.cabin.clone(),
        product_id: req.product_id,
        units: req.units,
    };
    match state.store.restore_ancillary(store_req).await {
        Ok(cap) => Json(AncillaryCapView::from_data(&cap)).into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn get_guardrails(State(state): State<AppState>) -> Response {
    match state.store.guardrails_get().await {
        Ok(guardrails) => Json(guardrails).into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn put_guardrails(
    State(state): State<AppState>,
    Json(configs): Json<Vec<GuardrailRecord>>,
) -> Response {
    match state.store.guardrails_put(configs).await {
        Ok(guardrails) => Json(guardrails).into_response(),
        Err(err) => map_store_error(err),
    }
}

// -- N2: flight management handlers (PRD §4.6.9) ----------------------------

const VALID_FLIGHT_STATUSES: [&str; 4] = ["scheduled", "active", "completed", "cancelled"];

fn parse_flight_date(value: &str, field: &str) -> Result<NaiveDate, Response> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            format!("{field} '{value}' is not a valid date (expected YYYY-MM-DD)"),
        )
    })
}

fn parse_flight_time(value: &str, field: &str) -> Result<NaiveTime, Response> {
    NaiveTime::parse_from_str(value, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(value, "%H:%M"))
        .map_err(|_| {
            error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!("{field} '{value}' is not a valid time (expected HH:MM or HH:MM:SS)"),
            )
        })
}

fn flight_create_data(req: &FlightCreateRequest) -> Result<FlightCreateData, Response> {
    Ok(FlightCreateData {
        flight_number: req.flight_number.clone(),
        departure_date: parse_flight_date(&req.departure_date, "departure_date")?,
        departure_airport: req.departure_airport.clone(),
        arrival_airport: req.arrival_airport.clone(),
        departure_time: parse_flight_time(&req.departure_time, "departure_time")?,
        arrival_time: parse_flight_time(&req.arrival_time, "arrival_time")?,
        aircraft_type: req.aircraft_type.clone(),
        total_seats: req.total_seats.clone(),
    })
}

/// GET /v1/flights — filtered, cursor-paginated list.
pub async fn list_flights(
    State(state): State<AppState>,
    Query(query): Query<FlightListQuery>,
) -> Response {
    let status = match query.status.as_deref() {
        Some(status) if VALID_FLIGHT_STATUSES.contains(&status) => Some(status.to_string()),
        Some(status) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!(
                    "status '{status}' must be one of {}",
                    VALID_FLIGHT_STATUSES.join(", ")
                ),
            )
        }
        None => None,
    };
    let date_from = match query.date_from.as_deref() {
        Some(value) => match parse_flight_date(value, "date_from") {
            Ok(date) => Some(date),
            Err(response) => return response,
        },
        None => None,
    };
    let date_to = match query.date_to.as_deref() {
        Some(value) => match parse_flight_date(value, "date_to") {
            Ok(date) => Some(date),
            Err(response) => return response,
        },
        None => None,
    };
    let store_query = crate::flights::FlightListQuery {
        cursor: query.cursor.clone(),
        limit: query.limit,
        date_from,
        date_to,
        status,
        origin: query.origin.clone(),
        destination: query.destination.clone(),
    };
    match state.store.list_flights(&store_query).await {
        Ok(page) => Json(FlightPageView {
            items: page.items.iter().map(FlightView::from_data).collect(),
            next_cursor: page.next_cursor,
        })
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

/// POST /v1/flights — creates the leg and opens Model C inventory records.
pub async fn create_flight(
    State(state): State<AppState>,
    Json(req): Json<FlightCreateRequest>,
) -> Response {
    let data = match flight_create_data(&req) {
        Ok(data) => data,
        Err(response) => return response,
    };
    match state.store.create_flight(data).await {
        Ok(flight) => (StatusCode::CREATED, Json(FlightView::from_data(&flight))).into_response(),
        Err(err) => map_store_error(err),
    }
}

/// GET /v1/flights/{flight_id}
pub async fn get_flight(
    State(state): State<AppState>,
    Path(flight_id): Path<uuid::Uuid>,
) -> Response {
    match state.store.get_flight(flight_id).await {
        Ok(Some(flight)) => Json(FlightView::from_data(&flight)).into_response(),
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "flight_not_found",
            format!("unknown flight {flight_id}"),
        ),
        Err(err) => map_store_error(err),
    }
}

/// PUT /v1/flights/{flight_id} — schedule edit; capacity changes re-derive
/// inventory (409 when infeasible) and emit `flight.schedule.changed`.
pub async fn update_flight(
    State(state): State<AppState>,
    Path(flight_id): Path<uuid::Uuid>,
    Json(req): Json<FlightCreateRequest>,
) -> Response {
    let data = match flight_create_data(&req) {
        Ok(data) => data,
        Err(response) => return response,
    };
    match state.store.update_flight(flight_id, data).await {
        Ok(flight) => Json(FlightView::from_data(&flight)).into_response(),
        Err(err) => map_store_error(err),
    }
}

/// POST /v1/flights/{flight_id}/equipment-swap — 200 when applied, 422 with
/// the violation list when the BR-01 invariant would break (nothing is
/// modified in that case).
pub async fn equipment_swap(
    State(state): State<AppState>,
    Path(flight_id): Path<uuid::Uuid>,
    Json(req): Json<EquipmentSwapRequest>,
) -> Response {
    let data = EquipmentSwapData {
        aircraft_type: req.aircraft_type.clone(),
        total_seats: req.total_seats.clone(),
        reason: req.reason.clone(),
    };
    match state.store.equipment_swap(flight_id, data).await {
        Ok(outcome) => {
            let status = if outcome.applied {
                StatusCode::OK
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            };
            let view = EquipmentSwapResultView {
                applied: outcome.applied,
                invariant_violations: outcome
                    .invariant_violations
                    .iter()
                    .map(|violation| ViolationView {
                        cabin: violation.cabin.clone(),
                        bucket_sum_plus_pool: violation.bucket_sum_plus_pool,
                        new_cabin_total: violation.new_cabin_total,
                        message: violation.message.clone(),
                    })
                    .collect(),
                recalculated_flights: outcome.recalculated_flights,
            };
            (status, Json(view)).into_response()
        }
        Err(err) => map_store_error(err),
    }
}

// -- O&D allocations (PRD §3.2.4) -------------------------------------------

fn parse_od_datetime(value: &str, field: &str) -> Result<DateTime<Utc>, Response> {
    DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|_| {
            error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!("{field} '{value}' is not a valid date-time (expected RFC 3339)"),
            )
        })
}

/// GET /v1/od/allocations — filter by `od_pair_id`, decimal-offset pagination.
pub async fn list_od_allocations(
    State(state): State<AppState>,
    Query(query): Query<OdAllocationListQueryRequest>,
) -> Response {
    let store_query = OdAllocationListQuery {
        od_pair_id: query.od_pair_id,
        cursor: query.cursor.clone(),
        limit: query.limit,
    };
    match state.store.list_od_allocations(&store_query).await {
        Ok(page) => Json(OdAllocationPageView {
            items: page.items.iter().map(OdAllocationView::from_data).collect(),
            next_cursor: page.next_cursor,
        })
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

/// POST /v1/od/allocations — 201 on success. `version` in the body is ignored;
/// new rows always start at version 1.
pub async fn create_od_allocation(
    State(state): State<AppState>,
    Json(req): Json<OdAllocationCreateRequest>,
) -> Response {
    let effective_from = match req.effective_from.as_deref() {
        Some(value) => match parse_od_datetime(value, "effective_from") {
            Ok(dt) => Some(dt),
            Err(response) => return response,
        },
        None => None,
    };
    let effective_to = match req.effective_to.as_deref() {
        Some(value) => match parse_od_datetime(value, "effective_to") {
            Ok(dt) => Some(dt),
            Err(response) => return response,
        },
        None => None,
    };
    let data = OdAllocationCreateData {
        od_pair_id: req.od_pair_id,
        leg_id: req.leg_id,
        cabin: req.cabin.clone(),
        allocation_limit: req.allocation_limit,
        nesting_rule: req.nesting_rule.clone(),
        effective_from,
        effective_to,
    };
    match state.store.create_od_allocation(data).await {
        Ok(alloc) => (
            StatusCode::CREATED,
            Json(OdAllocationView::from_data(&alloc)),
        )
            .into_response(),
        Err(err) => map_store_error(err),
    }
}

/// GET /v1/od/allocations/{allocation_id}
pub async fn get_od_allocation(
    State(state): State<AppState>,
    Path(allocation_id): Path<uuid::Uuid>,
) -> Response {
    match state.store.get_od_allocation(allocation_id).await {
        Ok(Some(alloc)) => Json(OdAllocationView::from_data(&alloc)).into_response(),
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "allocation_not_found",
            format!("unknown allocation {allocation_id}"),
        ),
        Err(err) => map_store_error(err),
    }
}

/// PUT /v1/od/allocations/{allocation_id} — optimistic locking on `version`;
/// omitted fields retain stored values, explicit `"effective_to": null`
/// clears the window end. Presence is recovered from the raw body bytes
/// (serde cannot distinguish absent from explicit null for `Option` fields).
pub async fn update_od_allocation(
    State(state): State<AppState>,
    Path(allocation_id): Path<uuid::Uuid>,
    bytes: axum::body::Bytes,
) -> Response {
    let req: OdAllocationUpdateRequest = match serde_json::from_slice(&bytes) {
        Ok(req) => req,
        Err(err) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                format!("invalid request body: {err}"),
            )
        }
    };
    let present_keys: std::collections::HashSet<String> =
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|v| v.as_object().map(|o| o.keys().cloned().collect()))
            .unwrap_or_default();
    let Some(expected_version) = req.version else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "version is required on update (optimistic locking)",
        );
    };
    let effective_from = match req.effective_from.as_deref() {
        Some(value) => match parse_od_datetime(value, "effective_from") {
            Ok(dt) => Some(dt),
            Err(response) => return response,
        },
        None => None,
    };
    let effective_to = match (&req.effective_to, present_keys.contains("effective_to")) {
        (Some(value), _) => match parse_od_datetime(value, "effective_to") {
            Ok(dt) => Some(Some(dt)),
            Err(response) => return response,
        },
        // Key present but no value => explicit null => clear the window end.
        (None, true) => Some(None),
        // Key absent => retain the stored value.
        (None, false) => None,
    };
    let data = OdAllocationUpdateData {
        od_pair_id: req.od_pair_id,
        leg_id: req.leg_id,
        cabin: req.cabin.clone(),
        allocation_limit: req.allocation_limit,
        nesting_rule: req.nesting_rule.clone(),
        effective_from,
        effective_to,
        expected_version,
    };
    match state.store.update_od_allocation(allocation_id, data).await {
        Ok(alloc) => Json(OdAllocationView::from_data(&alloc)).into_response(),
        Err(err) => map_store_error(err),
    }
}

/// Health check
pub async fn health() -> Response {
    Json(serde_json::json!({ "status": "ok" })).into_response()
}

/// Liveness probe (DD-09)
pub async fn healthz() -> Response {
    Json(serde_json::json!({ "status": "alive" })).into_response()
}

/// Readiness probe (DD-09)
pub async fn readyz() -> Response {
    Json(serde_json::json!({ "status": "ready" })).into_response()
}
