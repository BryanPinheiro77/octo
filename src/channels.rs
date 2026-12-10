use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::orchestrator::relay;
use crate::paths::Home;
use crate::util::random_bytes;

pub const FILE: &str = "channels.json";
const LOCK_FILE: &str = "channels.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub const MAX_CONTACTS: usize = 10;
pub const MAX_NAME_CHARS: usize = 64;
pub const LINK_TTL_MS: u64 = 10 * 60_000;
pub const LINK_ATTEMPTS: u32 = 5;
const LINK_CODES: u32 = 1_000_000;

pub const UNKNOWN_CONTACT: &str = "that contact is not linked";
pub const TOO_MANY_CONTACTS: &str = "too many linked contacts; remove one first";
pub const NO_TOKEN: &str = "set the bot token first: octo channel telegram set-token";
const LINK_CODE_FAILED: &str = "could not make a code";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    pub id: i64,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PendingLink {
    code: String,
    expires_at: u64,
    attempts: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Telegram {
    pub enabled: bool,
    pub username: String,
    pub default_bot: Option<u64>,
    pub approvals: bool,
    pub contacts: Vec<Contact>,
    pub offset: i64,
    pub revision: u64,
    pub problem: String,
    link: Option<PendingLink>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Channels {
    pub telegram: Telegram,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TelegramView {
    pub configured: bool,
    pub enabled: bool,
    pub username: String,
    pub default_bot: Option<u64>,
    pub approvals: bool,
    pub contacts: Vec<Contact>,
    pub linking_until: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub problem: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Linked {
    Yes,
    Already,
    No,
}

pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    name.trim().chars().take(MAX_NAME_CHARS).collect()
}

impl Telegram {
    pub fn contact(&self, id: i64) -> Option<&Contact> {
        self.contacts.iter().find(|contact| contact.id == id)
    }

    pub fn begin_link(&mut self, now: u64) -> Result<(String, u64), String> {
        if self.contacts.len() >= MAX_CONTACTS {
            return Err(TOO_MANY_CONTACTS.to_string());
        }
        let bytes = random_bytes::<4>().map_err(|_| LINK_CODE_FAILED.to_string())?;
        let code = format!("{:06}", u32::from_le_bytes(bytes) % LINK_CODES);
        let expires_at = now + LINK_TTL_MS;
        self.link = Some(PendingLink { code: code.clone(), expires_at, attempts: 0 });
        Ok((code, expires_at))
    }

    pub fn linking_until(&self, now: u64) -> Option<u64> {
        self.link.as_ref().map(|link| link.expires_at).filter(|until| *until > now)
    }

    pub fn claim_link(&mut self, code: &str, who: Contact, now: u64) -> Linked {
        if self.contact(who.id).is_some() {
            return Linked::Already;
        }
        let Some(link) = self.link.as_mut() else { return Linked::No };
        if link.expires_at <= now || self.contacts.len() >= MAX_CONTACTS {
            self.link = None;
            return Linked::No;
        }
        if link.code != code.trim() {
            link.attempts += 1;
            if link.attempts >= LINK_ATTEMPTS {
                self.link = None;
            }
            return Linked::No;
        }
        self.link = None;
        self.contacts.push(Contact { name: clean_name(&who.name), ..who });
        Linked::Yes
    }

    pub fn remove_contact(&mut self, id: i64) -> Result<(), String> {
        let before = self.contacts.len();
        self.contacts.retain(|contact| contact.id != id);
        if self.contacts.len() == before { Err(UNKNOWN_CONTACT.to_string()) } else { Ok(()) }
    }

    pub fn view(&self, configured: bool, now: u64) -> TelegramView {
        TelegramView {
            configured,
            enabled: self.enabled,
            username: self.username.clone(),
            default_bot: self.default_bot,
            approvals: self.approvals,
            contacts: self.contacts.clone(),
            linking_until: self.linking_until(now),
            problem: self.problem.clone(),
        }
    }
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

pub fn load(home: &Home) -> Channels {
    fsutil::read_json_opt::<Channels>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn edit<T>(home: &Home, change: impl FnOnce(&mut Channels) -> Result<T, String>) -> Result<(Channels, T), String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let before = load(home);
    let mut channels = before.clone();
    let made = change(&mut channels)?;
    if channels != before {
        save(home, &channels).map_err(|err| format!("could not keep the channels: {err}"))?;
    }
    Ok((channels, made))
}

fn save(home: &Home, channels: &Channels) -> io::Result<()> {
    if *channels == Channels::default() {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), channels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    fn who(id: i64) -> Contact {
        Contact { id, name: format!("User {id}") }
    }

    fn linking() -> (Telegram, String) {
        let mut telegram = Telegram::default();
        let (code, until) = telegram.begin_link(NOW).unwrap();
        assert_eq!(until, NOW + LINK_TTL_MS);
        (telegram, code)
    }

    #[test]
    fn a_code_has_six_digits_and_links_the_sender_once() {
        let (mut telegram, code) = linking();
        assert_eq!(code.len(), 6);
        assert!(code.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(telegram.linking_until(NOW), Some(NOW + LINK_TTL_MS));
        assert_eq!(telegram.claim_link(&format!(" {code} "), who(7), NOW + 1), Linked::Yes);
        assert_eq!(telegram.contacts, [who(7)]);
        assert_eq!(telegram.linking_until(NOW), None, "a code works once");
        assert_eq!(telegram.claim_link(&code, who(8), NOW + 2), Linked::No);
        assert_eq!(telegram.contacts.len(), 1);
    }

    #[test]
    fn a_linked_sender_is_told_so_and_a_wrong_code_does_not_link() {
        let (mut telegram, code) = linking();
        let wrong = if code == "000000" { "000001" } else { "000000" };
        assert_eq!(telegram.claim_link(wrong, who(7), NOW), Linked::No);
        assert!(telegram.contacts.is_empty());
        assert_eq!(telegram.claim_link(&code, who(7), NOW), Linked::Yes);
        assert_eq!(telegram.claim_link("anything", who(7), NOW), Linked::Already);
    }

    #[test]
    fn an_expired_code_is_refused_and_forgotten() {
        let (mut telegram, code) = linking();
        assert_eq!(telegram.claim_link(&code, who(7), NOW + LINK_TTL_MS), Linked::No);
        assert!(telegram.contacts.is_empty());
        assert_eq!(telegram.linking_until(NOW), None);
    }

    #[test]
    fn a_code_is_dropped_after_too_many_wrong_tries() {
        let (mut telegram, code) = linking();
        let wrong = if code == "000000" { "000001" } else { "000000" };
        for _ in 0..LINK_ATTEMPTS {
            assert_eq!(telegram.claim_link(wrong, who(9), NOW), Linked::No);
        }
        assert_eq!(telegram.claim_link(&code, who(7), NOW), Linked::No, "the right code is too late");
        assert!(telegram.contacts.is_empty());
    }

    #[test]
    fn contacts_are_bounded_named_cleanly_and_removed_by_id() {
        let mut telegram = Telegram::default();
        for id in 0..MAX_CONTACTS as i64 {
            let (code, _) = telegram.begin_link(NOW).unwrap();
            let name = if id == 0 { format!("  A\u{1b}[31m{}  ", "x".repeat(100)) } else { "n".into() };
            assert_eq!(telegram.claim_link(&code, Contact { id, name }, NOW), Linked::Yes);
        }
        assert_eq!(telegram.contacts[0].name.chars().count(), MAX_NAME_CHARS);
        assert!(!telegram.contacts[0].name.contains('\u{1b}'));
        assert_eq!(telegram.begin_link(NOW).unwrap_err(), TOO_MANY_CONTACTS);
        assert_eq!(telegram.remove_contact(3), Ok(()));
        assert_eq!(telegram.remove_contact(3).unwrap_err(), UNKNOWN_CONTACT);
        assert_eq!(telegram.contacts.len(), MAX_CONTACTS - 1);
    }

    #[test]
    fn the_view_never_carries_the_code_and_the_file_round_trips() {
        let (mut telegram, code) = linking();
        telegram.enabled = true;
        telegram.username = "octo_bot".into();
        let view = serde_json::to_string(&telegram.view(true, NOW)).unwrap();
        assert!(!view.contains(&code), "{view}");
        assert!(view.contains("\"linkingUntil\""));
        assert!(!view.contains("problem"));
        let read: Channels = serde_json::from_str("{}").unwrap();
        assert_eq!(read, Channels::default());
    }

    #[test]
    fn the_file_is_kept_under_a_lock_and_removed_when_nothing_is_left() {
        let dir = std::env::temp_dir().join(format!("orkai-channels-{}-{}", std::process::id(), crate::util::now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        assert_eq!(load(&home), Channels::default());
        edit(&home, |channels| {
            channels.telegram.enabled = true;
            Ok(())
        })
        .unwrap();
        assert!(load(&home).telegram.enabled);
        assert!(path(&home).exists());
        assert_eq!(edit(&home, |_| Err::<(), _>("no".into())).unwrap_err(), "no");
        edit(&home, |channels| {
            *channels = Channels::default();
            Ok(())
        })
        .unwrap();
        assert!(!path(&home).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
