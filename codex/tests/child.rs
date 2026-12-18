use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::UnixStream,
    },
    path::PathBuf,
    process::{Child, Command},
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::Duration,
};

struct Process {
    child: Child,
    path: PathBuf,
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(self.path.parent().unwrap());
    }
}
const WAIT: Duration = Duration::from_secs(4);
impl Process {
    fn start() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = env::temp_dir().join(format!(
            "ipc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let path = dir.join("child");
        let executable = env::var_os("CODEX_TEST_EXECUTABLE")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_codex-connector").into());
        let child = Command::new(executable)
            .arg("--socket")
            .arg(&path)
            .spawn()
            .unwrap();
        let mut p = Self { child, path };
        for _ in 0..200 {
            if fs::metadata(&p.path).is_ok_and(|s| s.permissions().mode() & 0o777 == 0o600) {
                return p;
            }
            assert!(p.child.try_wait().unwrap().is_none());
            thread::sleep(Duration::from_millis(10));
        }
        panic!("startup timeout")
    }
    fn connect(&self) -> UnixStream {
        let s = UnixStream::connect(&self.path).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        s.set_write_timeout(Some(WAIT)).unwrap();
        s
    }
}
fn send(s: &mut UnixStream, k: u8, b: &[u8]) {
    s.write_all(&((b.len() + 1) as u32).to_be_bytes()).unwrap();
    s.write_all(&[k]).unwrap();
    s.write_all(b).unwrap();
}
fn read(s: &mut UnixStream) -> (u8, Vec<u8>) {
    let mut h = [0; 5];
    s.read_exact(&mut h).unwrap();
    let n = u32::from_be_bytes(h[..4].try_into().unwrap());
    assert!((1..=262145).contains(&n));
    let mut b = vec![0; n as usize - 1];
    s.read_exact(&mut b).unwrap();
    (h[4], b)
}
fn expect(s: &mut UnixStream, k: u8) -> Vec<u8> {
    let (kind, b) = read(s);
    assert_eq!(kind, k, "{}", String::from_utf8_lossy(&b));
    b
}
fn begin(s: &mut UnixStream, base: &str, op: &str, body: Value) {
    begin_capture(s, base, op, body, false);
}
fn begin_capture(s: &mut UnixStream, base: &str, op: &str, body: Value, capture: bool) {
    let m = json!({"request_id":"22222222-2222-4222-8222-222222222222","attempt":1,"operation":op,"base_url":base,"access_token":"mock-token","metadata":{"capture_diagnostics":capture,"credential_id":"11111111-1111-4111-8111-111111111111"},"headers":[["x-forbidden","private"],["session-id","session"]]});
    send(s, 3, m.to_string().as_bytes());
    send(s, 4, body.to_string().as_bytes());
    send(s, 5, &[])
}
#[test]
fn handshake_rejects_invalid_frames_and_plaintext_non_loopback() {
    let child = Process::start();
    let mut s = child.connect();
    send(&mut s, 1, br#"{"version":2}"#);
    expect(&mut s, 10);
    let mut s = child.connect();
    s.write_all(&[255, 255, 255, 255, 3]).unwrap();
    expect(&mut s, 10);
    let mut s = child.connect();
    begin(
        &mut s,
        "http://example.invalid",
        "responses",
        json!({"model":"m","stream":true}),
    );
    let err = expect(&mut s, 10);
    assert_eq!(
        serde_json::from_slice::<Value>(&err).unwrap(),
        json!({"code":"invalid_target","phase":"prepare"})
    );
    let mut s = child.connect();
    send(&mut s, 1, br#"{"version":1}"#);
    let ready: Value = serde_json::from_slice(&expect(&mut s, 2)).unwrap();
    assert_eq!(ready["version"], 1);
    let mut operations: Vec<String> = serde_json::from_value(ready["operations"].clone()).unwrap();
    operations.sort();
    assert_eq!(
        operations,
        [
            "images_edit",
            "images_generation",
            "responses",
            "responses-ws",
            "web_search"
        ]
    );
}
fn listener() -> (TcpListener, String) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", l.local_addr().unwrap());
    (l, base)
}
#[test]
fn response_stream_is_observed_before_forwarding_and_upstream_is_reused() {
    const DATA: &str = "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"usage\":{\"input_tokens\":7,\"output_tokens\":3}}}\n\n";
    let child = Process::start();
    let (l, base) = listener();
    let server = thread::spawn(move || {
        let (mut conn, _) = l.accept().unwrap();
        conn.set_read_timeout(Some(WAIT)).unwrap();
        let mut r = BufReader::new(conn.try_clone().unwrap());
        for _ in 0..2 {
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(r.read_line(&mut headers).unwrap(), 0)
            }
            assert!(headers.starts_with("POST /api/responses HTTP/1.1"));
            assert!(headers.contains("authorization: Bearer mock-token"));
            assert!(!headers.contains("x-forbidden"));
            let size = headers
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut buf = vec![0; size];
            r.read_exact(&mut buf).unwrap();
            let value: Value = serde_json::from_slice(&buf).unwrap();
            assert_eq!(value["store"], false);
            assert_eq!(value["model"], "m");
            write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{DATA}",DATA.len()).unwrap();
        }
    });
    for capture in [false, true] {
        let mut s = child.connect();
        begin_capture(
            &mut s,
            &base,
            "responses",
            json!({"model":"m","stream":true,"store":true}),
            capture,
        );
        expect(&mut s, 6);
        let mut data = Vec::new();
        let mut terminal = false;
        loop {
            let (k, b) = read(&mut s);
            match k {
                7 => {
                    let v: Value = serde_json::from_slice(&b).unwrap();
                    if v["terminal"] == "completed" {
                        assert_eq!(v["usage"]["input_tokens"], 7);
                        assert_eq!(v["terminal_frame"].is_string(), capture);
                        assert_eq!(v["raw_usage"].is_object(), capture);
                        terminal = true
                    }
                }
                8 => {
                    data.extend(b);
                    if data.len() == DATA.len() {
                        assert!(terminal)
                    }
                }
                9 => break,
                _ => panic!("unexpected {k}"),
            }
        }
        assert_eq!(data, DATA.as_bytes());
    }
    server.join().unwrap();
}
#[test]
fn websocket_distinguishes_connection_failure_from_http_rejection() {
    let child = Process::start();
    let (l, base) = listener();
    let server = thread::spawn(move || {
        let (mut c, _) = l.accept().unwrap();
        c.set_read_timeout(Some(WAIT)).unwrap();
        for line in BufReader::new(&c).lines() {
            if line.unwrap().is_empty() {
                break;
            }
        }
        c.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
    });
    let attempt = |code| {
        let mut s = child.connect();
        begin(
            &mut s,
            &base,
            "responses-ws",
            json!({"type":"response.create","model":"m"}),
        );
        let err: Value = serde_json::from_slice(&expect(&mut s, 10)).unwrap();
        assert_eq!(err, json!({"phase":"connect","code":code}));
    };
    attempt("ws_handshake_rejected");
    server.join().unwrap();
    attempt("connect_failed");
}

#[test]
fn websocket_two_creates_use_one_upgrade() {
    let child = Process::start();
    let (l, base) = listener();
    let server = thread::spawn(move || {
        let (c, _) = l.accept().unwrap();
        c.set_read_timeout(Some(WAIT)).unwrap();
        let mut config = tungstenite::protocol::WebSocketConfig::default();
        config.extensions.permessage_deflate =
            Some(tungstenite::extensions::compression::deflate::DeflateConfig::default());
        let mut ws = tungstenite::accept_with_config(c, Some(config)).unwrap();
        for id in ["r1", "r2"] {
            assert!(
                ws.read()
                    .unwrap()
                    .into_text()
                    .unwrap()
                    .contains("response.create")
            );
            ws.send(tungstenite::Message::Text(
                json!({"type":"response.completed","response":{"id":id}})
                    .to_string()
                    .into(),
            ))
            .unwrap();
        }
    });
    let mut s = child.connect();
    for id in ["r1", "r2"] {
        let mut body = json!({"type":"response.create","model":"m"});
        if id == "r2" {
            body["previous_response_id"] = json!("r1")
        };
        begin(&mut s, &base, "responses-ws", body);
        expect(&mut s, 6);
        let obs: Value = serde_json::from_slice(&expect(&mut s, 7)).unwrap();
        assert_eq!(obs["websocket"]["response_id"], id);
        expect(&mut s, 8);
        expect(&mut s, 11);
        expect(&mut s, 9);
    }
    server.join().unwrap();
}

#[test]
fn cancelling_after_first_chunk_closes_the_incomplete_upstream() {
    let child = Process::start();
    let (l, base) = listener();
    let mut s = child.connect();
    begin(
        &mut s,
        &base,
        "responses",
        json!({"model":"m","stream":true}),
    );
    let (mut c, _) = l.accept().unwrap();
    c.set_read_timeout(Some(WAIT)).unwrap();
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert_ne!(r.read_line(&mut head).unwrap(), 0)
    }
    let n = head
        .lines()
        .find_map(|s| s.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    r.read_exact(&mut vec![0; n]).unwrap();
    c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 5000\r\n\r\n: heartbeat\n\n").unwrap();
    expect(&mut s, 6);
    assert_eq!(expect(&mut s, 8), b": heartbeat\n\n");
    drop(s);
    assert_eq!(r.read(&mut [0; 1]).unwrap(), 0);
}
#[test]
fn https_starts_with_tls_not_plaintext_or_credentials() {
    let child = Process::start();
    let (l, base) = listener();
    let mut s = child.connect();
    begin(
        &mut s,
        &base.replace("http:", "https:"),
        "responses",
        json!({"model":"m","stream":true}),
    );
    let (mut c, _) = l.accept().unwrap();
    c.set_read_timeout(Some(WAIT)).unwrap();
    let mut record = [0; 5];
    c.read_exact(&mut record).unwrap();
    assert_eq!(&record[..2], &[22, 3]);
    let n = u16::from_be_bytes([record[3], record[4]]) as usize;
    let mut hello = vec![0; n];
    c.read_exact(&mut hello).unwrap();
    assert_eq!(hello[0], 1);
    assert!(!String::from_utf8_lossy(&hello).contains("mock-token"));
    drop(c);
    expect(&mut s, 10);
}

fn control(p: &Process, command: &str, metadata: Value) -> Value {
    let mut s = p.connect();
    send(
        &mut s,
        13,
        json!({"command":command,"metadata":metadata})
            .to_string()
            .as_bytes(),
    );
    serde_json::from_slice(&expect(&mut s, 14)).unwrap()
}

fn accept_request(l: TcpListener) -> (std::net::TcpStream, String, Vec<u8>) {
    let (c, _) = l.accept().unwrap();
    c.set_read_timeout(Some(WAIT)).unwrap();
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert_ne!(r.read_line(&mut head).unwrap(), 0)
    }
    let n = head
        .lines()
        .find_map(|s| s.strip_prefix("content-length: "))
        .map_or(0, |n| n.parse().unwrap());
    let mut b = vec![0; n];
    r.read_exact(&mut b).unwrap();
    (c, head, b)
}

#[test]
fn oauth_controls_build_pkce_url_and_validate_callback_without_network() {
    let p = Process::start();
    let endpoints = control(&p, "oauth.endpoints/v1", json!({}));
    assert_eq!(endpoints["issuer"], "https://auth.openai.com/");
    let authorize = control(
        &p,
        "oauth.authorize_url/v1",
        json!({"state":"state","challenge":"challenge"}),
    );
    let url = url::Url::parse(authorize.as_str().unwrap()).unwrap();
    let params = url
        .query_pairs()
        .collect::<std::collections::HashMap<_, _>>();
    assert_eq!(params["state"], "state");
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params["code_challenge"], "challenge");
    let callback = control(
        &p,
        "oauth.parse_callback/v1",
        json!({"url":"http://localhost:1455/auth/callback?code=synthetic&state=state"}),
    );
    assert_eq!(callback, json!({"state":"state","code":"synthetic"}));
}

#[test]
fn control_uses_settings_and_refreshes_only_against_mock_issuer() {
    let p = Process::start();
    let settings = control(&p, "settings.describe/v1", json!({}));
    let compiled = control(
        &p,
        "settings.compile/v1",
        json!({"values":settings["defaults"],"schema_version":1}),
    );
    assert_eq!(compiled["config"], settings["defaults"]);
    let (l, base) = listener();
    let server = thread::spawn(move || {
        let (mut c, head, b) = accept_request(l);
        assert!(head.starts_with("POST /oauth/token HTTP/1.1"));
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["refresh_token"], "synthetic");
        let result = r#"{"access_token":"mock-new"}"#;
        write!(
            c,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{result}",
            result.len()
        )
        .unwrap();
    });
    let tokens = control(
        &p,
        "oauth.refresh/v1",
        json!({"refresh_token":"synthetic","endpoints":{"issuer":base,"responses_base_url":base}}),
    );
    assert_eq!(tokens["access_token"], "mock-new");
    server.join().unwrap();
}

#[test]
fn multipart_becomes_json_base64_and_zstd_response_is_decoded() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let p = Process::start();
    let (l, base) = listener();
    let mut s = p.connect();
    let m = json!({"request_id":"22222222-2222-4222-8222-222222222222","attempt":1,"operation":"images_edit","base_url":base,"access_token":"mock-token","metadata":{"credential_id":"11111111-1111-4111-8111-111111111111"},"headers":[["Content-Type","multipart/form-data; boundary=\"mock\""]]});
    send(&mut s, 3, m.to_string().as_bytes());
    let mut b=b"--mock\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nm\r\n--mock\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\np\r\n--mock\r\nContent-Disposition: form-data; name=\"image\"; filename=\"x.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
    let file = vec![241u8; 131073];
    b.extend_from_slice(&file);
    b.extend_from_slice(b"\r\n--mock--\r\n");
    for chunk in b.chunks(16000) {
        send(&mut s, 4, chunk)
    }
    send(&mut s, 5, &[]);
    let server = thread::spawn(move || {
        let (mut c, head, b) = accept_request(l);
        assert!(head.starts_with("POST /api/images/edits HTTP/1.1"));
        assert!(head.contains("content-type: application/json"));
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(
            v["images"][0]["image_url"],
            format!("data:image/png;base64,{}", STANDARD.encode(file))
        );
        let result = zstd::encode_all(&b"{\"data\":[]}"[..], 1).unwrap();
        write!(
            c,
            "HTTP/1.1 200 OK\r\nContent-Encoding: zstd\r\nContent-Length: {}\r\n\r\n",
            result.len()
        )
        .unwrap();
        c.write_all(&result).unwrap()
    });
    let head = String::from_utf8(expect(&mut s, 6)).unwrap();
    assert!(!head.contains("content-length"));
    assert!(!head.contains("content-encoding"));
    let mut body = Vec::new();
    loop {
        let (k, b) = read(&mut s);
        match k {
            7 => (),
            8 => body.extend(b),
            9 => break,
            _ => panic!("unexpected frame {k}"),
        }
    }
    assert_eq!(body, b"{\"data\":[]}");
    server.join().unwrap();
}

#[test]
fn interrupt_ack_after_terminal_is_forwarded_without_another_create() {
    let p = Process::start();
    let (l, base) = listener();
    let mut s = p.connect();
    let server = thread::spawn(move || {
        let (c, _) = l.accept().unwrap();
        c.set_read_timeout(Some(WAIT)).unwrap();
        let mut config = tungstenite::protocol::WebSocketConfig::default();
        config.extensions.permessage_deflate =
            Some(tungstenite::extensions::compression::deflate::DeflateConfig::default());
        let mut ws = tungstenite::accept_with_config(c, Some(config)).unwrap();
        assert!(
            ws.read()
                .unwrap()
                .into_text()
                .unwrap()
                .contains("response.create")
        );
        ws.send(tungstenite::Message::Text(
            json!({"type":"response.created","response":{"id":"r1"}})
                .to_string()
                .into(),
        ))
        .unwrap();
        assert!(
            ws.read()
                .unwrap()
                .into_text()
                .unwrap()
                .contains("response.interrupt")
        );
        ws.send(tungstenite::Message::Text(
            json!({"type":"response.completed","response":{"id":"r1"}})
                .to_string()
                .into(),
        ))
        .unwrap();
        ws.send(tungstenite::Message::Text(
            json!({"type":"response.interrupt.failed","response_id":"r1"})
                .to_string()
                .into(),
        ))
        .unwrap();
    });
    begin(
        &mut s,
        &base,
        "responses-ws",
        json!({"type":"response.create","model":"m"}),
    );
    expect(&mut s, 6);
    expect(&mut s, 7);
    expect(&mut s, 8);
    expect(&mut s, 11);
    send(
        &mut s,
        12,
        br#"{"type":"response.interrupt","response_id":"r1"}"#,
    );
    expect(&mut s, 7);
    expect(&mut s, 8);
    expect(&mut s, 11);
    expect(&mut s, 9);
    let ack: Value = serde_json::from_slice(&expect(&mut s, 8)).unwrap();
    assert_eq!(ack["type"], "response.interrupt.failed");
    expect(&mut s, 11);
    server.join().unwrap();
}

#[test]
fn response_compression_happens_after_policy_and_header_timeout_is_uncertain() {
    let p = Process::start();
    let (l, base) = listener();
    let mut s = p.connect();
    let metadata = json!({"credential_id":"11111111-1111-4111-8111-111111111111","compression":"zstd","header_ms":250});
    let cmd = json!({"request_id":"22222222-2222-4222-8222-222222222222","attempt":1,"operation":"responses","base_url":base,"access_token":"mock-token","metadata":metadata});
    send(&mut s, 3, cmd.to_string().as_bytes());
    send(&mut s, 4, br#"{"model":"m","stream":true,"store":true}"#);
    send(&mut s, 5, &[]);
    let (_c, headers, body) = accept_request(l);
    assert!(headers.contains("content-encoding: zstd"));
    let input: Value = serde_json::from_slice(&zstd::decode_all(body.as_slice()).unwrap()).unwrap();
    assert_eq!(input["store"], false);
    let error: Value = serde_json::from_slice(&expect(&mut s, 10)).unwrap();
    assert_eq!(error, json!({"code":"header_timeout","phase":"uncertain"}));
}

#[test]
fn explicit_proxy_receives_the_scoped_request_and_redirects_are_not_followed() {
    let process = Process::start();
    let mut stream = process.connect();
    let (proxy, _) = listener();
    let (origin, base) = listener();
    let payload = json!({
        "request_id": "22222222-2222-4222-8222-222222222222",
        "attempt": 1,
        "operation": "responses",
        "base_url": base,
        "access_token": "mock-token",
        "metadata": {"credential_id":"11111111-1111-4111-8111-111111111111"},
        "proxy": {"url":format!("http://{}",proxy.local_addr().unwrap()),"username":"u","password":"p"}
    });
    let server = thread::spawn(move || {
        let (mut conn, headers, _) = accept_request(proxy);
        assert!(headers.starts_with(&format!("POST {base}/responses HTTP/1.1")));
        assert!(headers.contains("proxy-authorization: Basic dTpw"));
        assert!(headers.contains("authorization: Bearer mock-token"));
        write!(conn,"HTTP/1.1 307 Temporary Redirect\r\nLocation: {base}/redirected\r\nContent-Length: 0\r\n\r\n").unwrap();
    });
    send(&mut stream, 3, payload.to_string().as_bytes());
    send(&mut stream, 4, br#"{"stream":true,"model":"m"}"#);
    send(&mut stream, 5, &[]);
    let headers: Value = serde_json::from_slice(&expect(&mut stream, 6)).unwrap();
    assert_eq!(headers["status"], 307);
    server.join().unwrap();
    origin.set_nonblocking(true).unwrap();
    assert_eq!(
        origin.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
