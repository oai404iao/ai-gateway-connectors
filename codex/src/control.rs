use crate::{
    Clients,
    content_coding::{ResponseContentCodings, decode_response_body},
    ipc::{INVALID, Result},
    request::{Proxy, validate_base, validate_proxy},
};
use ai_gateway_connector_codex::dispatch;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    command: String,
    metadata: Value,
    proxy: Option<Proxy>,
}
fn call(command: &str, metadata: Value, body: &[u8]) -> Result<(Value, Vec<u8>)> {
    let mut out = dispatch(command, metadata, body).map_err(|_| "invalid_control")?;
    if command.starts_with("settings.") {
        return Ok((out.metadata, out.body));
    }
    if !out.metadata["protocol_error"].is_null() {
        return Err(if out.metadata["protocol_error"] == "RefreshTokenInvalid" {
            "refresh_token_invalid"
        } else {
            "control_failed"
        });
    }
    Ok((out.metadata["result"].take(), out.body))
}
pub async fn run(data: &[u8], clients: &Clients) -> Result<Value> {
    let Control {
        command,
        mut metadata,
        proxy,
    } = serde_json::from_slice(data).map_err(|_| INVALID)?;
    if !metadata.is_object() {
        return Err(INVALID);
    }
    let op = match command.as_str() {
        "settings.describe/v1"
        | "settings.validate/v1"
        | "settings.compile/v1"
        | "oauth.endpoints/v1"
        | "oauth.parse_callback/v1"
        | "parse_identity"
        | "parse_expiration" => return Ok(call(&command, metadata, &[])?.0),
        "oauth.exchange/v1" => "exchange",
        "oauth.refresh/v1" => "refresh",
        "models" | "quota" | "quota_reset" | "oauth.authorize_url/v1" => command.as_str(),
        _ => return Err("invalid_control"),
    };
    validate_proxy(&proxy)?;
    if metadata["settings"].is_null() {
        metadata["settings"] = call("settings.describe/v1", json!({}), &[])?.0["defaults"].take();
    }
    call(
        "settings.compile/v1",
        json!({"schema_version":1,"values":metadata["settings"]}),
        &[],
    )?;
    if metadata["endpoints"].is_null() {
        metadata["endpoints"] = call("oauth.endpoints/v1", json!({}), &[])?.0;
    }
    for key in ["issuer", "responses_base_url"] {
        let base =
            Url::parse(metadata["endpoints"][key].as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
        validate_base(&base)?;
    }
    if op == "oauth.authorize_url/v1" {
        return Ok(call(op, metadata, &[])?.0);
    }
    let (plan, body) = call(&format!("{op}_plan"), metadata, &[])?;
    let target = Url::parse(plan["url"].as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
    let client = clients.get(&proxy, crate::CONNECT)?;
    let mut request = match plan["method"].as_str() {
        Some("POST") => client.post(target).body(body),
        Some("GET") => client.get(target),
        _ => return Err(INVALID),
    };
    for (k, v) in plan["headers"].as_object().ok_or(INVALID)? {
        request = request.header(k, v.as_str().ok_or(INVALID)?)
    }
    let response = request.send().await.map_err(|_| "control_network")?;
    let status = response.status().as_u16();
    let codings =
        ResponseContentCodings::parse(response.headers()).map_err(|_| "unsupported_encoding")?;
    let mut stream = decode_response_body(response, &codings);
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "control_body")?;
        if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
            return Err("control_body");
        };
        bytes.extend(chunk);
    }
    Ok(call(&format!("{op}_parse"), json!({"status":status}), &bytes)?.0)
}
