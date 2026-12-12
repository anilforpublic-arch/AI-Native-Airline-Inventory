use crate::action::{RuleDomain, RuleScope};
use crate::error::{Result, RulesEngineError};
use crate::{
    Action, AdvancePurchase, Condition, ConditionField, ConditionOperator, ConditionValue,
    InventoryAction, PricingAction, Rule,
};
use chrono::{DateTime, Datelike, NaiveTime, Utc};
use inventory_core::AttributeCombination;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Evaluation context containing all data needed to evaluate rules
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationContext {
    /// Flight ID for flight-scoped rules
    pub flight_id: Option<Uuid>,
    /// Flight number
    pub flight_number: Option<String>,
    /// Departure date/time
    pub departure_date: Option<DateTime<Utc>>,
    /// Departure time (local)
    pub departure_time: Option<NaiveTime>,
    /// Origin airport
    pub origin: Option<String>,
    /// Destination airport
    pub destination: Option<String>,
    /// Cabin class
    pub cabin: Option<String>,
    /// Route ID (e.g., "DEN-LAX")
    pub route_id: Option<String>,
    /// O&D pair ID (e.g., "OD-DEN-LAX")
    pub od_pair_id: Option<String>,
    /// Customer segment
    pub segment: Option<String>,
    /// Sales channel
    pub channel: Option<String>,
    /// Loyalty tier
    pub loyalty_tier: Option<String>,
    /// Corporate ID
    pub corporate_id: Option<String>,
    /// Attribute combination for product matching
    pub attribute_combination: Option<AttributeCombination>,
    /// Product code
    pub product_code: Option<String>,
    /// Current base price (for pricing rules)
    pub base_price: Option<f64>,
    /// Current date/time for evaluation
    pub now: DateTime<Utc>,
}

impl EvaluationContext {
    pub fn new(now: DateTime<Utc>) -> Self {
        Self {
            flight_id: None,
            flight_number: None,
            departure_date: None,
            departure_time: None,
            origin: None,
            destination: None,
            cabin: None,
            route_id: None,
            od_pair_id: None,
            segment: None,
            channel: None,
            loyalty_tier: None,
            corporate_id: None,
            attribute_combination: None,
            product_code: None,
            base_price: None,
            now,
        }
    }

    pub fn with_flight(
        mut self,
        flight_id: Uuid,
        flight_number: String,
        departure: DateTime<Utc>,
        origin: String,
        destination: String,
    ) -> Self {
        self.flight_id = Some(flight_id);
        self.flight_number = Some(flight_number);
        self.departure_date = Some(departure);
        self.departure_time = Some(departure.time());
        self.origin = Some(origin.clone());
        self.destination = Some(destination.clone());
        self.route_id = Some(format!("{}-{}", origin, destination));
        self
    }

    pub fn with_cabin(mut self, cabin: String) -> Self {
        self.cabin = Some(cabin);
        self
    }

    pub fn with_od_pair(mut self, od_pair_id: String) -> Self {
        self.od_pair_id = Some(od_pair_id);
        self
    }

    pub fn with_customer(
        mut self,
        segment: Option<String>,
        channel: Option<String>,
        loyalty_tier: Option<String>,
        corporate_id: Option<String>,
    ) -> Self {
        self.segment = segment;
        self.channel = channel;
        self.loyalty_tier = loyalty_tier;
        self.corporate_id = corporate_id;
        self
    }

    pub fn with_product(
        mut self,
        product_code: String,
        attribute_combination: AttributeCombination,
        base_price: f64,
    ) -> Self {
        self.product_code = Some(product_code);
        self.attribute_combination = Some(attribute_combination);
        self.base_price = Some(base_price);
        self
    }
}

/// Result of rule evaluation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationResult {
    pub rule_id: Uuid,
    pub rule_name: String,
    pub matched: bool,
    pub conditions_met: Vec<ConditionMatch>,
    pub actions_triggered: Vec<Action>,
    pub priority: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConditionMatch {
    pub field: String,
    pub operator: ConditionOperator,
    pub expected: ConditionValue,
    pub actual: ConditionValue,
    pub matched: bool,
}

/// Rule evaluator - evaluates rules against a context
pub struct RuleEvaluator;

impl RuleEvaluator {
    pub fn new() -> Self {
        Self
    }

    /// Evaluate a single rule against context
    pub fn evaluate(&self, rule: &Rule, context: &EvaluationContext) -> Result<EvaluationResult> {
        if !rule.is_effective_at(context.now) {
            return Ok(EvaluationResult {
                rule_id: rule.id,
                rule_name: rule.name.clone(),
                matched: false,
                conditions_met: vec![],
                actions_triggered: vec![],
                priority: rule.priority,
            });
        }

        let mut conditions_met = Vec::new();
        let mut all_matched = true;

        for condition in &rule.conditions {
            let matched = self.evaluate_condition(condition, context, &mut conditions_met)?;
            if !matched {
                all_matched = false;
            }
        }

        let actions_triggered = if all_matched {
            rule.actions.clone()
        } else {
            vec![]
        };

        Ok(EvaluationResult {
            rule_id: rule.id,
            rule_name: rule.name.clone(),
            matched: all_matched,
            conditions_met,
            actions_triggered,
            priority: rule.priority,
        })
    }

    /// Evaluate multiple rules, returning all matches sorted by priority (highest first)
    pub fn evaluate_all(
        &self,
        rules: &[Rule],
        context: &EvaluationContext,
    ) -> Result<Vec<EvaluationResult>> {
        let mut results = Vec::new();
        for rule in rules {
            let result = self.evaluate(rule, context)?;
            if result.matched {
                results.push(result);
            }
        }
        // Sort by priority descending (highest priority first)
        results.sort_by(|a, b| b.priority.cmp(&a.priority));
        Ok(results)
    }

    fn evaluate_condition(
        &self,
        condition: &Condition,
        context: &EvaluationContext,
        matches: &mut Vec<ConditionMatch>,
    ) -> Result<bool> {
        let actual = self.get_context_value(&condition.field, context)?;
        let matched = self.compare_values(&actual, &condition.operator, &condition.value)?;

        matches.push(ConditionMatch {
            field: condition.field.field_name().to_string(),
            operator: condition.operator,
            expected: condition.value.clone(),
            actual,
            matched,
        });

        Ok(matched)
    }

    fn get_context_value(
        &self,
        field: &ConditionField,
        context: &EvaluationContext,
    ) -> Result<ConditionValue> {
        match field {
            ConditionField::TimeWindow { .. } => Ok(context
                .departure_time
                .map(|t| ConditionValue::String(t.format("%H:%M:%S").to_string()))
                .unwrap_or(ConditionValue::String("".to_string()))),
            ConditionField::AdvancePurchase { .. } => {
                if let Some(departure) = context.departure_date {
                    let days = (departure.date_naive() - context.now.date_naive()).num_days();
                    Ok(ConditionValue::Integer(days))
                } else {
                    Ok(ConditionValue::Integer(-1))
                }
            }
            ConditionField::DayOfWeek { .. } => {
                if let Some(departure) = context.departure_date {
                    let weekday = departure.weekday().number_from_monday() as i64;
                    Ok(ConditionValue::Integer(weekday))
                } else {
                    Ok(ConditionValue::Integer(-1))
                }
            }
            ConditionField::Cabin { value } => Ok(ConditionValue::String(value.clone())),
            ConditionField::OdPair { value } => Ok(ConditionValue::String(value.clone())),
            ConditionField::Segment { value } => Ok(ConditionValue::String(value.clone())),
            ConditionField::Channel { value } => Ok(ConditionValue::String(value.clone())),
            ConditionField::CustomerSegment { segment } => Ok(ConditionValue::Object({
                let mut map = BTreeMap::new();
                if let Some(tier) = &segment.loyalty_tier {
                    map.insert(
                        "loyalty_tier".to_string(),
                        ConditionValue::String(tier.clone()),
                    );
                }
                if let Some(corp) = &segment.corporate_id {
                    map.insert(
                        "corporate_id".to_string(),
                        ConditionValue::String(corp.clone()),
                    );
                }
                map
            })),
            ConditionField::AttributeCombination { attributes } => Ok(ConditionValue::Object({
                let mut map = BTreeMap::new();
                for (k, v) in attributes {
                    map.insert(k.clone(), ConditionValue::String(v.clone()));
                }
                map
            })),
        }
    }

    fn compare_values(
        &self,
        actual: &ConditionValue,
        operator: &ConditionOperator,
        expected: &ConditionValue,
    ) -> Result<bool> {
        match (actual, expected, operator) {
            (ConditionValue::Integer(a), ConditionValue::Integer(e), op) => Ok(op.compare(*a, *e)),
            (ConditionValue::Float(a), ConditionValue::Float(e), op) => Ok(op.compare(*a, *e)),
            (ConditionValue::Integer(a), ConditionValue::Float(e), op) => {
                Ok(op.compare(*a as f64, *e))
            }
            (ConditionValue::Float(a), ConditionValue::Integer(e), op) => {
                Ok(op.compare(*a, *e as f64))
            }
            (ConditionValue::String(a), ConditionValue::String(e), ConditionOperator::Eq) => {
                Ok(a == e)
            }
            (ConditionValue::String(a), ConditionValue::String(e), ConditionOperator::Ne) => {
                Ok(a != e)
            }
            (ConditionValue::String(_a), ConditionValue::String(_e), ConditionOperator::In) => {
                Ok(false)
            } // handled by array comparison
            (ConditionValue::String(a), ConditionValue::Array(arr), ConditionOperator::In) => {
                Ok(arr
                    .iter()
                    .any(|v| matches!(v, ConditionValue::String(s) if s == a)))
            }
            (ConditionValue::String(a), ConditionValue::Array(arr), ConditionOperator::NotIn) => {
                Ok(!arr
                    .iter()
                    .any(|v| matches!(v, ConditionValue::String(s) if s == a)))
            }
            (ConditionValue::Object(a), ConditionValue::Object(e), ConditionOperator::Eq) => {
                Ok(a == e)
            }
            _ => Ok(false),
        }
    }
}

impl Default for RuleEvaluator {
    fn default() -> Self {
        Self::new()
    }
}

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

    #[test]
    fn evaluates_inventory_open_rule() {
        let evaluator = RuleEvaluator::new();
        let mut attrs = BTreeMap::new();
        attrs.insert("refundable".to_string(), "true".to_string());
        attrs.insert("fare_type".to_string(), "flex".to_string());

        let conditions = vec![
            Condition::new(
                ConditionField::Cabin {
                    value: "Y".to_string(),
                },
                ConditionOperator::Eq,
                ConditionValue::String("Y".to_string()),
            ),
            Condition::new(
                ConditionField::AdvancePurchase {
                    ap: AdvancePurchase {
                        operator: ConditionOperator::Gt,
                        days: 7,
                    },
                },
                ConditionOperator::Gt,
                ConditionValue::Integer(7),
            ),
        ];

        let actions = vec![Action::OpenAllocation(InventoryAction::open(
            "Y".to_string(),
            Some(attrs.clone()),
        ))];

        let rule = Rule::new(
            RuleDomain::Inventory,
            "Open Flex Fares Early".to_string(),
            100,
            conditions,
            actions,
            RuleScope::Flight,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );

        let departure = Utc::now() + chrono::Duration::days(10);
        let context = EvaluationContext::new(Utc::now())
            .with_flight(
                Uuid::new_v4(),
                "AX100".to_string(),
                departure,
                "DEN".to_string(),
                "LAX".to_string(),
            )
            .with_cabin("Y".to_string());

        let result = evaluator.evaluate(&rule, &context).unwrap();
        assert!(result.matched);
        assert_eq!(result.actions_triggered.len(), 1);
    }

    #[test]
    fn evaluates_pricing_discount_rule() {
        let evaluator = RuleEvaluator::new();
        let conditions = vec![Condition::new(
            ConditionField::AdvancePurchase {
                ap: AdvancePurchase {
                    operator: ConditionOperator::Gt,
                    days: 30,
                },
            },
            ConditionOperator::Gt,
            ConditionValue::Integer(30),
        )];

        let actions = vec![Action::ApplyDiscount(PricingAction::discount(
            Some("ECON-FLEX".to_string()),
            15,
        ))];

        let rule = Rule::new(
            RuleDomain::Pricing,
            "Early Bird 15% Off".to_string(),
            200,
            conditions,
            actions,
            RuleScope::Network,
            Utc::now() - chrono::Duration::days(1),
            None,
            None,
        );

        let departure = Utc::now() + chrono::Duration::days(45);
        let context = EvaluationContext::new(Utc::now())
            .with_flight(
                Uuid::new_v4(),
                "AX100".to_string(),
                departure,
                "DEN".to_string(),
                "LAX".to_string(),
            )
            .with_product(
                "ECON-FLEX".to_string(),
                AttributeCombination::default(),
                299.00,
            );

        let result = evaluator.evaluate(&rule, &context).unwrap();
        assert!(result.matched);
        assert_eq!(result.actions_triggered.len(), 1);
    }

    #[test]
    fn rule_not_effective_returns_no_match() {
        let evaluator = RuleEvaluator::new();
        let conditions = vec![];
        let actions = vec![];

        let rule = Rule::new(
            RuleDomain::Inventory,
            "Future Rule".to_string(),
            100,
            conditions,
            actions,
            RuleScope::Flight,
            Utc::now() + chrono::Duration::days(10), // Not yet effective
            None,
            None,
        );

        let context = EvaluationContext::new(Utc::now());
        let result = evaluator.evaluate(&rule, &context).unwrap();
        assert!(!result.matched);
    }
}
