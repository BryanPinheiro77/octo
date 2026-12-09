use std::io;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use super::connections::{
    self, ACCESS_TOKEN, API_KEY, CLIENT_SECRET, Connection, ConnectionView, REFRESH_TOKEN, Registration, Status,
};
use super::mcp_client::{self, Problem};
use super::oauth::{self, Login, RefreshError, Tokens};
use super::{ApiKey, Auth, CatalogEntry, Transport, load, parse_custom_url};
use crate::orchestrator::relay;
use crate::paths::Home;
use crate::util::now_ms;
use crate::vault::{Secret, Vault, connector_name};

pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const REFRESH_MARGIN_MS: u64 = 5 * 60 * 1000;
const REFRESH_LOCK_WAIT: Duration = Duration::from_secs(30);
const MAX_NAME_CHARS: usize = 60;
const MAX_KEY_BYTES: usize = 8 * 1024;
const MAX_HEADER_CHARS: usize = 64;
const BEARER: &str = "Bearer";
const AUTHORIZATION: &str = "Authorization";
const GIVE_ONE: &str = "give a connector id or a URL";
const GIVE_ONLY_ONE: &str = "give a connector id or a URL, not both";
const NO_KEY: &str = "give the API key";
const BAD_KEY: &str = "the API key must be one line of at most 8192 characters";
const BAD_HEADER: &str = "the header name can only have letters, digits and dashes";
const NO_LOGIN_NEEDED: &str = "this connector does not use OAuth";
const DISABLED: &str = "that connector is disabled";
const BAD_NAME: &str = "a connector name can have up to 60 characters";

pub fn needs_login(id: &str) -> String {
    format!("the login of {id} expired; sign in again with: octo connector add {id}")
}

fn problem(err: io::Error) -> String {
    err.to_string()
}

pub fn open_vault(home: &Home) -> Result<Vault, String> {
    Vault::open(home).map_err(|err| format!("the secret store is not available: {err}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub id: String,
    pub name: String,
    pub url: String,
    pub transport: Transport,
    pub auth: Auth,
}

fn from_entry(entry: &CatalogEntry) -> Resolved {
    Resolved {
        id: entry.id.clone(),
        name: entry.name.clone(),
        url: entry.url.clone(),
        transport: entry.transport,
        auth: entry.auth,
    }
}

fn clean_name(name: Option<&str>) -> Result<Option<String>, String> {
    let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) else { return Ok(None) };
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(BAD_NAME.to_string());
    }
    Ok(Some(name.to_string()))
}

pub fn resolve(home: &Home, id: Option<&str>, url: Option<&str>, name: Option<&str>) -> Result<Resolved, String> {
    let name = clean_name(name)?;
    let catalog = load()?;
    let mut resolved =
        match (id.map(str::trim).filter(|id| !id.is_empty()), url.map(str::trim).filter(|url| !url.is_empty())) {
            (Some(_), Some(_)) => return Err(GIVE_ONLY_ONE.to_string()),
            (None, None) => return Err(GIVE_ONE.to_string()),
            (Some(id), None) => {
                let known = connections::load(home);
                match (catalog.iter().find(|entry| entry.id == id), known.find(id)) {
                    (Some(entry), _) => from_entry(entry),
                    (None, Some(connection)) => Resolved {
                        id: connection.id.clone(),
                        name: connection.name.clone(),
                        url: connection.url.clone(),
                        transport: connection.transport,
                        auth: connection.auth,
                    },
                    (None, None) => return Err(format!("\"{id}\" is not in the catalog; add it with its URL")),
                }
            }
            (None, Some(url)) => {
                let url = parse_custom_url(url)?;
                let known = connections::load(home);
                match (catalog.iter().find(|entry| entry.url.eq_ignore_ascii_case(&url)), known.find_by_url(&url)) {
                    (Some(entry), _) => from_entry(entry),
                    (None, Some(connection)) => Resolved {
                        id: connection.id.clone(),
                        name: connection.name.clone(),
                        url: connection.url.clone(),
                        transport: connection.transport,
                        auth: connection.auth,
                    },
                    (None, None) => {
                        let (_, id) = connections::edit(home, |all| Ok(all.next_custom_id()))?;
                        let host = super::http::host_of(&url).to_string();
                        Resolved { id, name: host, url, transport: Transport::StreamableHttp, auth: Auth::Oauth }
                    }
                }
            }
        };
    if let Some(name) = name {
        resolved.name = name;
    }
    Ok(resolved)
}

fn clean_key(key: &ApiKey) -> Result<(), String> {
    let text = key.expose().trim();
    if text.is_empty() {
        return Err(NO_KEY.to_string());
    }
    if text.len() > MAX_KEY_BYTES || text.chars().any(char::is_control) {
        return Err(BAD_KEY.to_string());
    }
    Ok(())
}

fn clean_header(name: &str) -> Result<String, String> {
    let name = name.trim();
    let valid = !name.is_empty()
        && name.len() <= MAX_HEADER_CHARS
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if valid { Ok(name.to_string()) } else { Err(BAD_HEADER.to_string()) }
}

fn secret_name(id: &str, kind: &str) -> String {
    connector_name(id, kind)
}

fn forget_secrets(vault: &Vault, id: &str, kinds: &[&str]) -> Result<(), String> {
    kinds.iter().try_for_each(|kind| vault.delete(&secret_name(id, kind)).map_err(problem))
}

fn base_connection(resolved: &Resolved, auth: Auth, now: u64, previous: Option<&Connection>) -> Connection {
    Connection {
        id: resolved.id.clone(),
        name: resolved.name.clone(),
        url: resolved.url.clone(),
        transport: resolved.transport,
        auth,
        status: Status::Connected,
        header: None,
        scopes: Vec::new(),
        expires_at: None,
        registration: None,
        created_at: previous.map_or(now, |connection| connection.created_at),
        updated_at: now,
    }
}

fn save(home: &Home, connection: Connection) -> Result<ConnectionView, String> {
    let view = connection.view();
    connections::edit(home, |all| all.upsert(connection))?;
    Ok(view)
}

pub fn connect_without_login(
    home: &Home,
    vault: &Vault,
    resolved: &Resolved,
    auth: Auth,
    key: Option<&ApiKey>,
    header: Option<&str>,
) -> Result<ConnectionView, String> {
    if auth == Auth::Oauth {
        return Err("sign in to an OAuth connector with its login".to_string());
    }
    let header = header.map(clean_header).transpose()?;
    forget_secrets(vault, &resolved.id, &[ACCESS_TOKEN, REFRESH_TOKEN, CLIENT_SECRET])?;
    match (auth, key) {
        (Auth::ApiKey, Some(key)) => {
            clean_key(key)?;
            vault.set(&secret_name(&resolved.id, API_KEY), &Secret::new(key.expose().trim())).map_err(problem)?;
        }
        (Auth::ApiKey, None) => return Err(NO_KEY.to_string()),
        (_, _) => forget_secrets(vault, &resolved.id, &[API_KEY])?,
    }
    let previous = connections::load(home).find(&resolved.id).cloned();
    let mut connection = base_connection(resolved, auth, now_ms(), previous.as_ref());
    connection.header = header.filter(|_| auth == Auth::ApiKey);
    save(home, connection)
}

pub struct PendingLogin {
    login: Login,
    resolved: Resolved,
}

impl PendingLogin {
    pub fn url(&self) -> &str {
        self.login.url()
    }

    pub fn id(&self) -> &str {
        &self.resolved.id
    }
}

pub fn begin_login(resolved: Resolved) -> Result<PendingLogin, String> {
    if resolved.auth != Auth::Oauth {
        return Err(NO_LOGIN_NEEDED.to_string());
    }
    Ok(PendingLogin { login: Login::begin(&resolved.url)?, resolved })
}

fn expiry(tokens: &Tokens, now: u64) -> Option<u64> {
    tokens.expires_in.map(|seconds| now.saturating_add(seconds.saturating_mul(1000)))
}

fn scopes_of(tokens: &Tokens, fallback: &[String]) -> Vec<String> {
    match &tokens.scope {
        Some(scope) => scope.split_whitespace().map(str::to_string).collect(),
        None => fallback.to_vec(),
    }
}

pub fn finish_login(
    home: &Home,
    vault: &Vault,
    pending: PendingLogin,
    pasted: Option<&Receiver<String>>,
    timeout: Duration,
) -> Result<ConnectionView, String> {
    let PendingLogin { login, resolved } = pending;
    let code = login.wait(pasted, timeout)?;
    let tokens = login.exchange(&code)?;
    let now = now_ms();
    vault.set(&secret_name(&resolved.id, ACCESS_TOKEN), &tokens.access).map_err(problem)?;
    match &tokens.refresh {
        Some(refresh) => vault.set(&secret_name(&resolved.id, REFRESH_TOKEN), refresh).map_err(problem)?,
        None => forget_secrets(vault, &resolved.id, &[REFRESH_TOKEN])?,
    }
    match login.client_secret() {
        Some(secret) => vault.set(&secret_name(&resolved.id, CLIENT_SECRET), secret).map_err(problem)?,
        None => forget_secrets(vault, &resolved.id, &[CLIENT_SECRET])?,
    }
    forget_secrets(vault, &resolved.id, &[API_KEY])?;
    let previous = connections::load(home).find(&resolved.id).cloned();
    let mut connection = base_connection(&resolved, Auth::Oauth, now, previous.as_ref());
    connection.scopes = scopes_of(&tokens, &login.metadata().scopes);
    connection.expires_at = expiry(&tokens, now);
    connection.registration = Some(Registration {
        client_id: login.client_id().to_string(),
        authorization_endpoint: login.metadata().authorization_endpoint.clone(),
        token_endpoint: login.metadata().token_endpoint.clone(),
        revocation_endpoint: login.metadata().revocation_endpoint.clone(),
        resource: login.metadata().resource.clone(),
    });
    save(home, connection)
}

#[derive(Clone, Debug)]
pub struct Header {
    pub name: String,
    pub token: Secret,
    pub bearer: bool,
}

impl Header {
    pub fn value(&self) -> String {
        if self.bearer { format!("{BEARER} {}", self.token.expose()) } else { self.token.expose().to_string() }
    }
}

#[derive(Clone, Debug)]
pub struct Credential {
    pub id: String,
    pub url: String,
    pub transport: Transport,
    pub header: Option<Header>,
}

fn mark_needs_login(home: &Home, id: &str) {
    let _ = connections::edit(home, |all| {
        all.change(id, |connection| {
            connection.status = Status::NeedsLogin;
            connection.updated_at = now_ms();
        })
    });
}

fn still_valid(expires_at: Option<u64>, now: u64, margin: u64) -> bool {
    expires_at.is_none_or(|at| at > now.saturating_add(margin))
}

fn current_access(home: &Home, vault: &Vault, id: &str, now: u64) -> Result<Option<Secret>, String> {
    let connection = connections::load(home).find(id).cloned().ok_or(connections::UNKNOWN)?;
    let token = vault.get(&secret_name(id, ACCESS_TOKEN)).map_err(problem)?;
    Ok(token.filter(|_| still_valid(connection.expires_at, now, REFRESH_MARGIN_MS)))
}

fn renew(home: &Home, vault: &Vault, id: &str, now: u64) -> Result<Secret, String> {
    let connection = connections::load(home).find(id).cloned().ok_or(connections::UNKNOWN)?;
    let Some(registration) = connection.registration.clone() else {
        mark_needs_login(home, id);
        return Err(needs_login(id));
    };
    let Some(refresh_token) = vault.get(&secret_name(id, REFRESH_TOKEN)).map_err(problem)? else {
        mark_needs_login(home, id);
        return Err(needs_login(id));
    };
    let client_secret = vault.get(&secret_name(id, CLIENT_SECRET)).map_err(problem)?;
    match oauth::refresh(
        &registration.token_endpoint,
        &registration.client_id,
        client_secret.as_ref(),
        &refresh_token,
        &registration.resource,
    ) {
        Ok(tokens) => {
            if let Some(rotated) = &tokens.refresh {
                vault.set(&secret_name(id, REFRESH_TOKEN), rotated).map_err(problem)?;
            }
            vault.set(&secret_name(id, ACCESS_TOKEN), &tokens.access).map_err(problem)?;
            let scopes = scopes_of(&tokens, &connection.scopes);
            let expires_at = expiry(&tokens, now);
            connections::edit(home, |all| {
                all.change(id, |connection| {
                    connection.expires_at = expires_at;
                    connection.scopes = scopes;
                    connection.status = Status::Connected;
                    connection.updated_at = now;
                })
            })?;
            Ok(tokens.access)
        }
        Err(RefreshError::Rejected(_)) => {
            mark_needs_login(home, id);
            Err(needs_login(id))
        }
        Err(RefreshError::Unavailable(reason)) => match vault.get(&secret_name(id, ACCESS_TOKEN)).map_err(problem)? {
            Some(token) if still_valid(connection.expires_at, now, 0) => Ok(token),
            _ => Err(format!("could not renew the login of {id}: {reason}")),
        },
    }
}

fn fresh_access(home: &Home, vault: &Vault, id: &str, now: u64) -> Result<Secret, String> {
    if let Some(token) = current_access(home, vault, id, now)? {
        return Ok(token);
    }
    let _lock = relay::lock_for(&connections::refresh_lock(home, id), REFRESH_LOCK_WAIT).map_err(problem)?;
    if let Some(token) = current_access(home, vault, id, now)? {
        return Ok(token);
    }
    renew(home, vault, id, now)
}

pub fn credential(home: &Home, vault: &Vault, id: &str, now: u64) -> Result<Option<Credential>, String> {
    let connection = connections::load(home).find(id).cloned().ok_or(connections::UNKNOWN)?;
    let header = match (connection.status, connection.auth) {
        (Status::Disabled, _) => return Ok(None),
        (Status::NeedsLogin, _) => return Err(needs_login(id)),
        (Status::Connected, Auth::None) => None,
        (Status::Connected, Auth::ApiKey) => {
            let key = vault
                .get(&secret_name(id, API_KEY))
                .map_err(problem)?
                .ok_or_else(|| format!("the API key of {id} is missing; add the connector again"))?;
            Some(match &connection.header {
                Some(name) => Header { name: name.clone(), token: key, bearer: false },
                None => Header { name: AUTHORIZATION.to_string(), token: key, bearer: true },
            })
        }
        (Status::Connected, Auth::Oauth) => {
            Some(Header { name: AUTHORIZATION.to_string(), token: fresh_access(home, vault, id, now)?, bearer: true })
        }
    };
    Ok(Some(Credential { id: connection.id, url: connection.url, transport: connection.transport, header }))
}

pub fn test(home: &Home, vault: &Vault, id: &str) -> Result<usize, String> {
    let credential = credential(home, vault, id, now_ms())?.ok_or(DISABLED)?;
    let value = credential.header.as_ref().map(Header::value);
    let auth = credential.header.as_ref().zip(value.as_deref()).map(|(header, value)| (header.name.as_str(), value));
    match mcp_client::count_tools(&credential.url, auth) {
        Ok(tools) => Ok(tools),
        Err(Problem::Unauthorized) => {
            if credential.header.is_some() {
                mark_needs_login(home, id);
            }
            Err(format!("{id} did not accept the saved login"))
        }
        Err(Problem::Failed(reason)) => Err(reason),
    }
}

pub fn disconnect(home: &Home, vault: &Vault, id: &str) -> Result<(), String> {
    let connection = connections::load(home).find(id).cloned().ok_or(connections::UNKNOWN)?;
    if let Some(registration) = connection.registration.as_ref()
        && let Some(endpoint) = registration.revocation_endpoint.as_deref()
    {
        let refresh = vault.get(&secret_name(id, REFRESH_TOKEN)).ok().flatten();
        let access = vault.get(&secret_name(id, ACCESS_TOKEN)).ok().flatten();
        if let Some(token) = refresh {
            oauth::revoke(endpoint, &registration.client_id, &token, "refresh_token");
        } else if let Some(token) = access {
            oauth::revoke(endpoint, &registration.client_id, &token, "access_token");
        }
    }
    forget_secrets(vault, id, &connections::SECRET_KINDS)?;
    connections::edit(home, |all| all.remove(id).map(|_| ()))?;
    Ok(())
}

pub fn set_enabled(home: &Home, vault: &Vault, id: &str, enabled: bool) -> Result<ConnectionView, String> {
    let connection = connections::load(home).find(id).cloned().ok_or(connections::UNKNOWN)?;
    let status = if !enabled {
        Status::Disabled
    } else {
        let kept = match connection.auth {
            Auth::None => true,
            Auth::ApiKey => vault.get(&secret_name(id, API_KEY)).map_err(problem)?.is_some(),
            Auth::Oauth => {
                vault.get(&secret_name(id, ACCESS_TOKEN)).map_err(problem)?.is_some()
                    || vault.get(&secret_name(id, REFRESH_TOKEN)).map_err(problem)?.is_some()
            }
        };
        if kept { Status::Connected } else { Status::NeedsLogin }
    };
    let (all, ()) = connections::edit(home, |all| {
        all.change(id, |connection| {
            connection.status = status;
            connection.updated_at = now_ms();
        })
    })?;
    all.find(id).map(Connection::view).ok_or_else(|| connections::UNKNOWN.to_string())
}

pub fn views(home: &Home) -> Vec<ConnectionView> {
    connections::load(home).connections().iter().map(Connection::view).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::fake::{Fake, Options};
    use crate::vault::Preference;
    use std::fs;
    use std::path::Path;
    use std::sync::{Arc, mpsc};
    use std::thread;

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-service-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    fn vault(home: &Home) -> Vault {
        Vault::open_as(home, "OctoTest", Preference::File).unwrap()
    }

    fn custom(home: &Home, url: &str) -> Resolved {
        resolve(home, None, Some(url), Some("Fake")).unwrap()
    }

    fn sign_in(home: &Home, vault: &Vault, fake: &Fake) -> ConnectionView {
        let pending = begin_login(custom(home, &fake.mcp_url())).unwrap();
        let url = pending.url().to_string();
        let browser = thread::spawn(move || crate::connectors::fake::browse(&url).unwrap());
        let view = finish_login(home, vault, pending, None, Duration::from_secs(10)).unwrap();
        assert_eq!(browser.join().unwrap(), 200);
        view
    }

    fn oauth_fake(options: Options) -> Fake {
        Fake::start(Options { oauth: true, tools: 4, ..options })
    }

    fn mentions(dir: &Path, needles: &[String]) -> Vec<String> {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(fs::read_dir(&path).unwrap().flatten().map(|entry| entry.path()));
            } else if let Ok(data) = fs::read(&path) {
                for needle in needles.iter().filter(|needle| data.windows(needle.len()).any(|w| w == needle.as_bytes()))
                {
                    found.push(format!("{} in {}", needle, path.display()));
                }
            }
        }
        found
    }

    #[test]
    fn a_catalog_id_or_a_url_resolves_to_one_connector() {
        let home = temp_home("resolve");
        let github = resolve(&home, Some("github"), None, None).unwrap();
        assert_eq!((github.id.as_str(), github.name.as_str()), ("github", "GitHub"));
        assert_eq!(resolve(&home, None, Some(&github.url.to_uppercase()), None).unwrap().id, "github");
        assert_eq!(resolve(&home, Some("github"), None, Some("Work")).unwrap().name, "Work");
        let first = resolve(&home, None, Some("https://mcp.example.com/mcp"), None).unwrap();
        assert_eq!((first.id.as_str(), first.name.as_str()), ("custom-1", "mcp.example.com"));
        assert_eq!(first.auth, Auth::Oauth);
        let second = resolve(&home, None, Some("https://other.example.com/mcp"), None).unwrap();
        assert_eq!(second.id, "custom-2");
        assert!(resolve(&home, Some("nope"), None, None).unwrap_err().contains("not in the catalog"));
        assert_eq!(resolve(&home, None, None, None).unwrap_err(), GIVE_ONE);
        assert_eq!(resolve(&home, Some("github"), Some("https://x.example.com"), None).unwrap_err(), GIVE_ONLY_ONE);
        assert!(resolve(&home, None, Some("ftp://x.example.com"), None).is_err());
        assert_eq!(resolve(&home, Some("github"), None, Some(&"n".repeat(61))).unwrap_err(), BAD_NAME);
    }

    #[test]
    fn a_url_that_was_added_before_keeps_its_id() {
        let home = temp_home("again");
        let vault = vault(&home);
        let first = resolve(&home, None, Some("https://mcp.example.com/mcp"), None).unwrap();
        connect_without_login(&home, &vault, &first, Auth::None, None, None).unwrap();
        let again = resolve(&home, None, Some("https://MCP.example.com/mcp"), None).unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!(resolve(&home, Some(&first.id), None, None).unwrap().url, first.url);
    }

    #[test]
    fn an_api_key_is_kept_in_the_vault_and_sent_as_a_bearer_token() {
        let home = temp_home("key");
        let vault = vault(&home);
        let fake = Fake::start(Options { tools: 3, api_key: Some("sk-secret-key".into()), ..Options::default() });
        let resolved = custom(&home, &fake.mcp_url());
        let view =
            connect_without_login(&home, &vault, &resolved, Auth::ApiKey, Some(&ApiKey::new(" sk-secret-key\n")), None)
                .unwrap();
        assert_eq!((view.status, view.auth), (Status::Connected, Auth::ApiKey));
        assert_eq!(vault.get(&connector_name(&resolved.id, API_KEY)).unwrap().unwrap().expose(), "sk-secret-key");
        let credential = credential(&home, &vault, &resolved.id, now_ms()).unwrap().unwrap();
        assert_eq!(credential.header.unwrap().value(), "Bearer sk-secret-key");
        assert_eq!(test(&home, &vault, &resolved.id), Ok(3));
        assert!(mentions(home.root(), &["sk-secret-key".to_string()]).is_empty());
    }

    #[test]
    fn an_api_key_can_go_in_a_custom_header_and_a_bad_one_marks_the_login_as_needed() {
        let home = temp_home("header");
        let vault = vault(&home);
        let fake = Fake::start(Options {
            tools: 2,
            api_key: Some("raw-key".into()),
            key_header: Some("X-Api-Key".into()),
            ..Options::default()
        });
        let resolved = custom(&home, &fake.mcp_url());
        let view = connect_without_login(
            &home,
            &vault,
            &resolved,
            Auth::ApiKey,
            Some(&ApiKey::new("raw-key")),
            Some("X-Api-Key"),
        )
        .unwrap();
        assert_eq!(view.header.as_deref(), Some("X-Api-Key"));
        assert_eq!(test(&home, &vault, &resolved.id), Ok(2));
        connect_without_login(&home, &vault, &resolved, Auth::ApiKey, Some(&ApiKey::new("wrong")), Some("X-Api-Key"))
            .unwrap();
        assert!(test(&home, &vault, &resolved.id).unwrap_err().contains("did not accept"));
        assert_eq!(views(&home)[0].status, Status::NeedsLogin);
        assert_eq!(credential(&home, &vault, &resolved.id, now_ms()).unwrap_err(), needs_login(&resolved.id));
    }

    #[test]
    fn api_keys_and_headers_are_validated() {
        let home = temp_home("validate");
        let vault = vault(&home);
        let resolved = custom(&home, "https://mcp.example.com/mcp");
        let add = |key: Option<&str>, header: Option<&str>| {
            connect_without_login(&home, &vault, &resolved, Auth::ApiKey, key.map(ApiKey::new).as_ref(), header)
        };
        assert_eq!(add(None, None).unwrap_err(), NO_KEY);
        assert_eq!(add(Some("  "), None).unwrap_err(), NO_KEY);
        assert_eq!(add(Some("a\nb"), None).unwrap_err(), BAD_KEY);
        assert_eq!(add(Some(&"k".repeat(MAX_KEY_BYTES + 1)), None).unwrap_err(), BAD_KEY);
        assert_eq!(add(Some("k"), Some("Bad Header")).unwrap_err(), BAD_HEADER);
        assert_eq!(add(Some("k"), Some("X-Key:")).unwrap_err(), BAD_HEADER);
        assert!(connections::load(&home).connections().is_empty());
        let oauth = connect_without_login(&home, &vault, &resolved, Auth::Oauth, None, None);
        assert!(oauth.is_err());
    }

    #[test]
    fn a_server_without_a_login_is_connected_with_no_header() {
        let home = temp_home("open");
        let vault = vault(&home);
        let fake = Fake::start(Options { tools: 1, ..Options::default() });
        let resolved = custom(&home, &fake.mcp_url());
        connect_without_login(&home, &vault, &resolved, Auth::None, None, None).unwrap();
        assert!(credential(&home, &vault, &resolved.id, now_ms()).unwrap().unwrap().header.is_none());
        assert_eq!(test(&home, &vault, &resolved.id), Ok(1));
    }

    #[test]
    fn the_oauth_login_keeps_long_tokens_in_the_vault_and_nothing_in_the_files() {
        let home = temp_home("oauth");
        let vault = vault(&home);
        let fake = oauth_fake(Options { token_padding: 3_000, ..Options::default() });
        let view = sign_in(&home, &vault, &fake);
        assert_eq!((view.status, view.auth), (Status::Connected, Auth::Oauth));
        assert_eq!(view.scopes, vec!["read".to_string()]);
        assert!(view.expires_at.unwrap() > now_ms());
        let access = vault.get(&connector_name(&view.id, ACCESS_TOKEN)).unwrap().unwrap();
        assert!(access.expose().len() > 3_000);
        let refresh = vault.get(&connector_name(&view.id, REFRESH_TOKEN)).unwrap().unwrap();
        assert_eq!(test(&home, &vault, &view.id), Ok(4));
        let stored = connections::load(&home);
        let registration = stored.find(&view.id).unwrap().registration.clone().unwrap();
        assert_eq!(registration.client_id, "client-1");
        let listing = serde_json::to_string(&views(&home)).unwrap();
        let needles = vec![access.expose().to_string(), refresh.expose().to_string()];
        assert!(!listing.contains(&needles[1]));
        assert!(mentions(home.root(), &needles).is_empty());
    }

    #[test]
    fn a_login_with_a_wrong_state_stores_nothing() {
        let home = temp_home("badstate");
        let vault = vault(&home);
        let fake = oauth_fake(Options::default());
        let pending = begin_login(custom(&home, &fake.mcp_url())).unwrap();
        let (sender, lines) = mpsc::channel();
        sender.send("http://127.0.0.1:1/callback?code=x&state=wrong".to_string()).unwrap();
        let err = finish_login(&home, &vault, pending, Some(&lines), Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("state"), "{err}");
        assert!(connections::load(&home).connections().is_empty());
        assert!(vault.list_names().unwrap().is_empty());
        assert!(fake.seen_at("/token").is_empty());
    }

    #[test]
    fn a_token_near_its_end_is_refreshed_before_use_and_a_rotated_refresh_token_is_kept() {
        let home = temp_home("refresh");
        let vault = vault(&home);
        let fake = oauth_fake(Options { token_ttl: 60, rotate_refresh: true, ..Options::default() });
        let view = sign_in(&home, &vault, &fake);
        let first_access = vault.get(&connector_name(&view.id, ACCESS_TOKEN)).unwrap().unwrap();
        let first_refresh = vault.get(&connector_name(&view.id, REFRESH_TOKEN)).unwrap().unwrap();
        let credential = credential(&home, &vault, &view.id, now_ms()).unwrap().unwrap();
        let header = credential.header.unwrap();
        assert_ne!(header.token.expose(), first_access.expose());
        assert_eq!(
            vault.get(&connector_name(&view.id, ACCESS_TOKEN)).unwrap().unwrap().expose(),
            header.token.expose()
        );
        let second_refresh = vault.get(&connector_name(&view.id, REFRESH_TOKEN)).unwrap().unwrap();
        assert_ne!(second_refresh.expose(), first_refresh.expose());
        let forms: Vec<_> = fake.seen_at("/token").iter().map(|seen| seen.form()).collect();
        assert_eq!(forms.len(), 2);
        assert_eq!(forms[1]["grant_type"], "refresh_token");
        assert_eq!(forms[1]["resource"], fake.mcp_url());
        assert_eq!(connections::load(&home).find(&view.id).unwrap().status, Status::Connected);
    }

    #[test]
    fn a_token_that_is_still_good_is_used_without_calling_the_server() {
        let home = temp_home("good");
        let vault = vault(&home);
        let fake = oauth_fake(Options::default());
        let view = sign_in(&home, &vault, &fake);
        let before = fake.seen_at("/token").len();
        credential(&home, &vault, &view.id, now_ms()).unwrap().unwrap();
        assert_eq!(fake.seen_at("/token").len(), before);
    }

    #[test]
    fn a_refused_refresh_marks_the_login_as_needed_and_keeps_the_rest() {
        let home = temp_home("refused");
        let vault = vault(&home);
        let fake = oauth_fake(Options { token_ttl: 60, reject_refresh: true, ..Options::default() });
        let view = sign_in(&home, &vault, &fake);
        let err = credential(&home, &vault, &view.id, now_ms()).unwrap_err();
        assert_eq!(err, needs_login(&view.id));
        assert_eq!(views(&home)[0].status, Status::NeedsLogin);
        assert!(vault.get(&connector_name(&view.id, REFRESH_TOKEN)).unwrap().is_some());
        assert_eq!(credential(&home, &vault, &view.id, now_ms()).unwrap_err(), needs_login(&view.id));
        assert_eq!(fake.seen_at("/token").len(), 2);
    }

    #[test]
    fn a_login_without_a_refresh_token_that_expired_needs_a_new_login() {
        let home = temp_home("norefresh");
        let vault = vault(&home);
        let fake = oauth_fake(Options { token_ttl: 60, ..Options::default() });
        let view = sign_in(&home, &vault, &fake);
        vault.delete(&connector_name(&view.id, REFRESH_TOKEN)).unwrap();
        let err = credential(&home, &vault, &view.id, now_ms()).unwrap_err();
        assert_eq!(err, needs_login(&view.id));
        assert_eq!(views(&home)[0].status, Status::NeedsLogin);
    }

    #[test]
    fn an_unreachable_server_keeps_a_token_that_has_not_expired_and_fails_one_that_has() {
        let home = temp_home("offline");
        let vault = vault(&home);
        let fake = oauth_fake(Options { token_ttl: 60, ..Options::default() });
        let view = sign_in(&home, &vault, &fake);
        let access = vault.get(&connector_name(&view.id, ACCESS_TOKEN)).unwrap().unwrap();
        drop(fake);
        thread::sleep(Duration::from_millis(100));
        let kept = credential(&home, &vault, &view.id, now_ms()).unwrap().unwrap();
        assert_eq!(kept.header.unwrap().token.expose(), access.expose());
        let later = now_ms() + 120_000;
        let err = credential(&home, &vault, &view.id, later).unwrap_err();
        assert!(err.contains("could not renew"), "{err}");
        assert_eq!(views(&home)[0].status, Status::Connected);
    }

    #[test]
    fn two_users_of_the_same_login_refresh_it_only_once() {
        let home = Arc::new(temp_home("race"));
        let vault = Arc::new(vault(&home));
        let fake = oauth_fake(Options { token_ttl: 600, rotate_refresh: true, ..Options::default() });
        let view = sign_in(&home, &vault, &fake);
        let later = now_ms() + 400_000;
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let (home, vault, id) = (Arc::clone(&home), Arc::clone(&vault), view.id.clone());
                thread::spawn(move || credential(&home, &vault, &id, later).unwrap().unwrap().header.unwrap().token)
            })
            .collect();
        let tokens: Vec<String> = workers.into_iter().map(|w| w.join().unwrap().expose().to_string()).collect();
        assert!(tokens.windows(2).all(|pair| pair[0] == pair[1]));
        let refreshes =
            fake.seen_at("/token").iter().filter(|seen| seen.form()["grant_type"] == "refresh_token").count();
        assert_eq!(refreshes, 1);
    }

    #[test]
    fn disconnecting_revokes_forgets_every_secret_and_removes_the_connector() {
        let home = temp_home("rm");
        let vault = vault(&home);
        let fake = oauth_fake(Options::default());
        let view = sign_in(&home, &vault, &fake);
        assert!(!vault.list_names().unwrap().is_empty());
        disconnect(&home, &vault, &view.id).unwrap();
        assert!(vault.list_names().unwrap().is_empty());
        assert!(views(&home).is_empty());
        let revoked = fake.seen_at("/revoke");
        assert_eq!(revoked.len(), 1);
        assert_eq!(revoked[0].form()["token_type_hint"], "refresh_token");
        assert_eq!(disconnect(&home, &vault, &view.id).unwrap_err(), connections::UNKNOWN);
    }

    #[test]
    fn switching_from_a_login_to_an_api_key_forgets_the_tokens_of_the_login() {
        let home = temp_home("switch");
        let vault = vault(&home);
        let fake = oauth_fake(Options::default());
        let view = sign_in(&home, &vault, &fake);
        assert!(vault.get(&connector_name(&view.id, REFRESH_TOKEN)).unwrap().is_some());
        let resolved = resolve(&home, Some(&view.id), None, None).unwrap();
        connect_without_login(&home, &vault, &resolved, Auth::ApiKey, Some(&ApiKey::new("k")), None).unwrap();
        assert_eq!(vault.list_names().unwrap(), vec![connector_name(&view.id, API_KEY)]);
        assert_eq!(connections::load(&home).find(&view.id).unwrap().registration, None);
    }

    #[test]
    fn disabling_hides_the_credential_and_enabling_checks_that_a_login_is_still_kept() {
        let home = temp_home("toggle");
        let vault = vault(&home);
        let resolved = custom(&home, "https://mcp.example.com/mcp");
        connect_without_login(&home, &vault, &resolved, Auth::ApiKey, Some(&ApiKey::new("k")), None).unwrap();
        assert_eq!(set_enabled(&home, &vault, &resolved.id, false).unwrap().status, Status::Disabled);
        assert!(credential(&home, &vault, &resolved.id, now_ms()).unwrap().is_none());
        assert_eq!(set_enabled(&home, &vault, &resolved.id, true).unwrap().status, Status::Connected);
        vault.delete(&connector_name(&resolved.id, API_KEY)).unwrap();
        set_enabled(&home, &vault, &resolved.id, false).unwrap();
        assert_eq!(set_enabled(&home, &vault, &resolved.id, true).unwrap().status, Status::NeedsLogin);
        assert_eq!(set_enabled(&home, &vault, "zzz", true).unwrap_err(), connections::UNKNOWN);
    }

    #[test]
    fn testing_a_disabled_or_unknown_connector_fails_without_a_request() {
        let home = temp_home("untested");
        let vault = vault(&home);
        let resolved = custom(&home, "https://mcp.example.com/mcp");
        connect_without_login(&home, &vault, &resolved, Auth::None, None, None).unwrap();
        set_enabled(&home, &vault, &resolved.id, false).unwrap();
        assert_eq!(test(&home, &vault, &resolved.id).unwrap_err(), DISABLED);
        assert_eq!(test(&home, &vault, "zzz").unwrap_err(), connections::UNKNOWN);
    }
}
