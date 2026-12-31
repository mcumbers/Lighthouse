//! The plugin wire protocol: JSON-RPC 2.0, one message per line on the plugin's stdin and
//! stdout. Plugins log to stderr. See docs/plugins.md for the full description.
//!
//! | Direction | Method | Kind | Params |
//! |---|---|---|---|
//! | host → plugin | `initialize` | request | `{ lighthouse, protocol, settings }` |
//! | host → plugin | `binding.added` | notification | `{ binding, action, control, settings }` |
//! | host → plugin | `binding.removed`, `binding.visible`, `binding.hidden` | notification | `{ binding }` |
//! | host → plugin | `press`, `release` | notification | `{ binding }` |
//! | host → plugin | `turn` | request (the reply is the ack) | `{ binding, delta }` |
//! | host → plugin | `select` | notification | `{ binding, value }` |
//! | host → plugin | `options` | request | `{ action, field, settings }` → `[{ value, label }]` |
//! | host → plugin | `shutdown` | request | `{}` |
//! | plugin → host | `feedback` | notification | `{ binding, value?, label?, text?, active?, colour?, list?, data? }` |
//! | plugin → host | `status` | notification | `{ connected, message? }` |
//! | plugin → host | `wake` | notification | `{}` |
//! | plugin → host | `keep_awake` | notification | `{ reason, on }` |
//! | plugin → host | `data` | notification | `{ values: { key: value or null } }` |

use crate::feedback::Feedback;
use crate::manifest::Slot;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

/// The protocol version this build speaks. `plugin.json` must declare the same.
pub const PROTOCOL: u32 = 1;

pub mod method {
    pub const INITIALIZE: &str = "initialize";
    pub const BINDING_ADDED: &str = "binding.added";
    pub const BINDING_REMOVED: &str = "binding.removed";
    pub const BINDING_VISIBLE: &str = "binding.visible";
    pub const BINDING_HIDDEN: &str = "binding.hidden";
    pub const PRESS: &str = "press";
    pub const RELEASE: &str = "release";
    pub const TURN: &str = "turn";
    pub const SELECT: &str = "select";
    pub const OPTIONS: &str = "options";
    pub const SHUTDOWN: &str = "shutdown";

    pub const FEEDBACK: &str = "feedback";
    pub const STATUS: &str = "status";
    pub const WAKE: &str = "wake";
    pub const KEEP_AWAKE: &str = "keep_awake";
    pub const DATA: &str = "data";
}

/// JSON-RPC error codes used here.
pub mod code {
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    /// The plugin failed to do what was asked (e.g. its service is unreachable).
    pub const FAILED: i64 = -32000;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

/// One line of the protocol, in either direction.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Request { id: Json, method: String, params: Json },
    Notification { method: String, params: Json },
    Response { id: Json, result: Result<Json, RpcError> },
}

impl Message {
    pub fn request(id: u64, method: &str, params: Json) -> Self {
        Message::Request { id: json!(id), method: method.into(), params }
    }

    pub fn notification(method: &str, params: Json) -> Self {
        Message::Notification { method: method.into(), params }
    }

    pub fn parse(line: &str) -> Result<Self, String> {
        let v: Json = serde_json::from_str(line).map_err(|e| format!("not JSON: {e}"))?;
        let obj = v.as_object().ok_or("not a JSON object")?;
        let params = obj.get("params").cloned().unwrap_or(Json::Null);
        match (obj.get("method").and_then(|m| m.as_str()), obj.get("id")) {
            (Some(method), Some(id)) if !id.is_null() => {
                Ok(Message::Request { id: id.clone(), method: method.into(), params })
            }
            (Some(method), _) => Ok(Message::Notification { method: method.into(), params }),
            (None, Some(id)) => {
                let result = match obj.get("error") {
                    Some(e) => Err(serde_json::from_value(e.clone()).unwrap_or(RpcError {
                        code: code::FAILED,
                        message: e.to_string(),
                    })),
                    None => Ok(obj.get("result").cloned().unwrap_or(Json::Null)),
                };
                Ok(Message::Response { id: id.clone(), result })
            }
            (None, None) => Err("neither a request, a notification nor a response".into()),
        }
    }

    /// The message as one line, without the trailing newline.
    pub fn to_line(&self) -> String {
        let v = match self {
            Message::Request { id, method, params } => json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
            Message::Notification { method, params } => json!({ "jsonrpc": "2.0", "method": method, "params": params }),
            Message::Response { id, result: Ok(r) } => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Message::Response { id, result: Err(e) } => json!({ "jsonrpc": "2.0", "id": id, "error": e }),
        };
        v.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitializeParams {
    /// The Lighthouse version.
    pub lighthouse: String,
    pub protocol: u32,
    /// The module-wide settings from the plugin's settings form, secrets included.
    pub settings: Json,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindingAddedParams {
    pub binding: String,
    pub action: String,
    pub control: Slot,
    pub settings: Json,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindingParams {
    pub binding: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnParams {
    pub binding: String,
    pub delta: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectParams {
    pub binding: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionsParams {
    pub action: String,
    pub field: String,
    /// The binding's settings as currently entered, for choices that depend on another field.
    #[serde(default)]
    pub settings: Json,
}

/// One choice: for a `"options": "dynamic"` select field, or in a list action's list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionItem {
    pub value: String,
    pub label: String,
}

impl OptionItem {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        OptionItem { value: value.into(), label: label.into() }
    }
}

impl<S: Into<String>> From<S> for OptionItem {
    fn from(s: S) -> Self {
        let s = s.into();
        OptionItem { value: s.clone(), label: s }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedbackParams {
    pub binding: String,
    #[serde(flatten)]
    pub feedback: Feedback,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatusParams {
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeepAwakeParams {
    pub reason: String,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataParams {
    pub values: std::collections::BTreeMap<String, Json>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_each_kind() {
        for m in [
            Message::request(7, "turn", json!({ "binding": "c0.dial.knob", "delta": 3 })),
            Message::notification("press", json!({ "binding": "c0.button.press" })),
            Message::Response { id: json!(7), result: Ok(json!({})) },
            Message::Response { id: json!(8), result: Err(RpcError { code: -32601, message: "nope".into() }) },
        ] {
            assert_eq!(Message::parse(&m.to_line()).unwrap(), m);
        }
    }

    #[test]
    fn feedback_params_are_flat() {
        let m = Message::parse(r##"{"jsonrpc":"2.0","method":"feedback","params":{"binding":"b","value":46,"colour":"#ff0000"}}"##).unwrap();
        let Message::Notification { params, .. } = m else { panic!() };
        let p: FeedbackParams = serde_json::from_value(params).unwrap();
        assert_eq!(p.binding, "b");
        assert_eq!(p.feedback.value, Some(46.0));
        assert!(p.feedback.colour.is_some());
    }

    #[test]
    fn rejects_garbage() {
        assert!(Message::parse("hello").is_err());
        assert!(Message::parse("{}").is_err());
    }
}
