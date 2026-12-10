use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Auth, Transport};
use crate::fsutil;
use crate::orchestrator::relay;
use crate::paths::Home;

pub const FILE: &str = "connectors.json";
const LOCK_FILE: &str = "connectors.lock";
const LOCK_WAIT: Duration = Duration::from_secs(5);
pub const MAX_CONNECTIONS: usize = 100;
pub const CUSTOM_PREFIX: &str = "custom-";
pub const ACCESS_TOKEN: &str = "access_token";
pub const REFRESH_TOKEN: &str = "refresh_token";
pub const API_KEY: &str = "api_key";
pub const CLIENT_SECRET: &str = "client_secret";
pub const SECRET_KINDS: [&str; 4] = [ACCESS_TOKEN, REFRESH_TOKEN, API_KEY, CLIENT_SECRET];

pub const UNKNOWN: &str = "that connector is not connected";
const TOO_MANY: &str = "too many connectors; remove some first";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Connected,
    NeedsLogin,
    Disabled,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Connected => "connected",
            Status::NeedsLogin => "needs_login",
            Status::Disabled => "disabled",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub client_id: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revocation_endpoint: Option<String>,
    pub resource: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub url: String,
    pub transport: Transport,
    pub auth: Auth,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration: Option<Registration>,
    pub created_at: u64,
    pub updated_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub id: String,
    pub name: String,
    pub url: String,
    pub transport: Transport,
    pub auth: Auth,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub expires_at: Option<u64>,
    pub created_at: u64,
    pub updated_at: u64,
}

impl Connection {
    pub fn view(&self) -> ConnectionView {
        ConnectionView {
            id: self.id.clone(),
            name: self.name.clone(),
            url: self.url.clone(),
            transport: self.transport,
            auth: self.auth,
            status: self.status,
            header: self.header.clone(),
            scopes: self.scopes.clone(),
            expires_at: self.expires_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Connections {
    #[serde(default)]
    next: u64,
    #[serde(default)]
    connections: Vec<Connection>,
}

impl Connections {
    pub fn connections(&self) -> &[Connection] {
        &self.connections
    }

    pub fn find(&self, id: &str) -> Option<&Connection> {
        self.connections.iter().find(|connection| connection.id == id)
    }

    pub fn find_by_url(&self, url: &str) -> Option<&Connection> {
        self.connections.iter().find(|connection| connection.url.eq_ignore_ascii_case(url))
    }

    pub fn next_custom_id(&mut self) -> String {
        self.next += 1;
        format!("{CUSTOM_PREFIX}{}", self.next)
    }

    pub fn upsert(&mut self, connection: Connection) -> Result<(), String> {
        if let Some(known) = self.connections.iter_mut().find(|known| known.id == connection.id) {
            *known = connection;
            return Ok(());
        }
        if self.connections.len() >= MAX_CONNECTIONS {
            return Err(TOO_MANY.to_string());
        }
        self.connections.push(connection);
        Ok(())
    }

    pub fn change(&mut self, id: &str, change: impl FnOnce(&mut Connection)) -> Result<(), String> {
        let connection = self.connections.iter_mut().find(|connection| connection.id == id).ok_or(UNKNOWN)?;
        change(connection);
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<Connection, String> {
        let position = self.connections.iter().position(|connection| connection.id == id).ok_or(UNKNOWN)?;
        Ok(self.connections.remove(position))
    }
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

pub fn load(home: &Home) -> Connections {
    fsutil::read_json_opt::<Connections>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn edit<T>(
    home: &Home,
    change: impl FnOnce(&mut Connections) -> Result<T, String>,
) -> Result<(Connections, T), String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let before = load(home);
    let mut connections = before.clone();
    let made = change(&mut connections)?;
    if connections != before {
        save(home, &connections).map_err(|err| format!("could not keep the connectors: {err}"))?;
    }
    Ok((connections, made))
}

fn save(home: &Home, connections: &Connections) -> io::Result<()> {
    if connections.connections.is_empty() && connections.next == 0 {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), connections)
}

pub fn refresh_lock(home: &Home, id: &str) -> PathBuf {
    home.root().join(format!("connector-{id}.lock"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::now_ms;

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-connections-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    pub(crate) fn sample(id: &str) -> Connection {
        Connection {
            id: id.into(),
            name: id.into(),
            url: format!("https://{id}.example.com/mcp"),
            transport: Transport::StreamableHttp,
            auth: Auth::ApiKey,
            status: Status::Connected,
            header: None,
            scopes: Vec::new(),
            expires_at: None,
            registration: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn connections_are_kept_between_edits_and_found_by_id_or_url() {
        let home = temp_home("keep");
        assert!(load(&home).connections().is_empty());
        edit(&home, |all| all.upsert(sample("github"))).unwrap();
        let all = load(&home);
        assert_eq!(all.find("github").unwrap().name, "github");
        assert!(all.find_by_url("HTTPS://GITHUB.example.com/mcp").is_some());
        assert!(all.find("notion").is_none());
    }

    #[test]
    fn upserting_replaces_and_changing_updates_one_connection() {
        let home = temp_home("upsert");
        edit(&home, |all| {
            all.upsert(sample("a"))?;
            all.upsert(sample("b"))
        })
        .unwrap();
        edit(&home, |all| {
            all.change("a", |connection| connection.status = Status::NeedsLogin)?;
            let mut other = sample("b");
            other.name = "Renamed".into();
            all.upsert(other)
        })
        .unwrap();
        let all = load(&home);
        assert_eq!(all.connections().len(), 2);
        assert_eq!(all.find("a").unwrap().status, Status::NeedsLogin);
        assert_eq!(all.find("b").unwrap().name, "Renamed");
        assert_eq!(edit(&home, |all| all.change("zzz", |_| {})).unwrap_err(), UNKNOWN);
    }

    #[test]
    fn removing_the_last_connection_removes_the_file_unless_custom_ids_were_handed_out() {
        let home = temp_home("remove");
        edit(&home, |all| all.upsert(sample("a"))).unwrap();
        assert!(path(&home).exists());
        edit(&home, |all| all.remove("a").map(|_| ())).unwrap();
        assert!(!path(&home).exists());
        edit(&home, |all| {
            let id = all.next_custom_id();
            assert_eq!(id, "custom-1");
            all.upsert(sample(&id))
        })
        .unwrap();
        edit(&home, |all| all.remove("custom-1").map(|_| ())).unwrap();
        let next = edit(&home, |all| Ok(all.next_custom_id())).unwrap().1;
        assert_eq!(next, "custom-2");
    }

    #[test]
    fn the_number_of_connections_is_bounded() {
        let mut all = Connections::default();
        for number in 0..MAX_CONNECTIONS {
            all.upsert(sample(&format!("c{number}"))).unwrap();
        }
        assert_eq!(all.upsert(sample("one-more")).unwrap_err(), TOO_MANY);
        all.upsert(sample("c0")).unwrap();
    }

    #[test]
    fn the_view_carries_no_registration_and_the_file_never_holds_a_token() {
        let home = temp_home("view");
        let mut connection = sample("notion");
        connection.auth = Auth::Oauth;
        connection.registration = Some(Registration {
            client_id: "client-1".into(),
            authorization_endpoint: "https://a.example.com/authorize".into(),
            token_endpoint: "https://a.example.com/token".into(),
            revocation_endpoint: None,
            resource: connection.url.clone(),
        });
        edit(&home, |all| all.upsert(connection.clone())).unwrap();
        let view = serde_json::to_string(&connection.view()).unwrap();
        assert!(!view.contains("client-1") && !view.contains("token"));
        let text = std::fs::read_to_string(path(&home)).unwrap();
        assert!(text.contains("client-1") && !text.contains("access_token") && !text.contains("secret"));
    }

    #[test]
    fn a_connection_file_without_optional_fields_still_loads() {
        let home = temp_home("legacy");
        std::fs::write(
            path(&home),
            r#"{"connections":[{"id":"a","name":"A","url":"https://a.example.com/mcp","transport":"streamable_http","auth":"none","status":"connected","created_at":1,"updated_at":2}]}"#,
        )
        .unwrap();
        let all = load(&home);
        assert_eq!(all.find("a").unwrap().scopes.len(), 0);
    }
}
