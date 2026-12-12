use crate::action::{RuleDomain, RuleScope};
use crate::{Action, Condition, Rule};
use chrono::DateTime;
use inventory_core::{FlightId, RecordId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Preview result showing affected entities before rule activation
/// PRD §3.2.3: "show affected flights / O&D pairs" before activation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RulePreview {
    pub rule_id: Uuid,
    pub rule_name: String,
    pub domain: RuleDomain,
    pub affected_flights: Vec<AffectedFlight>,
    pub affected_od_pairs: Vec<AffectedOdPair>,
    pub estimated_impact: ImpactEstimate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffectedFlight {
    pub flight_id: FlightId,
    pub flight_number: String,
    pub departure_date: DateTime<chrono::Utc>,
    pub cabins_affected: Vec<CabinImpact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffectedOdPair {
    pub od_pair_id: Uuid,
    pub origin: String,
    pub destination: String,
    pub legs_affected: Vec<LegImpact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CabinImpact {
    pub cabin: String,
    pub current_allocation: u32,
    pub new_allocation: u32,
    pub change_pct: f64,
    pub attribute_combinations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegImpact {
    pub leg_id: FlightId,
    pub cabin: String,
    pub current_limit: u32,
    pub new_limit: u32,
    pub change_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactEstimate {
    pub total_seats_affected: i32,
    pub revenue_impact_estimate: Option<f64>,
    pub flights_count: usize,
    pub od_pairs_count: usize,
}

/// Trait for fetching data needed for preview
pub trait PreviewDataProvider: Send + Sync {
    fn get_flights_for_scope(
        &self,
        scope: &RuleScope,
        scope_value: Option<&str>,
    ) -> Vec<FlightSummary>;
    fn get_od_pairs_for_scope(
        &self,
        scope: &RuleScope,
        scope_value: Option<&str>,
    ) -> Vec<OdPairSummary>;
    fn get_inventory_records(
        &self,
        flight_id: &FlightId,
        cabin: &str,
    ) -> Vec<InventoryRecordSummary>;
    fn get_od_allocations(
        &self,
        od_pair_id: &Uuid,
        leg_id: &FlightId,
        cabin: &str,
    ) -> Option<OdAllocationSummary>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightSummary {
    pub flight_id: FlightId,
    pub flight_number: String,
    pub departure_date: DateTime<chrono::Utc>,
    pub origin: String,
    pub destination: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OdPairSummary {
    pub od_pair_id: Uuid,
    pub origin: String,
    pub destination: String,
    pub via_legs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InventoryRecordSummary {
    pub record_id: RecordId,
    pub record_type: String,
    pub attribute_combination: Option<BTreeMap<String, String>>,
    pub total_capacity: u32,
    pub available_seats: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OdAllocationSummary {
    pub allocation_limit: u32,
    pub nesting_rule: BTreeMap<String, serde_json::Value>,
}

/// Preview engine for rule impact analysis
pub struct PreviewEngine<P: PreviewDataProvider> {
    data_provider: P,
}

impl<P: PreviewDataProvider> PreviewEngine<P> {
    pub fn new(data_provider: P) -> Self {
        Self { data_provider }
    }

    pub fn preview(&self, rule: &Rule) -> RulePreview {
        let mut affected_flights = Vec::new();
        let mut affected_od_pairs = Vec::new();

        // Get affected flights based on rule scope
        let flights = self.data_provider.get_flights_for_scope(&rule.scope, None);
        for flight in flights {
            if let Some(impact) = self.analyze_flight_impact(rule, &flight) {
                affected_flights.push(impact);
            }
        }

        // Get affected O&D pairs
        let od_pairs = self.data_provider.get_od_pairs_for_scope(&rule.scope, None);
        for od_pair in od_pairs {
            if let Some(impact) = self.analyze_od_impact(rule, &od_pair) {
                affected_od_pairs.push(impact);
            }
        }

        let total_seats: i32 = affected_flights
            .iter()
            .flat_map(|f| &f.cabins_affected)
            .map(|c| c.new_allocation as i32 - c.current_allocation as i32)
            .sum();

        let flights_count = affected_flights.len();
        let od_pairs_count = affected_od_pairs.len();

        RulePreview {
            rule_id: rule.id,
            rule_name: rule.name.clone(),
            domain: rule.domain,
            affected_flights,
            affected_od_pairs,
            estimated_impact: ImpactEstimate {
                total_seats_affected: total_seats,
                revenue_impact_estimate: None, // Would need pricing data
                flights_count,
                od_pairs_count,
            },
        }
    }

    fn analyze_flight_impact(&self, rule: &Rule, flight: &FlightSummary) -> Option<AffectedFlight> {
        if rule.domain != crate::RuleDomain::Inventory {
            return None;
        }

        let mut cabins_affected = Vec::new();

        // Check each cabin that the rule might affect
        let cabins = ["Y", "W", "C", "F"]; // Standard cabins
        for cabin in cabins {
            let records = self
                .data_provider
                .get_inventory_records(&flight.flight_id, cabin);
            if records.is_empty() {
                continue;
            }

            let (current, new, combos) = self.calculate_cabin_impact(rule, cabin, &records)?;
            if current != new {
                cabins_affected.push(CabinImpact {
                    cabin: cabin.to_string(),
                    current_allocation: current,
                    new_allocation: new,
                    change_pct: if current > 0 {
                        (new as f64 - current as f64) / current as f64 * 100.0
                    } else {
                        0.0
                    },
                    attribute_combinations: combos,
                });
            }
        }

        if cabins_affected.is_empty() {
            None
        } else {
            Some(AffectedFlight {
                flight_id: flight.flight_id,
                flight_number: flight.flight_number.clone(),
                departure_date: flight.departure_date,
                cabins_affected,
            })
        }
    }

    fn analyze_od_impact(&self, rule: &Rule, od_pair: &OdPairSummary) -> Option<AffectedOdPair> {
        // Only for O&D scope rules that modify allocations
        if rule.scope != RuleScope::OdPair || rule.domain != crate::RuleDomain::Inventory {
            return None;
        }

        let mut legs_affected = Vec::new();

        for leg_route in &od_pair.via_legs {
            // Would need to resolve leg_route to flight_id
            // Simplified for now
        }

        if legs_affected.is_empty() {
            None
        } else {
            Some(AffectedOdPair {
                od_pair_id: od_pair.od_pair_id,
                origin: od_pair.origin.clone(),
                destination: od_pair.destination.clone(),
                legs_affected,
            })
        }
    }

    fn calculate_cabin_impact(
        &self,
        rule: &Rule,
        cabin: &str,
        records: &[InventoryRecordSummary],
    ) -> Option<(u32, u32, Vec<String>)> {
        let mut current_total = 0u32;
        let mut new_total = 0u32;
        let mut combos = Vec::new();

        for record in records {
            current_total += record.available_seats;

            // Check if this record matches the rule's target attribute combination
            let matches = self.record_matches_rule(record, rule, cabin);

            if matches {
                // Apply the rule's action to estimate new allocation
                for action in &rule.actions {
                    if let Some(new_cap) = self.apply_action_to_record(action, record) {
                        new_total += new_cap;
                        if let Some(ref attrs) = record.attribute_combination {
                            let combo_str = attrs
                                .iter()
                                .map(|(k, v)| format!("{}={}", k, v))
                                .collect::<Vec<_>>()
                                .join(", ");
                            combos.push(combo_str);
                        } else {
                            combos.push("pool".to_string());
                        }
                    }
                }
            } else {
                new_total += record.available_seats;
            }
        }

        if current_total != new_total {
            Some((current_total, new_total, combos))
        } else {
            None
        }
    }

    fn record_matches_rule(
        &self,
        record: &InventoryRecordSummary,
        rule: &Rule,
        cabin: &str,
    ) -> bool {
        for condition in &rule.conditions {
            match &condition.field {
                crate::ConditionField::Cabin { value } if value == cabin => continue,
                crate::ConditionField::AttributeCombination { attributes } => {
                    if let Some(ref record_attrs) = record.attribute_combination {
                        let matches = attributes
                            .iter()
                            .all(|(k, v)| record_attrs.get(k).map(|rv| rv == v).unwrap_or(false));
                        if !matches {
                            return false;
                        }
                    } else {
                        // Pool record doesn't have attributes
                        return false;
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn apply_action_to_record(
        &self,
        action: &Action,
        record: &InventoryRecordSummary,
    ) -> Option<u32> {
        match action {
            Action::OpenAllocation(_) => Some(record.total_capacity),
            Action::CloseAllocation(_) => Some(0),
            Action::ModifyAllocation(act) => {
                if let Some(cap) = act.capacity {
                    Some(cap.max(0) as u32)
                } else if let Some(pct) = act.capacity_pct {
                    let new = (record.total_capacity as f64 * (1.0 + pct as f64 / 100.0)) as i32;
                    Some(new.max(0) as u32)
                } else {
                    Some(record.available_seats)
                }
            }
            Action::SetCapacityCap(act) => {
                if let Some(max_pct) = act.max_capacity_pct {
                    let max = (record.total_capacity as f64 * max_pct as f64 / 100.0) as u32;
                    Some(record.available_seats.min(max))
                } else {
                    Some(record.available_seats)
                }
            }
            _ => Some(record.available_seats), // Pricing actions don't affect inventory
        }
    }
}

// Cabin constant for preview
const CABINS: [&str; 4] = ["Y", "W", "C", "F"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, Condition, ConditionField, ConditionOperator, ConditionValue, InventoryAction,
        Rule, RuleDomain, RuleScope,
    };
    use chrono::Utc;
    use std::collections::BTreeMap;
    use uuid::Uuid;

    struct MockProvider;

    impl PreviewDataProvider for MockProvider {
        fn get_flights_for_scope(
            &self,
            _scope: &RuleScope,
            _scope_value: Option<&str>,
        ) -> Vec<FlightSummary> {
            vec![FlightSummary {
                flight_id: Uuid::new_v4(),
                flight_number: "AX100".to_string(),
                departure_date: Utc::now() + chrono::Duration::days(10),
                origin: "DEN".to_string(),
                destination: "LAX".to_string(),
            }]
        }

        fn get_od_pairs_for_scope(
            &self,
            _scope: &RuleScope,
            _scope_value: Option<&str>,
        ) -> Vec<OdPairSummary> {
            vec![]
        }

        fn get_inventory_records(
            &self,
            _flight_id: &FlightId,
            cabin: &str,
        ) -> Vec<InventoryRecordSummary> {
            if cabin == "Y" {
                vec![
                    InventoryRecordSummary {
                        record_id: Uuid::new_v4(),
                        record_type: "bucket".to_string(),
                        attribute_combination: Some({
                            let mut m = BTreeMap::new();
                            m.insert("refundable".to_string(), "true".to_string());
                            m.insert("fare_type".to_string(), "flex".to_string());
                            m
                        }),
                        total_capacity: 40,
                        available_seats: 0, // Closed allocation - 0 available
                    },
                    InventoryRecordSummary {
                        record_id: Uuid::new_v4(),
                        record_type: "pool".to_string(),
                        attribute_combination: None,
                        total_capacity: 54,
                        available_seats: 54,
                    },
                ]
            } else {
                vec![]
            }
        }

        fn get_od_allocations(
            &self,
            _od_pair_id: &Uuid,
            _leg_id: &FlightId,
            _cabin: &str,
        ) -> Option<OdAllocationSummary> {
            None
        }
    }

    #[test]
    fn preview_open_allocation() {
        let provider = MockProvider;
        let engine = PreviewEngine::new(provider);

        let mut attrs = BTreeMap::new();
        attrs.insert("refundable".to_string(), "true".to_string());
        attrs.insert("fare_type".to_string(), "flex".to_string());

        let rule = Rule::new(
            RuleDomain::Inventory,
            "Open Flex".to_string(),
            100,
            vec![Condition::new(
                ConditionField::Cabin {
                    value: "Y".to_string(),
                },
                ConditionOperator::Eq,
                ConditionValue::String("Y".to_string()),
            )],
            vec![Action::OpenAllocation(InventoryAction::open(
                "Y".to_string(),
                Some(attrs),
            ))],
            RuleScope::Flight,
            Utc::now(),
            None,
            None,
        );

        let preview = engine.preview(&rule);
        assert_eq!(preview.affected_flights.len(), 1);
        assert_eq!(preview.affected_flights[0].cabins_affected.len(), 1);
        let cabin_impact = &preview.affected_flights[0].cabins_affected[0];
        assert_eq!(cabin_impact.cabin, "Y");
        // Pool unchanged, bucket opened to full capacity (already at capacity)
    }
}
