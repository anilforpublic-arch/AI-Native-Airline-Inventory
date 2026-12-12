//! Passenger entity
//! PRD §5.2.8

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Document type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PassengerDocumentType {
    Passport,
    NationalId,
    Other,
}

/// Passenger entity
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Passenger {
    pub id: Uuid,
    pub order_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub date_of_birth: Option<NaiveDate>,
    pub document_type: Option<PassengerDocumentType>,
    pub document_number: Option<String>,
    pub nationality: Option<String>,
    pub loyalty_number: Option<String>,
    pub loyalty_tier: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl Passenger {
    pub fn new(
        order_id: Uuid,
        first_name: String,
        last_name: String,
        date_of_birth: Option<NaiveDate>,
        document_type: Option<PassengerDocumentType>,
        document_number: Option<String>,
        nationality: Option<String>,
        loyalty_number: Option<String>,
        loyalty_tier: Option<String>,
    ) -> Self {
        let now = chrono::Utc::now();
        Self {
            id: Uuid::new_v4(),
            order_id,
            first_name,
            last_name,
            date_of_birth,
            document_type,
            document_number,
            nationality,
            loyalty_number,
            loyalty_tier,
            created_at: now,
            updated_at: now,
        }
    }
}
