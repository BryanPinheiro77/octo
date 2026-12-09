use super::*;
use crate::botdraft::{self, DRAFT_WAIT};
use crate::connectors;
use crate::orchestrator::engine::Call;
use crate::templates;

const DRAFT_TICKET: u64 = u64::MAX - 1;

impl Hub {
    pub fn draft_from_sentence(
        &self,
        sentence: &str,
        folder: &str,
        agent: AgentKind,
    ) -> Result<(bots::Draft, Vec<String>), String> {
        let catalog = connectors::load()?;
        let gallery = templates::load()?;
        let ask = |prompt: &str| {
            let call = Call { ticket: DRAFT_TICKET, kind: agent, model: None, prompt };
            self.ask_engine(&call, DRAFT_WAIT)
        };
        botdraft::draft_from_sentence(ask, sentence, folder, agent, &catalog, &gallery)
    }
}
