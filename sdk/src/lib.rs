//! Codex protocol results, settings and response observers.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroize;

mod json;
mod observation;
mod websocket;
pub use observation::*;
pub use websocket::*;
mod response;
mod settings;
mod sse;
mod usage;
pub use json::*;
pub use response::*;
pub use settings::*;
pub use sse::*;
pub use usage::*;

pub const MAX_METADATA_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
pub struct PluginOutput {
    pub metadata: Value,
    pub body: Vec<u8>,
}

impl std::fmt::Debug for PluginOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginOutput")
            .field("metadata", &"[redacted]")
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// Erase owned JSON strings and keys before releasing the value. This cannot
/// erase borrowed inputs, independent clones, or previous serializer allocations.
pub fn zeroize_json(value: &mut Value) {
    match std::mem::take(value) {
        Value::String(mut text) => text.zeroize(),
        Value::Array(mut values) => {
            for value in &mut values {
                zeroize_json(value);
            }
        }
        Value::Object(values) => {
            for (mut key, mut value) in values {
                key.zeroize();
                zeroize_json(&mut value);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCallError {
    pub code: String,
    pub message: String,
}

impl PluginCallError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for PluginCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PluginCallError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_json_is_erased_and_output_debug_is_redacted() {
        let mut metadata = serde_json::json!({"secret-key": ["token-value", {"nested":"secret"}]});
        let output = PluginOutput {
            metadata: metadata.clone(),
            body: b"secret-body".to_vec(),
        };
        let debug = format!("{output:?}");
        assert!(!debug.contains("token-value"));
        assert!(!debug.contains("secret-body"));
        zeroize_json(&mut metadata);
        assert!(metadata.is_null());
    }
}
