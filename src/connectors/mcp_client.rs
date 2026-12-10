use serde_json::{Value, json};

use super::http::{self, Reply};
use crate::mcp::PROTOCOL_VERSIONS;

const MAX_PAGES: usize = 20;
const CLIENT_NAME: &str = "octo";
const ACCEPT: &str = "application/json, text/event-stream";
const SESSION_HEADER: &str = "Mcp-Session-Id";
const VERSION_HEADER: &str = "MCP-Protocol-Version";

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    Unauthorized,
    Failed(String),
}

fn failed(text: impl Into<String>) -> Problem {
    Problem::Failed(text.into())
}

fn message_of(reply: &Reply, id: u64) -> Option<Value> {
    if reply.content_type.to_ascii_lowercase().contains("text/event-stream") {
        let text = String::from_utf8_lossy(&reply.body);
        return text
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
            .find(|message| message.get("id").and_then(Value::as_u64) == Some(id));
    }
    let value = reply.json()?;
    match value {
        Value::Array(items) => items.into_iter().find(|item| item.get("id").and_then(Value::as_u64) == Some(id)),
        other => Some(other),
    }
}

struct Session<'a> {
    url: &'a str,
    auth: Option<(&'a str, &'a str)>,
    id: Option<String>,
    version: String,
}

impl Session<'_> {
    fn headers(&self) -> Vec<(&str, String)> {
        let mut headers = vec![("Accept", ACCEPT.to_string())];
        if let Some((name, value)) = self.auth {
            headers.push((name, value.to_string()));
        }
        if let Some(id) = &self.id {
            headers.push((SESSION_HEADER, id.clone()));
            headers.push((VERSION_HEADER, self.version.clone()));
        }
        headers
    }

    fn send(&mut self, body: &Value) -> Result<Reply, Problem> {
        let reply = http::post_json(self.url, &self.headers(), body).map_err(failed)?;
        match reply.status {
            401 | 403 => Err(Problem::Unauthorized),
            _ if reply.is_success() => Ok(reply),
            status => Err(failed(format!("the server answered {status}"))),
        }
    }

    fn call(&mut self, id: u64, method: &str, params: Value) -> Result<Value, Problem> {
        let reply = self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        if let Some(session) = &reply.session {
            self.id = Some(session.clone());
        }
        let message = message_of(&reply, id).ok_or_else(|| failed("the server did not answer in MCP"))?;
        if let Some(error) = message.get("error") {
            let text = error.get("message").and_then(Value::as_str).unwrap_or("an error");
            return Err(failed(format!("the server refused {method}: {text}")));
        }
        message.get("result").cloned().ok_or_else(|| failed("the server did not answer in MCP"))
    }
}

pub fn count_tools(url: &str, auth: Option<(&str, &str)>) -> Result<usize, Problem> {
    let mut session = Session { url, auth, id: None, version: PROTOCOL_VERSIONS[0].to_string() };
    let init = session.call(
        1,
        "initialize",
        json!({
            "protocolVersion": PROTOCOL_VERSIONS[0],
            "capabilities": {},
            "clientInfo": { "name": CLIENT_NAME, "version": env!("CARGO_PKG_VERSION") }
        }),
    )?;
    if let Some(version) = init.get("protocolVersion").and_then(Value::as_str) {
        session.version = version.to_string();
    }
    session.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
    let mut total = 0;
    let mut cursor: Option<String> = None;
    for page in 0..MAX_PAGES {
        let params = cursor.as_ref().map_or_else(|| json!({}), |cursor| json!({ "cursor": cursor }));
        let result = session.call(2 + page as u64, "tools/list", params)?;
        total += result.get("tools").and_then(Value::as_array).map_or(0, Vec::len);
        cursor = result.get("nextCursor").and_then(Value::as_str).map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::fake::{Fake, Options};

    #[test]
    fn tools_are_counted_over_a_json_answer() {
        let fake = Fake::start(Options { tools: 3, ..Options::default() });
        assert_eq!(count_tools(&fake.mcp_url(), None), Ok(3));
    }

    #[test]
    fn tools_are_counted_over_an_event_stream_and_across_pages() {
        let fake = Fake::start(Options { tools: 5, page_size: 2, sse: true, ..Options::default() });
        assert_eq!(count_tools(&fake.mcp_url(), None), Ok(5));
    }

    #[test]
    fn the_session_id_is_sent_back_to_the_server() {
        let fake = Fake::start(Options { tools: 1, session: true, ..Options::default() });
        assert_eq!(count_tools(&fake.mcp_url(), None), Ok(1));
        assert!(fake.seen().iter().any(|request| request.session.as_deref() == Some("session-1")));
    }

    #[test]
    fn a_missing_or_wrong_credential_is_unauthorized() {
        let fake = Fake::start(Options { tools: 1, api_key: Some("good".into()), ..Options::default() });
        assert_eq!(count_tools(&fake.mcp_url(), None), Err(Problem::Unauthorized));
        assert_eq!(count_tools(&fake.mcp_url(), Some(("Authorization", "Bearer bad"))), Err(Problem::Unauthorized));
        assert_eq!(count_tools(&fake.mcp_url(), Some(("Authorization", "Bearer good"))), Ok(1));
    }

    #[test]
    fn a_server_that_does_not_speak_mcp_fails_cleanly() {
        let fake = Fake::start(Options { not_mcp: true, ..Options::default() });
        assert!(matches!(count_tools(&fake.mcp_url(), None), Err(Problem::Failed(_))));
    }

    #[test]
    fn an_unreachable_server_fails_cleanly() {
        assert!(matches!(count_tools("http://127.0.0.1:1/mcp", None), Err(Problem::Failed(_))));
    }
}
