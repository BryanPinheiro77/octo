use std::io::{self, Read, Write};
use std::sync::Arc;
use std::thread;

use crate::paths::Home;
use crate::pwa::bridge;
use crate::pwa::crypto::{self, Secret};
use crate::pwa::hub::Hub;
use crate::pwa::server::Server;

pub const READY: &str = "octo-ready";
pub const FAILED: &str = "octo-error";
pub const PORT_TAKEN: &str = "port";

pub fn ready_line(port: u16, secret: &Secret) -> String {
    format!("{READY} {port} {}", crypto::encode(secret))
}

pub fn parse_ready(line: &str) -> Option<(u16, Secret)> {
    let mut parts = line.split_whitespace();
    if parts.next()? != READY {
        return None;
    }
    let port = parts.next()?.parse().ok()?;
    let secret = crypto::decode_secret(parts.next()?)?;
    parts.next().is_none().then_some((port, secret))
}

fn start(home: &Home, port: u16) -> io::Result<(Server, Secret)> {
    let hub = Hub::open_serving(home)?;
    let secret = bridge::load_secret(home)?;
    match Server::bind(port, Arc::clone(&hub), secret) {
        Ok(server) => Ok((server, secret)),
        Err(err) => {
            if err.kind() == io::ErrorKind::AddrInUse {
                println!("{FAILED} {PORT_TAKEN}");
            }
            Err(err)
        }
    }
}

fn listening_line(port: u16) -> String {
    format!("octo serve is listening on port {port}")
}

pub fn run(home: &Home, port: u16) -> io::Result<()> {
    let (server, secret) = start(home, port)?;
    println!("{}", ready_line(server.port(), &secret));
    io::stdout().flush()?;
    thread::Builder::new().name("orkai-serve-accept".into()).spawn(move || server.serve())?;
    let mut ignored = [0u8; 256];
    let mut stdin = io::stdin().lock();
    while stdin.read(&mut ignored).is_ok_and(|read| read > 0) {}
    Ok(())
}

pub fn keep(home: &Home, port: u16) -> io::Result<()> {
    let (server, _) = start(home, port)?;
    eprintln!("{}", listening_line(server.port()));
    server.serve();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listening_line_names_the_port_and_carries_no_key() {
        let line = listening_line(50123);
        assert!(line.contains("50123"));
        assert!(!line.contains("octo-ready"));
    }

    #[test]
    fn the_line_that_says_the_server_is_up_carries_its_port_and_key() {
        let secret = crypto::secret().unwrap();
        let line = ready_line(50123, &secret);
        assert_eq!(parse_ready(&line), Some((50123, secret)));
        assert_eq!(parse_ready(&format!("  {line}\r\n")), Some((50123, secret)));
        assert_eq!(parse_ready("octo-ready 50123"), None);
        assert_eq!(parse_ready("octo-ready x key"), None);
        assert_eq!(parse_ready(&format!("{line} more")), None);
        assert_eq!(parse_ready("octo-error port"), None);
    }
}
