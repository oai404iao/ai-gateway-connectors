use super::{IDLE, MAX_BODY, dialer, ipc::*, request::Request, upload};
use ai_gateway_connector_sdk::{
    InterruptControl, ObservationInput, ObservationWire, inspect_websocket_event,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashSet;
use tokio::{
    net::unix::{ReadHalf, WriteHalf},
    time::timeout,
};
use tungstenite::{
    Message, extensions::compression::deflate::DeflateConfig, protocol::WebSocketConfig,
};

pub async fn run(mut req: Request, r: &mut ReadHalf<'_>, w: &mut WriteHalf<'_>) -> Result<()> {
    let mut config = WebSocketConfig::default()
        .read_buffer_size(64 * 1024)
        .write_buffer_size(32 * 1024)
        .max_write_buffer_size(MAX_BODY + 32 * 1024)
        .max_message_size(Some(MAX_BODY))
        .max_frame_size(Some(MAX_BODY));
    config.extensions.permessage_deflate = Some(DeflateConfig::default());
    let dial = dialer::connect(
        req.target.clone(),
        req.headers.clone(),
        req.proxy.as_ref(),
        req.connect,
        config,
        Some("x-codex-websocket-max-message-bytes"),
    );
    let (mut upstream, limit) = timeout(req.header, dial)
        .await
        .map_err(|_| "connect_failed")?
        .map_err(|e| match e {
            dialer::UpstreamWebSocketError::Http { status: 401 | 403 } => "ws_unauthorized",
            dialer::UpstreamWebSocketError::Http { .. } => "ws_handshake_rejected",
            _ => "connect_failed",
        })?;
    let mut previous = None;
    let mut pending = HashSet::<String>::new();
    loop {
        if req.body.len() > limit.unwrap_or(MAX_BODY) {
            return Err("message_too_large");
        }
        let input: Value = serde_json::from_slice(&req.body).map_err(|_| INVALID)?;
        if let Some(id) = input["previous_response_id"].as_str()
            && previous.as_deref() != Some(id)
        {
            return Err("previous_response_not_found");
        }
        let mut observer = req.observer(ObservationWire::WebSocket, 200)?;
        let text = String::from_utf8(std::mem::take(&mut req.body)).map_err(|_| INVALID)?;
        timeout(req.idle, upstream.send(Message::Text(text.into())))
            .await
            .map_err(|_| "write_timeout")?
            .map_err(|_| "dispatch_uncertain")?;
        json(w, HEAD, &json!({"status":101,"headers":[]})).await?;
        let mut created = None;
        let mut interrupted = false;
        let (kind, metadata) = {
            let mut command = Box::pin(read(r));
            loop {
                let message = tokio::select! {
                    command = &mut command => {
                        let (kind, bytes) = command.map_err(|_| "dispatch_uncertain")?;
                        if interrupted || kind != INTERRUPT {
                            return Err("invalid_interrupt");
                        }
                        let msg: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_interrupt")?;
                        if msg["type"] != "response.interrupt" || created.is_none()
                            || msg["response_id"].as_str() != created.as_deref()
                        {
                            return Err("invalid_interrupt");
                        }
                        let text = String::from_utf8(bytes).map_err(|_| "invalid_interrupt")?;
                        timeout(req.idle, upstream.send(Message::Text(text.into())))
                            .await.map_err(|_| "write_timeout")?.map_err(|_| "interrupt_failed")?;
                        let id=created.clone().ok_or("invalid_interrupt")?;
                        if pending.len()>=32 || !pending.insert(id){return Err("invalid_interrupt")}
                        interrupted = true;
                        None
                    }
                    message = timeout(req.idle, upstream.next()) => {
                        Some(message.map_err(|_| "idle_timeout")?.ok_or("ws_closed")?.map_err(|_| "ws_failed")?)
                    }
                };
                let text = match message {
                    None => {
                        drop(command);
                        command = Box::pin(read(r));
                        continue;
                    }
                    Some(Message::Text(text)) => text,
                    Some(Message::Ping(_) | Message::Pong(_)) => continue,
                    _ => return Err("ws_closed"),
                };
                let mut terminal = false;
                if let Some(facts) = observer.push(ObservationInput::WebSocket(text.as_bytes())) {
                    if let Some(event) = &facts.websocket {
                        if !event.parsed {
                            return Err("invalid_ws_event");
                        }
                        if matches!(
                            event.control,
                            Some(InterruptControl::Accepted | InterruptControl::Rejected)
                        ) {
                            let id = event.response_id.as_ref().ok_or("invalid_interrupt")?;
                            if !pending.remove(id) {
                                return Err("invalid_interrupt");
                            }
                        } else if event.control.is_none()
                            && event.response_id.as_ref().is_some_and(|id| {
                                pending.contains(id) && Some(id) != created.as_ref()
                            })
                        {
                            return Err("ambiguous_response_id");
                        }
                        if event.created {
                            created = event.response_id.clone();
                        }
                        if facts.terminal.is_some() {
                            if created.is_some()
                                && event.response_id.is_some()
                                && created != event.response_id
                            {
                                return Err("invalid_ws_event");
                            }
                            previous = event.response_id.clone();
                            terminal = true;
                        }
                    }
                    observation(w, facts).await?;
                }
                for chunk in text.as_bytes().chunks(MAX_DATA) {
                    send(w, DATA, chunk).await?;
                }
                send(w, EVENT_END, &[]).await?;
                if terminal {
                    break;
                }
            }
            send(w, END, &[]).await?;
            let deadline = tokio::time::sleep(IDLE);
            tokio::pin!(deadline);
            loop {
                let message = tokio::select! {
                    _ = &mut deadline => return Err("idle_timeout"),
                    next = &mut command => break next?,
                    message = upstream.next() => message.ok_or("ws_closed")?.map_err(|_|"ws_failed")?,
                };
                let text = match message {
                    Message::Text(text) => text,
                    Message::Ping(_) | Message::Pong(_) => continue,
                    _ => return Err("ws_closed"),
                };
                let event = inspect_websocket_event(text.as_bytes());
                match event.control {
                    Some(InterruptControl::Accepted | InterruptControl::Rejected) => {
                        if !event
                            .response_id
                            .as_ref()
                            .is_some_and(|id| pending.remove(id))
                        {
                            return Err("invalid_interrupt");
                        }
                    }
                    Some(InterruptControl::Metadata) => {}
                    _ => return Err("invalid_ws_event"),
                }
                for chunk in text.as_bytes().chunks(MAX_DATA) {
                    send(w, DATA, chunk).await?;
                }
                send(w, EVENT_END, &[]).await?;
            }
        };
        if kind != BEGIN {
            return Err(INVALID);
        }
        let next = timeout(IDLE, upload(r, &metadata))
            .await
            .map_err(|_| "upload_timeout")??;
        if next.operation != req.operation
            || next.target != req.target
            || next.proxy != req.proxy
            || next.credential != req.credential
            || next.headers != req.headers
        {
            return Err("binding_changed");
        }
        req = next;
    }
}
