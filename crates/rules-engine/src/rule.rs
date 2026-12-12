use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::action::{RuleDomain, RuleScope};
use crate::{Action, Condition};

/// Unified Rule entity - one engine, one rule-builder UI, one audit trail
/// PRD §3.2.3, §5.2.5, §14.4 D6/D7
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: Uuid,
    pub domain: RuleDomain,
    pub name: String,
    pub priority: i32,
    pub conditions: Vec<Condition>,
    pub actions: Vec<Action>,
    pub scope: RuleScope,
    pub effective_from: DateTime<Utc>,
    pub effective_to: Option<DateTime<Utc>>,
    pub is_active: bool,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
}

impl Rule {
    pub fn new(
        domain: RuleDomain,
        name: String,
        priority: i32,
        conditions: Vec<Condition>,
        actions: Vec<Action>,
        scope: RuleScope,
        effective_from: DateTime<Utc>,
        effective_to: Option<DateTime<Utc>>,
        created_by: Option<Uuid>,
    ) -> Self {
        // Validate all actions match the rule domain
        for action in &actions {
            assert_eq!(
                action.domain(),
                domain,
                "Action domain must match rule domain"
            );
        }

        Self {
            id: Uuid::new_v4(),
            domain,
            name,
            priority,
            conditions,
            actions,
            scope,
            effective_from,
            effective_to,
            is_active: true,
            version: 1,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            created_by,
        }
    }

    pub fn is_effective_at(&self, timestamp: DateTime<Utc>) -> bool {
        if !self.is_active {
            return false;
        }
        if timestamp < self.effective_from {
            return false;
        }
        if let Some(to) = self.effective_to {
            if timestamp > to {
                return false;
            }
        }
        true
    }

    pub fn matches_scope(&self, scope_value: &str) -> bool {
        match self.scope {
            RuleScope::Flight => true, // matched by flight_id in context
            RuleScope::Route => true,  // matched by route in context
            RuleScope::Network => true,
            RuleScope::OdPair => scope_value.starts_with("OD-"),
            RuleScope::CustomerSegment => true, // matched by customer segment in context
        }
    }
}

/// Rule priority for conflict resolution
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulePriority(pub i32);

impl RulePriority {
    pub const LOW: Self = Self(0);
    pub const NORMAL: Self = Self(100);
    pub const HIGH: Self = Self(1000);
    pub const CRITICAL: Self = Self(10000);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Action, Condition, ConditionField, ConditionOperator, ConditionValue, InventoryAction,
    };
    use std::collections::BTreeMap;

    #[test]
    fn rule_creation_validates_domain() {
        let mut attrs = BTreeMap::new();
        attrs.insert("refundable".to_string(), "true".to_string());

        let conditions = vec![Condition::new(
            ConditionField::Cabin {
                value: "Y".to_string(),
            },
            ConditionOperator::Eq,
            ConditionValue::String("Y".to_string()),
        )];

        let actions = vec![Action::OpenAllocation(InventoryAction::open(
            "Y".to_string(),
            Some(attrs),
        ))];

        let rule = Rule::new(
            RuleDomain::Inventory,
            "Test Rule".to_string(),
            100,
            conditions,
            actions,
            RuleScope::Flight,
            Utc::now(),
            None,
            None,
        );

        assert_eq!(rule.domain, RuleDomain::Inventory);
    }
}
