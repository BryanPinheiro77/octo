use orkai::devices::{DeviceInfo, Listing, here};
use orkai::ssh::Server;
use tauri::State;

use crate::link::Link;

#[tauri::command]
pub fn devices(link: State<'_, Link>) -> Listing {
    Listing { here: here(&link.hub().agent_views()), devices: link.devices().list() }
}

#[tauri::command]
pub fn add_device(link: State<'_, Link>, pairing: String) -> Result<DeviceInfo, String> {
    link.devices().add(&pairing)
}

#[tauri::command]
pub fn add_server(
    link: State<'_, Link>,
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
) -> Result<DeviceInfo, String> {
    link.devices().add_server(Server::parse(&host, port, &user)?, password)
}

#[tauri::command]
pub fn unlock_device(link: State<'_, Link>, id: String, password: String) -> Result<(), String> {
    link.devices().unlock(&id, password)
}

#[tauri::command]
pub fn rename_device(link: State<'_, Link>, id: String, name: String) -> Result<(), String> {
    link.devices().rename(&id, &name)
}

#[tauri::command]
pub fn forget_device(link: State<'_, Link>, id: String) -> Result<(), String> {
    link.devices().forget(&id)
}

#[tauri::command]
pub fn retry_device(link: State<'_, Link>, id: String) -> Result<(), String> {
    link.devices().retry(&id)
}
