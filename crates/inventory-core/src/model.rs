use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub type Cabin = String;
pub type FlightId = Uuid;
pub type HoldId = Uuid;
pub type RecordId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordType {
    Bucket,
    Pool,
}

/// Attribute combination: attribute name → typed value.
///
/// Values are `serde_json::Value` end-to-end (N3b / DD-03): the fixture seed
/// stores real booleans (`"refundable": false`), product attributes are typed,
/// and the attributes catalog declares a `data_type` per attribute. Matching
/// compares values natively, so the string `"false"` never matches the boolean
/// `false`. (`serde_json::Value` is not `Eq`, so this type derives
/// `PartialEq` only.)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AttributeCombination(pub BTreeMap<String, serde_json::Value>);

impl AttributeCombination {
    pub fn new(pairs: &[(&str, serde_json::Value)]) -> Self {
        Self(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    pub fn specificity(&self) -> usize {
        self.0.len()
    }

    /// Hierarchical matching (PRD §3.2.2 / D5, decision Q26=A): a bucket is
    /// consistent with a demand when the bucket's combination covers *all* of
    /// the demand's attributes (`request ⊆ bucket`, values compared natively).
    ///
    /// Consequences pinned by the test suite:
    /// - most-specific buckets match first (`CabinLedger::matched_records`
    ///   sorts by specificity DESC, tie by record id);
    /// - the cabin overflow pool is always the last resort;
    /// - a demand more specific than a bucket (e.g. `{refundable: true,
    ///   fare_type: flex}` vs a `{refundable: true}` bucket) does NOT match
    ///   that bucket — only buckets covering the whole demand qualify;
    /// - an empty-attribute demand is consistent with every bucket (vacuous
    ///   coverage), so unrestricted demand flows through the bucket hierarchy
    ///   in specificity order before draining the pool.
    pub fn is_consistent_with(&self, request: &Self) -> bool {
        request.0.iter().all(|(key, value)| {
            self.0
                .get(key)
                .is_some_and(|bucket_value| bucket_value == value)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordState {
    pub capacity: u32,
    pub blocked: u32,
    pub holds: u32,
    pub confirmed: u32,
    pub version: u64,
}

impl RecordState {
    pub fn new(capacity: u32) -> Self {
        Self {
            capacity,
            blocked: 0,
            holds: 0,
            confirmed: 0,
            version: 1,
        }
    }

    pub fn sellable(&self) -> u32 {
        self.capacity
            .saturating_sub(self.blocked + self.holds + self.confirmed)
    }

    pub fn floor_holds(&self) -> bool {
        self.blocked + self.holds + self.confirmed <= self.capacity
    }
}

#[derive(Debug, Clone)]
pub struct InventoryRecord {
    pub id: RecordId,
    pub record_type: RecordType,
    pub combination: Option<AttributeCombination>,
    pub state: RecordState,
}

#[derive(Debug, Clone)]
pub struct RecordSeed {
    pub id: RecordId,
    pub combination: Option<AttributeCombination>,
    pub capacity: u32,
    pub blocked: u32,
    pub holds: u32,
    pub confirmed: u32,
    pub version: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HoldStatus {
    Active,
    Confirmed,
    Expired,
    Released,
}

impl HoldStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            HoldStatus::Active => "active",
            HoldStatus::Confirmed => "confirmed",
            HoldStatus::Expired => "expired",
            HoldStatus::Released => "released",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HoldLeg {
    pub flight_id: FlightId,
    pub cabin: Cabin,
    pub record_id: RecordId,
    pub seats: u32,
}

#[derive(Debug, Clone)]
pub struct SeatHold {
    pub id: HoldId,
    pub legs: Vec<HoldLeg>,
    pub seats: u32,
    pub status: HoldStatus,
    pub expires_at: DateTime<Utc>,
    pub created_by_order: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct Allocation {
    pub record_id: RecordId,
    pub seats: u32,
}

#[derive(Debug, Clone)]
pub struct LegPlan {
    pub flight_id: FlightId,
    pub cabin: Cabin,
    pub allocations: Vec<Allocation>,
}

#[derive(Debug, Clone)]
pub struct HoldPlan {
    pub legs: Vec<HoldPlanLeg>,
}

#[derive(Debug, Clone)]
pub struct HoldPlanLeg {
    pub flight_id: FlightId,
    pub cabin: Cabin,
    pub allocations: Vec<Allocation>,
}

#[derive(Debug, Clone)]
pub struct LegRequest {
    pub flight_id: FlightId,
    pub cabin: Cabin,
    pub combination: AttributeCombination,
    pub seats: u32,
}
