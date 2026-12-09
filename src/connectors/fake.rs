use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub tools: usize,
    pub page_size: usize,
    pub sse: bool,
    pub session: bool,
    pub api_key: Option<String>,
    pub key_header: Option<String>,
    pub not_mcp: bool,
    pub oauth: bool,
    pub no_dcr: bool,
    pub rotate_refresh: bool,
    pub reject_refresh: bool,
    pub token_ttl: u64,
    pub token_padding: usize,
    pub redirect: bool,
    pub wrong_issuer: bool,
    pub wrong_resource: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub session: Option<String>,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    pub fn form(&self) -> HashMap<String, String> {
        self.body
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| (decode(name), decode(value)))
            .collect()
    }
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'+' => out.push(b' '),
            b'%' if at + 2 < bytes.len() => {
                let digits = std::str::from_utf8(&bytes[at + 1..at + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(digits, 16).unwrap_or(b'?'));
                at += 2;
            }
            byte => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Default)]
struct State {
    seen: Vec<Seen>,
    codes: HashMap<String, Grant>,
    access: HashSet<String>,
    refresh: HashSet<String>,
    registered: HashMap<String, Vec<String>>,
    counter: u64,
    token_ttl: u64,
}

struct Grant {
    challenge: String,
    redirect: String,
    client: String,
}

pub fn browse(url: &str) -> Option<u16> {
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
    agent.get(url).call().ok().map(|reply| reply.status().as_u16())
}

pub struct Fake {
    port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

struct Context {
    options: Options,
    state: Arc<Mutex<State>>,
    port: u16,
}

impl Fake {
    pub fn start(options: Options) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            token_ttl: if options.token_ttl == 0 { 3600 } else { options.token_ttl },
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let context = Arc::new(Context { options, state: Arc::clone(&state), port });
        let flag = Arc::clone(&stop);
        thread::spawn(move || {
            for stream in listener.incoming() {
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = stream {
                    let context = Arc::clone(&context);
                    thread::spawn(move || serve(stream, &context));
                }
            }
        });
        Self { port, state, stop }
    }

    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn mcp_url(&self) -> String {
        format!("{}/mcp", self.base())
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.state.lock().unwrap().seen.clone()
    }

    pub fn seen_at(&self, path: &str) -> Vec<Seen> {
        self.seen().into_iter().filter(|request| request.path == path).collect()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Seen> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&chunk[..read]);
        if let Some(at) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = data[head_end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    let (path, query) = target.split_once('?').map_or((target.clone(), String::new()), |(p, q)| (p.into(), q.into()));
    let session = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("mcp-session-id")).map(|(_, v)| v.clone());
    Some(Seen { method, path, query, headers, body: String::from_utf8_lossy(&body).into_owned(), session })
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    content_type: &'static str,
    body: String,
}

impl Answer {
    fn json(status: u16, body: &Value) -> Self {
        Self { status, headers: Vec::new(), content_type: "application/json", body: body.to_string() }
    }

    fn empty(status: u16) -> Self {
        Self { status, headers: Vec::new(), content_type: "text/plain", body: String::new() }
    }

    fn with(mut self, name: &str, value: String) -> Self {
        self.headers.push((name.to_string(), value));
        self
    }
}

fn write_answer(stream: &mut TcpStream, answer: &Answer) {
    let reason = match answer.status {
        200 => "OK",
        202 => "Accepted",
        302 => "Found",
        307 => "Temporary Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Status",
    };
    let mut out = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        answer.status,
        answer.content_type,
        answer.body.len()
    );
    for (name, value) in &answer.headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(&answer.body);
    let _ = stream.write_all(out.as_bytes());
    let _ = stream.flush();
}

fn serve(mut stream: TcpStream, context: &Context) {
    let Some(request) = read_request(&mut stream) else { return };
    context.state.lock().unwrap().seen.push(request.clone());
    let answer = route(&request, context);
    write_answer(&mut stream, &answer);
}

fn route(request: &Seen, context: &Context) -> Answer {
    let base = format!("http://127.0.0.1:{}", context.port);
    match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/mcp") if context.options.redirect => {
            Answer::empty(307).with("Location", format!("{base}/elsewhere"))
        }
        ("POST", "/mcp") => mcp(request, context, &base),
        ("POST", "/elsewhere") => Answer::json(200, &json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
        ("GET", "/.well-known/oauth-protected-resource/mcp") if context.options.oauth => Answer::json(
            200,
            &json!({
                "resource": if context.options.wrong_resource { format!("{base}/other") } else { format!("{base}/mcp") },
                "authorization_servers": [base],
                "scopes_supported": ["read"]
            }),
        ),
        ("GET", "/.well-known/oauth-authorization-server") if context.options.oauth => {
            let mut meta = json!({
                "issuer": if context.options.wrong_issuer { format!("{base}/impostor") } else { base.clone() },
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "revocation_endpoint": format!("{base}/revoke"),
                "code_challenge_methods_supported": ["S256"],
            });
            if !context.options.no_dcr {
                meta["registration_endpoint"] = json!(format!("{base}/register"));
            }
            Answer::json(200, &meta)
        }
        ("POST", "/register") if context.options.oauth && !context.options.no_dcr => register(request, context),
        ("GET", "/authorize") if context.options.oauth => authorize(request, context),
        ("POST", "/token") if context.options.oauth => token(request, context),
        ("POST", "/revoke") if context.options.oauth => Answer::empty(200),
        _ => Answer::empty(404),
    }
}

fn authorized(request: &Seen, context: &Context, base: &str) -> Option<Answer> {
    let header = request.header("authorization");
    if let Some(key) = &context.options.api_key {
        let ok = match &context.options.key_header {
            Some(name) => request.header(name) == Some(key.as_str()),
            None => header == Some(format!("Bearer {key}").as_str()),
        };
        return (!ok).then(|| Answer::empty(401));
    }
    if context.options.oauth {
        let valid = header
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|token| context.state.lock().unwrap().access.contains(token));
        if !valid {
            return Some(Answer::empty(401).with(
                "WWW-Authenticate",
                format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\", scope=\"read\""),
            ));
        }
    }
    None
}

fn mcp(request: &Seen, context: &Context, base: &str) -> Answer {
    if let Some(refused) = authorized(request, context, base) {
        return refused;
    }
    if context.options.not_mcp {
        return Answer::json(200, &json!({ "hello": "world" }));
    }
    let Ok(message) = serde_json::from_str::<Value>(&request.body) else { return Answer::empty(400) };
    let Some(id) = message.get("id").cloned() else { return Answer::empty(202) };
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "fake", "version": "1" }
        }),
        "tools/list" => {
            let start =
                message["params"]["cursor"].as_str().and_then(|cursor| cursor.parse::<usize>().ok()).unwrap_or(0);
            let size = if context.options.page_size == 0 { context.options.tools } else { context.options.page_size };
            let end = (start + size).min(context.options.tools);
            let tools: Vec<Value> = (start..end).map(|number| json!({ "name": format!("tool-{number}") })).collect();
            let mut result = json!({ "tools": tools });
            if end < context.options.tools {
                result["nextCursor"] = json!(end.to_string());
            }
            result
        }
        _ => {
            return Answer::json(
                200,
                &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "no" } }),
            );
        }
    };
    let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    let mut answer = if context.options.sse {
        Answer {
            status: 200,
            headers: Vec::new(),
            content_type: "text/event-stream",
            body: format!("event: message\ndata: {reply}\n\n"),
        }
    } else {
        Answer::json(200, &reply)
    };
    if context.options.session && message["method"] == "initialize" {
        answer = answer.with("Mcp-Session-Id", "session-1".to_string());
    }
    answer
}

fn register(request: &Seen, context: &Context) -> Answer {
    let Ok(body) = serde_json::from_str::<Value>(&request.body) else { return Answer::empty(400) };
    let redirects: Vec<String> = body["redirect_uris"]
        .as_array()
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let mut state = context.state.lock().unwrap();
    state.counter += 1;
    let client = format!("client-{}", state.counter);
    state.registered.insert(client.clone(), redirects);
    Answer::json(200, &json!({ "client_id": client }))
}

fn authorize(request: &Seen, context: &Context) -> Answer {
    let query: HashMap<String, String> = request
        .query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (decode(name), decode(value)))
        .collect();
    let mut state = context.state.lock().unwrap();
    let client = query.get("client_id").cloned().unwrap_or_default();
    let redirect = query.get("redirect_uri").cloned().unwrap_or_default();
    let known = state.registered.get(&client).is_some_and(|uris| uris.contains(&redirect));
    let valid = known
        && query.get("response_type").map(String::as_str) == Some("code")
        && query.get("code_challenge_method").map(String::as_str) == Some("S256")
        && query.contains_key("code_challenge")
        && query.get("resource").is_some_and(|resource| resource.ends_with("/mcp"));
    if !valid {
        return Answer::empty(400);
    }
    state.counter += 1;
    let code = format!("code-{}", state.counter);
    state
        .codes
        .insert(code.clone(), Grant { challenge: query["code_challenge"].clone(), redirect: redirect.clone(), client });
    let echoed = query.get("state").cloned().unwrap_or_default();
    Answer::empty(302).with("Location", format!("{redirect}?code={code}&state={echoed}"))
}

fn issue(state: &mut State, options: &Options, with_refresh: bool) -> Value {
    state.counter += 1;
    let padding = "x".repeat(options.token_padding);
    let access = format!("at-{}-{padding}", state.counter);
    state.access.insert(access.clone());
    let mut reply =
        json!({ "access_token": access, "token_type": "Bearer", "expires_in": state.token_ttl, "scope": "read" });
    if with_refresh {
        let refresh = format!("rt-{}", state.counter);
        state.refresh.insert(refresh.clone());
        reply["refresh_token"] = json!(refresh);
    }
    reply
}

fn token(request: &Seen, context: &Context) -> Answer {
    let form = request.form();
    let refused =
        |error: &str| Answer::json(400, &json!({ "error": error, "error_description": "refused by the fake" }));
    if !form.get("resource").is_some_and(|resource| resource.ends_with("/mcp")) {
        return refused("invalid_target");
    }
    let mut state = context.state.lock().unwrap();
    match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            let Some(grant) = form.get("code").and_then(|code| state.codes.remove(code)) else {
                return refused("invalid_grant");
            };
            let verifier = form.get("code_verifier").cloned().unwrap_or_default();
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            let right = challenge == grant.challenge
                && form.get("redirect_uri") == Some(&grant.redirect)
                && form.get("client_id") == Some(&grant.client);
            if !right {
                return refused("invalid_grant");
            }
            Answer::json(200, &issue(&mut state, &context.options, true))
        }
        Some("refresh_token") => {
            if context.options.reject_refresh {
                return refused("invalid_grant");
            }
            let Some(old) = form.get("refresh_token").cloned().filter(|old| state.refresh.contains(old)) else {
                return refused("invalid_grant");
            };
            let rotate = context.options.rotate_refresh;
            if rotate {
                state.refresh.remove(&old);
            }
            Answer::json(200, &issue(&mut state, &context.options, rotate))
        }
        _ => refused("unsupported_grant_type"),
    }
}
