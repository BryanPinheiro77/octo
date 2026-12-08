use orkai::defender::{self, DefenderStatus};
use tauri::State;

use crate::link::Link;

#[tauri::command]
pub fn defender_status(link: State<'_, Link>) -> DefenderStatus {
    defender::status(link.hub())
}

#[tauri::command(async)]
pub fn defender_exclude(link: State<'_, Link>) -> Result<(), String> {
    defender::exclude(link.hub())
}

#[tauri::command]
pub fn defender_skip(link: State<'_, Link>) -> Result<(), String> {
    defender::mark_offered(link.hub())
}
