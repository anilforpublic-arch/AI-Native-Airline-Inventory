use crate::error::{Result, RulesEngineError};
use jsonschema::Validator;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::OnceLock;

/// JSON Schema validator for rules
/// PRD §3.2.3: JSON Schema validation on save; rules referencing unknown vocabulary are rejected
pub struct RuleSchemaValidator {
    inventory_schema: Validator,
    pricing_schema: Validator,
}

impl RuleSchemaValidator {
    pub fn new() -> Result<Self> {
        let inventory_schema = compile_schema(inventory_rule_schema())?;
        let pricing_schema = compile_schema(pricing_rule_schema())?;
        Ok(Self {
            inventory_schema,
            pricing_schema,
        })
    }

    pub fn validate(&self, domain: &crate::RuleDomain, rule_json: &Value) -> Result<()> {
        let schema = match domain {
            crate::RuleDomain::Inventory => &self.inventory_schema,
            crate::RuleDomain::Pricing => &self.pricing_schema,
        };

        if let Err(errors) = schema.validate(rule_json) {
            let messages: Vec<String> = errors.map(|e| e.to_string()).collect();
            return Err(RulesEngineError::SchemaValidation(messages.join("; ")));
        }
        Ok(())
    }

    pub fn validate_condition(
        &self,
        domain: &crate::RuleDomain,
        condition_json: &Value,
    ) -> Result<()> {
        let condition_schema = get_condition_schema(domain);
        let condition_validator = compile_schema(condition_schema)?;
        if let Err(errors) = condition_validator.validate(condition_json) {
            let messages: Vec<String> = errors.map(|e| e.to_string()).collect();
            return Err(RulesEngineError::SchemaValidation(messages.join("; ")));
        }
        Ok(())
    }

    pub fn validate_action(&self, domain: &crate::RuleDomain, action_json: &Value) -> Result<()> {
        let action_schema = get_action_schema(domain);
        let action_validator = compile_schema(action_schema)?;
        if let Err(errors) = action_validator.validate(action_json) {
            let messages: Vec<String> = errors.map(|e| e.to_string()).collect();
            return Err(RulesEngineError::SchemaValidation(messages.join("; ")));
        }
        Ok(())
    }
}

fn compile_schema(schema_json: Value) -> Result<Validator> {
    Validator::new(&schema_json).map_err(|e| {
        RulesEngineError::SchemaValidation(format!("Schema compilation failed: {}", e))
    })
}

/// Schema version tracking
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaVersion {
    pub version: String,
    pub domain: crate::RuleDomain,
    pub schema: Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

// Inventory rule schema
fn inventory_rule_schema() -> Value {
    serde_json::json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "required": ["domain", "name", "priority", "conditions", "actions", "scope", "effective_from"],
        "properties": {
            "domain": {"const": "inventory"},
            "name": {"type": "string", "minLength": 1, "maxLength": 255},
            "priority": {"type": "integer"},
            "conditions": {
                "type": "array",
                "items": {"$ref": "#/$defs/condition"}
            },
            "actions": {
                "type": "array",
                "items": {"$ref": "#/$defs/inventory_action"}
            },
            "scope": {"enum": ["flight", "route", "network", "od_pair", "customer_segment"]},
            "effective_from": {"type": "string", "format": "date-time"},
            "effective_to": {"type": ["string", "null"], "format": "date-time"},
            "is_active": {"type": "boolean"},
            "version": {"type": "integer"},
        },
        "$defs": {
            "condition": {
                "type": "object",
                "required": ["field", "operator", "value"],
                "properties": {
                    "field": {
                        "type": "object",
                        "oneOf": [
                            {"$ref": "#/$defs/time_window_field"},
                            {"$ref": "#/$defs/advance_purchase_field"},
                            {"$ref": "#/$defs/day_of_week_field"},
                            {"$ref": "#/$defs/cabin_field"},
                            {"$ref": "#/$defs/od_pair_field"},
                            {"$ref": "#/$defs/segment_field"},
                            {"$ref": "#/$defs/channel_field"},
                            {"$ref": "#/$defs/customer_segment_field"},
                            {"$ref": "#/$defs/attribute_combination_field"}
                        ]
                    },
                    "operator": {"enum": ["eq", "ne", "gt", "gte", "lt", "lte", "in", "not_in"]},
                    "value": {}
                }
            },
            "time_window_field": {
                "type": "object",
                "required": ["time_window"],
                "properties": {
                    "time_window": {
                        "type": "object",
                        "properties": {
                            "start": {"type": "string", "format": "time"},
                            "end": {"type": "string", "format": "time"},
                            "timezone": {"type": "string"}
                        }
                    }
                }
            },
            "advance_purchase_field": {
                "type": "object",
                "required": ["advance_purchase"],
                "properties": {
                    "advance_purchase": {
                        "type": "object",
                        "required": ["operator", "days"],
                        "properties": {
                            "operator": {"enum": ["eq", "ne", "gt", "gte", "lt", "lte"]},
                            "days": {"type": "integer", "minimum": 0, "maximum": 365}
                        }
                    }
                }
            },
            "day_of_week_field": {
                "type": "object",
                "required": ["day_of_week"],
                "properties": {
                    "day_of_week": {
                        "type": "object",
                        "required": ["days"],
                        "properties": {
                            "days": {
                                "type": "array",
                                "items": {"type": "integer", "minimum": 1, "maximum": 7},
                                "minItems": 1,
                                "maxItems": 7
                            }
                        }
                    }
                }
            },
            "cabin_field": {
                "type": "object",
                "required": ["cabin"],
                "properties": {
                    "cabin": {"type": "object", "required": ["value"], "properties": {"value": {"type": "string", "pattern": "^[A-Z]$"}}}
                }
            },
            "od_pair_field": {
                "type": "object",
                "required": ["od_pair"],
                "properties": {
                    "od_pair": {"type": "object", "required": ["value"], "properties": {"value": {"type": "string", "pattern": "^OD-"}}}
                }
            },
            "segment_field": {
                "type": "object",
                "required": ["segment"],
                "properties": {
                    "segment": {"type": "object", "required": ["value"], "properties": {"value": {"type": "string"}}}
                }
            },
            "channel_field": {
                "type": "object",
                "required": ["channel"],
                "properties": {
                    "channel": {"type": "object", "required": ["value"], "properties": {"value": {"type": "string"}}}
                }
            },
            "customer_segment_field": {
                "type": "object",
                "required": ["customer_segment"],
                "properties": {
                    "customer_segment": {
                        "type": "object",
                        "properties": {
                            "loyalty_tier": {"type": "string"},
                            "corporate_id": {"type": "string"}
                        }
                    }
                }
            },
            "attribute_combination_field": {
                "type": "object",
                "required": ["attribute_combination"],
                "properties": {
                    "attribute_combination": {
                        "type": "object",
                        "required": ["attributes"],
                        "properties": {
                            "attributes": {"type": "object", "additionalProperties": {"type": "string"}}
                        }
                    }
                }
            },
            "inventory_action": {
                "type": "object",
                "required": ["type"],
                "oneOf": [
                    {"$ref": "#/$defs/open_allocation"},
                    {"$ref": "#/$defs/close_allocation"},
                    {"$ref": "#/$defs/modify_allocation"},
                    {"$ref": "#/$defs/set_capacity_cap"}
                ]
            },
            "open_allocation": {
                "type": "object",
                "required": ["type", "cabin"],
                "properties": {
                    "type": {"const": "open_allocation"},
                    "cabin": {"type": "string", "pattern": "^[A-Z]$"},
                    "attribute_combination": {"type": ["object", "null"], "additionalProperties": {"type": "string"}}
                }
            },
            "close_allocation": {
                "type": "object",
                "required": ["type", "cabin"],
                "properties": {
                    "type": {"const": "close_allocation"},
                    "cabin": {"type": "string", "pattern": "^[A-Z]$"},
                    "attribute_combination": {"type": ["object", "null"], "additionalProperties": {"type": "string"}}
                }
            },
            "modify_allocation": {
                "type": "object",
                "required": ["type", "cabin"],
                "properties": {
                    "type": {"const": "modify_allocation"},
                    "cabin": {"type": "string", "pattern": "^[A-Z]$"},
                    "attribute_combination": {"type": ["object", "null"], "additionalProperties": {"type": "string"}},
                    "capacity": {"type": ["integer", "null"]},
                    "capacity_pct": {"type": ["integer", "null"], "minimum": -100, "maximum": 100}
                }
            },
            "set_capacity_cap": {
                "type": "object",
                "required": ["type", "cabin", "max_capacity_pct"],
                "properties": {
                    "type": {"const": "set_capacity_cap"},
                    "cabin": {"type": "string", "pattern": "^[A-Z]$"},
                    "max_capacity_pct": {"type": "integer", "minimum": 0, "maximum": 100}
                }
            }
        }
    })
}

// Pricing rule schema
fn pricing_rule_schema() -> Value {
    serde_json::json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "required": ["domain", "name", "priority", "conditions", "actions", "scope", "effective_from"],
        "properties": {
            "domain": {"const": "pricing"},
            "name": {"type": "string", "minLength": 1, "maxLength": 255},
            "priority": {"type": "integer"},
            "conditions": {
                "type": "array",
                "items": {"$ref": "#/$defs/condition"}
            },
            "actions": {
                "type": "array",
                "items": {"$ref": "#/$defs/pricing_action"}
            },
            "scope": {"enum": ["flight", "route", "network", "od_pair", "customer_segment"]},
            "effective_from": {"type": "string", "format": "date-time"},
            "effective_to": {"type": ["string", "null"], "format": "date-time"},
            "is_active": {"type": "boolean"},
            "version": {"type": "integer"},
        },
        "$defs": {
            "condition": {
                "type": "object",
                "required": ["field", "operator", "value"],
                "properties": {
                    "field": {
                        "type": "object",
                        "oneOf": [
                            {"$ref": "#/$defs/time_window_field"},
                            {"$ref": "#/$defs/advance_purchase_field"},
                            {"$ref": "#/$defs/day_of_week_field"},
                            {"$ref": "#/$defs/cabin_field"},
                            {"$ref": "#/$defs/od_pair_field"},
                            {"$ref": "#/$defs/segment_field"},
                            {"$ref": "#/$defs/channel_field"},
                            {"$ref": "#/$defs/customer_segment_field"},
                            {"$ref": "#/$defs/attribute_combination_field"}
                        ]
                    },
                    "operator": {"enum": ["eq", "ne", "gt", "gte", "lt", "lte", "in", "not_in"]},
                    "value": {}
                }
            },
            "time_window_field": {
                "type": "object",
                "required": ["time_window"],
                "properties": {
                    "time_window": {
                        "type": "object",
                        "properties": {
                            "start": {"type": "string", "format": "time"},
                            "end": {"type": "string", "format": "time"},
                            "timezone": {"type": "string"}
                        }
                    }
                }
            },
            "advance_purchase_field": {
                "type": "object",
                "required": ["advance_purchase"],
                "properties": {
                    "advance_purchase": {
                        "type": "object",
                        "required": ["operator", "days"],
                        "properties": {
                            "operator": {"enum": ["eq", "ne", "gt", "gte", "lt", "lte"]},
                            "days": {"type": "integer", "minimum": 0, "maximum": 365}
                        }
                    }
                }
            },
            "day_of_week_field": {
                "type": "object",
                "required": ["day_of_week"],
                "properties": {
                    "day_of_week": {
                        "type": "object",
                        "required": ["days"],
                        "properties": {
                            "days": {
                                "type": "array",
                                "items": {"type": "integer", "minimum": 1, "maximum": 7},
                                "minItems": 1,
                                "maxItems": 7
                            }
                        }
                    }
                }
            },
            "cabin_field": {
                "type": "object",
                "required": ["cabin"],
                "properties": {
                    "cabin": {"type": "object", "required": ["value"], "properties": {"value": {"type": "string", "pattern": "^[A-Z]$"}}}
                }
            },
            "od_pair_field": {
                "type": "object",
                "required": ["od_pair"],
                "properties": {
                    "od_pair": {"type": "object", "required": ["value"], "properties": {"value": {"type": "string", "pattern": "^OD-"}}}
                }
            },
            "segment_field": {
                "type": "object",
                "required": ["segment"],
                "properties": {
                    "segment": {"type": "object", "required": ["value"], "properties": {"value": {"type": "string"}}}
                }
            },
            "channel_field": {
                "type": "object",
                "required": ["channel"],
                "properties": {
                    "channel": {"type": "object", "required": ["value"], "properties": {"value": {"type": "string"}}}
                }
            },
            "customer_segment_field": {
                "type": "object",
                "required": ["customer_segment"],
                "properties": {
                    "customer_segment": {
                        "type": "object",
                        "properties": {
                            "loyalty_tier": {"type": "string"},
                            "corporate_id": {"type": "string"}
                        }
                    }
                }
            },
            "attribute_combination_field": {
                "type": "object",
                "required": ["attribute_combination"],
                "properties": {
                    "attribute_combination": {
                        "type": "object",
                        "required": ["attributes"],
                        "properties": {
                            "attributes": {"type": "object", "additionalProperties": {"type": "string"}}
                        }
                    }
                }
            },
            "pricing_action": {
                "type": "object",
                "required": ["type"],
                "oneOf": [
                    {"$ref": "#/$defs/set_price_modifier"},
                    {"$ref": "#/$defs/set_base_price"},
                    {"$ref": "#/$defs/apply_discount"},
                    {"$ref": "#/$defs/apply_surcharge"}
                ]
            },
            "set_price_modifier": {
                "type": "object",
                "required": ["type"],
                "properties": {
                    "type": {"const": "set_price_modifier"},
                    "product_code": {"type": ["string", "null"]},
                    "attribute_combination": {"type": ["object", "null"], "additionalProperties": {"type": "string"}},
                    "modifier_pct": {"type": ["integer", "null"], "minimum": -100, "maximum": 1000},
                    "modifier_amount": {"type": ["number", "null"]},
                    "currency": {"type": ["string", "null"], "pattern": "^[A-Z]{3}$"},
                    "min_price": {"type": ["number", "null"]},
                    "max_price": {"type": ["number", "null"]}
                }
            },
            "set_base_price": {
                "type": "object",
                "required": ["type", "product_code", "modifier_amount", "currency"],
                "properties": {
                    "type": {"const": "set_base_price"},
                    "product_code": {"type": "string"},
                    "attribute_combination": {"type": ["object", "null"], "additionalProperties": {"type": "string"}},
                    "modifier_amount": {"type": "number", "minimum": 0},
                    "currency": {"type": "string", "pattern": "^[A-Z]{3}$"},
                    "min_price": {"type": ["number", "null"]},
                    "max_price": {"type": ["number", "null"]}
                }
            },
            "apply_discount": {
                "type": "object",
                "required": ["type"],
                "properties": {
                    "type": {"const": "apply_discount"},
                    "product_code": {"type": ["string", "null"]},
                    "attribute_combination": {"type": ["object", "null"], "additionalProperties": {"type": "string"}},
                    "modifier_pct": {"type": "integer", "minimum": -100, "maximum": -1},
                    "min_price": {"type": ["number", "null"]},
                    "max_price": {"type": ["number", "null"]}
                }
            },
            "apply_surcharge": {
                "type": "object",
                "required": ["type"],
                "properties": {
                    "type": {"const": "apply_surcharge"},
                    "product_code": {"type": ["string", "null"]},
                    "attribute_combination": {"type": ["object", "null"], "additionalProperties": {"type": "string"}},
                    "modifier_pct": {"type": "integer", "minimum": 1, "maximum": 1000},
                    "min_price": {"type": ["number", "null"]},
                    "max_price": {"type": ["number", "null"]}
                }
            }
        }
    })
}

fn get_condition_schema(domain: &crate::RuleDomain) -> Value {
    match domain {
        crate::RuleDomain::Inventory => inventory_rule_schema()["$defs"]["condition"].clone(),
        crate::RuleDomain::Pricing => pricing_rule_schema()["$defs"]["condition"].clone(),
    }
}

fn get_action_schema(domain: &crate::RuleDomain) -> Value {
    match domain {
        crate::RuleDomain::Inventory => {
            inventory_rule_schema()["$defs"]["inventory_action"].clone()
        }
        crate::RuleDomain::Pricing => pricing_rule_schema()["$defs"]["pricing_action"].clone(),
    }
}

// Global validator instance
static VALIDATOR: OnceLock<RuleSchemaValidator> = OnceLock::new();

pub fn get_validator() -> &'static RuleSchemaValidator {
    VALIDATOR.get_or_init(|| {
        RuleSchemaValidator::new().expect("Failed to initialize rule schema validator")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RuleDomain, RuleScope};
    use chrono::Utc;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn valid_inventory_rule_passes() {
        let validator = get_validator();
        let rule = json!({
            "domain": "inventory",
            "name": "Open Flexible Fares",
            "priority": 100,
            "conditions": [{
                "field": {"cabin": {"value": "Y"}},
                "operator": "eq",
                "value": "Y"
            }, {
                "field": {"attribute_combination": {"attributes": {"refundable": "true", "fare_type": "flex"}}},
                "operator": "eq",
                "value": {"refundable": "true", "fare_type": "flex"}
            }],
            "actions": [{
                "type": "open_allocation",
                "cabin": "Y",
                "attribute_combination": {"refundable": "true", "fare_type": "flex"}
            }],
            "scope": "flight",
            "effective_from": "2027-01-01T00:00:00Z",
            "is_active": true
        });
        assert!(validator.validate(&RuleDomain::Inventory, &rule).is_ok());
    }

    #[test]
    fn invalid_inventory_rule_fails() {
        let validator = get_validator();
        let rule = json!({
            "domain": "inventory",
            "name": "Bad Rule",
            "priority": 100,
            "conditions": [],
            "actions": [{
                "type": "invalid_action",
                "cabin": "Y"
            }],
            "scope": "flight",
            "effective_from": "2027-01-01T00:00:00Z"
        });
        assert!(validator.validate(&RuleDomain::Inventory, &rule).is_err());
    }

    #[test]
    fn valid_pricing_rule_passes() {
        let validator = get_validator();
        let rule = json!({
            "domain": "pricing",
            "name": "Early Bird Discount",
            "priority": 200,
            "conditions": [{
                "field": {"advance_purchase": {"operator": "gt", "days": 30}},
                "operator": "gt",
                "value": 30
            }],
            "actions": [{
                "type": "apply_discount",
                "product_code": "ECON-FLEX",
                "modifier_pct": -15
            }],
            "scope": "network",
            "effective_from": "2027-01-01T00:00:00Z",
            "is_active": true
        });
        assert!(validator.validate(&RuleDomain::Pricing, &rule).is_ok());
    }
}
