use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::model::{AgentId, AgentKind, AgentRecord, MAX_AGENT_NAME_LEN, Session};
use crate::mute;
use crate::orchestrator::relay;
use crate::paths::{Home, create_private_dir};
use crate::store::Store;
use crate::tui::format::project_label;
use crate::util::{DAY_MS, lock};
use crate::worktree;

pub const FILE: &str = "trash.json";
const LOCK_FILE: &str = "trash.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);
static EDITS: Mutex<()> = Mutex::new(());

pub type Stamp = Option<(SystemTime, u64)>;
pub const KEEP_DAYS: u64 = 7;
pub const KEEP_MS: u64 = KEEP_DAYS * DAY_MS;
pub const MAX_ENTRIES: usize = 200;
pub const HARD_MAX_ENTRIES: usize = 400;
const MAX_EVICT_CHECKS: usize = 32;
pub const CLAIM_MS: u64 = 10 * 60_000;
pub const MAX_PURGES_PER_TICK: usize = 20;
const UNKNOWN: &str = "that item is no longer in the trash";
const BEING_DELETED: &str = "that item is being deleted";
const FULL: &str = "the trash is full of agents with work to review, delete something from it first";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: u64,
    pub trashed_at_ms: u64,
    pub record: AgentRecord,
    #[serde(default)]
    pub group: Option<u64>,
    #[serde(default)]
    pub changed: Option<u32>,
    #[serde(default)]
    pub claimed_until_ms: u64,
}

impl Entry {
    fn open(&self, now: u64) -> bool {
        self.claimed_until_ms <= now
    }

    fn expired(&self, now: u64) -> bool {
        self.trashed_at_ms.saturating_add(KEEP_MS) <= now
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: u64,
    pub session: Session,
    pub trashed_at_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Trash {
    entries: Vec<Entry>,
    groups: Vec<Group>,
    next: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Agent,
    Session,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: u64,
    pub kind: ItemKind,
    pub name: String,
    #[serde(default)]
    pub agent: Option<AgentKind>,
    pub project: String,
    pub session: String,
    pub agents: usize,
    pub trashed_at: u64,
    pub expires_at: u64,
    pub worktrees: usize,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub changed: Option<u32>,
}

pub fn unique_name(taken: &HashSet<String>, name: &str) -> String {
    if !taken.contains(name) {
        return name.to_string();
    }
    (2..)
        .map(|n| {
            let suffix = format!("-{n}");
            let room = MAX_AGENT_NAME_LEN.saturating_sub(suffix.chars().count());
            format!("{}{suffix}", name.chars().take(room).collect::<String>())
        })
        .find(|candidate| !taken.contains(candidate))
        .unwrap_or_else(|| name.to_string())
}

impl Trash {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn reserved_ids(&self) -> impl Iterator<Item = AgentId> + '_ {
        self.entries.iter().map(|entry| entry.record.id)
    }

    fn fresh(&mut self) -> u64 {
        let top = self.entries.iter().map(|entry| entry.id).chain(self.groups.iter().map(|group| group.id)).max();
        let id = top.unwrap_or(0).max(self.next) + 1;
        self.next = id;
        id
    }

    pub fn add(&mut self, record: AgentRecord, group: Option<u64>, changed: Option<u32>, now: u64) -> u64 {
        let id = self.fresh();
        self.entries.push(Entry { id, trashed_at_ms: now, record, group, changed, claimed_until_ms: 0 });
        id
    }

    pub fn add_group(&mut self, session: Session, now: u64) -> u64 {
        let id = self.fresh();
        self.groups.push(Group { id, session, trashed_at_ms: now });
        id
    }

    fn forget(&mut self, entry: u64) {
        self.entries.retain(|candidate| candidate.id != entry);
    }

    fn tidy(&mut self) {
        let entries = &self.entries;
        self.groups.retain(|group| entries.iter().any(|entry| entry.group == Some(group.id)));
    }

    pub fn open_count(&self, now: u64) -> usize {
        self.entries.iter().filter(|entry| entry.open(now)).count()
    }

    pub fn open_records(&self, now: u64) -> Vec<AgentRecord> {
        self.entries.iter().filter(|entry| entry.open(now)).map(|entry| entry.record.clone()).collect()
    }

    pub fn evict(&mut self, now: u64, mut disposable: impl FnMut(&Entry) -> bool) -> Vec<Entry> {
        let excess = self.open_count(now).saturating_sub(MAX_ENTRIES);
        if excess == 0 {
            return Vec::new();
        }
        let mut oldest: Vec<usize> = (0..self.entries.len()).filter(|index| self.entries[*index].open(now)).collect();
        oldest.sort_by_key(|index| (self.entries[*index].trashed_at_ms, self.entries[*index].id));
        let mut evicted = Vec::new();
        for index in oldest.into_iter().take(MAX_EVICT_CHECKS) {
            if evicted.len() == excess {
                break;
            }
            if !disposable(&self.entries[index]) {
                continue;
            }
            self.entries[index].claimed_until_ms = now + CLAIM_MS;
            evicted.push(self.entries[index].clone());
        }
        evicted
    }

    fn claim_where(&mut self, now: u64, limit: usize, pick: impl Fn(&Entry) -> bool) -> Vec<Entry> {
        let mut claimed = Vec::new();
        for entry in self.entries.iter_mut().filter(|entry| entry.open(now) && pick(entry)) {
            if claimed.len() >= limit {
                break;
            }
            entry.claimed_until_ms = now + CLAIM_MS;
            claimed.push(entry.clone());
        }
        claimed
    }

    pub fn claim_expired(&mut self, now: u64, limit: usize) -> Vec<Entry> {
        self.claim_where(now, limit, |entry| entry.expired(now))
    }

    pub fn claim_item(&mut self, item: u64, now: u64) -> Result<Vec<Entry>, String> {
        let belongs = |entry: &Entry| (entry.id == item && entry.group.is_none()) || entry.group == Some(item);
        if !self.entries.iter().any(belongs) {
            return Err(UNKNOWN.to_string());
        }
        let claimed = self.claim_where(now, usize::MAX, belongs);
        if claimed.is_empty() { Err(BEING_DELETED.to_string()) } else { Ok(claimed) }
    }

    pub fn claim_all(&mut self, now: u64) -> Vec<Entry> {
        self.claim_where(now, usize::MAX, |_| true)
    }

    pub fn finish(&mut self, done: &[u64]) {
        self.entries.retain(|entry| !done.contains(&entry.id));
        self.tidy();
    }

    pub fn count(&self, now: u64) -> usize {
        let loose = self.entries.iter().filter(|entry| entry.open(now) && entry.group.is_none()).count();
        let grouped = self
            .groups
            .iter()
            .filter(|group| self.entries.iter().any(|entry| entry.open(now) && entry.group == Some(group.id)))
            .count();
        loose + grouped
    }

    pub fn items(&self, now: u64) -> Vec<Item> {
        let mut items: Vec<Item> = self
            .entries
            .iter()
            .filter(|entry| entry.open(now) && entry.group.is_none())
            .map(|entry| Item {
                id: entry.id,
                kind: ItemKind::Agent,
                name: entry.record.name.clone(),
                agent: Some(entry.record.kind),
                project: project_label(entry.record.project_dir()),
                session: entry.record.session.clone(),
                agents: 1,
                trashed_at: entry.trashed_at_ms,
                expires_at: entry.trashed_at_ms.saturating_add(KEEP_MS),
                worktrees: usize::from(entry.record.worktree.is_some()),
                branch: entry.record.worktree.as_ref().map(|worktree| worktree.branch.clone()),
                changed: entry.changed,
            })
            .collect();
        for group in &self.groups {
            let members: Vec<&Entry> =
                self.entries.iter().filter(|entry| entry.open(now) && entry.group == Some(group.id)).collect();
            let Some(first) = members.first() else { continue };
            let changed = members.iter().filter_map(|entry| entry.changed).reduce(u32::saturating_add);
            items.push(Item {
                id: group.id,
                kind: ItemKind::Session,
                name: group.session.name.clone(),
                agent: None,
                project: project_label(first.record.project_dir()),
                session: group.session.name.clone(),
                agents: members.len(),
                trashed_at: group.trashed_at_ms,
                expires_at: group.trashed_at_ms.saturating_add(KEEP_MS),
                worktrees: members.iter().filter(|entry| entry.record.worktree.is_some()).count(),
                branch: None,
                changed,
            });
        }
        items.sort_by(|a, b| b.trashed_at.cmp(&a.trashed_at).then(b.id.cmp(&a.id)));
        items
    }
}

pub fn path(home: &Home) -> std::path::PathBuf {
    home.root().join(FILE)
}

pub fn stamp(home: &Home) -> Stamp {
    let meta = fs::metadata(path(home)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

pub fn load(home: &Home) -> Trash {
    fsutil::read_json_opt::<Trash>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn save(home: &Home, trash: &Trash) -> io::Result<()> {
    if trash.entries.is_empty() && trash.groups.is_empty() && trash.next == 0 {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), trash)
}

fn edit<T>(home: &Home, change: impl FnOnce(&mut Trash) -> Result<T, String>) -> Result<(Trash, T), String> {
    let _editing = lock(&EDITS);
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let before = load(home);
    let mut trash = before.clone();
    let made = change(&mut trash)?;
    trash.tidy();
    if trash != before {
        save(home, &trash).map_err(|err| format!("could not keep the trash: {err}"))?;
    }
    Ok((trash, made))
}

#[derive(Debug)]
pub struct Put {
    pub item: u64,
    pub moved: usize,
    pub evicted: Vec<Entry>,
    pub over_cap: usize,
    pub problem: Option<String>,
}

fn has_nothing_to_review(entry: &Entry) -> bool {
    entry.record.worktree.as_ref().is_none_or(|tree| worktree::nothing_to_review(tree).unwrap_or(false))
}

pub fn put(
    store: &Store,
    session: Option<Session>,
    agents: &[(AgentId, Option<u32>)],
    now: u64,
) -> Result<Put, String> {
    let home = store.home();
    let (_, put) = edit(home, |trash| {
        if trash.open_count(now) + agents.len() > HARD_MAX_ENTRIES {
            return Err(FULL.to_string());
        }
        create_private_dir(&home.trash_dir()).map_err(|err| err.to_string())?;
        let group = session.map(|session| trash.add_group(session, now));
        let mut put = Put { item: group.unwrap_or(0), moved: 0, evicted: Vec::new(), over_cap: 0, problem: None };
        for (id, changed) in agents {
            let record = match store.load_agent(*id) {
                Ok(record) => record,
                Err(err) => {
                    put.problem = Some(format!("could not read agent #{id}: {err}"));
                    break;
                }
            };
            let entry = trash.add(record, group, *changed, now);
            if let Err(err) = fsutil::move_dir(&home.agent_dir(*id), &home.trashed_dir(entry)) {
                trash.forget(entry);
                put.problem = Some(format!("could not move agent #{id} to the trash: {err}"));
                break;
            }
            if put.item == 0 {
                put.item = entry;
            }
            put.moved += 1;
        }
        put.evicted = trash.evict(now, has_nothing_to_review);
        put.over_cap = trash.open_count(now).saturating_sub(MAX_ENTRIES);
        Ok(put)
    })?;
    match put.problem {
        Some(problem) if put.moved == 0 => Err(problem),
        _ => Ok(put),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    pub id: AgentId,
    pub name: String,
    pub session: String,
}

#[derive(Debug)]
pub struct Restore {
    pub name: String,
    pub agents: Vec<Restored>,
    pub problem: Option<String>,
}

fn move_contents(from: &Path, to: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let names: Vec<OsString> = entries.flatten().map(|entry| entry.file_name()).collect();
    for name in names {
        fsutil::move_path(&from.join(&name), &to.join(&name))?;
    }
    Ok(())
}

fn restore_one(store: &Store, entry: &Entry, session: &str, taken: &mut HashSet<String>) -> Result<Restored, String> {
    let home = store.home();
    let name = unique_name(taken, &entry.record.name);
    let mut id = entry.record.id;
    loop {
        match fs::create_dir(home.agent_dir(id)) {
            Ok(()) => break,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                id = store.max_agent_id().map_err(|err| err.to_string())?.max(id).saturating_add(1);
            }
            Err(err) => return Err(format!("could not restore {}: {err}", entry.record.name)),
        }
    }
    let (from, target) = (home.trashed_dir(entry.id), home.agent_dir(id));
    let old = entry.record.id;
    let undo = |reason: io::Error| {
        let _ = move_contents(&target, &from);
        let _ = fs::remove_dir(&target);
        format!("could not restore {}: {reason}", entry.record.name)
    };
    create_private_dir(&target).map_err(&undo)?;
    move_contents(&from, &target).map_err(&undo)?;
    let mut record = entry.record.clone();
    record.id = id;
    record.session = session.to_string();
    record.name = name.clone();
    store.save_agent(&record).map_err(&undo)?;
    if id != old {
        let _ = mute::move_agent_rules(home, old, id);
    }
    let _ = fsutil::remove_dir_all_retry(&from);
    taken.insert(name.clone());
    Ok(Restored { id, name, session: session.to_string() })
}

pub fn restore(store: &Store, item: u64, fallback: &str, now: u64) -> Result<Restore, String> {
    let home = store.home();
    let (_, restored) = edit(home, |trash| {
        let group = trash.groups.iter().find(|group| group.id == item).cloned();
        let mut members: Vec<Entry> = trash
            .entries
            .iter()
            .filter(|entry| (entry.id == item && entry.group.is_none()) || entry.group == Some(item))
            .cloned()
            .collect();
        if members.is_empty() {
            return Err(UNKNOWN.to_string());
        }
        members.retain(|entry| entry.open(now));
        if members.is_empty() {
            return Err(BEING_DELETED.to_string());
        }
        members.sort_by_key(|entry| entry.record.id);
        let mut sessions = store.load_sessions().map_err(|err| err.to_string())?;
        let session = match &group {
            Some(group) => {
                if !sessions.iter().any(|session| session.name == group.session.name) {
                    sessions.push(group.session.clone());
                    store.save_sessions(&sessions).map_err(|err| err.to_string())?;
                }
                group.session.name.clone()
            }
            None if sessions.iter().any(|session| session.name == members[0].record.session) => {
                members[0].record.session.clone()
            }
            None => fallback.to_string(),
        };
        let mut taken: HashSet<String> = store
            .list_agents()
            .map_err(|err| err.to_string())?
            .into_iter()
            .filter(|record| record.session == session)
            .map(|record| record.name)
            .collect();
        let name = group.as_ref().map_or_else(|| members[0].record.name.clone(), |group| group.session.name.clone());
        let mut restored = Restore { name, agents: Vec::new(), problem: None };
        let mut done = Vec::new();
        for entry in &members {
            match restore_one(store, entry, &session, &mut taken) {
                Ok(agent) => {
                    done.push(entry.id);
                    restored.agents.push(agent);
                }
                Err(problem) => {
                    restored.problem = Some(problem);
                    break;
                }
            }
        }
        trash.finish(&done);
        Ok(restored)
    })?;
    match restored.problem {
        Some(problem) if restored.agents.is_empty() => Err(problem),
        _ => Ok(restored),
    }
}

pub fn claim_expired(home: &Home, now: u64, limit: usize) -> Result<Vec<Entry>, String> {
    if !load(home).entries.iter().any(|entry| entry.open(now) && entry.expired(now)) {
        return Ok(Vec::new());
    }
    edit(home, |trash| Ok(trash.claim_expired(now, limit))).map(|(_, claimed)| claimed)
}

pub fn claim_item(home: &Home, item: u64, now: u64) -> Result<Vec<Entry>, String> {
    edit(home, |trash| trash.claim_item(item, now)).map(|(_, claimed)| claimed)
}

pub fn claim_all(home: &Home, now: u64) -> Result<Vec<Entry>, String> {
    edit(home, |trash| Ok(trash.claim_all(now))).map(|(_, claimed)| claimed)
}

pub fn open_records(home: &Home, now: u64) -> Vec<AgentRecord> {
    load(home).open_records(now)
}

pub fn purge(store: &Store, claimed: &[Entry], now: u64) -> Vec<String> {
    let home = store.home();
    let ids: Vec<u64> = claimed.iter().map(|entry| entry.id).collect();
    let mut others = store.list_agents().unwrap_or_default();
    others.extend(
        load(home)
            .entries
            .into_iter()
            .filter(|entry| entry.open(now) && !ids.contains(&entry.id))
            .map(|entry| entry.record),
    );
    let mut done = Vec::new();
    let mut gone = Vec::new();
    let mut problems = Vec::new();
    for entry in claimed {
        if let Some(tree) = entry.record.worktree.as_ref().filter(|tree| worktree::used_by(&others, tree).is_none()) {
            match worktree::discard(home, tree) {
                Err(err) if err.kind() != io::ErrorKind::InvalidInput => {
                    problems.push(format!("could not delete the worktree of {}: {err}", entry.record.name));
                    continue;
                }
                _ => {}
            }
        }
        match fsutil::remove_dir_all_retry(&home.trashed_dir(entry.id)) {
            Ok(()) => {
                gone.push(entry.record.id);
                done.push(entry.id);
            }
            Err(err) => problems.push(format!("could not delete {} from the trash: {err}", entry.record.name)),
        }
    }
    if !gone.is_empty() {
        let _ = mute::forget_agents(home, &gone);
    }
    if !done.is_empty()
        && let Err(problem) = edit(home, |trash| {
            trash.finish(&done);
            Ok(())
        })
    {
        problems.push(problem);
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NewAgent;
    use crate::util::now_ms;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        store: Store,
        dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(tag: &str) -> Fixture {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("orkai-trash-{tag}-{}-{}-{n}", std::process::id(), now_ms()));
        Fixture { store: Store::open(Home::at(dir.join("home"))).unwrap(), dir }
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git").args(args).current_dir(dir).status().unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn repo(fx: &Fixture) -> PathBuf {
        let repo = fx.dir.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@orkai.dev"]);
        git(&repo, &["config", "user.name", "orkai test"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("readme.txt"), "hello\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "start"]);
        repo
    }

    fn agent(fx: &Fixture, session: &str, name: &str) -> AgentRecord {
        let record = fx
            .store
            .create_agent(NewAgent {
                session: session.into(),
                name: name.into(),
                kind: AgentKind::Claude,
                cwd: PathBuf::from("/work/app"),
                task: "do it".into(),
            })
            .unwrap();
        fs::write(fx.store.home().output_log(record.id), format!("history of {name}")).unwrap();
        record
    }

    fn agent_with_worktree(fx: &Fixture, repo: &Path, name: &str) -> AgentRecord {
        let mut record = agent(fx, "default", name);
        let (tree, _) = worktree::create(fx.store.home(), record.id, name, repo).unwrap();
        fs::write(tree.path.join("work.txt"), "unmerged\n").unwrap();
        record.worktree = Some(tree);
        fx.store.save_agent(&record).unwrap();
        record
    }

    fn names(fx: &Fixture) -> Vec<String> {
        fx.store.list_agents().unwrap().into_iter().map(|record| record.name).collect()
    }

    fn branch_exists(repo: &Path, branch: &str) -> bool {
        let out = Command::new("git").args(["branch", "--list", branch]).current_dir(repo).output().unwrap();
        !String::from_utf8_lossy(&out.stdout).trim().is_empty()
    }

    fn synthetic(id: AgentId) -> AgentRecord {
        AgentRecord {
            id,
            session: "default".into(),
            name: format!("agent-{id}"),
            kind: AgentKind::Claude,
            cwd: PathBuf::from("/work/app"),
            task: String::new(),
            created_at_ms: 0,
            conversation_id: Some(format!("conversation-{id}")),
            launches: 1,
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
            tokens: Default::default(),
            profile: None,
            access: None,
        }
    }

    #[test]
    fn trashing_an_agent_moves_its_data_and_keeps_its_worktree_and_branch() {
        let fx = fixture("put");
        let repo = repo(&fx);
        let record = agent_with_worktree(&fx, &repo, "alpha");
        let tree = record.worktree.clone().unwrap();
        let put = put(&fx.store, None, &[(record.id, Some(3))], 1_000).unwrap();
        assert_eq!((put.moved, put.problem.is_none(), put.evicted.len()), (1, true, 0));
        assert!(fx.store.list_agents().unwrap().is_empty(), "the agent left the list");
        assert!(!fx.store.home().agent_dir(record.id).exists());
        let kept = fx.store.home().trashed_dir(put.item);
        assert_eq!(fs::read_to_string(kept.join("output.log")).unwrap(), "history of alpha");
        assert!(tree.path.join("work.txt").exists(), "the worktree stays until the deadline");
        assert!(branch_exists(&repo, &tree.branch), "and so does its branch");
        let items = load(fx.store.home()).items(1_000);
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].kind, items[0].name.as_str(), items[0].worktrees), (ItemKind::Agent, "alpha", 1));
        assert_eq!((items[0].changed, items[0].branch.as_deref()), (Some(3), Some(tree.branch.as_str())));
        assert_eq!(items[0].expires_at, 1_000 + KEEP_MS);
    }

    #[test]
    fn a_trashed_agent_keeps_its_number_reserved_so_a_new_agent_never_shares_its_worktree_folder() {
        let fx = fixture("reserve");
        let first = agent(&fx, "default", "a");
        put(&fx.store, None, &[(first.id, None)], 1).unwrap();
        let next = agent(&fx, "default", "b");
        assert_ne!(next.id, first.id);
        assert!(next.id > first.id);
    }

    #[test]
    fn restoring_brings_back_the_record_history_and_session_to_resume() {
        let fx = fixture("restore");
        let mut record = agent(&fx, "work", "alpha");
        record.conversation_id = Some("resume-me".into());
        record.launches = 4;
        fx.store.save_agent(&record).unwrap();
        fs::write(fx.store.home().exit_file(record.id), r#"{"code":0,"at_ms":5}"#).unwrap();
        let put = put(&fx.store, None, &[(record.id, None)], 10).unwrap();
        fx.store.delete_session("work").unwrap();
        let back = restore(&fx.store, put.item, "default", 20).unwrap();
        assert_eq!(back.agents, [Restored { id: record.id, name: "alpha".into(), session: "default".into() }]);
        let restored = fx.store.load_agent(record.id).unwrap();
        assert_eq!(restored, AgentRecord { session: "default".into(), ..record.clone() });
        assert_eq!(restored.conversation_id.as_deref(), Some("resume-me"));
        assert_eq!(fs::read_to_string(fx.store.home().output_log(record.id)).unwrap(), "history of alpha");
        assert!(fx.store.read_exit(record.id).unwrap().is_some(), "it comes back stopped, ready to resume");
        assert!(!fx.store.home().trashed_dir(put.item).exists());
        assert_eq!(load(fx.store.home()).count(20), 0);
        assert_eq!(restore(&fx.store, put.item, "default", 20).unwrap_err(), UNKNOWN);
    }

    #[test]
    fn restoring_into_a_session_that_still_exists_keeps_the_agent_there() {
        let fx = fixture("original-session");
        fx.store.create_session("work").unwrap();
        let record = agent(&fx, "work", "alpha");
        let put = put(&fx.store, None, &[(record.id, None)], 10).unwrap();
        restore(&fx.store, put.item, "default", 20).unwrap();
        assert_eq!(fx.store.load_agent(record.id).unwrap().session, "work");
    }

    #[test]
    fn a_taken_number_and_a_taken_name_get_a_new_number_and_a_suffix() {
        let fx = fixture("collision");
        let record = agent(&fx, "default", "alpha");
        let put = put(&fx.store, None, &[(record.id, None)], 10).unwrap();
        fs::create_dir(fx.store.home().agent_dir(record.id)).unwrap();
        let taken = agent(&fx, "default", "alpha");
        assert_ne!(taken.id, record.id);
        let back = restore(&fx.store, put.item, "default", 20).unwrap();
        let [restored] = &back.agents[..] else { panic!("one agent") };
        assert_ne!(restored.id, record.id, "the number was taken");
        assert_eq!(restored.name, "alpha-2", "so was the name");
        let loaded = fx.store.load_agent(restored.id).unwrap();
        assert_eq!((loaded.id, loaded.name.as_str()), (restored.id, "alpha-2"));
        assert_eq!(fs::read_to_string(fx.store.home().output_log(restored.id)).unwrap(), "history of alpha");
        assert!(names(&fx).contains(&"alpha".to_string()), "the agent that was there is untouched");
        fs::remove_dir(fx.store.home().agent_dir(record.id)).unwrap();
    }

    #[test]
    fn suffixed_names_stay_within_the_name_limit() {
        let long = "x".repeat(MAX_AGENT_NAME_LEN);
        let taken: HashSet<String> = [long.clone()].into();
        let named = unique_name(&taken, &long);
        assert_eq!(named.chars().count(), MAX_AGENT_NAME_LEN);
        assert!(named.ends_with("-2"));
        let both: HashSet<String> = ["a".to_string(), "a-2".to_string()].into();
        assert_eq!(unique_name(&both, "a"), "a-3");
        assert_eq!(unique_name(&both, "b"), "b");
    }

    #[test]
    fn a_session_goes_to_the_trash_with_all_its_agents_and_comes_back_whole() {
        let fx = fixture("session");
        fx.store.create_session("nightly").unwrap();
        let a = agent(&fx, "nightly", "one");
        let b = agent(&fx, "nightly", "two");
        let other = agent(&fx, "default", "other");
        let session = fx.store.load_sessions().unwrap().into_iter().find(|s| s.name == "nightly").unwrap();
        let put = put(&fx.store, Some(session.clone()), &[(a.id, Some(1)), (b.id, Some(2))], 50).unwrap();
        assert_eq!(put.moved, 2);
        fx.store.delete_session("nightly").unwrap();
        assert_eq!(names(&fx), ["other"]);
        let items = load(fx.store.home()).items(50);
        assert_eq!(items.len(), 1, "the group is one item");
        assert_eq!((items[0].kind, items[0].name.as_str(), items[0].agents), (ItemKind::Session, "nightly", 2));
        assert_eq!(items[0].changed, Some(3));
        assert_eq!(load(fx.store.home()).count(50), 1);

        let back = restore(&fx.store, put.item, "default", 60).unwrap();
        assert_eq!(back.name, "nightly");
        assert_eq!(back.agents.len(), 2);
        let sessions: Vec<String> = fx.store.load_sessions().unwrap().into_iter().map(|s| s.name).collect();
        assert!(sessions.contains(&"nightly".to_string()), "the session is back");
        let mut restored: Vec<_> = fx.store.list_agents().unwrap();
        restored.retain(|record| record.session == "nightly");
        assert_eq!(restored.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(fx.store.load_agent(other.id).unwrap().name, "other");
        assert!(load(fx.store.home()).entries().is_empty() && load(fx.store.home()).groups().is_empty());
    }

    #[test]
    fn nothing_is_deleted_before_the_deadline_and_the_worktree_goes_after_it() {
        let fx = fixture("purge");
        let repo = repo(&fx);
        let record = agent_with_worktree(&fx, &repo, "alpha");
        let tree = record.worktree.clone().unwrap();
        let put = put(&fx.store, None, &[(record.id, None)], 1_000).unwrap();
        let before = 1_000 + KEEP_MS - 1;
        assert!(claim_expired(fx.store.home(), before, 10).unwrap().is_empty(), "not yet");
        assert!(tree.path.exists() && branch_exists(&repo, &tree.branch));

        let after = 1_000 + KEEP_MS;
        let claimed = claim_expired(fx.store.home(), after, 10).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(load(fx.store.home()).count(after), 0, "an item being deleted is not listed");
        assert_eq!(restore(&fx.store, put.item, "default", after).unwrap_err(), BEING_DELETED);
        assert!(purge(&fx.store, &claimed, after).is_empty());
        assert!(!tree.path.exists(), "the worktree is deleted");
        assert!(!branch_exists(&repo, &tree.branch), "and its branch");
        assert!(!fx.store.home().trashed_dir(put.item).exists());
        assert!(load(fx.store.home()).entries().is_empty());
    }

    #[test]
    fn only_one_process_claims_an_expired_item() {
        let fx = Arc::new(fixture("claim"));
        let record = agent(&fx, "default", "alpha");
        put(&fx.store, None, &[(record.id, None)], 1).unwrap();
        let now = 1 + KEEP_MS;
        let claims: Vec<_> = (0..8)
            .map(|_| {
                let fx = Arc::clone(&fx);
                std::thread::spawn(move || claim_expired(fx.store.home(), now, 10).map_or(0, |claimed| claimed.len()))
            })
            .collect();
        let total: usize = claims.into_iter().map(|claim| claim.join().unwrap()).sum();
        assert_eq!(total, 1, "the file lock lets one of them take it");
        let later = now + CLAIM_MS;
        assert_eq!(
            claim_expired(fx.store.home(), later, 10).unwrap().len(),
            1,
            "a claim that was never finished expires"
        );
    }

    #[test]
    fn a_claim_takes_a_bounded_batch() {
        let mut trash = Trash::default();
        for id in 1..=5 {
            trash.add(synthetic(id), None, None, 0);
        }
        assert_eq!(trash.claim_expired(KEEP_MS, 2).len(), 2);
        assert_eq!(trash.claim_expired(KEEP_MS, 2).len(), 2);
        assert_eq!(trash.claim_expired(KEEP_MS, 2).len(), 1);
        assert!(trash.claim_expired(KEEP_MS, 2).is_empty());
    }

    #[test]
    fn the_trash_is_capped_and_the_oldest_are_purged_early() {
        let mut trash = Trash::default();
        for id in 1..=(MAX_ENTRIES as AgentId + 3) {
            trash.add(synthetic(id), None, None, u64::from(id));
        }
        let evicted = trash.evict(1_000, |_| true);
        let ids: Vec<AgentId> = evicted.iter().map(|entry| entry.record.id).collect();
        assert_eq!(ids, [1, 2, 3], "the oldest go first");
        assert_eq!(trash.count(1_000), MAX_ENTRIES);
        assert!(trash.evict(1_000, |_| true).is_empty(), "nothing more to evict");
    }

    #[test]
    fn eviction_skips_what_still_has_work_to_review() {
        let mut trash = Trash::default();
        for id in 1..=(MAX_ENTRIES as AgentId + 3) {
            trash.add(synthetic(id), None, None, u64::from(id));
        }
        let evicted = trash.evict(1_000, |entry| entry.record.id % 2 == 0);
        let ids: Vec<AgentId> = evicted.iter().map(|entry| entry.record.id).collect();
        assert_eq!(ids, [2, 4, 6], "the oldest that are safe to delete");
        let mut trash = Trash::default();
        for id in 1..=(MAX_ENTRIES as AgentId + 3) {
            trash.add(synthetic(id), None, None, u64::from(id));
        }
        assert!(trash.evict(1_000, |_| false).is_empty(), "nothing is purged when all of it has work");
        assert_eq!(trash.count(1_000), MAX_ENTRIES + 3, "the trash grows past the cap instead");
    }

    #[test]
    fn a_full_trash_of_unmerged_work_grows_without_purging_and_says_so() {
        let fx = fixture("keep-work");
        let repo = repo(&fx);
        let record = agent_with_worktree(&fx, &repo, "work");
        let mut trash = Trash::default();
        for id in 1..=MAX_ENTRIES as AgentId {
            let mut clone = synthetic(id + 1_000);
            clone.worktree = record.worktree.clone();
            trash.add(clone, None, None, 1);
        }
        save(fx.store.home(), &trash).unwrap();
        let late = agent(&fx, "default", "late");
        let put = put(&fx.store, None, &[(late.id, None)], 5).unwrap();
        assert!(put.evicted.is_empty(), "work that was never merged is not purged to make room");
        assert_eq!(put.over_cap, 1);
        assert_eq!(load(fx.store.home()).count(5), MAX_ENTRIES + 1);
        assert!(record.worktree.unwrap().path.join("work.txt").exists());
    }

    #[test]
    fn the_trash_refuses_new_items_past_the_hard_limit_and_keeps_the_agent() {
        let fx = fixture("hard");
        let mut trash = Trash::default();
        for id in 1..=HARD_MAX_ENTRIES as AgentId {
            trash.add(synthetic(id + 1_000), None, None, 1);
        }
        save(fx.store.home(), &trash).unwrap();
        let late = agent(&fx, "default", "late");
        assert_eq!(put(&fx.store, None, &[(late.id, None)], 5).unwrap_err(), FULL);
        assert_eq!(fx.store.load_agent(late.id).unwrap().name, "late", "the agent stays where it was");
        assert_eq!(load(fx.store.home()).entries().len(), HARD_MAX_ENTRIES);
    }

    #[test]
    fn mute_rules_survive_the_trash_and_a_restore_but_not_a_purge() {
        let fx = fixture("mutes");
        let record = agent(&fx, "default", "alpha");
        mute::edit(fx.store.home(), |mutes| mutes.set(mute::Target::Agent(record.id), None, now_ms())).unwrap();
        let put = put(&fx.store, None, &[(record.id, None)], 10).unwrap();
        assert!(
            mute::load(fx.store.home()).rules().iter().any(|rule| rule.target == mute::Target::Agent(record.id)),
            "trashing keeps the rule so an undo brings it back"
        );
        restore(&fx.store, put.item, "default", 20).unwrap();
        assert_eq!(mute::load(fx.store.home()).rules().len(), 1);

        let put = put_again(&fx, record.id);
        let claimed = claim_item(fx.store.home(), put, 30).unwrap();
        assert!(purge(&fx.store, &claimed, 30).is_empty());
        assert!(mute::load(fx.store.home()).rules().is_empty(), "deleting for good forgets it");
    }

    fn put_again(fx: &Fixture, id: AgentId) -> u64 {
        put(&fx.store, None, &[(id, None)], 25).unwrap().item
    }

    #[test]
    fn a_restore_that_changes_the_number_takes_the_mute_rules_along() {
        let fx = fixture("mutes-moved");
        let record = agent(&fx, "default", "alpha");
        mute::edit(fx.store.home(), |mutes| mutes.set(mute::Target::Agent(record.id), None, now_ms())).unwrap();
        let put = put(&fx.store, None, &[(record.id, None)], 10).unwrap();
        fs::create_dir(fx.store.home().agent_dir(record.id)).unwrap();
        let back = restore(&fx.store, put.item, "default", 20).unwrap();
        let new = back.agents[0].id;
        assert_ne!(new, record.id);
        let rules = mute::load(fx.store.home());
        assert_eq!(rules.rules().len(), 1);
        assert_eq!(rules.rules()[0].target, mute::Target::Agent(new));
        fs::remove_dir(fx.store.home().agent_dir(record.id)).unwrap();
    }

    #[test]
    fn putting_more_than_the_cap_hands_back_the_evicted_ones_to_purge() {
        let fx = fixture("cap");
        let mut trash = Trash::default();
        for id in 1..=MAX_ENTRIES as AgentId {
            trash.add(synthetic(id + 1_000), None, None, 1);
        }
        save(fx.store.home(), &trash).unwrap();
        let record = agent(&fx, "default", "late");
        let put = put(&fx.store, None, &[(record.id, None)], 5).unwrap();
        assert_eq!(put.evicted.len(), 1);
        assert_eq!(put.evicted[0].trashed_at_ms, 1);
        assert_eq!(load(fx.store.home()).count(5), MAX_ENTRIES, "the evicted one is already being deleted");
    }

    #[test]
    fn a_worktree_another_agent_still_uses_survives_the_purge() {
        let fx = fixture("used");
        let repo = repo(&fx);
        let old = agent_with_worktree(&fx, &repo, "old");
        let tree = old.worktree.clone().unwrap();
        let mut next = agent(&fx, "default", "next");
        next.worktree = Some(tree.clone());
        fx.store.save_agent(&next).unwrap();
        put(&fx.store, None, &[(old.id, None)], 1).unwrap();
        let now = 1 + KEEP_MS;
        let claimed = claim_expired(fx.store.home(), now, 10).unwrap();
        assert!(purge(&fx.store, &claimed, now).is_empty());
        assert!(tree.path.join("work.txt").exists(), "the live agent keeps working in it");
        assert!(branch_exists(&repo, &tree.branch));
        assert!(load(fx.store.home()).entries().is_empty(), "the old agent is gone from the trash");

        let put = put(&fx.store, None, &[(next.id, None)], 2).unwrap();
        let claimed = claim_item(fx.store.home(), put.item, now).unwrap();
        assert!(purge(&fx.store, &claimed, now).is_empty());
        assert!(!tree.path.exists(), "the last user of the worktree deletes it");
    }

    #[test]
    fn a_worktree_shared_with_another_trashed_agent_waits_for_that_one() {
        let fx = fixture("shared");
        let repo = repo(&fx);
        let old = agent_with_worktree(&fx, &repo, "old");
        let tree = old.worktree.clone().unwrap();
        let mut next = agent(&fx, "default", "next");
        next.worktree = Some(tree.clone());
        fx.store.save_agent(&next).unwrap();
        let first = put(&fx.store, None, &[(old.id, None)], 1).unwrap();
        let second = put(&fx.store, None, &[(next.id, None)], 1 + DAY_MS).unwrap();
        let now = 1 + KEEP_MS;
        let claimed = claim_expired(fx.store.home(), now, 10).unwrap();
        assert_eq!(claimed.len(), 1);
        assert!(purge(&fx.store, &claimed, now).is_empty());
        assert!(tree.path.exists(), "the other trashed agent still points at it");
        let claimed = claim_item(fx.store.home(), second.item, now).unwrap();
        assert!(purge(&fx.store, &claimed, now).is_empty());
        assert!(!tree.path.exists());
        assert_ne!(first.item, second.item);
    }

    #[test]
    fn deleting_forever_and_emptying_take_what_is_listed() {
        let fx = fixture("empty");
        let a = agent(&fx, "default", "a");
        let b = agent(&fx, "default", "b");
        let first = put(&fx.store, None, &[(a.id, None)], 1).unwrap();
        put(&fx.store, None, &[(b.id, None)], 2).unwrap();
        let claimed = claim_item(fx.store.home(), first.item, 3).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claim_item(fx.store.home(), first.item, 3).unwrap_err(), BEING_DELETED);
        assert_eq!(claim_item(fx.store.home(), 999, 3).unwrap_err(), UNKNOWN);
        assert!(purge(&fx.store, &claimed, 3).is_empty());
        let rest = claim_all(fx.store.home(), 3).unwrap();
        assert_eq!(rest.len(), 1);
        assert!(purge(&fx.store, &rest, 3).is_empty());
        assert!(load(fx.store.home()).entries().is_empty());
        assert_eq!(fs::read_dir(fx.store.home().trash_dir()).unwrap().count(), 0, "no folder is left behind");
        assert!(claim_all(fx.store.home(), 3).unwrap().is_empty());
    }

    #[test]
    fn a_restored_session_merges_into_one_that_was_made_again() {
        let fx = fixture("merge");
        fx.store.create_session("work").unwrap();
        let a = agent(&fx, "work", "one");
        let session = fx.store.load_sessions().unwrap().into_iter().find(|s| s.name == "work").unwrap();
        let put = put(&fx.store, Some(session), &[(a.id, None)], 1).unwrap();
        fx.store.delete_session("work").unwrap();
        fx.store.create_session("work").unwrap();
        let again = agent(&fx, "work", "one");
        let back = restore(&fx.store, put.item, "default", 2).unwrap();
        assert_eq!(back.agents.len(), 1);
        assert_eq!(back.agents[0].name, "one-2");
        assert_eq!(fx.store.load_agent(again.id).unwrap().name, "one");
        assert_eq!(fx.store.load_sessions().unwrap().iter().filter(|s| s.name == "work").count(), 1);
    }

    #[test]
    fn a_trash_entry_does_not_carry_the_message_ids_and_the_sidecar_travels_with_the_agent() {
        let fx = fixture("token-ids");
        let record = agent(&fx, "default", "alpha");
        let ids: Vec<String> = (0..256).map(|n| format!("msg_marker_{n}")).collect();
        let carry: Vec<String> = ids.iter().map(|id| format!(r#"{{"id":"{id}","seen":{{"input":1}}}}"#)).collect();
        let mut json: serde_json::Value = serde_json::to_value(&record).unwrap();
        json["tokens"] = serde_json::from_str(&format!(
            r#"{{"total":{{"input":5}},"carry":{{"recent":[{}]}},"anchor":{{"len":3,"hash":9}}}}"#,
            carry.join(",")
        ))
        .unwrap();
        fs::write(fx.store.home().agent_file(record.id), json.to_string()).unwrap();
        fx.store.write_token_state(record.id, &Default::default()).unwrap();
        let put = put(&fx.store, None, &[(record.id, None)], 10).unwrap();
        let text = fs::read_to_string(path(fx.store.home())).unwrap();
        assert!(!text.contains("msg_marker_"), "the ids stay out of trash.json");
        assert!(!text.contains("anchor"));
        assert!(text.replace([' ', '\n'], "").contains(r#""input":5"#), "the totals are kept");
        assert!(fx.store.home().trashed_dir(put.item).join("tokens.state").is_file());
    }

    #[test]
    fn a_trash_file_from_another_version_still_loads_and_an_empty_trash_leaves_no_file() {
        let fx = fixture("file");
        assert_eq!(load(fx.store.home()), Trash::default());
        fs::write(path(fx.store.home()), "{}").unwrap();
        assert_eq!(load(fx.store.home()), Trash::default());
        save(fx.store.home(), &Trash::default()).unwrap();
        assert!(!path(fx.store.home()).exists());
    }
}
