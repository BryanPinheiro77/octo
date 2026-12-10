use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use clap::{Args, Subcommand};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal;

use super::local::refused;
use super::{Local, Request};
use crate::browser;
use crate::cli::print_json;
use crate::connectors::service::{self, LOGIN_TIMEOUT};
use crate::connectors::{self, ApiKey, Auth, Category};
use crate::paths::Home;
use crate::pwa::protocol::PhoneMsg;

const MAX_KEY_STDIN_BYTES: u64 = 16 * 1024;
const KEY_PROMPT: &str = "API key (hidden): ";
const NO_KEY_SOURCE: &str = "give the API key on stdin with --api-key-stdin, or run this in a terminal to be asked";
const URL_MARK: &str = "://";

fn auth_kind(text: &str) -> Result<Auth, String> {
    match text {
        "oauth" => Ok(Auth::Oauth),
        "api-key" | "api_key" | "key" => Ok(Auth::ApiKey),
        "none" => Ok(Auth::None),
        _ => Err("use oauth, api-key or none".to_string()),
    }
}

fn category(text: &str) -> Result<Category, String> {
    serde_json::from_value(serde_json::Value::String(text.replace('-', "_")))
        .map_err(|_| "that is not a catalog category; see the CATEGORY column of connector catalog".to_string())
}

#[derive(Args, Debug, PartialEq, Eq)]
pub struct ConnectorAdd {
    #[arg(help = "A catalog id (see connector catalog) or the URL of an MCP server")]
    target: String,
    #[arg(long, help = "A name to show instead of the catalog or host name")]
    name: Option<String>,
    #[arg(long, value_parser = auth_kind, help = "oauth, api-key or none (default: what the catalog says, oauth for a URL)")]
    auth: Option<Auth>,
    #[arg(long, help = "Read the API key from stdin (the key is never taken as an argument)")]
    api_key_stdin: bool,
    #[arg(long, value_name = "NAME", help = "Send the API key in this header instead of Authorization: Bearer")]
    header: Option<String>,
    #[arg(long, help = "Do not open a browser; print the address to open anywhere and paste the answer here")]
    no_browser: bool,
}

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum ConnectorCommand {
    #[command(about = "List the connectors that are connected, with the catalog in --json")]
    List,
    #[command(about = "List the apps with a known MCP server")]
    Catalog {
        #[arg(long, value_parser = category, help = "Only this category, for example developer or project-management")]
        category: Option<Category>,
        #[arg(trailing_var_arg = true, help = "Words to look for in the name, id or category")]
        query: Vec<String>,
    },
    #[command(about = "Connect an app from the catalog or any MCP server URL")]
    Add(ConnectorAdd),
    #[command(about = "Disconnect a connector and forget its login")]
    Rm { id: String },
    #[command(about = "Let bots use a connector again")]
    Enable { id: String },
    #[command(about = "Keep a connector connected but away from every bot")]
    Disable { id: String },
    #[command(about = "Check a connector by listing the tools its server offers")]
    Test { id: String },
}

fn read_hidden(prompt: &str) -> io::Result<String> {
    eprint!("{prompt}");
    io::stderr().flush()?;
    terminal::enable_raw_mode()?;
    let mut typed = String::new();
    let outcome = loop {
        match event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Esc => break Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    break Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                KeyCode::Backspace => {
                    typed.pop();
                }
                KeyCode::Char(c) => typed.push(c),
                _ => {}
            },
            Ok(_) => {}
            Err(err) => break Err(err),
        }
    };
    let _ = terminal::disable_raw_mode();
    eprintln!();
    outcome.map(|()| typed)
}

pub(super) fn read_key(from_stdin: bool) -> io::Result<ApiKey> {
    read_secret(from_stdin, KEY_PROMPT, NO_KEY_SOURCE)
}

pub(super) fn read_secret(from_stdin: bool, prompt: &str, missing: &str) -> io::Result<ApiKey> {
    let text = if from_stdin {
        let mut text = String::new();
        io::stdin().take(MAX_KEY_STDIN_BYTES).read_to_string(&mut text)?;
        text.lines().next().unwrap_or_default().to_string()
    } else if io::stdin().is_terminal() {
        read_hidden(prompt)?
    } else {
        return Err(refused(missing.to_string()));
    };
    Ok(ApiKey::new(text.trim()))
}

fn default_auth(target: &str) -> Auth {
    let catalog = connectors::load().unwrap_or_default();
    let found = if target.contains(URL_MARK) {
        catalog.iter().find(|entry| entry.url.eq_ignore_ascii_case(target.trim()))
    } else {
        catalog.iter().find(|entry| entry.id == target.trim())
    };
    found.map_or(Auth::Oauth, |entry| entry.auth)
}

impl ConnectorAdd {
    fn request(self, read_key: impl FnOnce(bool) -> io::Result<ApiKey>) -> io::Result<Request> {
        let auth = match (self.auth, self.api_key_stdin) {
            (Some(Auth::Oauth | Auth::None), true) => {
                return Err(refused("--api-key-stdin only goes with --auth api-key".to_string()));
            }
            (Some(auth), _) => auth,
            (None, true) => Auth::ApiKey,
            (None, false) => default_auth(&self.target),
        };
        if self.header.is_some() && auth != Auth::ApiKey {
            return Err(refused("--header only goes with an API key".to_string()));
        }
        let (id, url) =
            if self.target.contains(URL_MARK) { (None, Some(self.target)) } else { (Some(self.target), None) };
        Ok(match auth {
            Auth::Oauth => {
                Request::Local(Local::ConnectorLogin { id, url, name: self.name, no_browser: self.no_browser })
            }
            Auth::ApiKey => Request::Message(PhoneMsg::ConnectConnector {
                id,
                url,
                name: self.name,
                auth: Some(auth),
                api_key: Some(read_key(self.api_key_stdin)?),
                header: self.header,
            }),
            Auth::None => Request::Message(PhoneMsg::ConnectConnector {
                id,
                url,
                name: self.name,
                auth: Some(auth),
                api_key: None,
                header: None,
            }),
        })
    }
}

impl ConnectorCommand {
    pub(super) fn request(self) -> io::Result<Request> {
        Ok(match self {
            ConnectorCommand::List => Request::Message(PhoneMsg::Connectors),
            ConnectorCommand::Catalog { category, query } => {
                Request::Local(Local::ConnectorCatalog { query: query.join(" "), category })
            }
            ConnectorCommand::Add(add) => return add.request(read_key),
            ConnectorCommand::Rm { id } => Request::Message(PhoneMsg::DisconnectConnector { id }),
            ConnectorCommand::Enable { id } => Request::Message(PhoneMsg::SetConnectorEnabled { id, enabled: true }),
            ConnectorCommand::Disable { id } => Request::Message(PhoneMsg::SetConnectorEnabled { id, enabled: false }),
            ConnectorCommand::Test { id } => Request::Message(PhoneMsg::TestConnector { id }),
        })
    }
}

pub(super) fn catalog(query: &str, category: Option<Category>, json: bool) -> io::Result<()> {
    let entries = connectors::load().map_err(refused)?;
    let found = connectors::search(&entries, query, category);
    if json {
        return print_json(&found);
    }
    if found.is_empty() {
        println!("nothing in the catalog matches");
    }
    for entry in found {
        println!("{:<18} {:<22} {:<18} {}", entry.id, entry.name, entry.category.label(), entry.auth.label());
    }
    Ok(())
}

fn pasted_lines() -> Receiver<String> {
    let (sender, lines) = mpsc::channel();
    let _ = thread::Builder::new().name("octo-connector-paste".into()).spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

pub(super) fn login(
    home: &Home,
    id: Option<&str>,
    url: Option<&str>,
    name: Option<&str>,
    no_browser: bool,
    json: bool,
) -> io::Result<()> {
    let resolved = service::resolve(home, id, url, name).map_err(refused)?;
    let pending = service::begin_login(resolved).map_err(refused)?;
    eprintln!("Sign in at this address:\n{}", pending.url());
    if no_browser {
        eprintln!("When the browser ends on a page that does not load, paste its address here and press Enter.");
    } else {
        browser::open(pending.url().to_string());
        eprintln!("Waiting for the browser...");
    }
    let lines = (no_browser || io::stdin().is_terminal()).then(pasted_lines);
    let vault = service::open_vault(home).map_err(refused)?;
    let view = service::finish_login(home, &vault, pending, lines.as_ref(), LOGIN_TIMEOUT).map_err(refused)?;
    if json {
        return print_json(&view);
    }
    println!("connected {} ({})", view.name, view.id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Probe {
        #[command(subcommand)]
        command: ConnectorCommand,
    }

    fn request(line: &[&str], key: &str) -> io::Result<Request> {
        let mut args = vec!["connector"];
        args.extend_from_slice(line);
        let command = Probe::try_parse_from(args).unwrap().command;
        match command {
            ConnectorCommand::Add(add) => add.request(|_| Ok(ApiKey::new(key))),
            other => other.request(),
        }
    }

    fn message(line: &[&str]) -> PhoneMsg {
        match request(line, "typed-key").unwrap() {
            Request::Message(message) => message,
            other => panic!("not a message: {other:?}"),
        }
    }

    #[test]
    fn the_simple_commands_are_messages() {
        assert_eq!(message(&["list"]), PhoneMsg::Connectors);
        assert_eq!(message(&["rm", "github"]), PhoneMsg::DisconnectConnector { id: "github".into() });
        assert_eq!(
            message(&["enable", "github"]),
            PhoneMsg::SetConnectorEnabled { id: "github".into(), enabled: true }
        );
        assert_eq!(
            message(&["disable", "github"]),
            PhoneMsg::SetConnectorEnabled { id: "github".into(), enabled: false }
        );
        assert_eq!(message(&["test", "github"]), PhoneMsg::TestConnector { id: "github".into() });
    }

    #[test]
    fn the_catalog_is_searched_here() {
        let Request::Local(local) =
            request(&["catalog", "--category", "project-management", "issue", "tracker"], "").unwrap()
        else {
            panic!("not local")
        };
        assert_eq!(
            local,
            Local::ConnectorCatalog { query: "issue tracker".into(), category: Some(Category::ProjectManagement) }
        );
        assert!(Probe::try_parse_from(["connector", "catalog", "--category", "nope"]).is_err());
    }

    #[test]
    fn an_oauth_connector_signs_in_here_and_never_reads_a_key() {
        let Request::Local(local) = request(&["add", "github", "--no-browser"], "must-not-be-read").unwrap() else {
            panic!("not local")
        };
        assert_eq!(local, Local::ConnectorLogin { id: Some("github".into()), url: None, name: None, no_browser: true });
        let Request::Local(local) = request(&["add", "https://mcp.example.com/mcp", "--name", "Mine"], "").unwrap()
        else {
            panic!("not local")
        };
        assert_eq!(
            local,
            Local::ConnectorLogin {
                id: None,
                url: Some("https://mcp.example.com/mcp".into()),
                name: Some("Mine".into()),
                no_browser: false
            }
        );
    }

    #[test]
    fn an_api_key_goes_in_the_message_and_never_in_the_arguments() {
        assert_eq!(
            message(&["add", "https://mcp.example.com/mcp", "--api-key-stdin", "--header", "X-Api-Key"]),
            PhoneMsg::ConnectConnector {
                id: None,
                url: Some("https://mcp.example.com/mcp".into()),
                name: None,
                auth: Some(Auth::ApiKey),
                api_key: Some(ApiKey::new("typed-key")),
                header: Some("X-Api-Key".into()),
            }
        );
        assert!(Probe::try_parse_from(["connector", "add", "x", "--api-key", "secret"]).is_err());
    }

    #[test]
    fn a_catalog_entry_that_uses_a_key_asks_for_one() {
        let keyed = connectors::load().unwrap().into_iter().find(|entry| entry.auth == Auth::ApiKey);
        if let Some(entry) = keyed {
            let PhoneMsg::ConnectConnector { auth, api_key, .. } = message(&["add", &entry.id]) else { panic!() };
            assert_eq!((auth, api_key), (Some(Auth::ApiKey), Some(ApiKey::new("typed-key"))));
        }
    }

    #[test]
    fn a_server_without_a_login_sends_no_key() {
        assert_eq!(
            message(&["add", "https://mcp.example.com/mcp", "--auth", "none"]),
            PhoneMsg::ConnectConnector {
                id: None,
                url: Some("https://mcp.example.com/mcp".into()),
                name: None,
                auth: Some(Auth::None),
                api_key: None,
                header: None,
            }
        );
    }

    #[test]
    fn options_that_do_not_fit_together_are_refused() {
        for line in [
            ["add", "github", "--auth", "oauth", "--api-key-stdin"].as_slice(),
            ["add", "github", "--auth", "none", "--api-key-stdin"].as_slice(),
            ["add", "github", "--header", "X-Key"].as_slice(),
            ["add", "github", "--auth", "none", "--header", "X-Key"].as_slice(),
        ] {
            assert!(request(line, "k").is_err(), "{line:?}");
        }
    }
}
