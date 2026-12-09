use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BODY_BYTES: u64 = 1024 * 1024;
const SECURE: &str = "https://";
const UNRESERVED_EXTRA: &[u8] = b"-._~";

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub www_authenticate: Option<String>,
    pub session: Option<String>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

fn agent(url: &str) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .https_only(url.starts_with(SECURE))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent(format!("octo/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn read(url: &str, mut response: ureq::http::Response<ureq::Body>) -> Result<Reply, String> {
    let header = |name: &str| response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_string);
    let content_type = header("content-type").unwrap_or_default();
    let www_authenticate = header("www-authenticate");
    let session = header("mcp-session-id");
    let status = response.status().as_u16();
    if response.status().is_redirection() {
        return Err(format!("{} answered with a redirect, which Octo does not follow", host_of(url)));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY_BYTES)
        .read_to_vec()
        .map_err(|err| format!("could not read the answer: {err}"))?;
    Ok(Reply { status, content_type, www_authenticate, session, body })
}

fn unreachable(url: &str, err: ureq::Error) -> String {
    format!("could not reach {}: {err}", host_of(url))
}

pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?']).next().unwrap_or(rest)
}

pub fn get(url: &str, headers: &[(&str, String)]) -> Result<Reply, String> {
    let mut request = agent(url).get(url);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    read(url, request.call().map_err(|err| unreachable(url, err))?)
}

pub fn post(url: &str, content_type: &str, headers: &[(&str, String)], body: &[u8]) -> Result<Reply, String> {
    let mut request = agent(url).post(url).header("Content-Type", content_type);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    read(url, request.send(body).map_err(|err| unreachable(url, err))?)
}

pub fn post_form(url: &str, fields: &[(&str, &str)]) -> Result<Reply, String> {
    let body = form(fields);
    post(url, "application/x-www-form-urlencoded", &[("Accept", "application/json".to_string())], body.as_bytes())
}

pub fn post_json(url: &str, headers: &[(&str, String)], body: &serde_json::Value) -> Result<Reply, String> {
    let data = serde_json::to_vec(body).map_err(|err| err.to_string())?;
    post(url, "application/json", headers, &data)
}

pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || UNRESERVED_EXTRA.contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'+' => out.push(b' '),
            b'%' if at + 2 < bytes.len() && hex(bytes[at + 1]).is_some() && hex(bytes[at + 2]).is_some() => {
                out.push(hex(bytes[at + 1]).unwrap_or(0) * 16 + hex(bytes[at + 2]).unwrap_or(0));
                at += 2;
            }
            byte => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    (byte as char).to_digit(16).map(|digit| digit as u8)
}

pub fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(name, value)| format!("{}={}", encode(name), encode(value))).collect::<Vec<_>>().join("&")
}

pub fn query(text: &str) -> Vec<(String, String)> {
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect()
}

pub fn origin_and_path(url: &str) -> (String, String) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    (format!("{scheme}://{authority}"), path.trim_end_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_is_an_error_and_is_never_followed_with_the_headers() {
        use crate::connectors::fake::{Fake, Options};
        let fake = Fake::start(Options { tools: 1, redirect: true, ..Options::default() });
        let secret = [("X-Api-Key", "sk-never-resent".to_string())];
        let err = post_json(&fake.mcp_url(), &secret, &serde_json::json!({ "id": 1 })).unwrap_err();
        assert!(err.contains("redirect"), "{err}");
        assert!(fake.seen_at("/elsewhere").is_empty());
    }

    #[test]
    fn encoding_keeps_unreserved_characters_and_escapes_the_rest() {
        assert_eq!(encode("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
    }

    #[test]
    fn decoding_reverses_encoding_and_tolerates_broken_escapes() {
        assert_eq!(decode(&encode("a b&c=d/é+")), "a b&c=d/é+");
        assert_eq!(decode("a+b"), "a b");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz%4"), "%zz%4");
    }

    #[test]
    fn forms_and_queries_round_trip() {
        let body = form(&[("grant_type", "authorization_code"), ("redirect_uri", "http://127.0.0.1:9/callback")]);
        assert_eq!(body, "grant_type=authorization_code&redirect_uri=http%3A%2F%2F127.0.0.1%3A9%2Fcallback");
        assert_eq!(
            query(&body),
            vec![
                ("grant_type".to_string(), "authorization_code".to_string()),
                ("redirect_uri".to_string(), "http://127.0.0.1:9/callback".to_string())
            ]
        );
        assert_eq!(query("a=1&&b"), vec![("a".to_string(), "1".to_string()), ("b".to_string(), String::new())]);
    }

    #[test]
    fn origin_and_path_split_a_url() {
        assert_eq!(origin_and_path("https://a.example.com/mcp/"), ("https://a.example.com".into(), "/mcp".into()));
        assert_eq!(origin_and_path("http://127.0.0.1:8080"), ("http://127.0.0.1:8080".into(), String::new()));
        assert_eq!(origin_and_path("https://a.example.com/x?y=1"), ("https://a.example.com".into(), "/x".into()));
        assert_eq!(host_of("https://a.example.com:8443/x"), "a.example.com:8443");
    }
}
