use ai_gateway_connector_sdk::{
    EventDisposition, GeneralObserver, InterruptControl, ObservationWire, ObserverStart,
    ResponseObserver, UsageFormat,
};
use serde::Deserialize;
use serde_json::Value;

pub(crate) const INTERFACE: &str = "codex.responses/v1";

pub(crate) fn open(start: ObserverStart) -> Option<Box<dyn ResponseObserver>> {
    if start.interface != INTERFACE
        || !matches!(
            (start.operation.as_str(), start.wire),
            ("responses", ObservationWire::Sse | ObservationWire::Json)
                | ("responses-ws", ObservationWire::WebSocket)
        )
    {
        return None;
    }
    Some(Box::new(
        GeneralObserver::new(UsageFormat::OpenAiResponses, start)
            .with_classifier(classify)
            .with_text_deltas()
            .with_websocket_controls(|kind| match kind {
                "codex.response.metadata" | "codex.rate_limits" => Some(InterruptControl::Metadata),
                _ => None,
            })
            .with_projection_keys(&[
                ("usage", "codex_rollout_budget_units"),
                ("response", "usage_metadata"),
                ("usage_metadata", "amount"),
                ("response", "end_turn"),
            ]),
    ))
}

fn classify(event: &Value, wire: ObservationWire) -> EventDisposition {
    use EventDisposition::{Failed, Ignore, Metadata};
    match event.get("type").and_then(Value::as_str) {
        Some("response.created" | "response.in_progress") => Metadata,
        Some("response.completed") => completion(event),
        Some("response.incomplete")
            if event
                .pointer("/response/incomplete_details/reason")
                .and_then(Value::as_str)
                == Some("interrupted") =>
        {
            completion(event)
        }
        Some("response.failed" | "response.incomplete") => Failed,
        Some("error") if terminal_error(event, wire) => Failed,
        _ => Ignore,
    }
}

fn completion(event: &Value) -> EventDisposition {
    match event.get("response") {
        None | Some(Value::Null) => EventDisposition::Ignore,
        Some(response) if CodexCompletion::deserialize(response).is_ok() => {
            EventDisposition::Complete
        }
        Some(_) => EventDisposition::Invalid,
    }
}

fn terminal_error(event: &Value, wire: ObservationWire) -> bool {
    let code = event.pointer("/error/code").and_then(Value::as_str);
    if code.is_some_and(codex_statusless_failure) {
        return true;
    }
    if wire != ObservationWire::WebSocket {
        return false;
    }
    matches!(
        code,
        Some("websocket_connection_limit_reached" | "previous_response_not_found")
    ) || event
        .get("status")
        .or_else(|| event.get("status_code"))
        .and_then(Value::as_u64)
        .is_some_and(|status| (100..600).contains(&status) && !(200..300).contains(&status))
}

// A malformed completion is a protocol failure even when its token totals are usable.
#[derive(Deserialize)]
#[allow(dead_code)]
struct CodexCompletion<'a> {
    id: &'a str,
    usage: Option<CodexCompletionUsage>,
    #[serde(borrow)]
    usage_metadata: Option<CodexUsageMetadata<'a>>,
    end_turn: Option<bool>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct CodexUsageMetadata<'a> {
    amount: Option<&'a str>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct CodexCompletionUsage {
    input_tokens: i64,
    input_tokens_details: Option<CodexInputTokensDetails>,
    output_tokens: i64,
    output_tokens_details: Option<CodexOutputTokensDetails>,
    total_tokens: Option<i64>,
    codex_rollout_budget_units: Option<serde_json::Number>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct CodexInputTokensDetails {
    cached_tokens: Option<i64>,
    cache_write_tokens: Option<i64>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct CodexOutputTokensDetails {
    reasoning_tokens: Option<i64>,
}

fn codex_statusless_failure(code: &str) -> bool {
    matches!(
        code,
        "policy_capacity_unavailable"
            | "server_is_overloaded"
            | "insufficient_quota"
            | "credit_balance_exhausted"
            | "usage_not_included"
            | "invalid_prompt"
            | "misalignment_policy_violation"
            | "api_key_spend_limit_exceeded"
            | "project_spend_limit_exceeded"
            | "organization_spend_limit_exceeded"
            | "inference_hook_denied"
            | "context_length_exceeded"
            | "invalid_access_program"
            | "unsupported_access_program"
            | "content_policy_violation"
            | "cyber_policy"
            | "bio_policy"
            | "access_program_not_enabled"
            | "budget_reached"
            | "audio_too_large"
            | "audio_too_short"
            | "invalid_audio"
            | "invalid_audio_data"
            | "invalid_audio_format"
            | "missing_audio_sample_rate"
            | "flex_unavailable"
            | "model_not_found"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_gateway_connector_sdk::{
        Observation, ObservationInput,
        ObservationWire::{Sse, WebSocket},
        TerminalOutcome::{Completed, Failed},
    };
    use serde_json::json;

    fn start(wire: ObservationWire) -> ObserverStart {
        ObserverStart {
            operation: if wire == WebSocket {
                "responses-ws"
            } else {
                "responses"
            }
            .into(),
            interface: INTERFACE.into(),
            status: if wire == WebSocket { 101 } else { 200 },
            wire,
            capture_diagnostics: false,
        }
    }

    fn push(
        observer: &mut dyn ResponseObserver,
        wire: ObservationWire,
        value: Value,
    ) -> Option<&Observation> {
        if wire == WebSocket {
            observer.push(ObservationInput::WebSocket(value.to_string().as_bytes()))
        } else {
            observer.push(ObservationInput::Bytes(
                format!("data: {value}\n\n").as_bytes(),
            ))
        }
    }

    #[test]
    fn only_the_declared_interface_and_transport_can_open_an_observer() {
        assert!(
            open(ObserverStart {
                interface: "other/v1".into(),
                ..start(Sse)
            })
            .is_none()
        );
        assert!(
            open(ObserverStart {
                wire: WebSocket,
                ..start(Sse)
            })
            .is_none()
        );
        assert!(
            open(ObserverStart {
                operation: "images_edit".into(),
                ..start(Sse)
            })
            .is_none()
        );
        assert!(
            open(ObserverStart {
                status: 403,
                ..start(ObservationWire::Json)
            })
            .is_some()
        );
    }

    #[test]
    fn only_terminal_events_supply_usage() {
        for wire in [Sse, WebSocket] {
            for (kind, error, reason, expected) in [
                ("response.failed", None, None, Failed),
                ("response.incomplete", None, Some("content_filter"), Failed),
                (
                    "response.incomplete",
                    None,
                    Some("max_output_tokens"),
                    Failed,
                ),
                ("response.incomplete", None, Some("interrupted"), Completed),
                ("response.completed", None, None, Completed),
                ("error", Some("api_key_spend_limit_exceeded"), None, Failed),
                ("error", Some("policy_capacity_unavailable"), None, Failed),
            ] {
                let mut observer = open(start(wire)).unwrap();
                for value in [
                    json!({"type":"response.cancelled","response":{"usage":{"input_tokens":88,"output_tokens":11}}}),
                    json!({"type":"error","error":{"code":"new_notification"},"usage":{"input_tokens":88,"output_tokens":11}}),
                    json!({"type":"response.completed"}),
                    json!({"type":"response.completed", "response":null}),
                ] {
                    if let Some(update) = push(&mut *observer, wire, value) {
                        assert!(update.usage.is_none());
                        assert!(update.terminal.is_none());
                        assert!(update.error.is_none());
                    }
                }
                let mut event = json!({"type":kind,"response":{"id":"r","incomplete_details":{"reason":reason},"usage":{"input_tokens":4,"output_tokens":3,"total_tokens":7}}});
                if let Some(code) = error {
                    event["error"] = json!({"code":code});
                }
                let result = push(&mut *observer, wire, event).unwrap();
                assert_eq!(result.terminal, Some(expected));
                assert_eq!(result.usage.unwrap().input_tokens, 4);
                assert_eq!(result.error.is_some(), expected == Failed);
            }
        }
    }

    #[test]
    fn wrapped_errors_are_terminal_only_on_websocket() {
        for event in [
            json!({"type":"error", "status":429}),
            json!({"type":"error", "status_code":404}),
            json!({"type":"error", "error":{"code":"websocket_connection_limit_reached"}}),
            json!({"type":"error", "error":{"code":"previous_response_not_found"}}),
        ] {
            for wire in [Sse, WebSocket] {
                let mut observer = open(start(wire)).unwrap();
                let terminal = push(&mut *observer, wire, event.clone()).and_then(|o| o.terminal);
                assert_eq!(terminal, (wire == WebSocket).then_some(Failed));
            }
        }
    }

    #[test]
    fn websocket_metadata_keeps_the_interrupt_id_without_charging() {
        let mut observer = open(start(WebSocket)).unwrap();
        for kind in ["codex.response.metadata", "codex.rate_limits"] {
            let update = push(
                &mut *observer,
                WebSocket,
                json!({"type":kind,"response_id":"r", "usage":{"input_tokens":2,"output_tokens":3}}),
            ).unwrap();
            assert!(update.validate());
            let event = update.websocket.as_ref().unwrap();
            assert_eq!(event.control, Some(InterruptControl::Metadata));
            assert_eq!(event.response_id.as_deref(), Some("r"));
            assert!(update.usage.is_none() && update.terminal.is_none());
        }
    }

    #[test]
    fn missing_id_fails_but_missing_usage_does_not() {
        for wire in [Sse, WebSocket] {
            for (response, expected) in [(json!({}), Failed), (json!({"id":"r"}), Completed)] {
                let mut observer = open(start(wire)).unwrap();
                let event = json!({"type":"response.completed", "response": response});
                let result = push(&mut *observer, wire, event).unwrap();
                assert_eq!(result.terminal, Some(expected));
                assert!(result.usage.is_none());
            }
        }
    }

    #[test]
    fn completion_validates_shape_independently_of_metering() {
        let usage = json!({"input_tokens":3,"output_tokens":1,"total_tokens":4});
        for kind in ["response.completed", "response.incomplete"] {
            for (fields, expected) in [
                (json!({"id":null,"usage":usage}), Failed),
                (json!({"usage":null,"end_turn":null}), Completed),
                (
                    json!({"usage":usage,"end_turn":false,"usage_metadata":{"amount":"0.1","metadata":[2]}}),
                    Completed,
                ),
                (
                    json!({"usage":{"input_tokens":3,"output_tokens":1}}),
                    Completed,
                ),
                (
                    json!({"usage":{"input_tokens":3,"output_tokens":1,"total_tokens":null,"input_tokens_details":{"cached_tokens":null,"cache_write_tokens":null},"output_tokens_details":{"reasoning_tokens":null}}}),
                    Completed,
                ),
                (
                    json!({"usage":{"input_tokens":3,"output_tokens":1,"total_tokens":"4"}}),
                    Failed,
                ),
                (
                    json!({"usage":{"input_tokens":3,"output_tokens":1,"total_tokens":4,"input_tokens_details":{}}}),
                    Completed,
                ),
                (
                    json!({"usage":{"input_tokens":3,"output_tokens":1,"total_tokens":4,"output_tokens_details":{"reasoning_tokens":false}}}),
                    Failed,
                ),
                (
                    json!({"usage":{"input_tokens":3,"output_tokens":1,"total_tokens":4,"codex_rollout_budget_units":"1"}}),
                    Failed,
                ),
                (json!({"usage":usage,"end_turn":"false"}), Failed),
                (
                    json!({"usage":usage,"usage_metadata":{"amount":0.1}}),
                    Failed,
                ),
            ] {
                let mut response = json!({"id":"r", "incomplete_details":{"reason":"interrupted"}});
                response
                    .as_object_mut()
                    .unwrap()
                    .extend(fields.as_object().unwrap().clone());
                let event = json!({"type":kind,"response":response});
                for wire in [Sse, WebSocket] {
                    let mut observer = open(start(wire)).unwrap();
                    let result = push(&mut *observer, wire, event.clone()).unwrap();
                    assert_eq!(result.terminal, Some(expected), "{event}");
                    if expected == Failed || fields["usage"].is_null() {
                        assert!(result.usage.is_none(), "{event}");
                    }
                }
            }
        }
    }

    #[test]
    fn metadata_survives_until_a_valid_terminal_override() {
        for wire in [Sse, WebSocket] {
            for (kind, early_tier, final_tier, expected, model) in [
                ("response.created", "priority", None, Some("priority"), None),
                ("response.created", "auto", Some("auto"), None, None),
                (
                    "response.in_progress",
                    "priority",
                    Some("auto"),
                    Some("priority"),
                    Some("snapshot-A"),
                ),
                (
                    "response.created",
                    "priority",
                    Some("default"),
                    Some("default"),
                    None,
                ),
                (
                    "response.created",
                    "priority",
                    Some("ultrafast"),
                    Some("ultrafast"),
                    Some("snapshot-B"),
                ),
            ] {
                let mut observer = open(start(wire)).unwrap();
                let event = json!({"type":kind,"response":{"id":"r","model":"early","service_tier":early_tier,"usage":{"input_tokens":999,"output_tokens":999}}});
                let first = push(&mut *observer, wire, event).unwrap();
                assert_eq!(first.model.as_deref(), Some("early"));
                assert!(first.terminal.is_none() && first.usage.is_none() && first.error.is_none());
                let event = json!({"type":"response.completed","response":{"id":"r","service_tier":final_tier,"model":model,"usage":{"input_tokens":10,"output_tokens":4}}});
                let result = push(&mut *observer, wire, event).unwrap();
                assert_eq!(result.terminal, Some(Completed));
                assert_eq!(result.service_tier.as_deref(), expected);
                assert_eq!(result.model.as_deref(), Some(model.unwrap_or("early")));
                assert_eq!(result.usage.unwrap().input_tokens, 10);
            }
        }
    }

    #[test]
    fn sse_requires_a_payload_terminal_not_an_event_name_or_sentinel() {
        let mut observer = open(start(Sse)).unwrap();
        for input in [
            b"data: [DONE]\n\n".as_slice(),
            b"event: response.completed\ndata: {}\n\n",
            b"data: {\"type\":\"response.created\",\"output\":[{\"type\":\"response.completed\"}]}\n\n",
        ] {
            let update = observer.push(ObservationInput::Bytes(input));
            assert!(update.is_none_or(|o| o.terminal.is_none()));
        }
        let event = json!({"type":"response.completed","response":{"id":"final"}});
        let result = push(&mut *observer, Sse, event).unwrap();
        assert_eq!(result.terminal, Some(Completed));
        assert!(result.usage.is_none());
    }

    #[test]
    fn oversized_usage_preserves_validation_and_counters() {
        let padding = [b'x'; 65536];
        for (total, extra, expected) in [
            ("8", "", Completed),
            ("null", "", Completed),
            ("\"bad\"", "", Failed),
            ("8", r#", "codex_rollout_budget_units":"1""#, Failed),
        ] {
            let mut observer = open(start(Sse)).unwrap();
            observer.push(ObservationInput::Bytes(
                br#"data: {"response":{"id":"r","end_turn":true,"usage":{"other":""#,
            ));
            for _ in 0..129 {
                observer.push(ObservationInput::Bytes(&padding));
            }
            let tail = format!(
                r#"","input_tokens":6,"output_tokens":2,"total_tokens":{total}{extra},"input_tokens_details":{{"cached_tokens":4}},"output_tokens_details":{{"reasoning_tokens":1}}}}}},"type":"response.completed"}}"#
            );
            observer.push(ObservationInput::Bytes(tail.as_bytes()));
            let result = observer.push(ObservationInput::Bytes(b"\n\n")).unwrap();
            assert_eq!(result.terminal, Some(expected));
            if expected == Completed {
                let usage = result.usage.unwrap();
                assert_eq!((usage.input_tokens, usage.output_tokens), (6, 2));
                assert_eq!((usage.cached_input_tokens, usage.reasoning_tokens), (4, 1));
            } else {
                assert!(result.usage.is_none());
            }
        }
    }
}
