//! Rules Engine - Unified rule evaluation for inventory and pricing domains
//! 
//! PRD §3.2.3, §5.2.5, §14.4 D6/D7
//! 
//! - Structured JSON over fixed condition/action vocabulary
//! - JSON Schema validation on save
//! - Typed Rust evaluator
//! - Rule preview / impact analysis

pub mod condition;
pub mod action;
pub mod evaluator;
pub mod schema;
pub mod rule;
pub mod preview;
pub mod error;

pub use condition::{Condition, ConditionValue, ConditionOperator, ConditionField, TimeWindow, AdvancePurchase, DayOfWeek, CustomerSegment};
pub use action::{Action, ActionType, InventoryAction, PricingAction, RuleDomain, RuleScope};
pub use evaluator::{RuleEvaluator, EvaluationContext, EvaluationResult};
pub use schema::{RuleSchemaValidator, SchemaVersion, get_validator};
pub use rule::{Rule, RulePriority};
pub use preview::{RulePreview, AffectedFlight, AffectedOdPair, CabinImpact, LegImpact, ImpactEstimate, PreviewDataProvider, FlightSummary, OdPairSummary, InventoryRecordSummary, OdAllocationSummary};
pub use error::{RulesEngineError, Result};
