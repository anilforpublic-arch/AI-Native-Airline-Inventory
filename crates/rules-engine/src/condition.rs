use chrono::{DateTime, Datelike, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Fixed condition vocabulary - PRD §3.2.3
/// Condition fields: time window, advance purchase, day-of-week, cabin, O&D pair, segment, channel, customer segment
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "field", rename_all = "snake_case")]
pub enum ConditionField {
    /// Time window condition (e.g., departure between 06:00 and 10:00)
    TimeWindow {
        #[serde(flatten)]
        window: TimeWindow,
    },
    /// Advance purchase condition (e.g., booking > 7 days before departure)
    AdvancePurchase {
        #[serde(flatten)]
        ap: AdvancePurchase,
    },
    /// Day of week condition (e.g., Mon-Fri)
    DayOfWeek {
        #[serde(flatten)]
        dow: DayOfWeek,
    },
    /// Cabin condition (e.g., cabin = "C")
    Cabin { value: String },
    /// O&D pair condition (e.g., od_pair = "OD-DEN-LAX")
    OdPair { value: String },
    /// Segment condition (e.g., segment = "leisure")
    Segment { value: String },
    /// Channel condition (e.g., channel = "ndc")
    Channel { value: String },
    /// Customer segment condition (loyalty tier, corporate)
    CustomerSegment {
        #[serde(flatten)]
        segment: CustomerSegment,
    },
    /// Attribute combination condition (for inventory rules)
    AttributeCombination {
        attributes: BTreeMap<String, String>,
    },
}

impl ConditionField {
    pub fn field_name(&self) -> &'static str {
        match self {
            ConditionField::TimeWindow { .. } => "time_window",
            ConditionField::AdvancePurchase { .. } => "advance_purchase",
            ConditionField::DayOfWeek { .. } => "day_of_week",
            ConditionField::Cabin { .. } => "cabin",
            ConditionField::OdPair { .. } => "od_pair",
            ConditionField::Segment { .. } => "segment",
            ConditionField::Channel { .. } => "channel",
            ConditionField::CustomerSegment { .. } => "customer_segment",
            ConditionField::AttributeCombination { .. } => "attribute_combination",
        }
    }
}

/// Time window condition
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TimeWindow {
    pub start: Option<NaiveTime>,
    pub end: Option<NaiveTime>,
    pub timezone: Option<String>,
}

impl TimeWindow {
    pub fn new(start: Option<NaiveTime>, end: Option<NaiveTime>) -> Self {
        Self {
            start,
            end,
            timezone: None,
        }
    }

    pub fn matches(&self, departure_time: NaiveTime) -> bool {
        let start_ok = self.start.map_or(true, |s| departure_time >= s);
        let end_ok = self.end.map_or(true, |e| departure_time <= e);
        start_ok && end_ok
    }
}

/// Advance purchase condition
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AdvancePurchase {
    pub operator: ConditionOperator,
    pub days: i64,
}

impl AdvancePurchase {
    pub fn matches(&self, days_before_departure: i64) -> bool {
        self.operator.compare(days_before_departure, self.days)
    }
}

/// Day of week condition
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DayOfWeek {
    pub days: Vec<u8>, // 1=Mon, 7=Sun
}

impl DayOfWeek {
    pub fn matches(&self, date: &DateTime<Utc>) -> bool {
        let weekday = date.weekday().number_from_monday() as u8;
        self.days.contains(&weekday)
    }
}

/// Customer segment condition
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CustomerSegment {
    pub loyalty_tier: Option<String>,
    pub corporate_id: Option<String>,
}

impl CustomerSegment {
    pub fn matches(&self, loyalty_tier: Option<&str>, corporate_id: Option<&str>) -> bool {
        if let Some(ref tier) = self.loyalty_tier {
            if loyalty_tier != Some(tier.as_str()) {
                return false;
            }
        }
        if let Some(ref corp) = self.corporate_id {
            if corporate_id != Some(corp.as_str()) {
                return false;
            }
        }
        true
    }
}

/// Condition operators
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOperator {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
    In,
    NotIn,
}

impl ConditionOperator {
    pub fn compare<T: PartialOrd>(&self, left: T, right: T) -> bool {
        match self {
            ConditionOperator::Eq => left == right,
            ConditionOperator::Ne => left != right,
            ConditionOperator::Gt => left > right,
            ConditionOperator::Gte => left >= right,
            ConditionOperator::Lt => left < right,
            ConditionOperator::Lte => left <= right,
            ConditionOperator::In | ConditionOperator::NotIn => {
                // For In/NotIn, right should be a collection - handled separately
                false
            }
        }
    }
}

/// Condition value (supports various types for JSON flexibility)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConditionValue {
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    Array(Vec<ConditionValue>),
    Object(BTreeMap<String, ConditionValue>),
}

/// Full condition structure
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub field: ConditionField,
    pub operator: ConditionOperator,
    pub value: ConditionValue,
}

impl Condition {
    pub fn new(field: ConditionField, operator: ConditionOperator, value: ConditionValue) -> Self {
        Self {
            field,
            operator,
            value,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveTime;

    #[test]
    fn time_window_serialization() {
        let tw = TimeWindow::new(
            Some(NaiveTime::from_hms_opt(6, 0, 0).unwrap()),
            Some(NaiveTime::from_hms_opt(10, 0, 0).unwrap()),
        );
        let json = serde_json::to_string(&tw).unwrap();
        assert!(json.contains("start"));
        assert!(json.contains("06:00:00"));
    }

    #[test]
    fn advance_purchase_matches() {
        let ap = AdvancePurchase {
            operator: ConditionOperator::Gt,
            days: 7,
        };
        assert!(ap.matches(10)); // 10 days before departure > 7
        assert!(!ap.matches(5)); // 5 days before departure !> 7
    }

    #[test]
    fn day_of_week_matches() {
        let dow = DayOfWeek {
            days: vec![1, 2, 3, 4, 5],
        }; // Mon-Fri
        let monday = Utc.with_ymd_and_hms(2027, 1, 4, 12, 0, 0).unwrap(); // Monday
        let saturday = Utc.with_ymd_and_hms(2027, 1, 9, 12, 0, 0).unwrap(); // Saturday
        assert!(dow.matches(&monday));
        assert!(!dow.matches(&saturday));
    }
}
