use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

pub mod connections;
pub mod deliver;
#[cfg(test)]
pub(crate) mod fake;
pub mod http;
pub mod mcp_client;
pub mod oauth;
pub mod service;

const CATALOG_JSON: &str = include_str!("connectors/catalog.json");
const MAX_URL_LEN: usize = 2048;
const HTTPS_PREFIX: &str = "https://";
const HTTP_PREFIX: &str = "http://";
const LOCALHOST: &str = "localhost";
const LOOPBACK_V4: &str = "127.0.0.1";
const LOOPBACK_V6: &str = "[::1]";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Developer,
    Productivity,
    ProjectManagement,
    Design,
    Payments,
    Analytics,
    Database,
    Communication,
    Crm,
    Storage,
    Search,
    Infrastructure,
    Monitoring,
    Ai,
    Website,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Developer => "developer",
            Category::Productivity => "productivity",
            Category::ProjectManagement => "project_management",
            Category::Design => "design",
            Category::Payments => "payments",
            Category::Analytics => "analytics",
            Category::Database => "database",
            Category::Communication => "communication",
            Category::Crm => "crm",
            Category::Storage => "storage",
            Category::Search => "search",
            Category::Infrastructure => "infrastructure",
            Category::Monitoring => "monitoring",
            Category::Ai => "ai",
            Category::Website => "website",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    StreamableHttp,
    Sse,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    Oauth,
    ApiKey,
    None,
}

impl Auth {
    pub fn label(self) -> &'static str {
        match self {
            Auth::Oauth => "oauth",
            Auth::ApiKey => "api-key",
            Auth::None => "none",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub url: String,
    pub transport: Transport,
    pub auth: Auth,
    pub docs: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(transparent)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

fn clean_id(id: &str) -> Result<(), String> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if valid { Ok(()) } else { Err(format!("connector id \"{id}\" must be 1-64 lowercase letters, digits or dashes")) }
}

fn has_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case(LOCALHOST) || host == LOOPBACK_V4 || host == LOOPBACK_V6
}

fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn split_host_port(authority: &str) -> Result<(&str, Option<&str>), String> {
    if authority.starts_with('[') {
        let end = authority.find(']').ok_or("the URL has an unclosed IPv6 host")?;
        let host = &authority[..=end];
        return match &authority[end + 1..] {
            "" => Ok((host, None)),
            rest => rest.strip_prefix(':').map(|port| (host, Some(port))).ok_or("the URL has an invalid host".into()),
        };
    }
    Ok(match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    })
}

fn clean_host(host: &str) -> Result<(), String> {
    if has_loopback_host(host) {
        return Ok(());
    }
    if host.is_empty() {
        return Err("the URL has no host".into());
    }
    if !host.split('.').all(valid_label) {
        return Err(format!("\"{host}\" is not a valid host name"));
    }
    if !host.contains('.') {
        return Err(format!("\"{host}\" is not a public host name"));
    }
    Ok(())
}

fn clean_port(port: &str) -> Result<(), String> {
    match port.parse::<u16>() {
        Ok(number) if number > 0 && port.chars().all(|c| c.is_ascii_digit()) => Ok(()),
        _ => Err(format!("\"{port}\" is not a valid port")),
    }
}

fn clean_url(input: &str, allow_loopback_http: bool) -> Result<String, String> {
    let url = input.trim();
    if url.is_empty() {
        return Err("the URL is empty".into());
    }
    if url.len() > MAX_URL_LEN {
        return Err(format!("the URL is longer than {MAX_URL_LEN} characters"));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("the URL must not contain spaces or control characters".into());
    }
    if url.contains('#') {
        return Err("the URL must not have a fragment".into());
    }
    let lower = url.to_ascii_lowercase();
    let (secure, rest) = if let Some(rest) = lower.strip_prefix(HTTPS_PREFIX) {
        (true, rest)
    } else if let Some(rest) = lower.strip_prefix(HTTP_PREFIX) {
        (false, rest)
    } else {
        return Err("the URL must start with https://".into());
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err("the URL must not contain credentials".into());
    }
    let (host, port) = split_host_port(authority)?;
    clean_host(host)?;
    if let Some(port) = port {
        clean_port(port)?;
    }
    if !secure && !(allow_loopback_http && has_loopback_host(host)) {
        return Err("the URL must use https (http is accepted only for localhost)".into());
    }
    Ok(url.to_string())
}

pub fn parse_custom_url(input: &str) -> Result<String, String> {
    clean_url(input, true)
}

fn clean_entry(entry: &CatalogEntry) -> Result<(), String> {
    clean_id(&entry.id)?;
    if entry.name.trim().is_empty() {
        return Err(format!("connector \"{}\" has no name", entry.id));
    }
    let url = clean_url(&entry.url, false).map_err(|error| format!("connector \"{}\": {error}", entry.id))?;
    if !url.to_ascii_lowercase().starts_with(HTTPS_PREFIX) {
        return Err(format!("connector \"{}\" must use https", entry.id));
    }
    clean_url(&entry.docs, false).map_err(|error| format!("connector \"{}\" docs: {error}", entry.id))?;
    Ok(())
}

pub fn parse(json: &str) -> Result<Vec<CatalogEntry>, String> {
    let entries: Vec<CatalogEntry> = serde_json::from_str(json).map_err(|error| format!("invalid catalog: {error}"))?;
    let mut ids = HashSet::new();
    let mut urls = HashSet::new();
    for entry in &entries {
        clean_entry(entry)?;
        if !ids.insert(entry.id.as_str()) {
            return Err(format!("duplicate connector id \"{}\"", entry.id));
        }
        if !urls.insert(entry.url.to_ascii_lowercase()) {
            return Err(format!("duplicate connector url \"{}\"", entry.url));
        }
    }
    Ok(entries)
}

pub fn load() -> Result<Vec<CatalogEntry>, String> {
    parse(CATALOG_JSON)
}

pub fn search<'a>(entries: &'a [CatalogEntry], query: &str, category: Option<Category>) -> Vec<&'a CatalogEntry> {
    let needle = query.trim().to_lowercase();
    entries
        .iter()
        .filter(|entry| category.is_none_or(|wanted| entry.category == wanted))
        .filter(|entry| {
            needle.is_empty()
                || entry.name.to_lowercase().contains(&needle)
                || entry.id.contains(&needle)
                || entry.category.label().contains(&needle)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, url: &str) -> String {
        format!(
            r#"{{"id":"{id}","name":"App","category":"developer","url":"{url}","transport":"streamable_http","auth":"oauth","docs":"https://example.com/docs"}}"#
        )
    }

    fn catalog(entries: &[String]) -> String {
        format!("[{}]", entries.join(","))
    }

    #[test]
    fn the_embedded_catalog_loads_and_validates() {
        let entries = load().unwrap();
        assert!(entries.len() >= 30);
    }

    #[test]
    fn every_entry_has_an_https_endpoint_and_docs() {
        for entry in load().unwrap() {
            assert!(entry.url.starts_with("https://"), "{}", entry.id);
            assert!(entry.docs.starts_with("https://"), "{}", entry.id);
            assert!(!entry.name.trim().is_empty(), "{}", entry.id);
        }
    }

    #[test]
    fn a_valid_catalog_parses() {
        let json = catalog(&[entry("a", "https://a.example.com/mcp"), entry("b", "https://b.example.com/mcp")]);
        assert_eq!(parse(&json).unwrap().len(), 2);
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let json = catalog(&[entry("a", "https://a.example.com/mcp"), entry("a", "https://b.example.com/mcp")]);
        assert!(parse(&json).unwrap_err().contains("duplicate connector id"));
    }

    #[test]
    fn duplicate_urls_are_rejected() {
        let json = catalog(&[entry("a", "https://a.example.com/mcp"), entry("b", "https://A.example.com/mcp")]);
        assert!(parse(&json).unwrap_err().contains("duplicate connector url"));
    }

    #[test]
    fn http_urls_are_rejected_even_on_loopback() {
        for url in ["http://a.example.com/mcp", "http://localhost:3000/mcp"] {
            assert!(parse(&catalog(&[entry("a", url)])).is_err(), "{url}");
        }
    }

    #[test]
    fn an_unknown_category_is_rejected() {
        let json = catalog(&[entry("a", "https://a.example.com/mcp").replace("developer", "teleport")]);
        assert!(parse(&json).unwrap_err().contains("invalid catalog"));
    }

    #[test]
    fn an_empty_name_is_rejected() {
        let json = catalog(&[entry("a", "https://a.example.com/mcp").replace("\"App\"", "\"  \"")]);
        assert!(parse(&json).unwrap_err().contains("no name"));
    }

    #[test]
    fn a_missing_or_insecure_docs_url_is_rejected() {
        let insecure =
            entry("a", "https://a.example.com/mcp").replace("https://example.com/docs", "http://example.com/docs");
        assert!(parse(&catalog(&[insecure])).is_err());
        let missing = entry("a", "https://a.example.com/mcp").replace(r#","docs":"https://example.com/docs""#, "");
        assert!(parse(&catalog(&[missing])).is_err());
    }

    #[test]
    fn a_bad_id_is_rejected() {
        assert!(parse(&catalog(&[entry("Bad Id", "https://a.example.com/mcp")])).is_err());
    }

    #[test]
    fn search_matches_name_id_and_category() {
        let entries = load().unwrap();
        assert!(search(&entries, "GITHUB", None).iter().any(|entry| entry.id == "github"));
        assert!(search(&entries, "payments", None).iter().any(|entry| entry.id == "stripe"));
        assert_eq!(search(&entries, "", None).len(), entries.len());
        assert!(search(&entries, "no-such-app", None).is_empty());
    }

    #[test]
    fn search_filters_by_category() {
        let entries = load().unwrap();
        let found = search(&entries, "", Some(Category::Payments));
        assert!(!found.is_empty());
        assert!(found.iter().all(|entry| entry.category == Category::Payments));
    }

    #[test]
    fn a_public_https_url_is_accepted() {
        assert_eq!(parse_custom_url("https://mcp.example.com/mcp").unwrap(), "https://mcp.example.com/mcp");
        assert!(parse_custom_url("HTTPS://mcp.example.com:8443/mcp?x=1").is_ok());
    }

    #[test]
    fn surrounding_whitespace_is_trimmed() {
        assert_eq!(parse_custom_url("  https://mcp.example.com/mcp \n").unwrap(), "https://mcp.example.com/mcp");
    }

    #[test]
    fn plain_http_is_rejected_for_public_hosts() {
        assert!(parse_custom_url("http://mcp.example.com/mcp").unwrap_err().contains("https"));
    }

    #[test]
    fn http_is_accepted_only_on_loopback() {
        for url in ["http://localhost:3000/mcp", "http://127.0.0.1:8080/mcp", "http://[::1]:8080/mcp"] {
            assert!(parse_custom_url(url).is_ok(), "{url}");
        }
        for url in ["http://192.168.0.2/mcp", "http://localhost.evil.com/mcp", "http://127.0.0.1.evil.com/mcp"] {
            assert!(parse_custom_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn credentials_are_rejected() {
        assert!(parse_custom_url("https://user:pass@mcp.example.com/mcp").unwrap_err().contains("credentials"));
        assert!(parse_custom_url("https://token@mcp.example.com/mcp").is_err());
        assert!(parse_custom_url("https://mcp.example.com/mcp@x").is_ok());
    }

    #[test]
    fn fragments_are_rejected() {
        assert!(parse_custom_url("https://mcp.example.com/mcp#top").unwrap_err().contains("fragment"));
    }

    #[test]
    fn garbage_is_rejected() {
        for input in [
            "",
            "   ",
            "mcp.example.com",
            "ftp://mcp.example.com",
            "javascript:alert(1)",
            "https://",
            "https:///path",
            "https://exa mple.com",
            "https://-bad.example.com",
            "https://bad_host.example.com",
            "https://intranet/mcp",
            "https://mcp.example.com:99999/mcp",
            "https://mcp.example.com:abc/mcp",
            "https://mcp.example.com:/mcp",
            "https://[::1/mcp",
        ] {
            assert!(parse_custom_url(input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn overlong_urls_are_rejected() {
        let url = format!("https://mcp.example.com/{}", "a".repeat(MAX_URL_LEN));
        assert!(parse_custom_url(&url).unwrap_err().contains("longer"));
    }
}
