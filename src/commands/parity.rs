use clap::Parser;

use super::Remote;

enum Parity {
    Command(&'static [&'static str]),
    Exempt(&'static str),
}

const TERMINAL_STREAM: &str = "terminal stream of the open agent, covered by the top-level attach and send";

const PARITY: &[(&str, Parity)] = &[
    ("Sync", Parity::Exempt("connection handshake, not a feature")),
    ("Call", Parity::Command(&["call", "{}"])),
    ("Device", Parity::Exempt("connection metadata of the phone, not a feature")),
    ("Open", Parity::Exempt(TERMINAL_STREAM)),
    ("Close", Parity::Exempt(TERMINAL_STREAM)),
    ("Size", Parity::Exempt(TERMINAL_STREAM)),
    ("Keys", Parity::Exempt(TERMINAL_STREAM)),
    ("Send", Parity::Exempt(TERMINAL_STREAM)),
    ("Paste", Parity::Exempt(TERMINAL_STREAM)),
    ("Key", Parity::Exempt(TERMINAL_STREAM)),
    ("Scroll", Parity::Exempt(TERMINAL_STREAM)),
    ("LinkAt", Parity::Exempt(TERMINAL_STREAM)),
    ("Attach", Parity::Exempt("upload of a file attached to a task, covered by start --attach")),
    ("Enqueue", Parity::Command(&["queue", "add", "1", "text"])),
    ("QueueEdit", Parity::Command(&["queue", "edit", "1", "1", "text"])),
    ("QueueMove", Parity::Command(&["queue", "move", "1", "1", "1"])),
    ("QueueRemove", Parity::Command(&["queue", "rm", "1", "1"])),
    ("QueueSendNow", Parity::Command(&["queue", "send-now", "1", "1"])),
    ("Mute", Parity::Command(&["mute", "add", "agent:1"])),
    ("Unmute", Parity::Command(&["mute", "rm", "agent:1"])),
    ("SetFocus", Parity::Command(&["focus", "set", "--filter", "text"])),
    ("ClearFocus", Parity::Command(&["focus", "clear"])),
    ("SaveView", Parity::Command(&["view", "add", "name"])),
    ("UpdateView", Parity::Command(&["view", "edit", "1"])),
    ("RenameView", Parity::Command(&["view", "rename", "1", "name"])),
    ("MoveView", Parity::Command(&["view", "move", "1", "1"])),
    ("DeleteView", Parity::Command(&["view", "rm", "1"])),
    ("SaveRoutine", Parity::Command(&["routine", "add", "name"])),
    ("UpdateRoutine", Parity::Command(&["routine", "edit", "1"])),
    ("DeleteRoutine", Parity::Command(&["routine", "rm", "1"])),
    ("ToggleRoutine", Parity::Command(&["routine", "enable", "1"])),
    ("Routine", Parity::Command(&["routine", "show", "1"])),
    ("RunRoutine", Parity::Command(&["routine", "run", "1"])),
    ("Bots", Parity::Command(&["bot", "list"])),
    ("Bot", Parity::Command(&["bot", "show", "1"])),
    ("SaveBot", Parity::Command(&["bot", "add", "name"])),
    ("UpdateBot", Parity::Command(&["bot", "edit", "1"])),
    ("DeleteBot", Parity::Command(&["bot", "rm", "1"])),
    ("RunBot", Parity::Command(&["bot", "run", "1"])),
    ("PauseBot", Parity::Command(&["bot", "pause", "1"])),
    ("ResumeBot", Parity::Command(&["bot", "resume", "1"])),
    ("ApproveBot", Parity::Command(&["bot", "approve", "1"])),
    ("DenyBot", Parity::Command(&["bot", "deny", "1"])),
    ("SetBotAvatar", Parity::Command(&["bot", "avatar", "1"])),
    ("SetBotWebhook", Parity::Command(&["bot", "webhook", "1", "on"])),
    ("BotChat", Parity::Command(&["bot", "chat", "1", "--history"])),
    ("BotSay", Parity::Command(&["bot", "chat", "1", "text"])),
    ("BotChatClear", Parity::Command(&["bot", "chat", "1", "--clear"])),
    ("BotTemplates", Parity::Command(&["bot", "templates"])),
    ("DraftFromTemplate", Parity::Command(&["bot", "add", "--template", "standup-summary"])),
    ("DraftFromSentence", Parity::Command(&["bot", "draft", "watch", "my", "pull", "requests"])),
    ("Groups", Parity::Command(&["group", "list"])),
    ("Group", Parity::Command(&["group", "show", "1"])),
    ("SaveGroup", Parity::Command(&["group", "add", "name", "--bot", "1"])),
    ("UpdateGroup", Parity::Command(&["group", "edit", "1"])),
    ("DeleteGroup", Parity::Command(&["group", "rm", "1"])),
    ("ArchiveGroup", Parity::Command(&["group", "archive", "1"])),
    ("RestoreGroup", Parity::Command(&["group", "restore", "1"])),
    ("GroupSay", Parity::Command(&["group", "say", "1", "text"])),
    ("GroupChatClear", Parity::Command(&["group", "clear", "1"])),
    ("SaveProfile", Parity::Command(&["profile", "add", "name"])),
    ("UpdateProfile", Parity::Command(&["profile", "edit", "1"])),
    ("DeleteProfile", Parity::Command(&["profile", "rm", "1"])),
    ("Profile", Parity::Command(&["profile", "show", "1"])),
    ("Consumption", Parity::Command(&["consumption"])),
    ("Spend", Parity::Command(&["spend"])),
    ("Trash", Parity::Command(&["trash", "list"])),
    ("RestoreTrash", Parity::Command(&["trash", "restore", "1"])),
    ("PurgeTrash", Parity::Command(&["trash", "purge", "1"])),
    ("EmptyTrash", Parity::Command(&["trash", "empty"])),
    ("Search", Parity::Command(&["search", "text"])),
    ("Stop", Parity::Command(&["agent", "stop", "1"])),
    ("Remove", Parity::Command(&["agent", "remove", "1"])),
    ("Erase", Parity::Command(&["agent", "erase", "1"])),
    ("Seen", Parity::Command(&["agent", "seen", "1"])),
    ("Rename", Parity::Command(&["agent", "rename", "1", "name"])),
    ("Start", Parity::Command(&["start"])),
    ("Session", Parity::Command(&["session", "new", "name"])),
    ("Recover", Parity::Command(&["session", "recover", "name"])),
    ("Folders", Parity::Command(&["folders"])),
    ("FolderSearch", Parity::Command(&["folder-search", "root", "text"])),
    ("MakeFolder", Parity::Command(&["make-folder", "parent", "name"])),
    ("Diff", Parity::Command(&["agent", "diff", "1"])),
    ("Merge", Parity::Command(&["agent", "merge", "1"])),
    ("ReviewNotes", Parity::Command(&["agent", "review", "1", "--note", "a.rs:1=text"])),
    ("Peek", Parity::Command(&["agent", "peek", "1"])),
    ("Details", Parity::Command(&["agent", "details", "1"])),
    ("Chat", Parity::Command(&["agent", "chat", "1"])),
    ("Restart", Parity::Command(&["agent", "restart", "1"])),
    ("Continue", Parity::Command(&["agent", "continue", "1"])),
    ("OpenPr", Parity::Command(&["agent", "open-pr", "1"])),
    ("PrAlerted", Parity::Command(&["agent", "pr-alerted", "1", "signature"])),
    ("CrossReview", Parity::Command(&["agent", "cross-review", "1"])),
    ("Tests", Parity::Command(&["agent", "tests", "1"])),
    ("Skills", Parity::Command(&["skills", "claude"])),
    ("Models", Parity::Command(&["models", "claude"])),
    ("Skill", Parity::Command(&["skill", "run", "claude", "name"])),
    ("Race", Parity::Command(&["race", "claude,codex", "task"])),
    ("Compare", Parity::Command(&["agent", "compare", "1"])),
    ("Pick", Parity::Command(&["agent", "pick", "1"])),
    ("RenameSession", Parity::Command(&["session", "rename", "name", "to"])),
    ("DeleteSession", Parity::Command(&["session", "delete", "name"])),
    ("MoveAgent", Parity::Command(&["agent", "move", "1", "session"])),
    ("Trust", Parity::Command(&["project", "trust"])),
    ("Orchestrator", Parity::Command(&["orchestrator", "show"])),
    ("OrchestratorSet", Parity::Command(&["orchestrator", "set"])),
    ("OrchestratorAnswer", Parity::Command(&["orchestrator", "answer", "1", "allow"])),
    ("OrchestratorChat", Parity::Command(&["orchestrator", "chat", "text"])),
    ("OrchestratorClearChat", Parity::Command(&["orchestrator", "clear-chat"])),
    ("OrchestratorInstructions", Parity::Command(&["orchestrator", "instructions", "show"])),
    ("OrchestratorSaveInstructions", Parity::Command(&["orchestrator", "instructions", "save", "text"])),
    ("OrchestratorActivity", Parity::Command(&["orchestrator", "activity"])),
    ("Connectors", Parity::Command(&["connector", "list"])),
    ("ConnectConnector", Parity::Command(&["connector", "add", "github"])),
    ("DisconnectConnector", Parity::Command(&["connector", "rm", "github"])),
    ("SetConnectorEnabled", Parity::Command(&["connector", "enable", "github"])),
    ("TestConnector", Parity::Command(&["connector", "test", "github"])),
    ("Telegram", Parity::Command(&["channel", "telegram", "status"])),
    ("SetTelegramToken", Parity::Command(&["channel", "telegram", "set-token"])),
    ("TelegramLink", Parity::Command(&["channel", "telegram", "link"])),
    ("SetTelegram", Parity::Command(&["channel", "telegram", "on"])),
    ("RemoveTelegramContact", Parity::Command(&["channel", "telegram", "rm-contact", "1"])),
    ("RemoveTelegram", Parity::Command(&["channel", "telegram", "rm"])),
];

fn variants() -> Vec<String> {
    include_str!("../pwa/protocol.rs")
        .lines()
        .skip_while(|line| *line != "pub enum PhoneMsg {")
        .skip(1)
        .take_while(|line| *line != "}")
        .filter(|line| line.starts_with("    ") && !line.starts_with("     ") && !line.starts_with("    #"))
        .map(|line| line.trim().chars().take_while(|c| c.is_alphanumeric()).collect())
        .filter(|name: &String| !name.is_empty())
        .collect()
}

#[derive(Parser)]
struct Probe {
    #[command(subcommand)]
    _remote: Remote,
}

#[test]
fn every_phone_message_has_a_cli_command_or_a_justified_exception() {
    let missing: Vec<String> =
        variants().into_iter().filter(|name| !PARITY.iter().any(|(known, _)| known == name)).collect();
    assert!(
        missing.is_empty(),
        "PhoneMsg {missing:?} has no CLI command: add the command and list it in PARITY (src/commands/parity.rs)"
    );
}

#[test]
fn the_parity_table_lists_only_phone_messages() {
    let variants = variants();
    let stale: Vec<&str> =
        PARITY.iter().map(|(name, _)| *name).filter(|name| !variants.iter().any(|known| known == name)).collect();
    assert!(stale.is_empty(), "PARITY names {stale:?}, which are not in PhoneMsg");
}

#[test]
fn every_mapped_command_is_in_the_cli() {
    for (name, parity) in PARITY {
        if let Parity::Command(args) = parity {
            let mut line = vec!["octo"];
            line.extend_from_slice(args);
            if let Err(err) = Probe::try_parse_from(line) {
                panic!("PhoneMsg::{name} maps to `octo {}`, which does not parse: {err}", args.join(" "));
            }
        }
    }
}

#[test]
fn exceptions_are_few_and_explained() {
    let exempt: Vec<&str> = PARITY
        .iter()
        .filter_map(|(name, parity)| match parity {
            Parity::Exempt("") => panic!("PhoneMsg::{name} has no reason"),
            Parity::Exempt(_) => Some(*name),
            Parity::Command(_) => None,
        })
        .collect();
    assert_eq!(exempt.len(), 12, "exempt: {exempt:?}");
}
