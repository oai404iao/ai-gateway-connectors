use super::*;
use ObservationInput::{Bytes, Eof, WebSocket};

fn open(wire: ObservationWire) -> Box<dyn ResponseObserver> {
    let (operation, status) = match wire {
        ObservationWire::Json => ("chat_completion", 200),
        ObservationWire::Sse => ("responses", 200),
        ObservationWire::WebSocket => ("responses-ws", 101),
    };
    observer(ObserverStart {
        operation: operation.into(),
        interface: INTERFACE.into(),
        wire,
        status,
        capture_diagnostics: false,
    })
    .unwrap()
}

#[test]
fn split_json_and_sse_skip_large_payloads_and_nested_decoys() {
    let padding = [b'x'; 16384];
    for wire in [ObservationWire::Json, ObservationWire::Sse] {
        let mut session = open(wire);
        if wire == ObservationWire::Sse {
            session.push(Bytes(b"data: "));
        }
        session.push(Bytes(br#"{"hidden":{"bill":{"in":99,"out":88}},"pad":""#));
        for _ in 0..513 {
            assert!(session.push(Bytes(&padding)).is_none());
        }
        for byte in r#"","engine":"星","lane":"Priority","op":"seal","bill":{"in":0,"out":5}}"#
            .as_bytes()
            .chunks(1)
        {
            session.push(Bytes(byte));
        }
        let facts = session.push(Eof).unwrap();
        assert!(facts.validate());
        assert_eq!(facts.model.as_deref(), Some("星"));
        assert_eq!(facts.service_tier.as_deref(), Some("priority"));
        let usage = facts.usage.unwrap();
        assert_eq!((usage.input_tokens, usage.output_tokens), (0, 5));
        assert_eq!(
            facts.terminal,
            (wire == ObservationWire::Sse).then_some(TerminalOutcome::Completed)
        );
    }
}

#[test]
fn ticks_reconcile_once_and_stop_at_first_seal() {
    let stream = b":ping\r\ndata: {\"op\":\"tick\",\"n\":2}\r\n\r\ndata:{\"op\":\"tick\",\"n\":3}\n\ndata: {\"op\":\"seal\",\ndata: \"bill\":{\"in\":7,\"out\":5}}\n\ndata: {\"op\":\"fault\"}\n\n";
    for size in 1..=stream.len() {
        let mut s = open(ObservationWire::Sse);
        let mut last = None;
        for part in stream.chunks(size) {
            if let Some(facts) = s.push(Bytes(part)) {
                last = Some(facts.clone());
            }
        }
        let facts = last.unwrap();
        assert_eq!(facts.terminal, Some(TerminalOutcome::Completed));
        assert_eq!(facts.usage.unwrap().output_tokens, 5);
    }
}

#[test]
fn missing_or_inconsistent_seal_never_bills_ticks() {
    for seal in [
        "",
        "{",
        r#"{"op":"seal"}"#,
        r#"{"op":"seal","bill":{"in":7,"out":3}}"#,
        r#"{"op":"seal","bill":{"in":7,"out":3,"out":2}}"#,
    ] {
        let mut s = open(ObservationWire::Sse);
        s.push(Bytes(b"data: {\"op\":\"tick\",\"n\":2}\n\n"));
        if !seal.is_empty() {
            s.push(Bytes(format!("data: {seal}").as_bytes()));
        }
        let f = s.push(Eof).unwrap();
        assert_eq!(f.usage, None);
        assert_eq!(f.missing_terminal, seal.is_empty());
        assert_eq!(
            f.terminal,
            (!seal.is_empty()).then_some(TerminalOutcome::Failed)
        );
    }
}

#[test]
fn fault_and_invalid_meter_are_different() {
    let mut s = open(ObservationWire::Json);
    s.push(Bytes(br#"{"op":"fault","reason":"busy","detail":"later"}"#));
    let f = s.push(Eof).unwrap();
    assert_eq!(f.terminal, Some(TerminalOutcome::Failed));
    assert_eq!(
        f.error,
        Some(ResponseErrorDetails::from_message(Some("busy"), "later"))
    );
    let mut s = open(ObservationWire::Json);
    s.push(Bytes(br#"{"bill":{"in":-1,"out":3}}"#));
    let f = s.push(Eof).unwrap();
    assert!(f.usage_invalid && f.usage.is_none() && f.terminal.is_none());
}

#[test]
fn websocket_controls_are_message_local() {
    let mut s = open(ObservationWire::WebSocket);
    let created = s.push(WebSocket(br#"{"op":"born","rid":"r1"}"#)).unwrap();
    assert!(created.websocket.as_ref().unwrap().created);
    let ack = s.push(WebSocket(br#"{"op":"ack","rid":"r1"}"#)).unwrap();
    let event = ack.websocket.as_ref().unwrap();
    assert_eq!(event.control, Some(InterruptControl::Accepted));
    assert_eq!(event.response_id.as_deref(), Some("r1"));
    assert_eq!(ack.terminal, None);
    let done = s
        .push(WebSocket(
            br#"{"op":"closed","rid":"r1","bill":{"in":7,"out":5}}"#,
        ))
        .unwrap();
    assert!(done.validate() && done.websocket.as_ref().unwrap().completion);
    assert_eq!(done.terminal, Some(TerminalOutcome::Completed));
    assert_eq!(done.usage.unwrap().input_tokens, 7);
}
