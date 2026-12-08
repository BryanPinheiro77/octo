use std::io::{self, BufRead};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use clap::Subcommand;

use super::local::{done, refused};
use crate::call::Reported;
use crate::cli::print_json;
use crate::devices::{DeviceInfo, Devices, Listing, here};
use crate::pwa::hub::Hub;
use crate::remote::Phase;
use crate::ssh::{DEFAULT_PORT, Server};

const LIST_WAIT: u64 = 8;
const INSTALL_WAIT: u64 = 90;
const POLL: Duration = Duration::from_millis(50);

#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum DeviceCommand {
    #[command(about = "List the other Octos and servers Octo knows, with how each one answers")]
    List {
        #[arg(long, default_value_t = LIST_WAIT, help = "Seconds to wait for the devices to answer")]
        wait: u64,
    },
    #[command(
        about = "Add another Octo by its pairing link (copy it from Pair your phone on that computer); prefer --link-stdin, the link holds the key"
    )]
    Add {
        #[arg(required_unless_present = "link_stdin", conflicts_with = "link_stdin")]
        link: Option<String>,
        #[arg(long, help = "Read the link from the first line of stdin, so the key stays out of the command line")]
        link_stdin: bool,
        #[arg(long, default_value_t = LIST_WAIT, help = "Seconds to wait for the device to answer")]
        wait: u64,
    },
    #[command(
        name = "add-server",
        about = "Add a Linux server reached by ssh and install Octo's server there (fails unless the server answered)"
    )]
    AddServer {
        host: String,
        #[arg(long, help = "The user ssh logs in as")]
        user: String,
        #[arg(long, default_value_t = DEFAULT_PORT)]
        port: u16,
        #[arg(long, help = "Read the ssh password from the first line of stdin (keys are used otherwise)")]
        password_stdin: bool,
        #[arg(long, default_value_t = INSTALL_WAIT, help = "Seconds to wait for the install and the first answer")]
        wait: u64,
    },
    #[command(about = "Give the ssh password of a server (read from the first line of stdin)")]
    Unlock {
        id: String,
        #[arg(long, default_value_t = INSTALL_WAIT, help = "Seconds to wait for the server to answer")]
        wait: u64,
    },
    #[command(about = "Give a device another name (an empty name goes back to the default)")]
    Rename { id: String, name: String },
    #[command(about = "Forget a device")]
    Forget { id: String },
    #[command(about = "Try to reach a device again (fails unless it answered)")]
    Retry {
        id: String,
        #[arg(long, default_value_t = LIST_WAIT, help = "Seconds to wait for the device to answer")]
        wait: u64,
    },
}

fn settled(info: &DeviceInfo) -> bool {
    !matches!(info.status.phase, Phase::Connecting | Phase::Installing)
}

fn settle(devices: &Devices, id: Option<&str>, wait: u64) -> Vec<DeviceInfo> {
    let until = Instant::now() + Duration::from_secs(wait);
    loop {
        let mut listed = devices.list();
        if let Some(id) = id {
            listed.retain(|info| info.id == id);
        }
        if listed.iter().all(settled) || Instant::now() >= until {
            return listed;
        }
        thread::sleep(POLL);
    }
}

fn phase_word(phase: Phase) -> String {
    serde_json::to_value(phase).ok().and_then(|word| word.as_str().map(str::to_string)).unwrap_or_default()
}

fn describe(info: &DeviceInfo) -> String {
    let note = info.status.note.as_deref().map(|note| format!(": {note}")).unwrap_or_default();
    format!("{} {} ({}) {}{note}", info.id, info.name, info.address, phase_word(info.status.phase))
}

fn show(info: &DeviceInfo, json: bool) -> io::Result<()> {
    if json {
        return print_json(info);
    }
    println!("{}", describe(info));
    Ok(())
}

fn answered(info: &DeviceInfo, json: bool) -> io::Result<()> {
    show(info, json)?;
    if info.status.phase == Phase::Live { Ok(()) } else { Err(io::Error::other(Reported)) }
}

fn one(listed: Vec<DeviceInfo>) -> io::Result<DeviceInfo> {
    listed.into_iter().next().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "this device is not on the list"))
}

fn read_line(what: &str) -> io::Result<String> {
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let line = line.trim_end_matches(['\r', '\n']).to_string();
    if line.is_empty() {
        return Err(refused(format!("give {what} as the first line of stdin")));
    }
    Ok(line)
}

fn read_password() -> io::Result<String> {
    read_line("the password")
}

fn print_listing(listing: &Listing, json: bool) -> io::Result<()> {
    if json {
        return print_json(listing);
    }
    println!(
        "this computer: {} agents, {} working, {} waiting",
        listing.here.agents, listing.here.working, listing.here.waiting
    );
    if listing.devices.is_empty() {
        println!("no other devices");
    }
    for info in &listing.devices {
        println!("{}", describe(info));
    }
    Ok(())
}

impl DeviceCommand {
    pub fn run(self, hub: &Arc<Hub>, json: bool) -> io::Result<()> {
        let home = hub.store().home();
        match self {
            DeviceCommand::List { wait } => {
                let devices = Devices::open(home);
                let listed = settle(&devices, None, wait);
                hub.snapshot();
                print_listing(&Listing { here: here(&hub.agent_views()), devices: listed }, json)
            }
            DeviceCommand::Add { link, link_stdin, wait } => {
                let link = match link {
                    Some(link) => link,
                    None if link_stdin => read_line("the pairing link")?,
                    None => return Err(refused("give the pairing link".into())),
                };
                let devices = Devices::stored(home);
                let added = devices.add(&link).map_err(refused)?;
                show(&one(settle(&devices, Some(&added.id), wait))?, json)
            }
            DeviceCommand::AddServer { host, user, port, password_stdin, wait } => {
                let server = Server::parse(&host, port, &user).map_err(refused)?;
                let password = if password_stdin { Some(read_password()?) } else { None };
                let devices = Devices::stored(home);
                let added = devices.add_server(server, password).map_err(refused)?;
                answered(&one(settle(&devices, Some(&added.id), wait))?, json)
            }
            DeviceCommand::Unlock { id, wait } => {
                let password = read_password()?;
                let devices = Devices::stored(home);
                devices.connect(&id).map_err(refused)?;
                devices.unlock(&id, password).map_err(refused)?;
                answered(&one(settle(&devices, Some(&id), wait))?, json)
            }
            DeviceCommand::Rename { id, name } => {
                Devices::stored(home).rename(&id, &name).map_err(refused)?;
                done("the device was renamed", json)
            }
            DeviceCommand::Forget { id } => {
                let devices = Devices::stored(home);
                if !devices.list().iter().any(|info| info.id == id) {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "this device is not on the list"));
                }
                devices.forget(&id).map_err(refused)?;
                done("the device was forgotten", json)
            }
            DeviceCommand::Retry { id, wait } => {
                let devices = Devices::stored(home);
                devices.connect(&id).map_err(refused)?;
                devices.retry(&id).map_err(refused)?;
                answered(&one(settle(&devices, Some(&id), wait))?, json)
            }
        }
    }
}
