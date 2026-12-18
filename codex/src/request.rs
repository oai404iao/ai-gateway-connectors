use crate::ipc::{INVALID, Result};
use ai_gateway_connector_codex::{dispatch, open_observer};
use ai_gateway_connector_sdk::{
    GeneralObserver, ObservationWire, ObserverStart, ResponseObserver, UsageFormat,
};
use http::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use url::Url;

#[derive(Deserialize, PartialEq, Eq, Hash, Clone)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    pub url: Url,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Begin {
    request_id: String,
    attempt: u32,
    pub operation: String,
    base_url: Url,
    access_token: String,
    metadata: Value,
    pub headers: Option<Vec<(String, String)>>,
    proxy: Option<Proxy>,
}
pub struct Request {
    pub operation: String,
    pub target: Url,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub image: Option<reqwest::Body>,
    pub proxy: Option<Proxy>,
    pub credential: String,
    pub connect: Duration,
    pub header: Duration,
    pub idle: Duration,
    pub zstd: bool,
    capture_diagnostics: bool,
}

impl Begin {
    pub fn prepare(self, body: &[u8]) -> Result<Request> {
        let mut meta = self.metadata;
        if meta["account_id"] == "" {
            meta["account_id"] = Value::Null;
        }
        let duration = |key: &str, default: Duration| -> Result<Duration> {
            if meta[key].is_null() {
                return Ok(default);
            }
            meta[key]
                .as_u64()
                .filter(|v| (1..=86_400_000).contains(v))
                .map(Duration::from_millis)
                .ok_or(INVALID)
        };
        let connect = duration("connect_ms", crate::CONNECT)?;
        let header = duration("header_ms", crate::IDLE)?;
        let idle = duration("idle_ms", crate::IDLE)?;
        let capture_diagnostics = match meta.get("capture_diagnostics") {
            None => false,
            Some(value) => value.as_bool().ok_or(INVALID)?,
        };
        let zstd = self.operation == "responses" && meta["compression"] == "zstd";
        let credential = meta["credential_id"]
            .as_str()
            .ok_or("invalid_credential")?
            .to_owned();
        if self.attempt == 0
            || self.access_token.trim().is_empty()
            || self.access_token.bytes().any(|b| !b.is_ascii_graphic())
        {
            return Err(INVALID);
        }
        let base = self.base_url;
        validate_base(&base)?;
        validate_proxy(&self.proxy)?;
        let input: Value = serde_json::from_slice(body).map_err(|_| "invalid_body")?;
        if !input.is_object() {
            return Err("invalid_body");
        }
        let ws = self.operation == "responses-ws";
        if ws && input["type"] != "response.create" {
            return Err("invalid_body");
        }
        let protocol = if ws {
            "websocket"
        } else if input["stream"] == true {
            "sse"
        } else {
            "non_stream"
        };
        let mut original = json!({});
        for (name, value) in self.headers.unwrap_or_default() {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| INVALID)?;
            if !original[name.as_str()].is_null() {
                return Err(INVALID);
            }
            original[name.as_str()] = json!(value);
        }
        meta["headers"] = original;
        meta["base_url"] = json!(base);
        meta["request_id"] = json!(self.request_id);
        meta["operation"] = json!(self.operation);
        meta["protocol"] = json!(protocol);
        meta["access_token"] = json!(self.access_token);
        meta["model"] = input["model"].clone();
        meta["service_tier"] = input["service_tier"].clone();
        if meta["settings"].is_null() {
            meta["settings"] = dispatch("settings.describe/v1", json!({}), &[])
                .map_err(|_| INVALID)?
                .metadata["defaults"]
                .take();
        }
        dispatch(
            "settings.compile/v1",
            json!({"schema_version":1,"values":meta["settings"]}),
            &[],
        )
        .map_err(|_| "invalid_settings")?;
        meta["request_context"] = dispatch("attempt.context", meta.clone(), &[])
            .map_err(|_| "invalid_context")?
            .metadata;
        let adapted = if self.operation == "images_edit" {
            body.to_vec()
        } else {
            dispatch("attempt.body", meta.clone(), body)
                .map_err(|_| "invalid_body")?
                .body
        };
        let output: Value = serde_json::from_slice(&adapted).map_err(|_| INVALID)?;
        for key in ["model", "service_tier"] {
            if input.get(key) != output.get(key) {
                return Err("invalid_body");
            }
        }
        let plan = dispatch("attempt.headers", meta.clone(), &[])
            .map_err(|_| "invalid_headers")?
            .metadata;
        let mut pairs = meta["headers"].as_object().ok_or(INVALID)?.clone();
        for key in plan["remove"].as_array().ok_or(INVALID)? {
            pairs.remove(key.as_str().ok_or(INVALID)?);
        }
        pairs.extend(plan["set"].as_object().ok_or(INVALID)?.clone());
        let mut headers = HeaderMap::new();
        for (k, v) in pairs {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| INVALID)?;
            if matches!(
                name.as_str(),
                "host"
                    | "connection"
                    | "transfer-encoding"
                    | "content-length"
                    | "proxy-authorization"
                    | "upgrade"
                    | "content-encoding"
            ) {
                return Err("invalid_headers");
            }
            let mut value =
                HeaderValue::from_str(v.as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
            if name == http::header::AUTHORIZATION {
                value.set_sensitive(true)
            }
            headers.insert(name, value);
        }
        let plan = dispatch("attempt.target", meta, &[]).map_err(|_| "invalid_target")?;
        let mut target =
            Url::parse(plan.metadata["url"].as_str().ok_or(INVALID)?).map_err(|_| INVALID)?;
        if target.origin() != base.origin() || target.fragment().is_some() {
            return Err("invalid_target");
        }
        if ws {
            target
                .set_scheme(if base.scheme() == "https" {
                    "wss"
                } else {
                    "ws"
                })
                .map_err(|_| INVALID)?;
        }
        Ok(Request {
            operation: self.operation,
            target,
            headers,
            body: adapted,
            image: None,
            proxy: self.proxy,
            credential,
            connect,
            header,
            idle,
            zstd,
            capture_diagnostics,
        })
    }
}

impl Request {
    pub fn observer(
        &self,
        wire: ObservationWire,
        status: u16,
    ) -> Result<Box<dyn ResponseObserver>> {
        let start = ObserverStart {
            operation: self.operation.clone(),
            interface: "codex.responses/v1".into(),
            wire,
            status,
            capture_diagnostics: self.capture_diagnostics,
        };
        if matches!(self.operation.as_str(), "responses" | "responses-ws") {
            open_observer(start).ok_or("observer_unavailable")
        } else {
            Ok(Box::new(GeneralObserver::new(
                UsageFormat::OpenAiResponses,
                start,
            )))
        }
    }
}

pub fn validate_base(base: &Url) -> Result<()> {
    let loopback = match base.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if !(base.scheme() == "https" || (base.scheme() == "http" && loopback))
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err("invalid_target");
    }
    Ok(())
}
pub fn validate_proxy(proxy: &Option<Proxy>) -> Result<()> {
    if let Some(p) = proxy
        && (!matches!(
            p.url.scheme(),
            "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
        ) || p.url.host_str().is_none()
            || !p.url.username().is_empty()
            || p.url.password().is_some()
            || p.username.is_some() != p.password.is_some())
    {
        return Err("invalid_proxy");
    }
    Ok(())
}
