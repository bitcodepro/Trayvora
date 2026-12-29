use serde::Serialize;
use serde_json::{json, Value};

const MAX_INPUT_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    pub request_id: String,
    pub tool_name: String,
    pub display_details: Value,
    #[serde(skip_serializing)]
    input: Value,
}

fn request_id(value: &Value) -> Option<&str> {
    if value.get("type")?.as_str()? != "control_request" {
        return None;
    }
    let id = value.get("request_id")?.as_str()?;
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return None;
    }
    Some(id)
}

/// Recognizes only Claude's can_use_tool control protocol, preserving exact validated input.
pub fn parse(value: &Value) -> Option<PermissionRequest> {
    let id = request_id(value)?;
    let request = value.get("request")?;
    if request.get("subtype")?.as_str()? != "can_use_tool" {
        return None;
    }
    let name = request.get("tool_name")?.as_str()?;
    if !name.starts_with("mcp__")
        || name.len() > 256
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
    {
        return None;
    }
    let input = request.get("input")?;
    if !input.is_object() {
        return None;
    }
    let encoded = serde_json::to_string(input).ok()?;
    if encoded.len() > MAX_INPUT_BYTES {
        return None;
    }
    let display_details = input.clone();
    Some(PermissionRequest {
        request_id: id.into(),
        tool_name: name.into(),
        display_details,
        input: input.clone(),
    })
}

pub fn answer(request: &PermissionRequest, allowed: bool) -> Value {
    let decision = if allowed {
        json!({"behavior":"allow","updatedInput":request.input})
    } else {
        json!({"behavior":"deny","message":"Permission was not granted for this tool call."})
    };
    json!({"type":"control_response","response":{
        "subtype":"success","request_id":request.request_id,"response":decision
    }})
}

/// Gives unsupported requests an explicit error. Non-control traffic has no response.
pub fn reject(value: &Value) -> Option<Value> {
    let id = request_id(value)?;
    if value.pointer("/request/subtype").and_then(Value::as_str) == Some("can_use_tool") {
        return Some(
            json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":{"behavior":"deny","message":"Permission was not granted for this tool call."}}}),
        );
    }
    Some(json!({"type":"control_response","response":{
        "subtype":"error","request_id":id,"error":"Unsupported or invalid host request"
    }}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_input_and_request_binding_survive_approval() {
        let input = json!({"command":"echo \"quoted\"","nested":{"value":[1,true,"Привет"]}});
        let request = parse(&json!({"type":"control_request","request_id":"request-7",
            "request":{"subtype":"can_use_tool","tool_name":"mcp__repository_tools__status","input":input}}))
        .unwrap();
        let allowed = answer(&request, true);
        assert_eq!(allowed["response"]["request_id"], "request-7");
        assert_eq!(allowed["response"]["response"]["updatedInput"], input);
        assert_eq!(allowed["response"]["response"]["behavior"], "allow");
        assert_eq!(
            answer(&request, false)["response"]["response"]["behavior"],
            "deny"
        );
        assert!(serde_json::to_value(&request)
            .unwrap()
            .get("input")
            .is_none());
    }

    #[test]
    fn malformed_and_unknown_requests_never_become_allow_decisions() {
        for value in [
            json!({"type":"control_request","request_id":"id","request":{"subtype":"unknown"}}),
            json!({"type":"control_request","request_id":"id","request":{"subtype":"can_use_tool","tool_name":"Bash","input":[]}}),
            json!({"type":"control_request","request_id":"id","request":{"subtype":"can_use_tool","tool_name":"bad\nname","input":{}}}),
        ] {
            assert!(parse(&value).is_none());
            let rejected = reject(&value).unwrap();
            assert_ne!(
                rejected
                    .pointer("/response/response/behavior")
                    .and_then(Value::as_str),
                Some("allow")
            );
        }
        assert!(reject(&json!({"type":"assistant"})).is_none());
    }
}
