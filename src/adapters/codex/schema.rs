//! Strict native output shapes; Rust validates the same fields and handoff guards.
use crate::core::workflow::Step;
use serde_json::{Value, json};
fn object(properties: Value) -> Value {
    let required: Vec<_> = properties
        .as_object()
        .expect("schema properties")
        .keys()
        .cloned()
        .collect();
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn string() -> Value {
    json!({"type":"string"})
}
fn strings() -> Value {
    json!({"type":"array","items":string()})
}
fn nullable(value: Value) -> Value {
    json!({"anyOf":[value,{"type":"null"}]})
}
fn verification() -> Value {
    object(
        json!({"checks":{"type":"array","items":object(json!({"command":string(),"working_directory":string(),"status":{"type":"string","enum":["passed","failed","not_run","unknown"]},"exit_code":{"type":["integer","null"]},"reason":string(),"evidence":strings()}))},"gaps":strings()}),
    )
}
pub(super) fn for_step(step: Step) -> Value {
    let result = match step {
        Step::Plan => object(
            json!({"plan":strings(),"acceptance_criteria":strings(),"exclusions":strings(),"verification_requirements":strings(),"assignment":string()}),
        ),
        Step::Implement => object(
            json!({"summary":string(),"files_changed":strings(),"verification":verification()}),
        ),
        Step::Review => object(
            json!({"verdict":{"type":"string","enum":["approved","changes_requested"]},"summary":string(),"findings":{"type":"array","items":object(json!({"id":string(),"description":string()}))},"verification":verification()}),
        ),
        Step::Assess => object(
            json!({"action":{"type":"string","enum":["revise","review_again","ready_for_human"]},"reason":string(),"instructions":nullable(string()),"review_execution_id":string(),"accepted_findings":strings(),"disputed_findings":{"type":"array","items":object(json!({"finding_id":string(),"rationale":string()}))}}),
        ),
    };
    object(
        json!({"status":{"type":"string","enum":["success","needs_intervention"]},"result":nullable(result),"intervention":nullable(object(json!({"reason":string(),"requested_information":string(),"verification":nullable(verification())})))}),
    )
}

pub(super) fn validate(step: Step, value: &Value) -> Result<(), String> {
    validate_value(&for_step(step), value)
}
fn validate_value(schema: &Value, value: &Value) -> Result<(), String> {
    if let Some(variants) = schema.get("anyOf").and_then(Value::as_array) {
        return if variants
            .iter()
            .any(|variant| validate_value(variant, value).is_ok())
        {
            Ok(())
        } else {
            Err("Role result does not match its nullable schema".into())
        };
    }
    let matches_type = |name: &str| match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "null" => value.is_null(),
        _ => false,
    };
    let valid_type = match &schema["type"] {
        Value::String(name) => matches_type(name),
        Value::Array(types) => types.iter().filter_map(Value::as_str).any(matches_type),
        _ => false,
    };
    if !valid_type {
        return Err("Role result field has the wrong schema type".into());
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.contains(value)
    {
        return Err("Role result field has an unsupported schema value".into());
    }
    if let Some(object) = value.as_object() {
        let properties = schema["properties"]
            .as_object()
            .ok_or("Object schema missing")?;
        if object.len() != properties.len() {
            return Err("Role result has missing or extra fields".into());
        }
        for (name, field_schema) in properties {
            validate_value(
                field_schema,
                object
                    .get(name)
                    .ok_or_else(|| format!("Required result field {name} missing"))?,
            )?;
        }
    }
    if let Some(array) = value.as_array() {
        for item in array {
            validate_value(&schema["items"], item)?;
        }
    }
    Ok(())
}
