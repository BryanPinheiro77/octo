use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::http;
use super::parse_custom_url;
use crate::mcp::PROTOCOL_VERSIONS;
use crate::util::{constant_time_eq, random_bytes, random_token};
use crate::vault::Secret;

const CLIENT_NAME: &str = "Octo";
const CALLBACK_PATH: &str = "/callback";
const ACCEPT_POLL: Duration = Duration::from_millis(50);
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const MAX_REASON_CHARS: usize = 200;
const PKCE_METHOD: &str = "S256";
const PROTECTED_RESOURCE: &str = "/.well-known/oauth-protected-resource";
const AUTHORIZATION_SERVER: &str = "/.well-known/oauth-authorization-server";
const OPENID_CONFIGURATION: &str = "/.well-known/openid-configuration";
const LEGACY_AUTHORIZE: &str = "/authorize";
const LEGACY_TOKEN: &str = "/token";
const LEGACY_REGISTER: &str = "/register";
const LOGIN_DONE: &str = "Octo is connected. You can close this tab.";
const NO_REGISTRATION: &str = "this server does not allow Octo to sign up on its own (no dynamic client registration)";
const NO_PKCE: &str = "this server does not support PKCE with S256, which Octo requires";
const STATE_MISMATCH: &str = "the answer does not belong to this login (the state did not match)";
const INSECURE: &str = "the server gave an address that is not secure";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    pub revocation_endpoint: Option<String>,
    pub scopes: Vec<String>,
    pub resource: String,
}

#[derive(Clone, Debug)]
pub struct Tokens {
    pub access: Secret,
    pub refresh: Option<Secret>,
    pub expires_in: Option<u64>,
    pub scope: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RefreshError {
    Rejected(String),
    Unavailable(String),
}

struct Challenge {
    resource_metadata: Option<String>,
    scope: Option<String>,
}

fn challenge_param(header: &str, name: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let key = format!("{name}=");
    let mut from = 0;
    while let Some(found) = lower[from..].find(&key) {
        let at = from + found;
        let boundary = at == 0 || matches!(lower.as_bytes()[at - 1], b' ' | b',');
        if boundary {
            let value = &header[at + key.len()..];
            return Some(match value.strip_prefix('"') {
                Some(quoted) => quoted.split('"').next().unwrap_or_default().to_string(),
                None => value.split([',', ' ']).next().unwrap_or_default().to_string(),
            });
        }
        from = at + key.len();
    }
    None
}

fn reason_of(reply: &http::Reply) -> String {
    let Some(body) = reply.json() else { return format!("the server answered {}", reply.status) };
    let error = body.get("error").and_then(Value::as_str).unwrap_or("an error");
    let description = body.get("error_description").and_then(Value::as_str).unwrap_or_default();
    let text = if description.is_empty() { error.to_string() } else { format!("{error}: {description}") };
    text.chars().take(MAX_REASON_CHARS).collect()
}

fn is_secure(url: &str) -> bool {
    url.to_ascii_lowercase().starts_with("https://")
}

fn secure(url: &str, mcp_url: &str) -> Result<String, String> {
    let clean = parse_custom_url(url).map_err(|_| INSECURE.to_string())?;
    if is_secure(&clean) || !is_secure(mcp_url) { Ok(clean) } else { Err(INSECURE.to_string()) }
}

fn same_origin(left: &str, right: &str) -> bool {
    http::origin_and_path(left).0.eq_ignore_ascii_case(&http::origin_and_path(right).0)
}

fn same_address(left: &str, right: &str) -> bool {
    left.trim_end_matches('/') == right.trim_end_matches('/')
}

fn probe(mcp_url: &str) -> Result<Option<Challenge>, String> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSIONS[0],
            "capabilities": {},
            "clientInfo": { "name": "octo", "version": env!("CARGO_PKG_VERSION") }
        }
    });
    let reply = http::post_json(mcp_url, &[("Accept", "application/json, text/event-stream".to_string())], &body)?;
    if reply.is_success() {
        return Err(format!("{} does not ask for a login; connect it without one", http::host_of(mcp_url)));
    }
    if reply.status != 401 {
        return Ok(None);
    }
    let header = reply.www_authenticate.unwrap_or_default();
    Ok(Some(Challenge {
        resource_metadata: challenge_param(&header, "resource_metadata"),
        scope: challenge_param(&header, "scope"),
    }))
}

fn fetch_json(url: &str) -> Option<Value> {
    let reply = http::get(url, &[("Accept", "application/json".to_string())]).ok()?;
    if reply.is_success() { reply.json() } else { None }
}

fn resource_candidates(mcp_url: &str, challenge: Option<&Challenge>) -> Vec<String> {
    let (origin, path) = http::origin_and_path(mcp_url);
    let mut candidates: Vec<String> = Vec::new();
    if let Some(url) = challenge.and_then(|challenge| challenge.resource_metadata.as_deref())
        && same_origin(url, mcp_url)
        && let Ok(url) = secure(url, mcp_url)
    {
        candidates.push(url);
    }
    if !path.is_empty() {
        candidates.push(format!("{origin}{PROTECTED_RESOURCE}{path}"));
    }
    candidates.push(format!("{origin}{PROTECTED_RESOURCE}"));
    candidates
}

fn protected_resource(mcp_url: &str, challenge: Option<&Challenge>) -> Option<Value> {
    resource_candidates(mcp_url, challenge).iter().filter_map(|url| fetch_json(url)).find(|body| {
        body.get("authorization_servers").and_then(Value::as_array).is_some_and(|list| !list.is_empty())
            && body.get("resource").and_then(Value::as_str).is_some_and(|resource| same_address(resource, mcp_url))
    })
}

fn authorization_server(issuer: &str) -> Option<Value> {
    let (origin, path) = http::origin_and_path(issuer);
    let mut candidates =
        vec![format!("{origin}{AUTHORIZATION_SERVER}{path}"), format!("{origin}{OPENID_CONFIGURATION}{path}")];
    if !path.is_empty() {
        candidates.push(format!("{issuer}{OPENID_CONFIGURATION}"));
    }
    candidates.iter().filter_map(|url| fetch_json(url)).find(|body| {
        body.get("issuer").and_then(Value::as_str).is_some_and(|given| same_address(given, issuer))
            && body.get("authorization_endpoint").and_then(Value::as_str).is_some()
            && body.get("token_endpoint").and_then(Value::as_str).is_some()
    })
}

fn text_of(body: &Value, key: &str) -> Option<String> {
    body.get(key).and_then(Value::as_str).map(str::to_string)
}

pub fn discover(mcp_url: &str) -> Result<Metadata, String> {
    let challenge = probe(mcp_url)?;
    let resource = protected_resource(mcp_url, challenge.as_ref());
    let (origin, _) = http::origin_and_path(mcp_url);
    let issuer = match &resource {
        Some(body) => secure(body["authorization_servers"][0].as_str().unwrap_or_default(), mcp_url)?,
        None => origin.clone(),
    };
    let scopes: Vec<String> = match challenge.as_ref().and_then(|challenge| challenge.scope.as_deref()) {
        Some(scope) => scope.split_whitespace().map(str::to_string).collect(),
        None => resource
            .as_ref()
            .and_then(|body| body.get("scopes_supported"))
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(|scope| scope.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
    };
    let server = authorization_server(&issuer);
    let (authorization_endpoint, token_endpoint, registration_endpoint, revocation_endpoint) = match &server {
        Some(body) => {
            let methods = body.get("code_challenge_methods_supported").and_then(Value::as_array);
            if methods.is_some_and(|list| !list.iter().any(|method| method.as_str() == Some(PKCE_METHOD))) {
                return Err(NO_PKCE.to_string());
            }
            (
                secure(&text_of(body, "authorization_endpoint").unwrap_or_default(), mcp_url)?,
                secure(&text_of(body, "token_endpoint").unwrap_or_default(), mcp_url)?,
                text_of(body, "registration_endpoint").map(|url| secure(&url, mcp_url)).transpose()?,
                text_of(body, "revocation_endpoint").map(|url| secure(&url, mcp_url)).transpose()?,
            )
        }
        None if resource.is_none() => (
            format!("{origin}{LEGACY_AUTHORIZE}"),
            format!("{origin}{LEGACY_TOKEN}"),
            Some(format!("{origin}{LEGACY_REGISTER}")),
            None,
        ),
        None => return Err(format!("could not find how to sign in to {}", http::host_of(mcp_url))),
    };
    Ok(Metadata {
        authorization_endpoint,
        token_endpoint,
        registration_endpoint,
        revocation_endpoint,
        scopes,
        resource: mcp_url.to_string(),
    })
}

fn register(metadata: &Metadata, redirect: &str) -> Result<(String, Option<Secret>), String> {
    let endpoint = metadata.registration_endpoint.as_deref().ok_or(NO_REGISTRATION)?;
    let mut body = json!({
        "client_name": CLIENT_NAME,
        "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "application_type": "native"
    });
    if !metadata.scopes.is_empty() {
        body["scope"] = json!(metadata.scopes.join(" "));
    }
    let reply = http::post_json(endpoint, &[("Accept", "application/json".to_string())], &body)?;
    if !reply.is_success() {
        return Err(format!("the sign-up was refused: {}", reason_of(&reply)));
    }
    let answer = reply.json().unwrap_or_default();
    let client_id = text_of(&answer, "client_id").filter(|id| !id.is_empty()).ok_or("the sign-up gave no client id")?;
    Ok((client_id, text_of(&answer, "client_secret").filter(|secret| !secret.is_empty()).map(Secret::new)))
}

fn parse_tokens(reply: &http::Reply) -> Result<Tokens, String> {
    let body = reply.json().unwrap_or_default();
    let access =
        text_of(&body, "access_token").filter(|token| !token.is_empty()).ok_or("the server gave no access token")?;
    if text_of(&body, "token_type").is_some_and(|kind| !kind.eq_ignore_ascii_case("bearer")) {
        return Err("the server gave a token that is not a bearer token".to_string());
    }
    Ok(Tokens {
        access: Secret::new(access),
        refresh: text_of(&body, "refresh_token").filter(|token| !token.is_empty()).map(Secret::new),
        expires_in: body.get("expires_in").and_then(Value::as_u64),
        scope: text_of(&body, "scope"),
    })
}

pub fn refresh(
    metadata_token_endpoint: &str,
    client_id: &str,
    client_secret: Option<&Secret>,
    refresh_token: &Secret,
    resource: &str,
) -> Result<Tokens, RefreshError> {
    let mut fields = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token.expose()),
        ("client_id", client_id),
        ("resource", resource),
    ];
    if let Some(secret) = client_secret {
        fields.push(("client_secret", secret.expose()));
    }
    let reply = http::post_form(metadata_token_endpoint, &fields).map_err(RefreshError::Unavailable)?;
    match reply.status {
        _ if reply.is_success() => parse_tokens(&reply).map_err(RefreshError::Rejected),
        400 | 401 => Err(RefreshError::Rejected(reason_of(&reply))),
        _ => Err(RefreshError::Unavailable(reason_of(&reply))),
    }
}

pub fn revoke(endpoint: &str, client_id: &str, token: &Secret, hint: &str) {
    let _ =
        http::post_form(endpoint, &[("token", token.expose()), ("token_type_hint", hint), ("client_id", client_id)]);
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(stream: &mut TcpStream, status: &str, message: &str) {
    let body = format!("<!doctype html><meta charset=utf-8><title>Octo</title><p>{}</p>", escape(message));
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(answer.as_bytes());
    let _ = stream.flush();
}

fn read_head(stream: &mut TcpStream) -> Option<(String, String)> {
    stream.set_nonblocking(false).ok()?;
    let deadline = Instant::now() + REQUEST_READ_TIMEOUT;
    let mut data = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        let remaining = deadline.checked_duration_since(Instant::now()).filter(|left| !left.is_zero())?;
        stream.set_read_timeout(Some(remaining)).ok()?;
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 || data.len() + read > MAX_REQUEST_BYTES {
            return None;
        }
        data.extend_from_slice(&chunk[..read]);
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut request = httparse::Request::new(&mut headers);
        if let Ok(httparse::Status::Complete(_)) = request.parse(&data) {
            return Some((request.method?.to_string(), request.path?.to_string()));
        }
    }
}

fn state_matches(params: &[(String, String)], state: &str) -> bool {
    params
        .iter()
        .find(|(known, _)| known == "state")
        .is_some_and(|(_, given)| constant_time_eq(given.as_bytes(), state.as_bytes()))
}

fn check_callback(params: &[(String, String)], state: &str) -> Result<String, String> {
    let find = |name: &str| params.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str());
    if !state_matches(params, state) {
        return Err(STATE_MISMATCH.to_string());
    }
    if let Some(error) = find("error") {
        let description = find("error_description").unwrap_or_default();
        let text: String = format!("{error} {description}").trim().chars().take(MAX_REASON_CHARS).collect();
        return Err(format!("the server refused the login: {text}"));
    }
    find("code").filter(|code| !code.is_empty()).map(str::to_string).ok_or_else(|| "the answer had no code".to_string())
}

pub fn parse_redirect(text: &str, state: &str) -> Result<String, String> {
    let text = text.trim();
    let query = text.split_once('?').map_or(text, |(_, query)| query);
    let query = query.split('#').next().unwrap_or(query);
    if !query.contains('=') {
        return if text.is_empty() { Err("nothing was pasted".to_string()) } else { Ok(text.to_string()) };
    }
    check_callback(&http::query(query), state)
}

pub struct Login {
    listener: TcpListener,
    state: String,
    verifier: String,
    redirect: String,
    metadata: Metadata,
    client_id: String,
    client_secret: Option<Secret>,
    url: String,
}

impl Login {
    pub fn begin(mcp_url: &str) -> Result<Self, String> {
        let metadata = discover(mcp_url)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .map_err(|err| format!("could not listen for the login: {err}"))?;
        listener.set_nonblocking(true).map_err(|err| err.to_string())?;
        let port = listener.local_addr().map_err(|err| err.to_string())?.port();
        let redirect = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
        let (client_id, client_secret) = register(&metadata, &redirect)?;
        let verifier = URL_SAFE_NO_PAD.encode(random_bytes::<32>().map_err(|err| err.to_string())?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = random_token().map_err(|err| err.to_string())?;
        let mut fields = vec![
            ("response_type", "code"),
            ("client_id", client_id.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", PKCE_METHOD),
            ("state", state.as_str()),
            ("resource", metadata.resource.as_str()),
        ];
        let scope = metadata.scopes.join(" ");
        if !scope.is_empty() {
            fields.push(("scope", scope.as_str()));
        }
        let joiner = if metadata.authorization_endpoint.contains('?') { '&' } else { '?' };
        let url = format!("{}{joiner}{}", metadata.authorization_endpoint, http::form(&fields));
        Ok(Self { listener, state, verifier, redirect, metadata, client_id, client_secret, url })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn client_secret(&self) -> Option<&Secret> {
        self.client_secret.as_ref()
    }

    fn answer(&self, mut stream: TcpStream) -> Option<Result<String, String>> {
        let Some((method, target)) = read_head(&mut stream) else {
            page(&mut stream, "400 Bad Request", "Octo could not read this request.");
            return None;
        };
        let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
        if method != "GET" || path != CALLBACK_PATH {
            page(&mut stream, "404 Not Found", "Nothing here.");
            return None;
        }
        let params = http::query(query);
        if !state_matches(&params, &self.state) {
            page(&mut stream, "400 Bad Request", STATE_MISMATCH);
            return None;
        }
        let outcome = check_callback(&params, &self.state);
        match &outcome {
            Ok(_) => page(&mut stream, "200 OK", LOGIN_DONE),
            Err(problem) => page(&mut stream, "400 Bad Request", problem),
        }
        Some(outcome)
    }

    pub fn wait(&self, pasted: Option<&Receiver<String>>, timeout: Duration) -> Result<String, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(lines) = pasted {
                while let Ok(line) = lines.try_recv() {
                    if !line.trim().is_empty() {
                        return parse_redirect(&line, &self.state);
                    }
                }
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(outcome) = self.answer(stream) {
                        return outcome;
                    }
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
                Err(err) => return Err(format!("the login listener failed: {err}")),
            }
            if Instant::now() >= deadline {
                return Err("the login was not finished in time".to_string());
            }
        }
    }

    pub fn exchange(&self, code: &str) -> Result<Tokens, String> {
        let mut fields = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", self.redirect.as_str()),
            ("client_id", self.client_id.as_str()),
            ("code_verifier", self.verifier.as_str()),
            ("resource", self.metadata.resource.as_str()),
        ];
        if let Some(secret) = &self.client_secret {
            fields.push(("client_secret", secret.expose()));
        }
        let reply = http::post_form(&self.metadata.token_endpoint, &fields)?;
        if !reply.is_success() {
            return Err(format!("the server refused the code: {}", reason_of(&reply)));
        }
        parse_tokens(&reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::fake::{Fake, Options};
    use std::sync::mpsc;

    fn oauth(options: Options) -> Fake {
        Fake::start(Options { oauth: true, tools: 2, ..options })
    }

    fn browse(url: &str) -> thread::JoinHandle<Option<u16>> {
        let url = url.to_string();
        thread::spawn(move || crate::connectors::fake::browse(&url))
    }

    fn sign_in(fake: &Fake) -> (Login, Tokens) {
        let login = Login::begin(&fake.mcp_url()).unwrap();
        let browser = browse(login.url());
        let code = login.wait(None, Duration::from_secs(10)).unwrap();
        assert_eq!(browser.join().unwrap(), Some(200));
        let tokens = login.exchange(&code).unwrap();
        (login, tokens)
    }

    #[test]
    fn the_server_is_discovered_from_the_login_challenge() {
        let fake = oauth(Options::default());
        let metadata = discover(&fake.mcp_url()).unwrap();
        assert_eq!(metadata.authorization_endpoint, format!("{}/authorize", fake.base()));
        assert_eq!(metadata.token_endpoint, format!("{}/token", fake.base()));
        assert_eq!(metadata.registration_endpoint, Some(format!("{}/register", fake.base())));
        assert_eq!(metadata.revocation_endpoint, Some(format!("{}/revoke", fake.base())));
        assert_eq!(metadata.scopes, vec!["read".to_string()]);
        assert_eq!(metadata.resource, fake.mcp_url());
        assert_eq!(fake.seen_at("/.well-known/oauth-protected-resource/mcp").len(), 1);
    }

    #[test]
    fn a_server_without_a_login_is_not_signed_in_to() {
        let fake = Fake::start(Options { tools: 1, ..Options::default() });
        let err = discover(&fake.mcp_url()).unwrap_err();
        assert!(err.contains("does not ask for a login"), "{err}");
    }

    #[test]
    fn the_whole_login_registers_asks_with_pkce_and_the_resource_and_trades_the_code() {
        let fake = oauth(Options::default());
        let (login, tokens) = sign_in(&fake);
        assert_eq!(login.client_id(), "client-1");
        assert!(tokens.access.expose().starts_with("at-"));
        assert!(tokens.refresh.is_some());
        assert_eq!(tokens.expires_in, Some(3600));
        assert_eq!(tokens.scope.as_deref(), Some("read"));
        let register = &fake.seen_at("/register")[0];
        let body: Value = serde_json::from_str(&register.body).unwrap();
        assert_eq!(body["token_endpoint_auth_method"], "none");
        assert!(body["redirect_uris"][0].as_str().unwrap().starts_with("http://127.0.0.1:"));
        let ask = &fake.seen_at("/authorize")[0];
        let query: std::collections::HashMap<String, String> = http::query(&ask.query).into_iter().collect();
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["resource"], fake.mcp_url());
        assert_eq!(query["scope"], "read");
        assert_eq!(query["state"].len(), 64);
        let exchange = fake.seen_at("/token")[0].form();
        assert_eq!(exchange["resource"], fake.mcp_url());
        assert_eq!(exchange["code_verifier"].len(), 43);
    }

    #[test]
    fn a_wrong_verifier_or_a_reused_code_is_refused_by_the_server() {
        let fake = oauth(Options::default());
        let login = Login::begin(&fake.mcp_url()).unwrap();
        let browser = browse(login.url());
        let code = login.wait(None, Duration::from_secs(10)).unwrap();
        browser.join().unwrap();
        let wrong = http::post_form(
            &login.metadata().token_endpoint,
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", "not-the-verifier"),
                ("redirect_uri", &login.redirect),
                ("client_id", login.client_id()),
                ("resource", &fake.mcp_url()),
            ],
        )
        .unwrap();
        assert_eq!(wrong.status, 400);
        let err = login.exchange(&code).unwrap_err();
        assert!(err.contains("invalid_grant"), "{err}");
    }

    #[test]
    fn an_answer_with_another_state_is_refused_and_the_login_keeps_waiting() {
        let fake = oauth(Options::default());
        let login = Login::begin(&fake.mcp_url()).unwrap();
        let stolen = format!("{}?code=stolen&state=wrong", login.redirect);
        let missing = format!("{}?code=stolen", login.redirect);
        let real = format!("{}?code=real&state={}", login.redirect, login.state);
        thread::scope(|scope| {
            let waiting = scope.spawn(|| login.wait(None, Duration::from_secs(10)));
            assert_eq!(http::get(&stolen, &[]).unwrap().status, 400);
            assert_eq!(http::get(&missing, &[]).unwrap().status, 400);
            assert_eq!(http::get(&real, &[]).unwrap().status, 200);
            assert_eq!(waiting.join().unwrap().unwrap(), "real");
        });
    }

    #[test]
    fn a_request_that_drips_its_head_is_dropped_after_a_fixed_time() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let dripper = thread::spawn(move || {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            for _ in 0..40 {
                if stream.write_all(b"X").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(150));
            }
        });
        let (mut stream, _) = listener.accept().unwrap();
        let started = Instant::now();
        assert!(read_head(&mut stream).is_none());
        assert!(started.elapsed() < REQUEST_READ_TIMEOUT + Duration::from_secs(1), "{:?}", started.elapsed());
        drop(stream);
        dripper.join().unwrap();
    }

    #[test]
    fn a_refusal_from_the_server_is_reported() {
        let fake = oauth(Options::default());
        let login = Login::begin(&fake.mcp_url()).unwrap();
        let callback = format!("{}?error=access_denied&error_description=no&state={}", login.redirect, login.state);
        let browser = browse(&callback);
        let err = login.wait(None, Duration::from_secs(10)).unwrap_err();
        assert!(err.contains("access_denied"), "{err}");
        browser.join().unwrap();
    }

    #[test]
    fn other_requests_to_the_listener_are_ignored_until_the_callback_comes() {
        let fake = oauth(Options::default());
        let login = Login::begin(&fake.mcp_url()).unwrap();
        let favicon = format!("{}/favicon.ico", login.redirect.trim_end_matches(CALLBACK_PATH));
        thread::scope(|scope| {
            let waiting = scope.spawn(|| login.wait(None, Duration::from_secs(10)));
            assert_eq!(http::get(&favicon, &[]).unwrap().status, 404);
            assert_eq!(crate::connectors::fake::browse(login.url()), Some(200));
            assert!(waiting.join().unwrap().is_ok());
        });
    }

    #[test]
    fn a_pasted_redirect_or_code_finishes_the_login_and_a_wrong_state_does_not() {
        let fake = oauth(Options::default());
        let login = Login::begin(&fake.mcp_url()).unwrap();
        let (sender, lines) = mpsc::channel();
        sender.send(format!("{}?code=abc&state={}", login.redirect, login.state)).unwrap();
        assert_eq!(login.wait(Some(&lines), Duration::from_secs(5)).unwrap(), "abc");
        sender.send("   ".into()).unwrap();
        sender.send(format!("{}?code=abc&state=nope", login.redirect)).unwrap();
        assert!(login.wait(Some(&lines), Duration::from_secs(5)).unwrap_err().contains("state"));
        sender.send("just-a-code".into()).unwrap();
        assert_eq!(login.wait(Some(&lines), Duration::from_secs(5)).unwrap(), "just-a-code");
    }

    #[test]
    fn waiting_for_the_login_gives_up() {
        let fake = oauth(Options::default());
        let login = Login::begin(&fake.mcp_url()).unwrap();
        let err = login.wait(None, Duration::from_millis(150)).unwrap_err();
        assert!(err.contains("in time"), "{err}");
    }

    #[test]
    fn a_server_that_cannot_register_clients_is_refused_with_the_reason() {
        let fake = oauth(Options { no_dcr: true, ..Options::default() });
        let err = Login::begin(&fake.mcp_url()).err().unwrap();
        assert!(err.contains("dynamic client registration"), "{err}");
    }

    #[test]
    fn the_refresh_gives_a_new_access_token_and_keeps_the_refresh_token_unless_rotated() {
        let fake = oauth(Options::default());
        let (login, tokens) = sign_in(&fake);
        let endpoint = &login.metadata().token_endpoint;
        let refresh_token = tokens.refresh.clone().unwrap();
        let renewed = refresh(endpoint, login.client_id(), None, &refresh_token, &fake.mcp_url()).unwrap();
        assert_ne!(renewed.access.expose(), tokens.access.expose());
        assert!(renewed.refresh.is_none());
        assert!(refresh(endpoint, login.client_id(), None, &refresh_token, &fake.mcp_url()).is_ok());
    }

    #[test]
    fn a_rotated_refresh_token_replaces_the_old_one() {
        let fake = oauth(Options { rotate_refresh: true, ..Options::default() });
        let (login, tokens) = sign_in(&fake);
        let endpoint = &login.metadata().token_endpoint;
        let first = tokens.refresh.clone().unwrap();
        let renewed = refresh(endpoint, login.client_id(), None, &first, &fake.mcp_url()).unwrap();
        let second = renewed.refresh.clone().unwrap();
        assert_ne!(first.expose(), second.expose());
        let err = refresh(endpoint, login.client_id(), None, &first, &fake.mcp_url()).unwrap_err();
        assert!(matches!(err, RefreshError::Rejected(_)));
        assert!(refresh(endpoint, login.client_id(), None, &second, &fake.mcp_url()).is_ok());
    }

    #[test]
    fn a_refused_refresh_is_rejected_and_an_unreachable_server_is_only_unavailable() {
        let fake = oauth(Options { reject_refresh: true, ..Options::default() });
        let (login, tokens) = sign_in(&fake);
        let endpoint = login.metadata().token_endpoint.clone();
        let err = refresh(&endpoint, login.client_id(), None, &tokens.refresh.unwrap(), &fake.mcp_url()).unwrap_err();
        assert_eq!(err, RefreshError::Rejected("invalid_grant: refused by the fake".to_string()));
        let gone = refresh("http://127.0.0.1:1/token", "c", None, &Secret::new("r"), "http://127.0.0.1:1/mcp");
        assert!(matches!(gone, Err(RefreshError::Unavailable(_))));
    }

    #[test]
    fn the_challenge_parameters_are_read_from_the_header() {
        let header = r#"Bearer realm="x", resource_metadata="https://a.example.com/.well-known/p", scope="a b""#;
        assert_eq!(challenge_param(header, "resource_metadata").unwrap(), "https://a.example.com/.well-known/p");
        assert_eq!(challenge_param(header, "scope").unwrap(), "a b");
        assert_eq!(challenge_param("Bearer error=invalid_token", "error").unwrap(), "invalid_token");
        assert_eq!(challenge_param("Bearer", "scope"), None);
    }

    #[test]
    fn redirects_are_parsed_with_their_state() {
        assert_eq!(parse_redirect("http://127.0.0.1:1/callback?code=c1&state=s", "s").unwrap(), "c1");
        assert_eq!(parse_redirect("code=c2&state=s#frag", "s").unwrap(), "c2");
        assert!(parse_redirect("code=c2", "s").is_err());
        assert!(parse_redirect("code=c2&state=x", "s").is_err());
        assert!(parse_redirect("?state=s", "s").is_err());
        assert!(parse_redirect("", "s").is_err());
    }

    #[test]
    fn insecure_endpoints_are_refused_unless_the_server_itself_is_local_and_not_secure() {
        let remote = "https://mcp.example.com/mcp";
        let local = "http://127.0.0.1:9/mcp";
        assert_eq!(secure("http://example.com/token", remote).unwrap_err(), INSECURE);
        assert_eq!(secure("http://127.0.0.1:9/token", remote).unwrap_err(), INSECURE);
        assert_eq!(secure("http://example.com/token", local).unwrap_err(), INSECURE);
        assert!(secure("https://example.com/token", remote).is_ok());
        assert!(secure("https://example.com/token", local).is_ok());
        assert!(secure("http://127.0.0.1:9/token", local).is_ok());
    }

    #[test]
    fn a_server_that_names_another_issuer_or_another_resource_is_not_trusted() {
        let impostor = oauth(Options { wrong_issuer: true, ..Options::default() });
        let err = discover(&impostor.mcp_url()).unwrap_err();
        assert!(err.contains("could not find how to sign in"), "{err}");
        let other = oauth(Options { wrong_resource: true, ..Options::default() });
        let metadata = discover(&other.mcp_url()).unwrap();
        assert_eq!(metadata.authorization_endpoint, format!("{}/authorize", other.base()));
        assert!(!other.seen_at("/.well-known/oauth-protected-resource/mcp").is_empty());
    }

    #[test]
    fn the_metadata_address_of_the_challenge_must_stay_on_the_origin_of_the_server() {
        let mcp = "https://mcp.example.com/mcp";
        let challenge = |url: &str| Challenge { resource_metadata: Some(url.to_string()), scope: None };
        let own = resource_candidates(mcp, Some(&challenge("https://mcp.example.com/.well-known/p")));
        assert_eq!(own[0], "https://mcp.example.com/.well-known/p");
        for foreign in ["https://evil.example.net/p", "http://mcp.example.com/p", "https://mcp.example.com:8443/p"] {
            let candidates = resource_candidates(mcp, Some(&challenge(foreign)));
            assert!(candidates.iter().all(|url| !url.contains("/p")), "{candidates:?}");
        }
    }
}
