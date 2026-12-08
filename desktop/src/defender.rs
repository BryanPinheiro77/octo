use std::path::{Path, PathBuf};

use orkai::config::Config;
use orkai::pwa::hub::Hub;
use serde::Serialize;
use tauri::State;

use crate::link::Link;
use crate::settings;

pub const AVAILABLE: bool = cfg!(windows);

#[cfg(any(windows, test))]
const PROCESS: &str = "octo.exe";

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DefenderStatus {
    pub available: bool,
    pub offered: bool,
}

fn exclusions(home: &Path, exe: &Path) -> Vec<PathBuf> {
    let mut paths = vec![home.to_path_buf()];
    if let Some(folder) = exe.parent()
        && !paths.contains(&folder.to_path_buf())
    {
        paths.push(folder.to_path_buf());
    }
    paths
}

#[cfg(any(windows, test))]
fn quote(value: &str) -> String {
    value.replace('\'', "''")
}

#[cfg(any(windows, test))]
fn script(paths: &[PathBuf], process: &str) -> String {
    let mut lines = String::from("$ErrorActionPreference = 'Stop'\n");
    for path in paths {
        lines.push_str(&format!("Add-MpPreference -ExclusionPath '{}'\n", quote(&path.display().to_string())));
    }
    lines.push_str(&format!("Add-MpPreference -ExclusionProcess '{}'\n", quote(process)));
    lines
}

fn mark_offered(hub: &Hub) -> Result<(), String> {
    let config = Config { defender_offered: true, ..hub.launcher().config().clone() };
    settings::save(hub, config).map(drop)
}

// The exit code across the elevation boundary cannot be trusted: a medium-IL
// process often cannot read an elevated child's ExitCode, so success looks
// like failure. Instead the elevated script writes a marker file only when it
// finishes, and we read that file to tell "it worked" from "it was refused".
// The outer script still tells "the user said Yes" (it launched) from "the
// user closed the prompt" (Start-Process throws): that is exit code 2.
#[cfg(windows)]
fn run(paths: &[PathBuf], marker: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CANCELLED: i32 = 2;

    let _ = std::fs::remove_file(marker);
    let inner = format!(
        "try {{\n{body}Set-Content -LiteralPath '{out}' -Value 'ok'\nexit 0\n}} catch {{ exit 1 }}\n",
        body = script(paths, PROCESS),
        out = quote(&marker.display().to_string()),
    );
    let utf16: Vec<u8> = inner.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = STANDARD.encode(utf16);
    let elevated = format!(
        "try {{ Start-Process -FilePath powershell -Verb RunAs -WindowStyle Hidden -Wait \
         -ArgumentList '-NoLogo','-NoProfile','-ExecutionPolicy','Bypass','-EncodedCommand','{encoded}' }} \
         catch {{ exit {CANCELLED} }}; exit 0"
    );
    let status = Command::new(crate::install::interpreter()?)
        .args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &elevated])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|err| err.to_string())?;
    if status.code() == Some(CANCELLED) {
        return Err("You closed the Windows prompt. Open it again and choose Yes.".to_string());
    }
    let done = marker.exists();
    let _ = std::fs::remove_file(marker);
    if done {
        Ok(())
    } else {
        Err("Windows Defender did not accept the change. If Tamper Protection is on, turn it off in Windows \
             Security › Virus & threat protection and try again."
            .to_string())
    }
}

#[cfg(not(windows))]
fn run(_paths: &[PathBuf], _marker: &Path) -> Result<(), String> {
    Err("Windows Defender exclusions are only available on Windows.".to_string())
}

fn exclude(hub: &Hub) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    let paths = exclusions(hub.store().home().root(), &exe);
    let marker = hub.store().home().root().join("defender-result.txt");
    let _ = mark_offered(hub);
    run(&paths, &marker)
}

#[tauri::command]
pub fn defender_status(link: State<'_, Link>) -> DefenderStatus {
    DefenderStatus { available: AVAILABLE, offered: link.hub().launcher().config().defender_offered }
}

#[tauri::command(async)]
pub fn defender_exclude(link: State<'_, Link>) -> Result<(), String> {
    exclude(link.hub())
}

#[tauri::command]
pub fn defender_skip(link: State<'_, Link>) -> Result<(), String> {
    mark_offered(link.hub())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exclusions_cover_the_data_folder_and_the_install_folder_without_repeats() {
        let home = Path::new("C:/Users/ana/AppData/Local/Octo");
        let exe = Path::new("C:/Users/ana/AppData/Local/Programs/Octo/octo.exe");
        let paths = exclusions(home, exe);
        assert_eq!(
            paths,
            vec![home.to_path_buf(), Path::new("C:/Users/ana/AppData/Local/Programs/Octo").to_path_buf()]
        );
    }

    #[test]
    fn the_install_folder_is_not_listed_twice_when_the_exe_sits_in_the_data_folder() {
        let home = Path::new("C:/data/Octo");
        let exe = Path::new("C:/data/Octo/octo.exe");
        assert_eq!(exclusions(home, exe), vec![home.to_path_buf()]);
    }

    #[test]
    fn the_script_adds_every_folder_and_the_process_and_stops_on_the_first_error() {
        let paths = vec![PathBuf::from("C:/data/Octo"), PathBuf::from("C:/Program Files/Octo")];
        let text = script(&paths, PROCESS);
        assert!(text.starts_with("$ErrorActionPreference = 'Stop'"), "{text}");
        assert!(text.contains("Add-MpPreference -ExclusionPath 'C:/data/Octo'"), "{text}");
        assert!(text.contains("Add-MpPreference -ExclusionPath 'C:/Program Files/Octo'"), "{text}");
        assert!(text.contains("Add-MpPreference -ExclusionProcess 'octo.exe'"), "{text}");
    }

    #[test]
    fn a_single_quote_in_a_path_is_doubled_so_it_cannot_break_out_of_the_string() {
        let paths = vec![PathBuf::from("C:/Ana's Files/Octo")];
        let text = script(&paths, PROCESS);
        assert!(text.contains("Add-MpPreference -ExclusionPath 'C:/Ana''s Files/Octo'"), "{text}");
    }
}
