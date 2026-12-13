//! Utility functions for the frontend.

use chrono::NaiveDate;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActualLoad {
    pub taken: u32,
    pub capacity: u32,
    pub load_factor: Option<f64>,
}

impl ActualLoad {
    pub fn new(taken: u32, capacity: u32) -> Self {
        let load_factor = if capacity > 0 {
            Some((taken as f64 / capacity as f64).clamp(0.0, 1.0))
        } else {
            None
        };
        Self {
            taken,
            capacity,
            load_factor,
        }
    }

    pub fn none() -> Self {
        Self {
            taken: 0,
            capacity: 0,
            load_factor: None,
        }
    }
}

pub fn format_percent(value: f64) -> String {
    format!("{:.1}%", value * 100.0)
}

pub fn format_delta(value: f64) -> String {
    let sign = if value >= 0.0 { "+" } else { "" };
    format!("{}{:.1}", sign, value * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        ApiClient, ApiError, AvailabilityResponse, FlightView, ForecastView, LegAvailability,
        OdForecastView, RecordView,
    };
    use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
    use uuid::Uuid;

    #[test]
    fn test_actual_load_math() {
        // Normal case
        let load = ActualLoad::new(100, 176);
        assert_eq!(load.taken, 100);
        assert_eq!(load.capacity, 176);
        assert!((load.load_factor.unwrap() - 100.0 / 176.0).abs() < 0.001);

        // Zero capacity -> None
        let load = ActualLoad::new(10, 0);
        assert_eq!(load.load_factor, None);

        // Full capacity
        let load = ActualLoad::new(176, 176);
        assert!((load.load_factor.unwrap() - 1.0).abs() < 0.001);

        // Over capacity (clamped)
        let load = ActualLoad::new(200, 176);
        assert!((load.load_factor.unwrap() - 1.0).abs() < 0.001);

        // None
        let load = ActualLoad::none();
        assert_eq!(load.load_factor, None);
    }

    #[test]
    fn test_format_percent() {
        assert_eq!(format_percent(0.0), "0.0%");
        assert_eq!(format_percent(0.5), "50.0%");
        assert_eq!(format_percent(0.949), "94.9%");
        assert_eq!(format_percent(1.0), "100.0%");
        assert_eq!(format_percent(0.917), "91.7%");
    }

    #[test]
    fn test_format_delta() {
        assert_eq!(format_delta(0.0), "+0.0");
        assert_eq!(format_delta(0.05), "+5.0");
        assert_eq!(format_delta(-0.05), "-5.0");
        assert_eq!(format_delta(-0.949), "-94.9");
        assert_eq!(format_delta(0.949), "+94.9");
    }

    #[test]
    fn test_error_normalization() {
        // Test {code, message} shape
        let err =
            ApiError::from_response(400, r#"{"code":"invalid_request","message":"bad input"}"#);
        match err {
            ApiError::Http {
                status,
                code,
                message,
            } => {
                assert_eq!(status, 400);
                assert_eq!(code, "invalid_request");
                assert_eq!(message, "bad input");
            }
            _ => panic!("Expected Http error"),
        }

        // Test non-JSON body
        let err = ApiError::from_response(500, "Internal Server Error");
        match err {
            ApiError::Http {
                status,
                code,
                message,
            } => {
                assert_eq!(status, 500);
                assert_eq!(code, "unknown");
                assert_eq!(message, "Internal Server Error");
            }
            _ => panic!("Expected Http error"),
        }

        // Test empty body
        let err = ApiError::from_response(404, "");
        match err {
            ApiError::Http {
                status,
                code,
                message,
            } => {
                assert_eq!(status, 404);
                assert_eq!(code, "unknown");
                assert_eq!(message, "HTTP 404");
            }
            _ => panic!("Expected Http error"),
        }
    }

    #[test]
    fn test_retry_eligibility() {
        // Retryable: 429, 502, 503, 504
        assert!(ApiClient::is_retryable_status(429));
        assert!(ApiClient::is_retryable_status(502));
        assert!(ApiClient::is_retryable_status(503));
        assert!(ApiClient::is_retryable_status(504));

        // Not retryable: 400, 404, 409, 200
        assert!(!ApiClient::is_retryable_status(400));
        assert!(!ApiClient::is_retryable_status(404));
        assert!(!ApiClient::is_retryable_status(409));
        assert!(!ApiClient::is_retryable_status(200));
    }

    fn make_flight(id: Uuid, number: &str, date: NaiveDate, seats: &[(&str, u32)]) -> FlightView {
        let mut total_seats = std::collections::BTreeMap::new();
        for (cabin, cap) in seats {
            total_seats.insert(cabin.to_string(), *cap);
        }
        FlightView {
            id,
            flight_number: number.to_string(),
            departure_date: date,
            departure_airport: "DEN".to_string(),
            arrival_airport: "LAX".to_string(),
            departure_time: NaiveTime::from_hms_opt(6, 0, 0).unwrap(),
            arrival_time: NaiveTime::from_hms_opt(8, 15, 0).unwrap(),
            aircraft_type: "A321neo".to_string(),
            total_seats,
            status: "scheduled".to_string(),
            created_at: DateTime::from_timestamp(0, 0).unwrap(),
            updated_at: DateTime::from_timestamp(0, 0).unwrap(),
        }
    }

    fn make_forecast(
        flight_id: Uuid,
        cabin: &str,
        date: NaiveDate,
        predicted_bookings: u32,
        predicted_load: f64,
    ) -> ForecastView {
        ForecastView {
            id: Uuid::new_v4(),
            flight_id,
            forecast_date: date,
            cabin: cabin.to_string(),
            predicted_bookings,
            predicted_load_factor: predicted_load,
            confidence_lower: predicted_load - 0.05,
            confidence_upper: predicted_load + 0.05,
            model_version: "baseline-v1".to_string(),
            created_at: DateTime::from_timestamp(0, 0).unwrap(),
            updated_at: DateTime::from_timestamp(0, 0).unwrap(),
        }
    }

    #[test]
    fn test_forecast_join_exact_match() {
        use crate::components::join_forecasts;

        let flight_id = Uuid::from_u128(1);
        let date = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let flights = vec![make_flight(
            flight_id,
            "AX100",
            date,
            &[("Y", 176), ("W", 12)],
        )];
        let forecasts = vec![
            make_forecast(flight_id, "Y", date, 167, 0.949),
            make_forecast(flight_id, "W", date, 11, 0.917),
        ];

        let rows = join_forecasts(&flights, &forecasts, None);
        assert_eq!(rows.len(), 2);

        let y_row = rows.iter().find(|r| r.cabin == "Y").unwrap();
        assert_eq!(y_row.predicted_bookings, Some(167));
        assert!((y_row.predicted_load_factor.unwrap() - 0.949).abs() < 0.001);

        let w_row = rows.iter().find(|r| r.cabin == "W").unwrap();
        assert_eq!(w_row.predicted_bookings, Some(11));
        assert!((w_row.predicted_load_factor.unwrap() - 0.917).abs() < 0.001);
    }

    #[test]
    fn test_forecast_join_missing() {
        use crate::components::join_forecasts;

        let flight_id = Uuid::from_u128(2);
        let date = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let flights = vec![make_flight(
            flight_id,
            "AX200",
            date,
            &[("Y", 176), ("W", 12)],
        )];
        let forecasts = vec![make_forecast(flight_id, "Y", date, 167, 0.949)];
        // No W forecast

        let rows = join_forecasts(&flights, &forecasts, None);
        assert_eq!(rows.len(), 2);

        let y_row = rows.iter().find(|r| r.cabin == "Y").unwrap();
        assert_eq!(y_row.predicted_bookings, Some(167));

        let w_row = rows.iter().find(|r| r.cabin == "W").unwrap();
        assert_eq!(w_row.predicted_bookings, None);
        assert_eq!(w_row.predicted_load_factor, None);
    }

    #[test]
    fn test_forecast_join_date_preference() {
        use crate::components::join_forecasts;

        let flight_id = Uuid::from_u128(3);
        let date1 = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let date2 = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let flights = vec![make_flight(flight_id, "AX300", date1, &[("Y", 176)])];
        // Two forecasts, prefer the one matching departure_date
        let forecasts = vec![
            make_forecast(flight_id, "Y", date2, 100, 0.568), // later date
            make_forecast(flight_id, "Y", date1, 167, 0.949), // exact match
        ];

        let rows = join_forecasts(&flights, &forecasts, None);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.predicted_bookings, Some(167)); // Should pick exact match
    }

    #[test]
    fn test_actual_load_calculation() {
        use crate::components::join_forecasts;

        let flight_id = Uuid::from_u128(4);
        let date = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let flights = vec![make_flight(flight_id, "AX400", date, &[("Y", 176)])];
        let forecasts = vec![make_forecast(flight_id, "Y", date, 167, 0.949)];

        // Availability with 10 confirmed + 5 hold = 15 taken
        let availability = AvailabilityResponse {
            legs: vec![LegAvailability {
                flight_id,
                records: vec![RecordView {
                    cabin: "Y".to_string(),
                    id: Uuid::new_v4(),
                    record_type: "pool".to_string(),
                    combination: None,
                    total_capacity: 176,
                    available_seats: 161,
                    hold_seats: 5,
                    blocked_seats: 0,
                    confirmed_seats: 10,
                    version: 1,
                }],
                od_constrained_available: None,
            }],
            itinerary_available: Some(161),
        };

        let rows = join_forecasts(&flights, &forecasts, Some(&availability));
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert!((row.actual_load_factor.unwrap() - 15.0 / 176.0).abs() < 0.001);
        // delta = actual - predicted = 15/176 - 0.949 ≈ -0.864
        assert!(row.delta_pp.is_some());
        assert!(row.delta_pp.unwrap() < 0.0);
    }

    #[test]
    fn test_empty_flights() {
        use crate::components::join_forecasts;

        let flights: Vec<FlightView> = vec![];
        let forecasts: Vec<ForecastView> = vec![];

        let rows = join_forecasts(&flights, &forecasts, None);
        assert!(rows.is_empty());
    }

    #[test]
    fn test_zero_capacity_cabin_excluded() {
        use crate::components::join_forecasts;

        let flight_id = Uuid::from_u128(5);
        let date = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let flights = vec![make_flight(
            flight_id,
            "AX500",
            date,
            &[("Y", 176), ("W", 0)],
        )];
        let forecasts = vec![make_forecast(flight_id, "Y", date, 167, 0.949)];

        let rows = join_forecasts(&flights, &forecasts, None);
        // W has 0 capacity, should be excluded
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cabin, "Y");
    }
}
