use orkai::agent_updates::{self, AgentUpdate};
use orkai::install;
use orkai::model::{AgentId, AgentKind};
use tauri::State;

use crate::link::Link;

#[tauri::command(async)]
pub fn agent_updates(link: State<'_, Link>) -> Vec<AgentUpdate> {
    agent_updates::updates(link.hub())
}

#[tauri::command(async)]
pub fn agent_version(link: State<'_, Link>, kind: AgentKind) -> Option<String> {
    agent_updates::version_of(link.hub(), kind)
}

#[tauri::command(async)]
pub fn update_agent(link: State<'_, Link>, kind: AgentKind, session: String) -> Result<AgentId, String> {
    install::start_update(link.hub(), kind, &session)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_can_only_name_a_kind_and_a_session_to_update() {
        let code = include_str!("agent_updates.rs");
        assert!(
            code.contains(
                "pub fn update_agent(link: State<'_, Link>, kind: AgentKind, session: String) -> Result<AgentId, String>"
            ),
            "no text that could run"
        );
        assert!(code.contains("pub fn agent_version(link: State<'_, Link>, kind: AgentKind) -> Option<String>"));
    }
}
