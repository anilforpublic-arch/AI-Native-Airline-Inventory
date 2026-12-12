use thiserror::Error;

pub type Result<T> = std::result::Result<T, RulesEngineError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RulesEngineError {
    #[error("schema validation failed: {0}")]
    SchemaValidation(String),
    
    #[error("unknown condition field: {0}")]
    UnknownConditionField(String),
    
    #[error("unknown action type: {0}")]
    UnknownActionType(String),
    
    #[error("invalid condition value for field {field}: {message}")]
    InvalidConditionValue { field: String, message: String },
    
    #[error("invalid action parameters for {action_type}: {message}")]
    InvalidActionParameters { action_type: String, message: String },
    
    #[error("rule not found: {0}")]
    RuleNotFound(String),
    
    #[error("evaluation error: {0}")]
    EvaluationError(String),
    
    #[error("conflicting rules: {0}")]
    ConflictError(String),
    
    #[error("serialization error: {0}")]
    SerializationError(String),
}
