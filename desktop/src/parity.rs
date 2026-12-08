use clap::{Command, Subcommand};
use orkai::commands::Remote;

enum Parity {
    Ui(&'static str),
    Command(&'static [&'static str]),
    Pending(&'static str),
}

const DEVICE_CARD: &str = "LUC-65";
const PENDING_CARDS: [&str; 1] = [DEVICE_CARD];
const BINARY_COMMANDS: [&str; 2] = ["update", "pwa"];

const PARITY: &[(&str, Parity)] = &[
    ("attach", Parity::Pending(DEVICE_CARD)),
    ("send", Parity::Pending(DEVICE_CARD)),
    ("open_link", Parity::Ui("opens a link in the system browser")),
    ("commit_info", Parity::Command(&["commit"])),
    ("home_dir", Parity::Ui("default folder of the native folder picker")),
    ("pick_files", Parity::Ui("native file picker dialog")),
    ("settings", Parity::Command(&["settings", "show"])),
    ("save_settings", Parity::Command(&["settings", "set"])),
    ("play_chime", Parity::Ui("previews a sound in the settings screen")),
    ("check_update", Parity::Command(&["update"])),
    ("install_agent", Parity::Command(&["agents", "install"])),
    ("recheck_agents", Parity::Command(&["agents", "recheck"])),
    ("defender_status", Parity::Command(&["defender", "status"])),
    ("defender_exclude", Parity::Command(&["defender", "exclude"])),
    ("defender_skip", Parity::Command(&["defender", "skip"])),
    ("transcribe_status", Parity::Ui("voice dictation")),
    ("transcribe_install", Parity::Ui("voice dictation")),
    ("transcribe_mics", Parity::Ui("voice dictation")),
    ("transcribe_set_enabled", Parity::Ui("voice dictation")),
    ("transcribe_command", Parity::Ui("voice dictation")),
    ("transcribe_history", Parity::Ui("voice dictation")),
    ("transcribe_clear_history", Parity::Ui("voice dictation")),
    ("transcribe_meter", Parity::Ui("voice dictation")),
    ("transcribe_pill_drag", Parity::Ui("dictation pill window")),
    ("transcribe_pill_fit", Parity::Ui("dictation pill window")),
    ("agent_updates", Parity::Command(&["agents", "updates"])),
    ("agent_version", Parity::Command(&["agents", "version"])),
    ("update_agent", Parity::Command(&["agents", "update"])),
    ("alert", Parity::Ui("native toast, chime and dock bounce for alerts the window works out from its own view")),
    ("pairing", Parity::Command(&["pwa"])),
    ("set_phone", Parity::Command(&["pwa"])),
    ("renew_phone", Parity::Command(&["pwa"])),
    ("devices", Parity::Command(&["device", "list"])),
    ("add_device", Parity::Command(&["device", "add"])),
    ("add_server", Parity::Command(&["device", "add-server"])),
    ("unlock_device", Parity::Command(&["device", "unlock"])),
    ("rename_device", Parity::Command(&["device", "rename"])),
    ("forget_device", Parity::Command(&["device", "forget"])),
    ("retry_device", Parity::Command(&["device", "retry"])),
    ("paste_image", Parity::Ui("pastes a clipboard image into the window")),
    ("update_ready", Parity::Ui("tells the window an update is ready")),
    ("restart_app", Parity::Ui("restarts the app window")),
    ("term_open", Parity::Ui("terminal painting")),
    ("term_input", Parity::Ui("terminal painting")),
    ("term_resize", Parity::Ui("terminal painting")),
    ("term_close", Parity::Ui("terminal painting")),
    ("island_attach", Parity::Ui("island window")),
    ("island_drag", Parity::Ui("island window")),
    ("island_layout", Parity::Ui("island window")),
    ("island_shape", Parity::Ui("island window")),
    ("island_notch", Parity::Ui("island window")),
    ("island_open", Parity::Ui("island window")),
];

fn registered() -> Vec<String> {
    include_str!("link.rs")
        .split("generate_handler![")
        .nth(1)
        .and_then(|rest| rest.split(']').next())
        .unwrap_or_default()
        .split(',')
        .map(|entry| entry.trim().rsplit("::").next().unwrap_or_default().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

#[test]
fn every_tauri_command_is_classified() {
    let missing: Vec<String> =
        registered().into_iter().filter(|name| !PARITY.iter().any(|(known, _)| known == name)).collect();
    assert!(
        missing.is_empty(),
        "Tauri commands {missing:?} are not classified: give each a CLI command, or mark it as UI drawing with a reason (desktop/src/parity.rs)"
    );
}

#[test]
fn the_parity_table_lists_only_registered_commands() {
    let registered = registered();
    assert!(!registered.is_empty(), "no command found in generate_handler!");
    let stale: Vec<&str> =
        PARITY.iter().map(|(name, _)| *name).filter(|name| !registered.iter().any(|known| known == name)).collect();
    assert!(stale.is_empty(), "the table names {stale:?}, which generate_handler! does not register");
}

#[test]
fn every_classification_is_justified() {
    let remote = Remote::augment_subcommands(Command::new("octo"));
    for (name, parity) in PARITY {
        match parity {
            Parity::Ui(reason) => assert!(!reason.is_empty(), "{name} has no reason"),
            Parity::Pending(card) => {
                assert!(PENDING_CARDS.contains(card), "{name} is pending on {card}, which is not a known card")
            }
            Parity::Command(path) => {
                let first = path.first().copied().unwrap_or_default();
                assert!(
                    BINARY_COMMANDS.contains(&first) || remote.find_subcommand(first).is_some(),
                    "{name} maps to `octo {}`, which is not a CLI command",
                    path.join(" ")
                );
            }
        }
    }
}
