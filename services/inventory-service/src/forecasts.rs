//! Baseline demand forecasts (leg + O&D) — deterministic `baseline-v1`.
//!
//! Pure planning helpers shared by `MemoryStore` and `PostgresStore` so both
//! backends generate and serve identical forecast rows. This is the disease
//! the full ML vision (PRD §3.5.1/§6.2, decision Q24) cures later: a fixed
//! rule that needs no training data and no clock, plus the read endpoints
//! (Requirement 9) that make the numbers visible.
//!
//! * **Leg math:** for each flight × cabin with capacity `C > 0`,
//!   `predicted_bookings = min(C, round(C × dow_factor(departure_date)))`
//!   (round half away from zero), `predicted_load_factor =
//!   predicted_bookings / C`, `forecast_date = departure_date`.
//! * **Day-of-week table (Mon…Sun):** `0.80, 0.75, 0.80, 0.85, 0.95, 0.90,
//!   0.85`. Friday 2027-01-01 therefore factors 0.95 (Y 176 → 167).
//! * **Confidence band:** with `days_until = max(0, departure − as_of)`,
//!   `half_width = min(0.05 + 0.001 × days_until, 0.25)`; lower/upper are
//!   `point ∓ half_width` clamped to `[0, 1]`, rounded to 3dp at
//!   persistence with `lower ≤ point ≤ upper` preserved. The band widens
//!   with horizon and never exceeds width 0.5.
//! * **O&D math:** per active `od_pair`, per date where every via leg
//!   operates, per cabin present on all via legs: leg capacity is the sum
//!   of that cabin's seats over the day's flights on the route, the
//!   bottleneck is the min leg capacity, and `predicted_pax` applies the
//!   same DOW factor to the bottleneck. Confidence stores load fractions
//!   (0003 CHECKs are 0..1), around `predicted_pax / bottleneck`.
//! * **`baseline-v1` replacement semantics:** every generated row carries
//!   `model_version = "baseline-v1"` and a deterministic uuid5 id derived
//!   from the natural key (leg: `flight_id × date × cabin`; O&D:
//!   `od_pair_id × date × cabin`) + model version (seed.rs
//!   `SEED_NAMESPACE` convention, AC-22). Regeneration delete-replaces the
//!   `baseline-v1` rows, so re-running yields byte-identical rows — never
//!   duplicates. Generation reads only flights/od_pairs: it never writes
//!   inventory (single-writer D15).
//! * **`as_of`:** callers pass the earliest `departure_date` in the
//!   generated dataset (stores compute the min), so seeded output is
//!   reproducible regardless of the wall clock. No flights → no rows.

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

use crate::flights::FlightData;
use crate::store::StoreError;

/// Fixed model version stamped on every baseline row.
pub const MODEL_VERSION: &str = "baseline-v1";

/// Day-of-week seasonality factors, Monday first.
pub const DOW_FACTORS: [f64; 7] = [0.80, 0.75, 0.80, 0.85, 0.95, 0.90, 0.85];

/// Day-of-week factor for a departure date (Mon=0.80 … Sun=0.85).
pub fn dow_factor(date: NaiveDate) -> f64 {
    DOW_FACTORS[date.weekday().num_days_from_monday() as usize]
}

/// Round half away from zero to 3 decimal places (NUMERIC(4,3) persistence).
pub fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// Confidence band around `point` (a load fraction) for a departure
/// `days_until` days after `as_of`. Returns rounded `(lower, upper)` with
/// `0 ≤ lower ≤ point ≤ upper ≤ 1` preserved after rounding.
pub fn confidence_band(point: f64, as_of: NaiveDate, departure_date: NaiveDate) -> (f64, f64) {
    let days_until = (departure_date - as_of).num_days().max(0);
    let half_width = (0.05 + 0.001 * days_until as f64).min(0.25);
    let lower = round3((point - half_width).clamp(0.0, 1.0));
    let upper = round3((point + half_width).clamp(0.0, 1.0));
    (lower, upper)
}

/// Deterministic timestamp stamped on generated rows (midnight UTC of
/// `as_of`), so re-generation is byte-identical including timestamps.
fn deterministic_ts(as_of: NaiveDate) -> DateTime<Utc> {
    DateTime::<Utc>::from_naive_utc_and_offset(
        as_of.and_hms_opt(0, 0, 0).expect("midnight is valid"),
        Utc,
    )
}

/// Deterministic leg forecast id: uuid5 of the natural key + model version.
pub fn leg_forecast_id(flight_id: Uuid, forecast_date: NaiveDate, cabin: &str) -> Uuid {
    Uuid::new_v5(
        &crate::seed::SEED_NAMESPACE,
        format!(
            "FCST-{flight_id}-{}-{cabin}-{MODEL_VERSION}",
            forecast_date.format("%Y%m%d")
        )
        .as_bytes(),
    )
}

/// Deterministic O&D forecast id: uuid5 of the natural key + model version.
pub fn od_forecast_id(od_pair_id: Uuid, departure_date: NaiveDate, cabin: &str) -> Uuid {
    Uuid::new_v5(
        &crate::seed::SEED_NAMESPACE,
        format!(
            "ODF-{od_pair_id}-{}-{cabin}-{MODEL_VERSION}",
            departure_date.format("%Y%m%d")
        )
        .as_bytes(),
    )
}

/// Leg-level baseline forecast row (`forecasts` table / OpenAPI `Forecast`).
#[derive(Debug, Clone, PartialEq)]
pub struct ForecastData {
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

/// O&D pair as the planner consumes it (Postgres `od_pairs` row / seeded
/// demo pair). `via_legs` are route strings like `"ABQ-DEN"` (fixture
/// convention, not flight UUIDs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OdPairData {
    pub id: Uuid,
    pub origin: String,
    pub destination: String,
    pub via_legs: Vec<String>,
    pub is_active: bool,
}

/// O&D baseline forecast row (`od_forecasts` table). The API view joins
/// `origin`/`destination` (carried here) and hides `od_pair_id`.
#[derive(Debug, Clone, PartialEq)]
pub struct OdForecastData {
    pub id: Uuid,
    pub od_pair_id: Uuid,
    pub origin: String,
    pub destination: String,
    pub departure_date: NaiveDate,
    pub cabin: String,
    pub predicted_pax: u32,
    pub confidence_lower: f64,
    pub confidence_upper: f64,
    pub model_version: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// `GET /v1/forecasts` filters (store-level; dates already parsed).
#[derive(Debug, Clone, Default)]
pub struct ForecastListQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
    pub flight_id: Option<Uuid>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
}

#[derive(Debug, Clone)]
pub struct ForecastPage {
    pub items: Vec<ForecastData>,
    pub next_cursor: Option<String>,
}

/// `GET /v1/od-forecasts` filters (store-level; dates already parsed).
#[derive(Debug, Clone, Default)]
pub struct OdForecastListQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
    pub origin: Option<String>,
    pub destination: Option<String>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
}

#[derive(Debug, Clone)]
pub struct OdForecastPage {
    pub items: Vec<OdForecastData>,
    pub next_cursor: Option<String>,
}

/// Earliest departure in the dataset — the stores' `as_of` anchor.
pub fn earliest_as_of(flights: &[FlightData]) -> Option<NaiveDate> {
    flights.iter().map(|f| f.departure_date).min()
}

/// `predicted_bookings = min(C, round(C × factor))`, round half away from zero.
fn predicted_from_capacity(capacity: u32, date: NaiveDate) -> u32 {
    let raw = (capacity as f64 * dow_factor(date)).round() as u32;
    raw.min(capacity)
}

/// Leg forecasts: one row per flight × cabin with capacity > 0, skipping
/// cancelled flights. Sorted by `forecast_date, flight_id, cabin`.
pub fn generate_leg_forecasts(flights: &[FlightData], as_of: NaiveDate) -> Vec<ForecastData> {
    let ts = deterministic_ts(as_of);
    let mut out = Vec::new();
    for flight in flights {
        if flight.status == "cancelled" {
            continue;
        }
        for (cabin, capacity) in &flight.total_seats {
            if *capacity == 0 {
                continue;
            }
            let predicted_bookings = predicted_from_capacity(*capacity, flight.departure_date);
            let point_raw = predicted_bookings as f64 / *capacity as f64;
            let point = round3(point_raw.clamp(0.0, 1.0));
            let (mut lower, mut upper) = confidence_band(point_raw, as_of, flight.departure_date);
            // Rounding is monotonic; this guards f64 edge spillover.
            lower = lower.min(point);
            upper = upper.max(point);
            out.push(ForecastData {
                id: leg_forecast_id(flight.id, flight.departure_date, cabin),
                flight_id: flight.id,
                forecast_date: flight.departure_date,
                cabin: cabin.clone(),
                predicted_bookings,
                predicted_load_factor: point,
                confidence_lower: lower,
                confidence_upper: upper,
                model_version: MODEL_VERSION.to_string(),
                created_at: ts,
                updated_at: ts,
            });
        }
    }
    out.sort_by(|a, b| {
        (a.forecast_date, a.flight_id, &a.cabin).cmp(&(b.forecast_date, b.flight_id, &b.cabin))
    });
    out
}

fn parse_route(route: &str) -> Option<(String, String)> {
    let (origin, destination) = route.split_once('-')?;
    if origin.len() != 3 || destination.len() != 3 {
        return None;
    }
    Some((origin.to_string(), destination.to_string()))
}

/// O&D forecasts: for each active pair, each date where every via leg
/// operates, each cabin present on all via legs. Leg capacity sums the
/// day's flights on the route; predicted pax derives from the bottleneck
/// (min leg capacity). Sorted by `departure_date, origin, destination,
/// cabin`.
pub fn generate_od_forecasts(
    flights: &[FlightData],
    od_pairs: &[OdPairData],
    as_of: NaiveDate,
) -> Vec<OdForecastData> {
    let ts = deterministic_ts(as_of);
    // (date, origin, destination) -> cabin -> summed seats that day.
    let mut route_day: BTreeMap<(NaiveDate, String, String), BTreeMap<String, u32>> =
        BTreeMap::new();
    for flight in flights {
        if flight.status == "cancelled" {
            continue;
        }
        let day_map = route_day
            .entry((
                flight.departure_date,
                flight.departure_airport.clone(),
                flight.arrival_airport.clone(),
            ))
            .or_default();
        for (cabin, capacity) in &flight.total_seats {
            if *capacity > 0 {
                *day_map.entry(cabin.clone()).or_insert(0) += capacity;
            }
        }
    }

    let mut out = Vec::new();
    for pair in od_pairs {
        if !pair.is_active || pair.via_legs.is_empty() {
            continue;
        }
        let routes: Vec<(String, String)> = pair
            .via_legs
            .iter()
            .filter_map(|r| parse_route(r))
            .collect();
        if routes.len() != pair.via_legs.len() {
            continue;
        }
        // Dates on which the first leg operates, narrowed to dates where
        // every via leg operates.
        let mut dates: BTreeSet<NaiveDate> = route_day
            .keys()
            .filter(|(_, o, d)| (o, d) == (&routes[0].0, &routes[0].1))
            .map(|(date, _, _)| *date)
            .collect();
        for date in dates.clone().iter() {
            if routes
                .iter()
                .any(|route| !route_day.contains_key(&(*date, route.0.clone(), route.1.clone())))
            {
                dates.remove(date);
            }
        }

        for date in dates {
            let leg_maps: Vec<&BTreeMap<String, u32>> = routes
                .iter()
                .map(|route| &route_day[&(date, route.0.clone(), route.1.clone())])
                .collect();
            // Cabins present (with capacity > 0) on every leg that date.
            let mut cabins: BTreeSet<String> = leg_maps[0].keys().cloned().collect();
            for map in &leg_maps[1..] {
                cabins.retain(|cabin| map.contains_key(cabin));
            }
            for cabin in cabins {
                let bottleneck = leg_maps.iter().map(|map| map[&cabin]).min().unwrap_or(0);
                if bottleneck == 0 {
                    continue;
                }
                let predicted_pax = predicted_from_capacity(bottleneck, date);
                let point_raw = predicted_pax as f64 / bottleneck as f64;
                let point = round3(point_raw.clamp(0.0, 1.0));
                let (mut lower, mut upper) = confidence_band(point_raw, as_of, date);
                lower = lower.min(point);
                upper = upper.max(point);
                out.push(OdForecastData {
                    id: od_forecast_id(pair.id, date, &cabin),
                    od_pair_id: pair.id,
                    origin: pair.origin.clone(),
                    destination: pair.destination.clone(),
                    departure_date: date,
                    cabin: cabin.clone(),
                    predicted_pax,
                    confidence_lower: lower,
                    confidence_upper: upper,
                    model_version: MODEL_VERSION.to_string(),
                    created_at: ts,
                    updated_at: ts,
                });
            }
        }
    }
    out.sort_by(|a, b| {
        (a.departure_date, &a.origin, &a.destination, &a.cabin).cmp(&(
            b.departure_date,
            &b.origin,
            &b.destination,
            &b.cabin,
        ))
    });
    out
}

/// Full baseline generation: (leg rows, O&D rows) for a dataset anchored
/// at `as_of`. Pure and deterministic — same inputs, same rows incl. ids.
pub fn generate_baseline_forecasts(
    flights: &[FlightData],
    od_pairs: &[OdPairData],
    as_of: NaiveDate,
) -> (Vec<ForecastData>, Vec<OdForecastData>) {
    (
        generate_leg_forecasts(flights, as_of),
        generate_od_forecasts(flights, od_pairs, as_of),
    )
}

/// Shared cursor parsing: decimal offset string, non-negative.
fn parse_offset(cursor: Option<&str>) -> Result<usize, StoreError> {
    let offset: i64 = match cursor {
        Some(cursor) => cursor
            .parse()
            .map_err(|_| StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset")))?,
        None => 0,
    };
    if offset < 0 {
        return Err(StoreError::Invalid(
            "cursor must be a non-negative offset".to_string(),
        ));
    }
    Ok(offset as usize)
}

fn page_window<T>(
    items: Vec<T>,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<(Vec<T>, Option<String>), StoreError> {
    let limit = limit.unwrap_or(50).clamp(1, 500) as usize;
    let offset = parse_offset(cursor)?;
    let mut window: Vec<T> = if offset >= items.len() {
        Vec::new()
    } else {
        items.into_iter().skip(offset).take(limit + 1).collect()
    };
    let has_more = window.len() > limit;
    let next_cursor = if has_more {
        Some((offset + limit).to_string())
    } else {
        None
    };
    window.truncate(limit);
    Ok((window, next_cursor))
}

/// Offset-paginate a sorted leg list (same convention as `GET /v1/flights`).
pub fn paginate_forecasts(
    items: Vec<ForecastData>,
    query: &ForecastListQuery,
) -> Result<ForecastPage, StoreError> {
    let (items, next_cursor) = page_window(items, query.cursor.as_deref(), query.limit)?;
    Ok(ForecastPage { items, next_cursor })
}

/// Offset-paginate a sorted O&D list (same convention as `GET /v1/flights`).
pub fn paginate_od_forecasts(
    items: Vec<OdForecastData>,
    query: &OdForecastListQuery,
) -> Result<OdForecastPage, StoreError> {
    let (items, next_cursor) = page_window(items, query.cursor.as_deref(), query.limit)?;
    Ok(OdForecastPage { items, next_cursor })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveTime;

    fn flight(
        id: Uuid,
        date: NaiveDate,
        origin: &str,
        destination: &str,
        status: &str,
        total_seats: &[(&str, u32)],
    ) -> FlightData {
        FlightData {
            id,
            flight_number: "AX900".to_string(),
            departure_date: date,
            departure_airport: origin.to_string(),
            arrival_airport: destination.to_string(),
            departure_time: NaiveTime::from_hms_opt(7, 0, 0).unwrap(),
            arrival_time: NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
            aircraft_type: "A321neo".to_string(),
            total_seats: total_seats
                .iter()
                .map(|(cabin, seats)| (cabin.to_string(), *seats))
                .collect(),
            status: status.to_string(),
            created_at: DateTime::<Utc>::from_timestamp(0, 0).unwrap(),
            updated_at: DateTime::<Utc>::from_timestamp(0, 0).unwrap(),
        }
    }

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn dow_table_and_rounding() {
        // 2027-03-01 is a Monday; the week runs Mon..Sun from there.
        let monday = date(2027, 3, 1);
        let expected = [0.80, 0.75, 0.80, 0.85, 0.95, 0.90, 0.85];
        for (i, factor) in expected.iter().enumerate() {
            let d = monday + chrono::Duration::days(i as i64);
            assert_eq!(dow_factor(d), *factor, "day offset {i}");
        }
        assert_eq!(DOW_FACTORS, expected);

        // Capacity 176 on Monday -> 141 (140.8 rounds up); Friday -> 167.
        let monday_flight = flight(
            Uuid::from_u128(1),
            monday,
            "DEN",
            "LAX",
            "scheduled",
            &[("Y", 176)],
        );
        let rows = generate_leg_forecasts(&[monday_flight], monday);
        assert_eq!(rows[0].predicted_bookings, 141);
        assert!((rows[0].predicted_load_factor - 0.801).abs() < 0.001);

        let friday = date(2027, 1, 1); // Friday
        let friday_flight = flight(
            Uuid::from_u128(2),
            friday,
            "DEN",
            "LAX",
            "scheduled",
            &[("Y", 176), ("W", 12), ("C", 12)],
        );
        let rows = generate_leg_forecasts(&[friday_flight], friday);
        let y = rows.iter().find(|r| r.cabin == "Y").unwrap();
        assert_eq!(y.predicted_bookings, 167);
        assert!((y.predicted_load_factor - 0.949).abs() <= 0.001);
        for cabin in ["W", "C"] {
            let row = rows.iter().find(|r| r.cabin == cabin).unwrap();
            assert_eq!(row.predicted_bookings, 11);
            assert!((row.predicted_load_factor - 0.917).abs() <= 0.001);
        }

        // Round half away from zero: 90 × 0.85 (Thursday) = 76.5 -> 77.
        let thursday = date(2027, 3, 4);
        assert_eq!(dow_factor(thursday), 0.85);
        let flight = flight(
            Uuid::from_u128(3),
            thursday,
            "DEN",
            "LAX",
            "scheduled",
            &[("Y", 90)],
        );
        let rows = generate_leg_forecasts(std::slice::from_ref(&flight), thursday);
        assert_eq!(rows[0].predicted_bookings, 77);
    }

    #[test]
    fn confidence_band_widens_and_clamps() {
        let as_of = date(2027, 1, 1);
        let point = 0.80f64;
        let mut widths = Vec::new();
        for days in [0i64, 90, 365] {
            let dep = as_of + chrono::Duration::days(days);
            let (lower, upper) = confidence_band(point, as_of, dep);
            assert!(lower <= point && point <= upper, "days {days}");
            assert!(lower >= 0.0 && upper <= 1.0, "days {days}");
            widths.push(upper - lower);
        }
        assert!(widths[0] <= widths[1] && widths[1] <= widths[2]);
        assert!(widths.iter().all(|w| *w <= 0.5 + 1e-9));
        // Half-width cap: 365 days would be 0.415 uncapped -> 0.25 capped.
        // At point 0.80 the upper clamps to 1.0 (width 0.45); at the
        // interior point 0.50 the capped width is exactly 0.5.
        let dep = as_of + chrono::Duration::days(365);
        let (lower, upper) = confidence_band(point, as_of, dep);
        assert_eq!(lower, 0.55);
        assert_eq!(upper, 1.0); // 0.80 + 0.25 clamps at 1.05 -> 1.0
        let (lower, upper) = confidence_band(0.50, as_of, dep);
        assert!((upper - lower - 0.5).abs() < 0.001);
        assert_eq!(lower, 0.25);
        assert_eq!(upper, 0.75);

        // Near-boundary points clamp into [0,1] with lower <= point <= upper.
        for near in [0.0f64, 0.02, 0.98, 1.0] {
            let (lower, upper) = confidence_band(near, as_of, dep);
            assert!(lower <= near && near <= upper, "point {near}");
            assert!(lower >= 0.0 && upper <= 1.0, "point {near}");
        }
        // Past departures never go negative in days_until.
        let (lower, upper) = confidence_band(0.5, as_of, date(2026, 1, 1));
        assert!((upper - lower - 0.1).abs() < 0.001);
    }

    #[test]
    fn leg_generation_skips_cancelled_and_zero_capacity() {
        let friday = date(2027, 1, 1);
        let cancelled = flight(
            Uuid::from_u128(10),
            friday,
            "DEN",
            "LAX",
            "cancelled",
            &[("Y", 176)],
        );
        let zero_cabin = flight(
            Uuid::from_u128(11),
            friday,
            "DEN",
            "LAX",
            "scheduled",
            &[("Y", 0), ("W", 12)],
        );
        let rows = generate_leg_forecasts(&[cancelled, zero_cabin], friday);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cabin, "W");
        assert_eq!(rows[0].model_version, MODEL_VERSION);
        assert!(rows[0].confidence_lower <= rows[0].predicted_load_factor);
        assert!(rows[0].predicted_load_factor <= rows[0].confidence_upper);
    }

    #[test]
    fn generation_is_deterministic_including_ids() {
        let friday = date(2027, 1, 1);
        let flights = vec![
            flight(
                Uuid::from_u128(20),
                friday,
                "DEN",
                "LAX",
                "scheduled",
                &[("Y", 176), ("W", 12)],
            ),
            flight(
                Uuid::from_u128(21),
                friday,
                "LAX",
                "DEN",
                "scheduled",
                &[("Y", 176)],
            ),
        ];
        let pairs = vec![OdPairData {
            id: Uuid::from_u128(30),
            origin: "DEN".to_string(),
            destination: "LAX".to_string(),
            via_legs: vec!["DEN-LAX".to_string()],
            is_active: true,
        }];
        let first = generate_baseline_forecasts(&flights, &pairs, friday);
        let second = generate_baseline_forecasts(&flights, &pairs, friday);
        assert_eq!(first, second);
        // Leg ids are the deterministic uuid5 of the natural key.
        assert_eq!(
            first.0[0].id,
            leg_forecast_id(first.0[0].flight_id, friday, &first.0[0].cabin)
        );
    }

    #[test]
    fn od_bottleneck_math_skips_absent_cabins_and_missing_dates() {
        let friday = date(2027, 1, 1);
        let saturday = date(2027, 1, 2);
        // ABQ->DEN Y=76 has no W; DEN->LAS Y=176/W=12. Friday bottleneck Y=76.
        let flights = vec![
            flight(
                Uuid::from_u128(40),
                friday,
                "ABQ",
                "DEN",
                "scheduled",
                &[("Y", 76)],
            ),
            flight(
                Uuid::from_u128(41),
                friday,
                "DEN",
                "LAS",
                "scheduled",
                &[("Y", 176), ("W", 12)],
            ),
            // Saturday: only the first leg operates -> no O&D row that date.
            flight(
                Uuid::from_u128(42),
                saturday,
                "ABQ",
                "DEN",
                "scheduled",
                &[("Y", 76)],
            ),
        ];
        let pairs = vec![OdPairData {
            id: Uuid::from_u128(50),
            origin: "ABQ".to_string(),
            destination: "LAS".to_string(),
            via_legs: vec!["ABQ-DEN".to_string(), "DEN-LAS".to_string()],
            is_active: true,
        }];
        let rows = generate_od_forecasts(&flights, &pairs, friday);
        assert_eq!(rows.len(), 1, "only Friday Y survives: {rows:?}");
        assert_eq!(rows[0].departure_date, friday);
        assert_eq!(rows[0].cabin, "Y");
        // bottleneck 76 x 0.95 (Friday) = 72.2 -> 72
        assert_eq!(rows[0].predicted_pax, 72);
        assert_eq!(rows[0].model_version, MODEL_VERSION);
        assert!(rows[0].confidence_lower <= rows[0].confidence_upper);
        assert!(rows[0].confidence_lower >= 0.0 && rows[0].confidence_upper <= 1.0);

        // Two flights on DEN-LAS the same day sum: 176 + 176 = 352 leg
        // capacity, bottleneck stays the ABQ-DEN leg at 76.
        let mut flights2 = flights.clone();
        flights2.push(flight(
            Uuid::from_u128(43),
            friday,
            "DEN",
            "LAS",
            "scheduled",
            &[("Y", 176), ("W", 12)],
        ));
        let rows2 = generate_od_forecasts(&flights2, &pairs, friday);
        assert_eq!(rows2.len(), 1);
        assert_eq!(rows2[0].predicted_pax, 72);

        // Inactive pairs produce nothing.
        let inactive = vec![OdPairData {
            is_active: false,
            ..pairs.into_iter().next().unwrap()
        }];
        assert!(generate_od_forecasts(&flights, &inactive, friday).is_empty());
    }

    #[test]
    fn pagination_matches_flights_convention() {
        let mut items: Vec<ForecastData> = (0..5)
            .map(|i| ForecastData {
                id: Uuid::from_u128(100 + i),
                flight_id: Uuid::from_u128(200),
                forecast_date: date(2027, 1, 1),
                cabin: format!("C{i}"),
                predicted_bookings: 0,
                predicted_load_factor: 0.0,
                confidence_lower: 0.0,
                confidence_upper: 0.0,
                model_version: MODEL_VERSION.to_string(),
                created_at: DateTime::<Utc>::from_timestamp(0, 0).unwrap(),
                updated_at: DateTime::<Utc>::from_timestamp(0, 0).unwrap(),
            })
            .collect();
        let _ = &mut items;
        let page = paginate_forecasts(
            items.clone(),
            &ForecastListQuery {
                cursor: None,
                limit: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.next_cursor.as_deref(), Some("2"));
        // Cursor past end -> empty page, null cursor (never an error).
        let page = paginate_forecasts(
            items.clone(),
            &ForecastListQuery {
                cursor: Some("99".to_string()),
                limit: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(page.items.is_empty() && page.next_cursor.is_none());
        // Bad cursors -> Invalid (handler maps to 400 invalid_request).
        for bad in ["abc", "-1"] {
            assert!(matches!(
                paginate_forecasts(
                    items.clone(),
                    &ForecastListQuery {
                        cursor: Some(bad.to_string()),
                        ..Default::default()
                    },
                ),
                Err(StoreError::Invalid(_))
            ));
        }
    }
}
