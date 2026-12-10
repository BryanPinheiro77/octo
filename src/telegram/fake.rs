use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct State {
    updates: Vec<Value>,
    sent: Vec<(String, Value)>,
    paths: Vec<String>,
    forced: HashMap<String, VecDeque<(u16, String)>>,
}

pub struct Fake {
    port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

fn serve(mut stream: TcpStream, token: &str, state: &Mutex<State>) {
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
        if buffer.len() > MAX_REQUEST_BYTES {
            return;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let path = head.split_whitespace().nth(1).unwrap_or_default().to_string();
    let length = head
        .lines()
        .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse().ok()))
        .unwrap_or(0usize);
    while buffer.len() < head_end + length && buffer.len() < MAX_REQUEST_BYTES {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    let body: Value = serde_json::from_slice(&buffer[head_end.min(buffer.len())..]).unwrap_or(Value::Null);
    let (status, answer) = answer(&path, token, body, state);
    let text = answer.to_string();
    let reply = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(reply.as_bytes());
}

fn failure(status: u16, description: &str) -> (u16, Value) {
    let retry = description.rsplit("retry after ").next().and_then(|n| n.parse::<u64>().ok());
    let mut body = json!({ "ok": false, "error_code": status, "description": description });
    if let (429, Some(seconds)) = (status, retry) {
        body["parameters"] = json!({ "retry_after": seconds });
    }
    (status, body)
}

fn answer(path: &str, token: &str, body: Value, state: &Mutex<State>) -> (u16, Value) {
    let mut state = state.lock().unwrap();
    state.paths.push(path.to_string());
    let Some(method) = path.strip_prefix(&format!("/bot{token}/")) else {
        return failure(401, "Unauthorized");
    };
    let method = method.to_string();
    if let Some((status, description)) = state.forced.get_mut(&method).and_then(VecDeque::pop_front) {
        return failure(status, &description);
    }
    state.sent.push((method.clone(), body.clone()));
    match method.as_str() {
        "getMe" => (200, json!({ "ok": true, "result": { "id": 99, "is_bot": true, "username": "octo_test_bot" } })),
        "getUpdates" => {
            let offset = body["offset"].as_i64().unwrap_or(0);
            let found: Vec<Value> = state
                .updates
                .iter()
                .filter(|update| update["update_id"].as_i64().unwrap_or(0) >= offset)
                .cloned()
                .collect();
            (200, json!({ "ok": true, "result": found }))
        }
        _ => (200, json!({ "ok": true, "result": true })),
    }
}

impl Fake {
    pub fn start(token: &str) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, flag, expected) = (Arc::clone(&state), Arc::clone(&stop), token.to_string());
        thread::spawn(move || {
            for stream in listener.incoming() {
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = stream {
                    let (state, token) = (Arc::clone(&shared), expected.clone());
                    thread::spawn(move || serve(stream, &token, &state));
                }
            }
        });
        Self { port, state, stop }
    }

    pub fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn push_raw(&self, update: Value) {
        self.state.lock().unwrap().updates.push(update);
    }

    pub fn push_text(&self, update_id: i64, from: i64, name: &str, text: &str) {
        self.push_raw(json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "chat": { "id": from, "type": "private" },
                "from": { "id": from, "first_name": name },
                "text": text
            }
        }));
    }

    pub fn push_callback(&self, update_id: i64, from: i64, data: &str) {
        self.push_raw(json!({
            "update_id": update_id,
            "callback_query": {
                "id": format!("cb{update_id}"),
                "from": { "id": from, "first_name": "Cb" },
                "data": data,
                "message": { "message_id": 500, "chat": { "id": from, "type": "private" } }
            }
        }));
    }

    pub fn fail_next(&self, method: &str, status: u16, description: &str) {
        self.state
            .lock()
            .unwrap()
            .forced
            .entry(method.to_string())
            .or_default()
            .push_back((status, description.to_string()));
    }

    pub fn sent(&self, method: &str) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        state.sent.iter().filter(|(name, _)| name == method).map(|(_, body)| body.clone()).collect()
    }

    pub fn texts(&self) -> Vec<(i64, String)> {
        self.sent("sendMessage")
            .iter()
            .map(|body| (body["chat_id"].as_i64().unwrap_or(0), body["text"].as_str().unwrap_or_default().to_string()))
            .collect()
    }

    pub fn paths(&self) -> Vec<String> {
        self.state.lock().unwrap().paths.clone()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }
}
