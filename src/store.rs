use std::fs;
use std::io;
use std::sync::Mutex;
use std::time::Duration;

use crate::fsutil;
use crate::model::{
    AgentId, AgentRecord, DEFAULT_SESSION, ExitInfo, LaunchSpec, NewAgent, RuntimeInfo, SavedNested, Session,
    SessionList, UiState, validate_agent_name, validate_session_name,
};
use crate::mute;
use crate::orchestrator::relay;
use crate::paths::{Home, create_private_dir};
use crate::queue::Queue;
use crate::tokens::{State as TokenState, Tokens};
use crate::trash;
use crate::util::{lock, now_ms};

const QUEUE_LOCK_WAIT: Duration = Duration::from_secs(1);
static QUEUE_EDITS: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug)]
pub struct Store {
    home: Home,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn default_session() -> Session {
    Session { name: DEFAULT_SESSION.to_string(), created_at_ms: now_ms() }
}

impl Store {
    pub fn open(home: Home) -> io::Result<Self> {
        home.ensure()?;
        Ok(Self { home })
    }

    pub fn home(&self) -> &Home {
        &self.home
    }

    pub fn load_sessions(&self) -> io::Result<Vec<Session>> {
        let records = self.list_agents()?;
        self.load_sessions_with(&records)
    }

    pub fn load_sessions_with(&self, records: &[AgentRecord]) -> io::Result<Vec<Session>> {
        let (sessions, changed) = self.peek_sessions_with(records)?;
        if changed {
            self.save_sessions(&sessions)?;
        }
        Ok(sessions)
    }

    pub fn peek_sessions_with(&self, records: &[AgentRecord]) -> io::Result<(Vec<Session>, bool)> {
        let saved = fsutil::read_json_opt::<SessionList>(&self.home.sessions_file())?;
        let mut changed = saved.is_none();
        let mut list = saved.unwrap_or_else(|| SessionList { sessions: vec![default_session()] });
        for record in records {
            if !list.sessions.iter().any(|s| s.name == record.session) {
                list.sessions.push(Session { name: record.session.clone(), created_at_ms: record.created_at_ms });
                changed = true;
            }
        }
        if list.sessions.is_empty() {
            list.sessions.push(default_session());
            changed = true;
        }
        Ok((list.sessions, changed))
    }

    pub fn save_sessions(&self, sessions: &[Session]) -> io::Result<()> {
        fsutil::write_json_atomic(&self.home.sessions_file(), &SessionList { sessions: sessions.to_vec() })
    }

    pub fn create_session(&self, name: &str) -> io::Result<Session> {
        let name = validate_session_name(name).map_err(invalid)?;
        let mut sessions = self.load_sessions()?;
        if sessions.iter().any(|s| s.name == name) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("session '{name}' already exists")));
        }
        let session = Session { name, created_at_ms: now_ms() };
        sessions.push(session.clone());
        self.save_sessions(&sessions)?;
        Ok(session)
    }

    pub fn next_session_name(&self) -> io::Result<String> {
        let sessions = self.load_sessions()?;
        let name = (2..)
            .map(|n| format!("session-{n}"))
            .find(|candidate| !sessions.iter().any(|s| &s.name == candidate))
            .unwrap_or_else(|| "session".to_string());
        Ok(name)
    }

    pub fn rename_session(&self, old: &str, new: &str) -> io::Result<()> {
        let new = validate_session_name(new).map_err(invalid)?;
        let mut sessions = self.load_sessions()?;
        if sessions.iter().any(|s| s.name == new) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("session '{new}' already exists")));
        }
        let Some(session) = sessions.iter_mut().find(|s| s.name == old) else {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("session '{old}' not found")));
        };
        session.name = new.clone();
        for mut record in self.list_agents()?.into_iter().filter(|r| r.session == old) {
            record.session = new.clone();
            self.save_agent(&record)?;
        }
        self.save_sessions(&sessions)
    }

    pub fn delete_session(&self, name: &str) -> io::Result<()> {
        if self.list_agents()?.iter().any(|r| r.session == name) {
            return Err(invalid(format!("session '{name}' still has agents")));
        }
        let mut sessions = self.load_sessions()?;
        sessions.retain(|s| s.name != name);
        self.save_sessions(&sessions)
    }

    pub fn move_agent(&self, id: AgentId, session: &str) -> io::Result<AgentRecord> {
        let mut record = self.load_agent(id)?;
        if record.session == session {
            return Ok(record);
        }
        if !self.load_sessions()?.iter().any(|s| s.name == session) {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("session '{session}' not found")));
        }
        record.session = session.to_string();
        self.save_agent(&record)?;
        Ok(record)
    }

    pub fn list_agents(&self) -> io::Result<Vec<AgentRecord>> {
        let mut records = Vec::new();
        let entries = match fs::read_dir(self.home.agents_dir()) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(records),
            Err(err) => return Err(err),
        };
        for entry in entries.flatten() {
            let Some(id) = entry.file_name().to_str().and_then(|n| n.parse::<AgentId>().ok()) else {
                continue;
            };
            if let Ok(Some(record)) = fsutil::read_json_opt::<AgentRecord>(&self.home.agent_file(id))
                && record.id == id
            {
                records.push(record);
            }
        }
        records.sort_by_key(|r| r.id);
        Ok(records)
    }

    pub fn load_agent(&self, id: AgentId) -> io::Result<AgentRecord> {
        fsutil::read_json(&self.home.agent_file(id))
    }

    pub(crate) fn max_agent_id(&self) -> io::Result<AgentId> {
        let trashed = trash::load(&self.home).reserved_ids().max().unwrap_or(0);
        let entries = match fs::read_dir(self.home.agents_dir()) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(trashed),
            Err(err) => return Err(err),
        };
        Ok(entries
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<AgentId>().ok()))
            .max()
            .unwrap_or(0)
            .max(trashed))
    }

    pub fn create_agent(&self, draft: NewAgent) -> io::Result<AgentRecord> {
        let name = validate_agent_name(&draft.name).map_err(invalid)?;
        let session = validate_session_name(&draft.session).map_err(invalid)?;
        let mut id = self.max_agent_id()?.saturating_add(1);
        loop {
            match fs::create_dir(self.home.agent_dir(id)) {
                Ok(()) => break,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => id = id.saturating_add(1),
                Err(err) => return Err(err),
            }
        }
        create_private_dir(&self.home.agent_dir(id))?;
        let record = AgentRecord {
            id,
            session,
            name,
            kind: draft.kind,
            cwd: draft.cwd,
            task: draft.task,
            created_at_ms: now_ms(),
            conversation_id: None,
            launches: 0,
            worktree: None,
            bypass: false,
            remote_control: false,
            project: None,
            parent: None,
            race: None,
            model: None,
            effort: None,
            continued_from: None,
            continued_in: None,
            pr: None,
            tokens: Tokens::default(),
            profile: None,
            access: None,
        };
        self.save_agent(&record)?;
        Ok(record)
    }

    pub fn save_agent(&self, record: &AgentRecord) -> io::Result<()> {
        fsutil::write_json_atomic(&self.home.agent_file(record.id), record)
    }

    pub fn remove_agent(&self, id: AgentId) -> io::Result<()> {
        fsutil::remove_dir_all_retry(&self.home.agent_dir(id))?;
        let _ = mute::forget_agent(&self.home, id);
        Ok(())
    }

    pub fn write_launch(&self, id: AgentId, spec: &LaunchSpec) -> io::Result<()> {
        fsutil::write_json_atomic(&self.home.launch_file(id), spec)
    }

    pub fn read_launch(&self, id: AgentId) -> io::Result<Option<LaunchSpec>> {
        fsutil::read_json_opt(&self.home.launch_file(id))
    }

    pub fn read_nested(&self, id: AgentId) -> io::Result<Option<SavedNested>> {
        fsutil::read_json_opt(&self.home.nested_file(id))
    }

    pub fn write_nested(&self, id: AgentId, nested: &SavedNested) -> io::Result<()> {
        fsutil::write_json_atomic(&self.home.nested_file(id), nested)
    }

    pub fn read_runtime(&self, id: AgentId) -> io::Result<Option<RuntimeInfo>> {
        fsutil::read_json_opt(&self.home.runtime_file(id))
    }

    pub fn read_exit(&self, id: AgentId) -> io::Result<Option<ExitInfo>> {
        fsutil::read_json_opt(&self.home.exit_file(id))
    }

    pub fn clear_runtime_markers(&self, id: AgentId) -> io::Result<()> {
        fsutil::remove_file_if_exists(&self.home.runtime_file(id))?;
        fsutil::remove_file_if_exists(&self.home.exit_file(id))
    }

    pub fn read_token_state(&self, id: AgentId) -> io::Result<Option<TokenState>> {
        fsutil::read_json_opt(&self.home.token_state_file(id))
    }

    pub fn has_token_state(&self, id: AgentId) -> bool {
        self.home.token_state_file(id).is_file()
    }

    pub fn write_token_state(&self, id: AgentId, state: &TokenState) -> io::Result<()> {
        fsutil::write_json_atomic(&self.home.token_state_file(id), state)
    }

    pub fn read_queue(&self, id: AgentId) -> io::Result<Queue> {
        Ok(fsutil::read_json_opt(&self.home.queue_file(id))?.unwrap_or_default())
    }

    pub fn edit_queue<T>(
        &self,
        id: AgentId,
        edit: impl FnOnce(&mut Queue) -> Result<T, String>,
    ) -> Result<(T, Queue), String> {
        let _editing = lock(&QUEUE_EDITS);
        let _shared = relay::lock_for(&self.home.queue_lock(id), QUEUE_LOCK_WAIT).map_err(|err| err.to_string())?;
        let mut queue = self.read_queue(id).map_err(|err| err.to_string())?;
        let done = edit(&mut queue)?;
        if queue.is_empty() && !queue.has_delivery_receipt() {
            fsutil::remove_file_if_exists(&self.home.queue_file(id)).map_err(|err| err.to_string())?;
        } else {
            fsutil::write_json_atomic(&self.home.queue_file(id), &queue).map_err(|err| err.to_string())?;
        }
        Ok((done, queue))
    }

    pub fn any_queued(&self) -> bool {
        let Ok(entries) = fs::read_dir(self.home.agents_dir()) else { return false };
        entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().and_then(|name| name.parse::<AgentId>().ok()))
            .any(|id| self.read_queue(id).is_ok_and(|queue| !queue.is_empty()))
    }

    pub fn load_ui(&self) -> UiState {
        fsutil::read_json_opt::<UiState>(&self.home.ui_file()).ok().flatten().unwrap_or_default()
    }

    pub fn pwa_enabled(&self) -> Option<bool> {
        fsutil::read_json_opt::<UiState>(&self.home.ui_file()).ok().flatten().map(|ui| ui.pwa)
    }

    pub fn save_ui(&self, state: &UiState) -> io::Result<()> {
        fsutil::write_json_atomic(&self.home.ui_file(), state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentKind;
    use std::path::PathBuf;

    fn temp_store(tag: &str) -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!("orkai-store-{tag}-{}-{}", std::process::id(), now_ms()));
        (Store::open(Home::at(&dir)).unwrap(), dir)
    }

    fn draft(session: &str, name: &str) -> NewAgent {
        NewAgent {
            session: session.into(),
            name: name.into(),
            kind: AgentKind::Claude,
            cwd: PathBuf::from("/work/app"),
            task: "do it".into(),
        }
    }

    #[test]
    fn default_session_always_exists() {
        let (store, dir) = temp_store("default");
        let sessions = store.load_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].name, DEFAULT_SESSION);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sessions_can_be_created_renamed_and_deleted() {
        let (store, dir) = temp_store("sessions");
        assert_eq!(store.next_session_name().unwrap(), "session-2");
        store.create_session("session-2").unwrap();
        assert_eq!(store.next_session_name().unwrap(), "session-3");
        assert!(store.create_session("session-2").is_err());
        let agent = store.create_agent(draft("session-2", "a")).unwrap();
        store.rename_session("session-2", "café 2026").unwrap();
        assert_eq!(store.load_agent(agent.id).unwrap().session, "café 2026");
        assert!(store.delete_session("café 2026").is_err());
        store.remove_agent(agent.id).unwrap();
        store.delete_session("café 2026").unwrap();
        let names: Vec<_> = store.load_sessions().unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec![DEFAULT_SESSION]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_agent_moves_to_another_session_and_keeps_everything_else() {
        let (store, dir) = temp_store("move");
        store.create_session("work").unwrap();
        let mut agent = store.create_agent(draft(DEFAULT_SESSION, "a")).unwrap();
        agent.conversation_id = Some("conversation".into());
        agent.launches = 3;
        store.save_agent(&agent).unwrap();

        let moved = store.move_agent(agent.id, "work").unwrap();
        assert_eq!(moved.session, "work");
        assert_eq!(store.load_agent(agent.id).unwrap(), AgentRecord { session: "work".into(), ..agent.clone() });
        assert_eq!(
            store.move_agent(agent.id, "work").unwrap().session,
            "work",
            "moving it where it is changes nothing"
        );

        let err = store.move_agent(agent.id, "gone").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(store.load_agent(agent.id).unwrap().session, "work", "a session that does not exist moves nothing");
        assert!(!store.load_sessions().unwrap().iter().any(|s| s.name == "gone"));
        assert!(store.move_agent(agent.id + 1, "work").is_err(), "an agent that does not exist moves nothing");

        store.delete_session(DEFAULT_SESSION).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_default_session_is_renamed_and_deleted_like_any_other_and_stays_gone() {
        let (store, dir) = temp_store("default-gone");
        let agent = store.create_agent(draft(DEFAULT_SESSION, "a")).unwrap();
        store.rename_session(DEFAULT_SESSION, "home").unwrap();
        assert_eq!(store.load_agent(agent.id).unwrap().session, "home");
        let names: Vec<_> = store.load_sessions().unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["home"], "a renamed default session does not come back");
        store.remove_agent(agent.id).unwrap();
        store.create_session("work").unwrap();
        store.delete_session("home").unwrap();
        let names: Vec<_> = store.load_sessions().unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["work"]);
        store.create_session(DEFAULT_SESSION).unwrap();
        store.delete_session(DEFAULT_SESSION).unwrap();
        let names: Vec<_> = store.load_sessions().unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["work"], "a deleted default session does not come back");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleting_the_last_session_leaves_a_default_one_to_work_in() {
        let (store, dir) = temp_store("last");
        store.rename_session(DEFAULT_SESSION, "only").unwrap();
        store.delete_session("only").unwrap();
        let names: Vec<_> = store.load_sessions().unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec![DEFAULT_SESSION]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn agent_ids_are_sequential_and_unique() {
        let (store, dir) = temp_store("ids");
        let a = store.create_agent(draft("default", "a")).unwrap();
        let b = store.create_agent(draft("default", "b")).unwrap();
        assert_eq!((a.id, b.id), (1, 2));
        fs::create_dir(store.home().agent_dir(3)).unwrap();
        let c = store.create_agent(draft("default", "c")).unwrap();
        assert_eq!(c.id, 4);
        let ids: Vec<_> = store.list_agents().unwrap().into_iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![1, 2, 4]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn agents_in_unknown_sessions_register_the_session() {
        let (store, dir) = temp_store("orphan");
        store.create_agent(draft("recovered", "a")).unwrap();
        let names: Vec<_> = store.load_sessions().unwrap().into_iter().map(|s| s.name).collect();
        assert!(names.contains(&"recovered".to_string()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_names_are_rejected() {
        let (store, dir) = temp_store("invalid");
        assert!(store.create_agent(draft("bad/session", "a")).is_err());
        let agent = store.create_agent(draft("projeto ção", "a")).unwrap();
        assert_eq!(store.load_agent(agent.id).unwrap().session, "projeto ção");
        assert!(store.create_agent(draft("default", "")).is_err());
        assert!(store.create_session("../x").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn remove_agent_deletes_its_directory() {
        let (store, dir) = temp_store("remove");
        let a = store.create_agent(draft("default", "a")).unwrap();
        store.remove_agent(a.id).unwrap();
        assert!(!store.home().agent_dir(a.id).exists());
        assert!(store.list_agents().unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_removed_agent_takes_its_mutes_along_and_a_new_agent_with_its_number_starts_unmuted() {
        use crate::mute::{Channel, Mutes, Target};
        let (store, dir) = temp_store("remove-mutes");
        let a = store.create_agent(draft("default", "a")).unwrap();
        let b = store.create_agent(draft("default", "b")).unwrap();
        let mut mutes = Mutes::default();
        mutes.set(Target::Agent(a.id), None, 1).unwrap();
        mutes.set(Target::Agent(b.id), None, 1).unwrap();
        mutes.set(Target::Project("p".into()), None, 1).unwrap();
        mutes.set(Target::Channel(Channel::Phone), None, 1).unwrap();
        mute::save(store.home(), &mutes).unwrap();
        store.remove_agent(b.id).unwrap();
        let fresh = store.create_agent(draft("default", "fresh")).unwrap();
        assert_eq!(fresh.id, b.id, "the number of the removed agent is reused");
        let kept = mute::load(store.home());
        assert!(!kept.rules().iter().any(|rule| rule.target == Target::Agent(fresh.id)), "it is not muted");
        assert!(kept.rules().iter().any(|rule| rule.target == Target::Agent(a.id)), "another agent keeps its mute");
        assert_eq!(kept.rules().len(), 3, "the project and the channel keep theirs");
        store.remove_agent(a.id).unwrap();
        store.remove_agent(fresh.id).unwrap();
        mute::forget_agent(store.home(), 99).unwrap();
        assert_eq!(mute::load(store.home()).rules().len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn peeking_at_the_sessions_never_writes_them() {
        let (store, dir) = temp_store("peek");
        let record = store.create_agent(draft("work", "a")).unwrap();
        assert!(!store.home().sessions_file().exists());
        let (sessions, changed) = store.peek_sessions_with(std::slice::from_ref(&record)).unwrap();
        assert!(changed);
        assert_eq!(sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), [DEFAULT_SESSION, "work"]);
        assert!(!store.home().sessions_file().exists(), "a peek leaves the file to its writers");
        store.load_sessions_with(&[record]).unwrap();
        assert!(store.home().sessions_file().exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ui_state_round_trips_and_defaults() {
        let (store, dir) = temp_store("ui");
        assert_eq!(store.load_ui(), UiState::default());
        let state = UiState {
            session: "work".into(),
            who: AgentKind::Codex,
            where_dir: Some(PathBuf::from("/x")),
            tabs: vec![3, 1],
            session_dirs: [("work".to_string(), PathBuf::from("/x/y"))].into(),
            worktree: true,
            bypass: true,
            pwa: true,
        };
        store.save_ui(&state).unwrap();
        assert_eq!(store.load_ui(), state);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_pwa_switch_is_only_read_from_a_ui_state_that_parses() {
        let (store, dir) = temp_store("pwa-switch");
        assert_eq!(store.pwa_enabled(), None, "no ui state yet");
        store.save_ui(&UiState { pwa: true, ..UiState::default() }).unwrap();
        assert_eq!(store.pwa_enabled(), Some(true));
        store.save_ui(&UiState::default()).unwrap();
        assert_eq!(store.pwa_enabled(), Some(false));
        fs::write(store.home().ui_file(), b"{\"pwa\": tr").unwrap();
        assert_eq!(store.pwa_enabled(), None, "a half written file says nothing");
        assert!(!store.load_ui().pwa);
        fs::remove_dir_all(dir).unwrap();
    }
}
