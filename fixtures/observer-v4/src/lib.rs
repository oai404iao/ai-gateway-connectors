//! Local-only protocol 4 observer for a fictional upstream.

mod projection;

use ai_gateway_connector_sdk::{
    ATTEMPT_DESCRIBE, AttemptCapabilities, AttemptDescriptor, CanonicalUsage, ConnectorProtocol,
    InterruptControl, Observation, ObservationInput, ObservationPlan, ObservationWire,
    ObserverStart, PluginCallError, PluginManifest, PluginOutput, ProtocolCapability,
    ResponseErrorDetails, ResponseMode, ResponseObserver, TerminalOutcome, WebSocketEvent,
    export_observer, export_plugin, normalize_observed_service_tier,
};
use projection::Projection;
use serde_json::{Value, json};

const INTERFACE: &str = "fixture.seal/v1";
const OPERATIONS: [&str; 3] = ["chat_completion", "responses", "responses-ws"];

fn manifest() -> PluginManifest {
    PluginManifest {
        id: "observer-v4".into(),
        protocol_version: 4,
        version: env!("CARGO_PKG_VERSION").into(),
        operations: OPERATIONS.map(String::from).into(),
        commands: [
            ATTEMPT_DESCRIBE,
            "attempt.body",
            "attempt.headers",
            "attempt.target",
        ]
        .map(String::from)
        .into(),
    }
}

fn dispatch(command: &str, metadata: Value, body: &[u8]) -> Result<PluginOutput, PluginCallError> {
    let invalid = || PluginCallError::new("invalid_request", "Invalid fixture request");
    let op = metadata["operation"]
        .as_str()
        .filter(|op| OPERATIONS.contains(op))
        .ok_or_else(invalid)?;
    let mut output = PluginOutput {
        metadata: json!({}),
        body: Vec::new(),
    };
    match command {
        ATTEMPT_DESCRIBE => {
            let protocols: &[ConnectorProtocol] = if op == "responses-ws" {
                &[ConnectorProtocol::Websocket]
            } else {
                &[ConnectorProtocol::NonStream, ConnectorProtocol::Sse]
            };
            output.metadata = json!(AttemptDescriptor {
                capabilities: AttemptCapabilities {
                    preserves_affinity_on_failure: false,
                    successful_response_is_sse: false,
                    changes_request_body: false,
                    allows_automatic_retry: true,
                },
                protocols: protocols
                    .iter()
                    .map(|&protocol| ProtocolCapability {
                        protocol,
                        response: ResponseMode::Passthrough,
                    })
                    .collect(),
                observation: ObservationPlan::Native {
                    interface: INTERFACE.into()
                },
                auth_mode: Default::default(),
                websocket_limit_header: None,
                context_headers: vec![],
            });
        }
        "attempt.body" => output.body = body.to_vec(),
        "attempt.headers" => output.metadata = json!({"set":{}, "remove":[]}),
        "attempt.target" => {
            let base = metadata["base_url"]
                .as_str()
                .ok_or_else(invalid)?
                .trim_end_matches('/');
            let path = if op == "chat_completion" {
                "/v1/chat/completions"
            } else {
                "/v1/responses"
            };
            let mut url = format!("{base}{path}");
            if let Some(query) = metadata["query"].as_str() {
                url.push('?');
                url.push_str(query);
            }
            output.metadata = json!({"url":url});
        }
        _ => return Err(invalid()),
    }
    Ok(output)
}

fn observer(start: ObserverStart) -> Option<Box<dyn ResponseObserver>> {
    if start.interface != INTERFACE || !OPERATIONS.contains(&start.operation.as_str()) {
        return None;
    }
    Some(Box::new(SealObserver {
        wire: start.wire,
        facts: Observation::default(),
        document: Projection::default(),
        sse: Sse::default(),
        ticks: None,
    }))
}

export_plugin!(manifest, dispatch);
export_observer!(observer);

struct SealObserver {
    wire: ObservationWire,
    facts: Observation,
    document: Projection,
    sse: Sse,
    ticks: Option<i64>,
}

#[derive(Default)]
struct Sse {
    prefix: usize,
    ignored: bool,
    after_cr: bool,
}

impl Sse {
    fn feed(&mut self, mut part: &[u8], document: &mut Projection) -> bool {
        if std::mem::take(&mut self.after_cr) && part == b"\n" {
            return false;
        }
        self.after_cr = part.ends_with(b"\r");
        let ended = self.after_cr || part.ends_with(b"\n");
        if ended {
            part = &part[..part.len() - 1];
        }
        let empty = self.prefix == 0 && !self.ignored && part.is_empty();
        while !self.ignored && self.prefix < b"data:".len() && !part.is_empty() {
            self.ignored = part[0] != b"data:"[self.prefix];
            part = &part[1..];
            self.prefix += 1;
            if !self.ignored && self.prefix == b"data:".len() && !document.is_empty() {
                document.push(b"\n");
            }
        }
        if !self.ignored {
            document.push(part);
        }
        if ended {
            self.prefix = 0;
            self.ignored = false;
        }
        ended && empty && !document.is_empty()
    }
}

impl ResponseObserver for SealObserver {
    fn push(&mut self, input: ObservationInput<'_>) -> Option<&Observation> {
        if self.facts.terminal.is_some() {
            return None;
        }
        match input {
            ObservationInput::Bytes(bytes) if self.wire == ObservationWire::Sse => {
                let mut changed = false;
                for part in bytes.split_inclusive(|b| matches!(b, b'\n' | b'\r')) {
                    if self.sse.feed(part, &mut self.document) {
                        self.record();
                        changed = true;
                        if self.facts.terminal.is_some() {
                            break;
                        }
                    }
                }
                if !changed {
                    return None;
                }
            }
            ObservationInput::Bytes(bytes) => {
                self.document.push(bytes);
                return None;
            }
            ObservationInput::WebSocket(bytes) => {
                self.document.push(bytes);
                self.record();
            }
            ObservationInput::Eof => {
                if !self.document.is_empty() {
                    self.record();
                }
                self.facts.missing_terminal =
                    self.wire != ObservationWire::Json && self.facts.terminal.is_none();
            }
        }
        Some(&self.facts)
    }
}

fn count(v: &Value) -> Option<i64> {
    v.as_i64().filter(|&n| n >= 0)
}

fn bill(value: &Value) -> Option<CanonicalUsage> {
    Some(CanonicalUsage {
        input_tokens: count(&value["in"])?,
        output_tokens: count(&value["out"])?,
        cached_input_tokens: 0,
        cache_write_tokens: 0,
        reasoning_tokens: 0,
    })
}

impl SealObserver {
    fn record(&mut self) {
        let v = std::mem::take(&mut self.document).finish();
        let op = v["op"].as_str();
        let facts = &mut self.facts;
        if let Some(engine) = v["engine"].as_str() {
            facts.model = Some(engine.trim().to_owned());
        }
        if let Some(lane) = v["lane"].as_str().and_then(normalize_observed_service_tier) {
            facts.service_tier = Some(lane);
        }
        if self.wire == ObservationWire::WebSocket {
            facts.websocket = Some(WebSocketEvent {
                parsed: v.is_object(),
                created: op == Some("born"),
                metadata_only: op == Some("born"),
                completion: op == Some("closed"),
                control: (op == Some("ack")).then_some(InterruptControl::Accepted),
                response_id: v["rid"].as_str().map(str::to_owned),
                ..Default::default()
            });
        }
        match (self.wire, op) {
            (_, Some("fault")) => {
                facts.terminal = Some(TerminalOutcome::Failed);
                facts.error = Some(ResponseErrorDetails::from_message(
                    v["reason"].as_str(),
                    v["detail"].as_str().unwrap_or("fixture failure"),
                ));
            }
            (ObservationWire::Json, _) => {
                facts.usage = bill(&v["bill"]);
                facts.usage_invalid =
                    v.is_null() || (v.get("bill").is_some() && facts.usage.is_none());
            }
            (_, Some("tick")) => {
                self.ticks = count(&v["n"]).and_then(|n| self.ticks.unwrap_or(0).checked_add(n));
                facts.usage_invalid |= self.ticks.is_none();
            }
            (ObservationWire::Sse, Some("seal")) | (ObservationWire::WebSocket, Some("closed")) => {
                facts.usage = bill(&v["bill"]).filter(|u| {
                    !facts.usage_invalid && self.ticks.is_none_or(|n| n == u.output_tokens)
                });
                if facts.usage.is_some() {
                    facts.terminal = Some(TerminalOutcome::Completed);
                } else {
                    self.reject();
                }
            }
            _ if v.is_null() => self.reject(),
            _ => {}
        }
    }

    fn reject(&mut self) {
        self.facts.usage_invalid = true;
        self.facts.terminal = Some(TerminalOutcome::Failed);
        self.facts.error = Some(ResponseErrorDetails::from_message(
            Some("invalid_seal"),
            "Malformed fixture event or conflicting counters",
        ));
    }
}

#[cfg(test)]
mod tests;
