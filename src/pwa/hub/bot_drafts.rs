use super::*;
use crate::botdraft::{self, DRAFT_WAIT};
use crate::connectors;
use crate::orchestrator::engine::Call;
use crate::templates;

const DRAFT_TICKET: u64 = u64::MAX - 1;
const MAX_DRAFTS_AT_ONCE: usize = 2;
pub(super) const DRAFT_BUSY: &str = "Another draft is still being written. Try again in a moment.";

pub(super) struct DraftSlot<'a>(&'a AtomicUsize);

impl Drop for DraftSlot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Hub {
    pub(super) fn take_draft_slot(&self) -> Result<DraftSlot<'_>, String> {
        if self.drafting.fetch_add(1, Ordering::SeqCst) >= MAX_DRAFTS_AT_ONCE {
            self.drafting.fetch_sub(1, Ordering::SeqCst);
            return Err(DRAFT_BUSY.to_string());
        }
        Ok(DraftSlot(&self.drafting))
    }

    pub fn draft_from_sentence(
        &self,
        sentence: &str,
        folder: &str,
        agent: AgentKind,
    ) -> Result<(bots::Draft, Vec<String>), String> {
        let catalog = connectors::load()?;
        let gallery = templates::load()?;
        let ask = |prompt: &str| {
            let _slot = self.take_draft_slot()?;
            let call = Call { ticket: DRAFT_TICKET, kind: agent, model: None, prompt };
            CliEngine::with_timeout(self.store.home(), DRAFT_WAIT).ask(self.launcher().config(), &call)
        };
        botdraft::draft_from_sentence(ask, sentence, folder, agent, &catalog, &gallery)
    }
}
