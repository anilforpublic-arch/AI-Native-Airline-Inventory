//! Rules Engine - Unified rule evaluation for inventory and pricing domains
//!
//! PRD §3.2.3, §5.2.5, §14.4 D6/D7
//!
//! - Structured JSON over fixed condition/action vocabulary
//! - JSON Schema validation on save
//! - Typed Rust evaluator
//! - Rule preview / impact analysis

pub mod action;
pub mod condition;
pub mod error;
pub mod evaluator;
pub mod preview;
pub mod rule;
pub mod schema;

pub use action::{Action, ActionType, InventoryAction, PricingAction, RuleDomain, RuleScope};
pub use condition::{
    AdvancePurchase, Condition, ConditionField, ConditionOperator, ConditionValue, CustomerSegment,
    DayOfWeek, TimeWindow,
};
pub use error::{Result, RulesEngineError};
pub use evaluator::{EvaluationContext, EvaluationResult, RuleEvaluator};
pub use preview::{
    AffectedFlight, AffectedOdPair, CabinImpact, FlightSummary, ImpactEstimate,
    InventoryRecordSummary, LegImpact, OdAllocationSummary, OdPairSummary, PreviewDataProvider,
    RulePreview,
};
pub use rule::{Rule, RulePriority};
pub use schema::{get_validator, RuleSchemaValidator, SchemaVersion};
