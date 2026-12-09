use std::io::{self, BufRead, Write};

use crate::bots::AvatarStyle;
use crate::call;
use crate::pwa::protocol::{BridgeMsg, PhoneMsg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Save {
    Never,
    Ask,
    Always,
}

#[derive(Debug, PartialEq)]
pub struct Drafting {
    pub ask: PhoneMsg,
    pub save: Save,
    pub avatar: Option<(String, String)>,
}

fn confirmed() -> io::Result<bool> {
    print!("Create this bot, off until you turn it on? [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

impl Drafting {
    pub fn run(self, call: impl Fn(PhoneMsg) -> io::Result<Vec<BridgeMsg>>, json: bool) -> io::Result<()> {
        let replies = call(self.ask)?;
        let drafted = replies.iter().find_map(|reply| match reply {
            BridgeMsg::BotDraft { draft, notes } => Some((draft.clone(), notes.clone())),
            _ => None,
        });
        let Some((draft, notes)) = drafted else { return call::report(&replies, json) };
        let save = if json && self.save == Save::Ask { Save::Never } else { self.save };
        match save {
            Save::Never => return call::report(&replies, json),
            Save::Ask => {
                call::report(&replies, json)?;
                if !confirmed()? {
                    println!("nothing was created");
                    return Ok(());
                }
            }
            Save::Always if !json => notes.iter().for_each(|note| eprintln!("note: {note}")),
            Save::Always => {}
        }
        let saved = call(PhoneMsg::SaveBot { bot: draft })?;
        let Some(id) = saved.iter().find_map(|reply| match reply {
            BridgeMsg::Bot(bot) => Some(bot.id),
            _ => None,
        }) else {
            return call::report(&saved, json);
        };
        let mut followed = call(PhoneMsg::PauseBot { id })?;
        if let Some((seed, color)) = self.avatar {
            let style = AvatarStyle::default();
            followed.extend(call(PhoneMsg::SetBotAvatar { id, seed: Some(seed), color: Some(color), style })?);
        }
        followed.extend(call(PhoneMsg::Bot { id })?);
        call::report(&followed, json)
    }
}
