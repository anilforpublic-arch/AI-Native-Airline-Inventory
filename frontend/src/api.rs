//! Typed API client with auth, retry, and error normalization.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use leptos::prelude::*;
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct ApiClient {
    base_url: String,
}

impl Clone for ApiClient {
    fn clone(&self) -> Self {
        Self {
            base_url: self.base_url.clone(),
        }
    }
}

impl ApiClient {
    pub fn new() -> Self {
        // Check for api_base query parameter
        let window = web_sys::window().expect("no global window");
        let location = window.location();
        let href = location.href().unwrap_or_default();

        let base_url = if let Some(url_str) = href.strip_prefix("?api_base=") {
            // Extract the base URL from query parameter
            let end = url_str.find('&').unwrap_or(url_str.len());
            url_str[..end].to_string()
        } else if let Some(url_str) = href.strip_prefix("&api_base=") {
            let end = url_str.find('&').unwrap_or(url_str.len());
            url_str[..end].to_string()
        } else {
            "http://localhost:8080".to_string()
        };

        Self { base_url }
    }

    async fn sleep_wasm(duration: Duration) {
        #[cfg(target_arch = "wasm32")]
        {
            let promise = js_sys::Promise::new(&mut |resolve, _reject| {
                let window = web_sys::window().expect("no global window");
                let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                    &resolve,
                    duration.as_millis() as i32,
                );
            });
            let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::thread::sleep(duration);
        }
    }

    fn client(&self) -> Client {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

        // Check for access token in localStorage
        if let Ok(Some(token)) = Self::get_access_token() {
            if !token.is_empty() {
                if let Ok(auth_header) = HeaderValue::from_str(&format!("Bearer {}", token)) {
                    headers.insert(AUTHORIZATION, auth_header);
                }
            }
        }

        Client::builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(30))
            .build()
            .expect("reqwest client")
    }

    fn get_access_token() -> Result<Option<String>, wasm_bindgen::JsValue> {
        let window = web_sys::window().expect("no global window");
        let storage = window.local_storage()?.expect("no localStorage");
        storage.get_item("access_token")
    }

    async fn request_with_retry<T>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, ApiError>
    where
        T: for<'de> Deserialize<'de>,
    {
        let url = format!("{}{}", self.base_url, path);
        let max_attempts = 3;
        let mut last_error = None;

        for attempt in 1..=max_attempts {
            let request = self.client().request(method.clone(), &url);
            let request = if let Some(body) = body.clone() {
                request.json(&body)
            } else {
                request
            };

            match request.send().await {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        match response.json::<T>().await {
                            Ok(data) => return Ok(data),
                            Err(e) => {
                                last_error = Some(ApiError::decode_error(e));
                                // Don't retry decode errors
                                break;
                            }
                        }
                    } else if Self::is_retryable_status(status.as_u16()) && attempt < max_attempts {
                        let body_text = response.text().await.unwrap_or_default();
                        last_error = Some(ApiError::from_response(status.as_u16(), &body_text));
                        // Exponential backoff - use a simple polling sleep that works on WASM
                        let delay = Duration::from_millis(100 * 2_u64.pow(attempt - 1));
                        Self::sleep_wasm(delay).await;
                        continue;
                    } else {
                        let body_text = response.text().await.unwrap_or_default();
                        return Err(ApiError::from_response(status.as_u16(), &body_text));
                    }
                }
                Err(e) => {
                    last_error = Some(ApiError::network_error(e));
                    if attempt < max_attempts {
                        let delay = Duration::from_millis(100 * 2_u64.pow(attempt - 1));
                        Self::sleep_wasm(delay).await;
                        continue;
                    }
                }
            }
        }

        Err(last_error.unwrap_or_else(|| ApiError::unknown("Request failed after retries")))
    }

    pub fn is_retryable_status(status: u16) -> bool {
        matches!(status, 429 | 502 | 503 | 504)
    }

    // API methods
    pub async fn get_flights(&self) -> Result<FlightPageResponse, ApiError> {
        self.request_with_retry(reqwest::Method::GET, "/v1/flights?limit=100", None)
            .await
    }

    pub async fn get_all_flights(&self) -> Result<Vec<FlightView>, ApiError> {
        let mut all_flights = Vec::new();
        let mut cursor: Option<String> = None;

        loop {
            let mut url = "/v1/flights?limit=100".to_string();
            if let Some(c) = &cursor {
                url.push_str(&format!("&cursor={}", c));
            }
            let page: FlightPageResponse = self
                .request_with_retry(reqwest::Method::GET, &url, None)
                .await?;
            all_flights.extend(page.items);
            if let Some(next) = page.next_cursor {
                cursor = Some(next);
            } else {
                break;
            }
        }
        Ok(all_flights)
    }

    pub async fn get_forecasts(&self) -> Result<ForecastPageResponse, ApiError> {
        self.request_with_retry(reqwest::Method::GET, "/v1/forecasts?limit=100", None)
            .await
    }

    pub async fn get_all_forecasts(&self) -> Result<Vec<ForecastView>, ApiError> {
        let mut all_forecasts = Vec::new();
        let mut cursor: Option<String> = None;

        loop {
            let mut url = "/v1/forecasts?limit=100".to_string();
            if let Some(c) = &cursor {
                url.push_str(&format!("&cursor={}", c));
            }
            let page: ForecastPageResponse = self
                .request_with_retry(reqwest::Method::GET, &url, None)
                .await?;
            all_forecasts.extend(page.items);
            if let Some(next) = page.next_cursor {
                cursor = Some(next);
            } else {
                break;
            }
        }
        Ok(all_forecasts)
    }

    pub async fn get_od_forecasts(&self) -> Result<OdForecastPageResponse, ApiError> {
        self.request_with_retry(reqwest::Method::GET, "/v1/od-forecasts?limit=100", None)
            .await
    }

    pub async fn get_all_od_forecasts(&self) -> Result<Vec<OdForecastView>, ApiError> {
        let mut all_forecasts = Vec::new();
        let mut cursor: Option<String> = None;

        loop {
            let mut url = "/v1/od-forecasts?limit=100".to_string();
            if let Some(c) = &cursor {
                url.push_str(&format!("&cursor={}", c));
            }
            let page: OdForecastPageResponse = self
                .request_with_retry(reqwest::Method::GET, &url, None)
                .await?;
            all_forecasts.extend(page.items);
            if let Some(next) = page.next_cursor {
                cursor = Some(next);
            } else {
                break;
            }
        }
        Ok(all_forecasts)
    }

    pub async fn get_availability(
        &self,
        flight_ids: Vec<Uuid>,
    ) -> Result<AvailabilityResponse, ApiError> {
        let itinerary: Vec<LegQuery> = flight_ids
            .into_iter()
            .map(|flight_id| LegQuery {
                flight_id,
                cabin: None,
                attributes: std::collections::BTreeMap::new(),
            })
            .collect();
        let request = AvailabilityRequest {
            itinerary,
            include_holds: false,
        };
        let body = serde_json::to_value(request).ok();
        self.request_with_retry(reqwest::Method::POST, "/v1/inventory/availability", body)
            .await
    }
}

#[derive(Debug, Error, Clone, PartialEq)]
pub enum ApiError {
    #[error("Network error: {0}")]
    Network(String),
    #[error("HTTP {status}: {code} - {message}")]
    Http {
        status: u16,
        code: String,
        message: String,
    },
    #[error("Decode error: {0}")]
    Decode(String),
    #[error("Unknown error: {0}")]
    Unknown(String),
}

impl ApiError {
    pub fn from_response(status: u16, body: &str) -> Self {
        // Try to parse the {code, message} shape
        if let Ok(err_body) = serde_json::from_str::<ErrorBody>(body) {
            Self::Http {
                status,
                code: err_body.code,
                message: err_body.message,
            }
        } else {
            Self::Http {
                status,
                code: "unknown".to_string(),
                message: if body.is_empty() {
                    format!("HTTP {}", status)
                } else {
                    body.to_string()
                },
            }
        }
    }

    fn network_error(e: reqwest::Error) -> Self {
        Self::Network(e.to_string())
    }

    fn decode_error(e: reqwest::Error) -> Self {
        Self::Decode(e.to_string())
    }

    fn unknown(msg: &str) -> Self {
        Self::Unknown(msg.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ErrorBody {
    code: String,
    message: String,
}

// Request/Response types

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvailabilityRequest {
    pub itinerary: Vec<LegQuery>,
    #[serde(default)]
    pub include_holds: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegQuery {
    pub flight_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cabin: Option<String>,
    #[serde(default)]
    pub attributes: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AvailabilityResponse {
    pub legs: Vec<LegAvailability>,
    pub itinerary_available: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegAvailability {
    pub flight_id: Uuid,
    pub records: Vec<RecordView>,
    pub od_constrained_available: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordView {
    pub cabin: String,
    pub id: Uuid,
    pub record_type: String,
    pub combination: Option<std::collections::BTreeMap<String, Value>>,
    pub total_capacity: u32,
    pub available_seats: u32,
    pub hold_seats: u32,
    pub blocked_seats: u32,
    pub confirmed_seats: u32,
    pub version: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightView {
    pub id: Uuid,
    pub flight_number: String,
    pub departure_date: NaiveDate,
    pub departure_airport: String,
    pub arrival_airport: String,
    pub departure_time: chrono::NaiveTime,
    pub arrival_time: chrono::NaiveTime,
    pub aircraft_type: String,
    pub total_seats: std::collections::BTreeMap<String, u32>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightPageResponse {
    pub items: Vec<FlightView>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForecastPageResponse {
    pub items: Vec<ForecastView>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OdForecastPageResponse {
    pub items: Vec<OdForecastView>,
    pub next_cursor: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_retryable_status() {
        assert!(ApiClient::is_retryable_status(429));
        assert!(ApiClient::is_retryable_status(502));
        assert!(ApiClient::is_retryable_status(503));
        assert!(ApiClient::is_retryable_status(504));
        assert!(!ApiClient::is_retryable_status(400));
        assert!(!ApiClient::is_retryable_status(404));
        assert!(!ApiClient::is_retryable_status(409));
        assert!(!ApiClient::is_retryable_status(200));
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
}
