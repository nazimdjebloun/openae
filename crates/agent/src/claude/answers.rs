use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::events::{FormValue, PermissionDecision};

/// Builds the `can_use_tool` allow/deny result payload for one decision.
pub fn permission_response_data(
    decision: PermissionDecision,
    original_input: &Value,
    suggestions: &[Value],
) -> Value {
    match decision {
        PermissionDecision::AllowOnce => json!({
            "behavior": "allow",
            "updatedInput": original_input
        }),
        PermissionDecision::AllowAlways => {
            let mut result = Map::new();
            result.insert("behavior".to_string(), json!("allow"));
            result.insert("updatedInput".to_string(), original_input.clone());
            let updates: Vec<Value> = suggestions
                .iter()
                .map(|suggestion| {
                    let mut suggestion = suggestion.clone();
                    if let Some(object) = suggestion.as_object_mut() {
                        object.insert("destination".to_string(), json!("session"));
                    }
                    suggestion
                })
                .collect();
            if !updates.is_empty() {
                result.insert("updatedPermissions".to_string(), json!(updates));
            }
            Value::Object(result)
        }
        PermissionDecision::Deny => json!({
            "behavior": "deny",
            "message": "User denied this action"
        }),
    }
}

/// Builds the `updatedInput` for an answered `AskUserQuestion` call.
pub fn answers_updated_input(
    original_questions: Value,
    answers: &BTreeMap<String, FormValue>,
) -> Value {
    let mut answer_map = Map::new();
    for (key, value) in answers {
        let text = match value {
            FormValue::Text(text) => text.clone(),
            FormValue::Bool(value) => value.to_string(),
            FormValue::Number(number) => number.to_string(),
            FormValue::Choices(choices) => choices.join(", "),
        };
        answer_map.insert(key.clone(), json!(text));
    }
    json!({
        "questions": original_questions,
        "answers": Value::Object(answer_map)
    })
}
