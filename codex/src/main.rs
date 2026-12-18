mod content_coding;
mod control;
mod dialer;
mod image;
mod ipc;
mod request;
mod websocket;

use ai_gateway_connector_sdk::{ObservationInput, ObservationWire};
use content_coding::{ResponseContentCodings, UPSTREAM_ACCEPT_ENCODING, decode_response_body};
use futures_util::StreamExt;
use ipc::*;
use request::{Begin, Proxy, Request};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    env, fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::{
        UnixListener, UnixStream,
        unix::{ReadHalf, WriteHalf},
    },
    time::timeout,
};

const CONNECT: Duration = Duration::from_secs(10);
const IDLE: Duration = Duration::from_secs(120);
const MAX_BODY: usize = 32 * 1024 * 1024;
const OPERATIONS: [&str; 5] = [
    "images_edit",
    "responses",
    "web_search",
    "images_generation",
    "responses-ws",
];
#[derive(Default)]
struct Clients(Mutex<VecDeque<ClientEntry>>);
struct ClientEntry {
    proxy: Option<Proxy>,
    connect: Duration,
    client: Client,
}
impl Clients {
    fn get(&self, proxy: &Option<Proxy>, connect: Duration) -> Result<Client> {
        let mut clients = self.0.lock().map_err(|_| "unavailable")?;
        if let Some(entry) = clients
            .iter()
            .find(|e| &e.proxy == proxy && e.connect == connect)
        {
            return Ok(entry.client.clone());
        }
        let mut builder = Client::builder()
            .connect_timeout(connect)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .use_rustls_tls()
            .tls_built_in_webpki_certs(true)
            .no_proxy();
        if let Some(p) = proxy {
            let mut rule = reqwest::Proxy::all(p.url.clone()).map_err(|_| "invalid_proxy")?;
            if let (Some(u), Some(p)) = (&p.username, &p.password) {
                rule = rule.basic_auth(u, p);
            }
            builder = builder.proxy(rule);
        }
        let client = builder.build().map_err(|_| "invalid_transport")?;
        if clients.len() == 32 {
            clients.pop_front();
        }
        clients.push_back(ClientEntry {
            proxy: proxy.clone(),
            connect,
            client: client.clone(),
        });
        Ok(client)
    }
}

async fn http(mut request: Request, clients: &Clients, w: &mut WriteHalf<'_>) -> Result<()> {
    let client = clients.get(&request.proxy, request.connect)?;
    if request.zstd {
        let body = std::mem::take(&mut request.body);
        request.body =
            tokio::task::spawn_blocking(move || zstd::stream::encode_all(body.as_slice(), 3))
                .await
                .map_err(|_| "compression_failed")?
                .map_err(|_| "compression_failed")?;
        request
            .headers
            .insert("content-encoding", http::HeaderValue::from_static("zstd"));
    }
    let accept_encoding = if request.headers.contains_key(http::header::RANGE) {
        "identity"
    } else {
        UPSTREAM_ACCEPT_ENCODING
    };
    request.headers.insert(
        http::header::ACCEPT_ENCODING,
        http::HeaderValue::from_static(accept_encoding),
    );
    let response = timeout(
        request.header,
        client
            .post(request.target.clone())
            .headers(std::mem::take(&mut request.headers))
            .body(
                request
                    .image
                    .take()
                    .unwrap_or_else(|| std::mem::take(&mut request.body).into()),
            )
            .send(),
    )
    .await
    .map_err(|_| "header_timeout")?
    .map_err(|e| {
        if e.is_connect() {
            "connect_failed"
        } else {
            "dispatch_uncertain"
        }
    })?;
    let codings =
        ResponseContentCodings::parse(response.headers()).map_err(|_| "unsupported_encoding")?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter(|(k, _)| {
            !codings.is_encoded()
                || !matches!(
                    k.as_str(),
                    "content-length" | "content-encoding" | "accept-ranges"
                )
        })
        .map(|(k, v)| {
            v.to_str()
                .map(|v| (k.as_str(), v))
                .map_err(|_| "invalid_upstream_header")
        })
        .collect::<Result<Vec<_>>>()?;
    let sse = (response.status().is_success() && request.operation == "responses")
        || response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/event-stream"))
            });
    let mut observer = request.observer(
        if sse {
            ObservationWire::Sse
        } else {
            ObservationWire::Json
        },
        status,
    )?;
    json(w, HEAD, &json!({"status":status,"headers":headers})).await?;
    let mut stream = decode_response_body(response, &codings);
    while let Some(chunk) = timeout(request.idle, stream.next())
        .await
        .map_err(|_| "idle_timeout")?
    {
        let chunk = chunk.map_err(|_| "upstream_body")?;
        for data in chunk.chunks(MAX_DATA) {
            if let Some(facts) = observer.push(ObservationInput::Bytes(data)) {
                observation(w, facts).await?;
            }
            send(w, DATA, data).await?;
        }
    }
    if let Some(facts) = observer.push(ObservationInput::Eof) {
        observation(w, facts).await?;
    }
    send(w, END, &[]).await
}

async fn upload(r: &mut ReadHalf<'_>, metadata: &[u8]) -> Result<Request> {
    let begin: Begin = serde_json::from_slice(metadata).map_err(|_| INVALID)?;
    if begin.operation == "images_edit" {
        return image::upload(begin, r).await;
    }
    let mut body = Vec::new();
    loop {
        let (kind, chunk) = read(r).await?;
        match kind {
            BODY if !chunk.is_empty() && body.len() + chunk.len() <= MAX_BODY => body.extend(chunk),
            END_BODY if chunk.is_empty() => return begin.prepare(&body),
            _ => return Err(INVALID),
        }
    }
}

async fn serve(r: &mut ReadHalf<'_>, w: &mut WriteHalf<'_>, clients: &Clients) -> Result<()> {
    let (kind, data) = timeout(CONNECT, read(r))
        .await
        .map_err(|_| "hello_timeout")??;
    if kind == HELLO {
        if serde_json::from_slice::<Value>(&data).map_err(|_| INVALID)? != json!({"version":1}) {
            return Err("invalid_version");
        }
        return json(w, READY, &json!({"version":1,"operations":OPERATIONS})).await;
    }
    if kind == CONTROL {
        let result = tokio::select! {
            _ = r.read_u8() => return Err("dispatch_uncertain"),
            result = timeout(IDLE, control::run(&data, clients)) => result.map_err(|_| "control_timeout")??,
        };
        return json(w, CONTROL_RESULT, &result).await;
    }
    if kind != BEGIN {
        return Err(INVALID);
    }
    let request = timeout(IDLE, upload(r, &data))
        .await
        .map_err(|_| "upload_timeout")??;
    if request.operation == "responses-ws" {
        return websocket::run(request, r, w).await;
    }
    tokio::select! {
        _ = r.read_u8() => Err("dispatch_uncertain"),
        result = http(request, clients, w) => result,
    }
}

async fn handle(mut stream: UnixStream, clients: Arc<Clients>) {
    let (mut r, mut w) = stream.split();
    if let Err(code) = serve(&mut r, &mut w, &clients).await {
        let phase = match code {
            "compression_failed" | "invalid_frame" | "invalid_body" | "invalid_context"
            | "invalid_credential" | "invalid_headers" | "invalid_version" | "invalid_settings"
            | "invalid_target" | "invalid_proxy" | "invalid_multipart" | "spool_unavailable"
            | "upload_timeout" => "prepare",
            "connect_failed" | "ws_handshake_rejected" | "ws_unauthorized" => "connect",
            _ => "uncertain",
        };
        let _ = json(&mut w, ERROR, &json!({"phase":phase,"code":code})).await;
    }
}

#[tokio::main]
async fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some("--socket".as_ref()) {
        return Err(io::Error::other("expected --socket PATH"));
    }
    let socket = PathBuf::from(
        args.next()
            .ok_or_else(|| io::Error::other("missing socket"))?,
    );
    let directory = fs::symlink_metadata(
        socket
            .parent()
            .ok_or_else(|| io::Error::other("invalid socket"))?,
    )?;
    let uid = rustix::process::geteuid().as_raw();
    if args.next().is_some()
        || !socket.is_absolute()
        || !directory.is_dir()
        || directory.uid() != uid
        || directory.mode() & 0o077 != 0
    {
        return Err(io::Error::other("expected private socket directory"));
    }
    let parent = rustix::process::getppid().ok_or_else(|| io::Error::other("missing parent"))?;
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    let clients = Arc::new(Clients::default());
    let mut check = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = check.tick() => {
                if rustix::process::getppid() != Some(parent) {
                    return Ok(());
                }
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let peer = stream.peer_cred()?;
                if peer.uid() == uid && peer.pid() == Some(parent.as_raw_pid()) {
                    tokio::spawn(handle(stream, clients.clone()));
                }
            }
        }
    }
}
