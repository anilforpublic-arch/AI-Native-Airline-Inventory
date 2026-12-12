use crate::error::{ProductError, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Attribute definition for product modeling
/// PRD §3.1.2, §5.2.2
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attribute {
    pub id: Uuid,
    pub name: String,
    pub data_type: AttributeDataType,
    pub allowed_values: Option<BTreeMap<String, serde_json::Value>>,
    pub is_inventory_relevant: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeDataType {
    String,
    Integer,
    Decimal,
    Boolean,
    Enum,
}

impl AttributeDataType {
    pub fn validate(&self, value: &serde_json::Value) -> Result<()> {
        match (self, value) {
            (AttributeDataType::String, serde_json::Value::String(_)) => Ok(()),
            (AttributeDataType::Integer, serde_json::Value::Number(n)) if n.is_i64() => Ok(()),
            (AttributeDataType::Decimal, serde_json::Value::Number(_)) => Ok(()),
            (AttributeDataType::Boolean, serde_json::Value::Bool(_)) => Ok(()),
            (AttributeDataType::Enum, serde_json::Value::String(_)) => Ok(()),
            _ => Err(ProductError::AttributeValidation(format!(
                "Value {:?} does not match type {:?}",
                value, self
            ))),
        }
    }
}

/// Request to create an attribute
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttributeCreate {
    pub name: String,
    pub data_type: AttributeDataType,
    pub allowed_values: Option<BTreeMap<String, serde_json::Value>>,
    pub is_inventory_relevant: bool,
}

impl AttributeCreate {
    pub fn validate(&self) -> Result<()> {
        if self.name.is_empty() {
            return Err(ProductError::AttributeValidation(
                "Attribute name cannot be empty".to_string(),
            ));
        }
        if self.data_type == AttributeDataType::Enum && self.allowed_values.is_none() {
            return Err(ProductError::AttributeValidation(
                "Enum attributes require allowed_values".to_string(),
            ));
        }
        Ok(())
    }
}

impl Attribute {
    pub fn new(create: AttributeCreate) -> Result<Self> {
        create.validate()?;
        Ok(Self {
            id: Uuid::new_v4(),
            name: create.name,
            data_type: create.data_type,
            allowed_values: create.allowed_values,
            is_inventory_relevant: create.is_inventory_relevant,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
    }

    pub fn validate_value(&self, value: &serde_json::Value) -> Result<()> {
        self.data_type.validate(value)?;
        if let Some(ref allowed) = self.allowed_values {
            if let serde_json::Value::String(s) = value {
                if !allowed.contains_key(s) {
                    return Err(ProductError::AttributeValidation(format!(
                        "Value '{}' not in allowed values: {:?}",
                        s,
                        allowed.keys().collect::<Vec<_>>()
                    )));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn string_attribute_validation() {
        let attr = Attribute::new(AttributeCreate {
            name: "fare_type".to_string(),
            data_type: AttributeDataType::String,
            allowed_values: None,
            is_inventory_relevant: true,
        })
        .unwrap();

        assert!(attr.validate_value(&json!("flex")).is_ok());
        assert!(attr.validate_value(&json!(123)).is_err());
    }

    #[test]
    fn enum_attribute_validation() {
        let mut allowed = BTreeMap::new();
        allowed.insert("value".to_string(), json!("value"));
        allowed.insert("flex".to_string(), json!("flex"));
        allowed.insert("premium".to_string(), json!("premium"));

        let attr = Attribute::new(AttributeCreate {
            name: "fare_brand".to_string(),
            data_type: AttributeDataType::Enum,
            allowed_values: Some(allowed),
            is_inventory_relevant: true,
        })
        .unwrap();

        assert!(attr.validate_value(&json!("flex")).is_ok());
        assert!(attr.validate_value(&json!("invalid")).is_err());
    }

    #[test]
    fn boolean_attribute_validation() {
        let attr = Attribute::new(AttributeCreate {
            name: "refundable".to_string(),
            data_type: AttributeDataType::Boolean,
            allowed_values: None,
            is_inventory_relevant: true,
        })
        .unwrap();

        assert!(attr.validate_value(&json!(true)).is_ok());
        assert!(attr.validate_value(&json!(false)).is_ok());
        assert!(attr.validate_value(&json!("true")).is_err());
    }
}
