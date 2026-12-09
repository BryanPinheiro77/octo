use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::channels::{self, TelegramView};
use crate::paths::Home;
use crate::util::now_ms;
use crate::vault::{self, Secret, Vault};

#[cfg(test)]
pub(crate) mod fake;

pub const API: &str = "https://api.telegram.org";
pub const API_ENV: &str = "OCTO_TELEGRAM_API";
pub const MAX_MESSAGE_UNITS: usize = 4096;
pub const MAX_INCOMING_CHARS: usize = 4000;
pub const MAX_PARTS: usize = 6;
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BODY_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TOKEN_CHARS: usize = 128;
const MIN_SECRET_CHARS: usize = 20;
const MASK: &str = "***";
const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];
const CUT_NOTE: &str = "\n(the rest was cut)";

pub const BAD_TOKEN: &str = "that does not look like a bot token; copy it from @BotFather";

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Conflict,
    Unauthorized,
    Limited(u64),
    Refused(String),
    Unreachable,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Conflict => {
                f.write_str("another program is reading this bot's messages; stop it or use another bot")
            }
            Failure::Unauthorized => f.write_str("Telegram does not accept this token; set it again"),
            Failure::Limited(seconds) => write!(f, "Telegram asked to wait {seconds} seconds"),
            Failure::Refused(reason) => write!(f, "Telegram refused the request: {reason}"),
            Failure::Unreachable => f.write_str("could not reach Telegram"),
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Me {
    pub id: i64,
    #[serde(default)]
    pub username: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
}

impl User {
    pub fn display(&self) -> String {
        let full = [Some(self.first_name.as_str()), self.last_name.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        match (full.is_empty(), &self.username) {
            (false, _) => full,
            (true, Some(username)) => format!("@{username}"),
            (true, None) => self.id.to_string(),
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Chat {
    pub id: i64,
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Message {
    #[serde(default)]
    pub message_id: i64,
    pub chat: Chat,
    #[serde(default)]
    pub from: Option<User>,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Callback {
    pub id: String,
    pub from: User,
    #[serde(default)]
    pub data: Option<String>,
    #[serde(default)]
    pub message: Option<Message>,
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub callback_query: Option<Callback>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Batch {
    pub last: Option<i64>,
    pub updates: Vec<Update>,
}

pub struct Api {
    base: String,
    token: Secret,
    agent: ureq::Agent,
}

pub fn api_base() -> String {
    match std::env::var(API_ENV) {
        Ok(text) if loopback(&text) => text.trim_end_matches('/').to_string(),
        _ => API.to_string(),
    }
}

fn loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    if rest.contains('@') {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = match authority.rfind(']') {
        Some(end) => (&authority[..=end], authority[end + 1..].strip_prefix(':')),
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    LOOPBACK_HOSTS.contains(&host)
        && authority.len() == host.len() + port.map_or(0, |port| port.len() + 1)
        && port.is_none_or(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
}

pub fn valid_token(text: &str) -> bool {
    let Some((id, secret)) = text.split_once(':') else { return false };
    text.len() <= MAX_TOKEN_CHARS
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && secret.len() >= MIN_SECRET_CHARS
        && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn redact(text: &str, token: &str) -> String {
    if token.is_empty() { text.to_string() } else { text.replace(token, MASK) }
}

pub fn split_text(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        if parts.len() == MAX_PARTS {
            if let Some(last) = parts.last_mut() {
                last.push_str(CUT_NOTE);
            }
            break;
        }
        let mut units = 0;
        let mut end = rest.len();
        for (at, c) in rest.char_indices() {
            units += c.len_utf16();
            if units > MAX_MESSAGE_UNITS {
                end = at;
                break;
            }
        }
        if end < rest.len() {
            let head = &rest[..end];
            let half = head.len() / 2;
            if let Some(newline) = head.rfind('\n').filter(|at| *at >= half) {
                end = newline + 1;
            }
        }
        parts.push(rest[..end].trim_end().to_string());
        rest = rest[end..].trim_start();
    }
    parts
}

impl Api {
    pub fn new(base: &str, token: Secret) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(CALL_TIMEOUT))
            .https_only(base.starts_with("https://"))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .user_agent(format!("octo/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Self { base: base.trim_end_matches('/').to_string(), token, agent }
    }

    fn call(&self, method: &str, body: &Value, timeout: Duration) -> Result<Value, Failure> {
        let url = format!("{}/bot{}/{method}", self.base, self.token.expose());
        let data = serde_json::to_vec(body).map_err(|_| Failure::Unreachable)?;
        let mut response = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .config()
            .timeout_global(Some(timeout))
            .build()
            .send(&data[..])
            .map_err(|_| Failure::Unreachable)?;
        let status = response.status().as_u16();
        let bytes =
            response.body_mut().with_config().limit(MAX_BODY_BYTES).read_to_vec().map_err(|_| Failure::Unreachable)?;
        let answer: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if answer["ok"] == true {
            return Ok(answer["result"].clone());
        }
        let code = answer["error_code"].as_u64().unwrap_or(u64::from(status));
        Err(match code {
            401 | 404 => Failure::Unauthorized,
            409 => Failure::Conflict,
            429 => Failure::Limited(answer["parameters"]["retry_after"].as_u64().unwrap_or(1).clamp(1, 60)),
            _ => {
                let reason = answer["description"].as_str().unwrap_or("unknown reason");
                Failure::Refused(redact(reason, self.token.expose()).chars().take(200).collect())
            }
        })
    }

    pub fn get_me(&self) -> Result<Me, Failure> {
        let result = self.call("getMe", &json!({}), CALL_TIMEOUT)?;
        serde_json::from_value(result).map_err(|_| Failure::Unreachable)
    }

    pub fn get_updates(&self, offset: i64, wait: u64) -> Result<Batch, Failure> {
        let body = json!({ "offset": offset, "timeout": wait, "allowed_updates": ["message", "callback_query"] });
        let result = self.call("getUpdates", &body, CALL_TIMEOUT + Duration::from_secs(wait))?;
        let items = result.as_array().cloned().unwrap_or_default();
        let last = items.iter().filter_map(|item| item["update_id"].as_i64()).max();
        let updates = items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect();
        Ok(Batch { last, updates })
    }

    pub fn send_message(&self, chat: i64, text: &str, buttons: &[(&str, String)]) -> Result<(), Failure> {
        let parts = split_text(text);
        let last = parts.len().saturating_sub(1);
        for (at, part) in parts.iter().enumerate() {
            let mut body = json!({ "chat_id": chat, "text": part, "disable_web_page_preview": true });
            if at == last && !buttons.is_empty() {
                let row: Vec<Value> =
                    buttons.iter().map(|(label, data)| json!({ "text": label, "callback_data": data })).collect();
                body["reply_markup"] = json!({ "inline_keyboard": [row] });
            }
            self.call("sendMessage", &body, CALL_TIMEOUT)?;
        }
        Ok(())
    }

    pub fn answer_callback(&self, id: &str, text: &str) -> Result<(), Failure> {
        self.call("answerCallbackQuery", &json!({ "callback_query_id": id, "text": text }), CALL_TIMEOUT).map(|_| ())
    }

    pub fn clear_buttons(&self, chat: i64, message: i64) -> Result<(), Failure> {
        let body = json!({ "chat_id": chat, "message_id": message, "reply_markup": { "inline_keyboard": [] } });
        self.call("editMessageReplyMarkup", &body, CALL_TIMEOUT).map(|_| ())
    }
}

pub fn set_token(home: &Home, vault: &Vault, base: &str, token: &str) -> Result<(), String> {
    let token = token.trim();
    if !valid_token(token) {
        return Err(BAD_TOKEN.to_string());
    }
    let me = Api::new(base, Secret::new(token)).get_me().map_err(|failure| failure.to_string())?;
    vault.set(vault::TELEGRAM_TOKEN, &Secret::new(token)).map_err(|err| err.to_string())?;
    let now = now_ms();
    channels::edit(home, |channels| {
        let telegram = &mut channels.telegram;
        if telegram.username != me.username {
            telegram.offset = 0;
        }
        telegram.enabled = true;
        telegram.username = me.username;
        telegram.revision = now;
        telegram.problem.clear();
        Ok(())
    })
    .map(|_| ())
}

pub fn remove(home: &Home, vault: &Vault) -> Result<(), String> {
    vault.delete(vault::TELEGRAM_TOKEN).map_err(|err| err.to_string())?;
    channels::edit(home, |channels| {
        *channels = channels::Channels::default();
        Ok(())
    })
    .map(|_| ())
}

pub fn configured(vault: Option<&Vault>) -> bool {
    vault.is_some_and(|vault| vault.get(vault::TELEGRAM_TOKEN).ok().flatten().is_some())
}

pub fn view(home: &Home) -> TelegramView {
    let configured = configured(Vault::open(home).ok().as_ref());
    channels::load(home).telegram.view(configured, now_ms())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fake::Fake;

    const TOKEN: &str = "123456:abcdefghijklmnopqrstuvwxyz_-0123";

    fn api(fake: &Fake) -> Api {
        Api::new(&fake.base(), Secret::new(TOKEN))
    }

    #[test]
    fn a_token_has_an_id_a_colon_and_a_long_secret() {
        assert!(valid_token(TOKEN));
        for bad in [
            "",
            "abc",
            "123:short",
            "12a:abcdefghijklmnopqrstuvwxyz",
            ":abcdefghijklmnopqrstuvwxyz",
            &format!("1:{}", "a".repeat(200)),
        ] {
            assert!(!valid_token(bad), "{bad}");
        }
        assert!(!valid_token("1:abcdefghijklmnopqrstuvwxyz\n"));
    }

    #[test]
    fn text_is_cut_at_4096_units_preferring_a_line_end_and_a_runaway_text_is_capped() {
        assert_eq!(split_text("  hello  "), ["hello"]);
        assert!(split_text(" \n ").is_empty());
        let long = "x".repeat(MAX_MESSAGE_UNITS * 2 + 10);
        let parts = split_text(&long);
        assert_eq!(parts.iter().map(String::len).collect::<Vec<_>>(), [4096, 4096, 10]);
        let lines = format!("{}\n{}", "a".repeat(3000), "b".repeat(3000));
        assert_eq!(split_text(&lines), ["a".repeat(3000), "b".repeat(3000)]);
        let wide = "😀".repeat(MAX_MESSAGE_UNITS);
        let parts = split_text(&wide);
        assert!(parts.iter().all(|part| part.encode_utf16().count() <= MAX_MESSAGE_UNITS));
        assert_eq!(parts.len(), 2);
        let huge = "y".repeat(MAX_MESSAGE_UNITS * (MAX_PARTS + 3));
        let parts = split_text(&huge);
        assert_eq!(parts.len(), MAX_PARTS);
        assert!(parts.last().unwrap().ends_with(CUT_NOTE));
    }

    #[test]
    fn the_token_is_masked_wherever_it_could_be_echoed() {
        assert_eq!(redact(&format!("bad /bot{TOKEN}/x"), TOKEN), "bad /bot***/x");
        assert_eq!(redact("nothing", ""), "nothing");
        let shown =
            format!("{} {} {} {}", Failure::Conflict, Failure::Unauthorized, Failure::Unreachable, Failure::Limited(3));
        assert!(!shown.contains(TOKEN));
    }

    #[test]
    fn only_a_loopback_address_replaces_the_telegram_address() {
        for good in ["http://127.0.0.1:8080", "http://localhost:1", "http://[::1]:9", "http://127.0.0.1"] {
            assert!(loopback(good), "{good}");
        }
        for bad in [
            "https://evil.example",
            "http://127.0.0.1.evil.example",
            "http://evil.example/127.0.0.1",
            "http://localhost.evil.example",
            "http://127.0.0.1:80@evil.example/",
            "http://127.0.0.1@evil.example",
            "http://localhost:80@evil.example:443/x",
            "http://evil.example/@127.0.0.1",
            "http://127.0.0.1:80x",
            "http://127.0.0.1:",
            "http://[::1]x",
        ] {
            assert!(!loopback(bad), "{bad}");
        }
    }

    #[test]
    fn the_bot_is_asked_who_it_is_and_updates_come_with_the_last_id_even_when_one_is_not_understood() {
        let fake = Fake::start(TOKEN);
        fake.push_text(10, 5, "Ana", "hello");
        fake.push_raw(serde_json::json!({ "update_id": 11, "edited_message": {} }));
        let api = api(&fake);
        assert_eq!(api.get_me().unwrap(), Me { id: 99, username: "octo_test_bot".into() });
        let batch = api.get_updates(0, 0).unwrap();
        assert_eq!(batch.last, Some(11));
        assert_eq!(batch.updates.len(), 2);
        assert_eq!(batch.updates[0].message.as_ref().unwrap().text.as_deref(), Some("hello"));
        assert_eq!(api.get_updates(11, 0).unwrap().updates.len(), 1, "the offset keeps what it names");
        assert_eq!(api.get_updates(12, 0).unwrap(), Batch { last: None, updates: Vec::new() });
    }

    #[test]
    fn telegram_answers_are_told_apart_and_none_of_them_shows_the_token() {
        let fake = Fake::start(TOKEN);
        let api = api(&fake);
        fake.fail_next("getUpdates", 409, "Conflict: terminated by other getUpdates request");
        assert_eq!(api.get_updates(0, 0).unwrap_err(), Failure::Conflict);
        fake.fail_next("getUpdates", 429, "Too Many Requests: retry after 7");
        assert_eq!(api.get_updates(0, 0).unwrap_err(), Failure::Limited(7));
        fake.fail_next("sendMessage", 400, &format!("Bad Request: /bot{TOKEN}/sendMessage is broken"));
        let refused = api.send_message(1, "x", &[]).unwrap_err();
        assert!(matches!(&refused, Failure::Refused(reason) if reason.contains("***") && !reason.contains(TOKEN)));
        let wrong = Api::new(&fake.base(), Secret::new("1:wrongwrongwrongwrongwrong"));
        assert_eq!(wrong.get_me().unwrap_err(), Failure::Unauthorized);
    }

    #[test]
    fn an_unreachable_server_is_reported_without_the_address_that_holds_the_token() {
        let fake = Fake::start(TOKEN);
        let base = fake.base();
        drop(fake);
        let failure = Api::new(&base, Secret::new(TOKEN)).get_me().unwrap_err();
        assert_eq!(failure, Failure::Unreachable);
        assert!(!format!("{failure} {failure:?}").contains(TOKEN));
    }

    #[test]
    fn a_long_message_goes_out_in_parts_and_only_the_last_has_the_buttons() {
        let fake = Fake::start(TOKEN);
        api(&fake).send_message(5, &"z".repeat(5000), &[("Approve", "a:1".into()), ("Deny", "d:1".into())]).unwrap();
        let sent = fake.sent("sendMessage");
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().all(|body| body["text"].as_str().unwrap().len() <= 4096));
        assert!(sent[0].get("reply_markup").is_none());
        assert_eq!(sent[1]["reply_markup"]["inline_keyboard"][0][1]["callback_data"], "d:1");
    }
}
