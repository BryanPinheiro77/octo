use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::PathBuf;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::style::Color;
use serde::{Deserialize, Serialize};

use crate::botchat::{self, Status as ChatStatus};
use crate::botcheck;
use crate::bots::{self, AvatarStyle, Bot, Bots, Outcome};
use crate::chat;
use crate::client::{self, Connection};
use crate::config::{self, Config};
use crate::fsutil;
use crate::handoff::{self, Choice};
use crate::hooks;
use crate::launch::{self, Launcher};
use crate::model::{
    AgentId, AgentKind, AgentRecord, AgentState, DEFAULT_SESSION, ExitInfo, RuntimeInfo, Session, StatusReport,
    UiState, Worktree,
};
use crate::mute::{self, FocusOn, Mutes, Target};
use crate::notify::Alert;
use crate::orchestrator::question;
use crate::orchestrator::relay::{self, Follower};
use crate::orchestrator::runner::Jobs;
use crate::orchestrator::{CliEngine, Engine, Orchestrator, OrchestratorView, Sight, Sighting};
use crate::paths::Home;
use crate::prices::Prices;
use crate::profiles::{self, Profile, Profiles};
use crate::protocol::{ClientMsg, HolderMsg};
use crate::pullrequest::{self, PrState, Problem, Runner, Status, System};
use crate::pwa::hook;
use crate::pwa::protocol::{
    AgentView, BotView, BridgeMsg, ChangeCount, HandoffView, Overview, PhoneMsg, PrView, ProfileLink, RoutineAlertView,
    RoutineLink, RunView, SessionView, SubagentView, Tone, UsageEntry, UsageWindow, WebhookAction,
};
use crate::pwa::push;
use crate::queue::{self, Queue};
use crate::routines::{self, Draft, Routine, RunResult};
use crate::search::Want;
use crate::spend;
use crate::spendreport;
use crate::store::Store;
use crate::subagents::{self, Subagent, SubagentWatcher};
use crate::tokens::{self, Breakdown, Source, TokenView, Tokens};
use crate::trash::{self, Trash};
use crate::tui::format::{display_path, project_label};
use crate::tui::render::{USAGE_MONTHLY_LABEL, USAGE_SESSION_LABEL, USAGE_WEEKLY_LABEL};
use crate::tui::theme;
use crate::usage::{self, Usage};
use crate::util::{local_offset_ms, lock, now_ms};
use crate::views::{self, Views};
use crate::worktree::{ChangeWatcher, Changes};

mod bot_drafts;
mod group_turns;

pub const WATCH_EVERY: Duration = Duration::from_millis(500);
const RESCAN_EVERY: Duration = Duration::from_secs(1);
const SCAN_EVERY: Duration = Duration::from_secs(2);
const SNAPSHOT_SETTLE: Duration = Duration::from_secs(3);
const SNAPSHOT_POLL: Duration = Duration::from_millis(25);
const FRESH_RECORD_MS: u64 = 60_000;
const ROUTINES_EVERY: Duration = Duration::from_secs(30);
const APPROVE_INPUT: &[u8] = b"\r";
const DENY_INPUT: &[u8] = b"\x1b";
const NOT_WAITING: &str = "that bot is not waiting for an answer";
const CHAT_POLL: Duration = Duration::from_millis(250);
const CHAT_SCREEN_ROWS: u16 = 24;
const TRASH_EVERY: Duration = Duration::from_secs(300);
const TOKENS_EVERY: Duration = Duration::from_secs(15);
const TOKENS_RECENT_MS: u64 = 10 * 60 * 1_000;
const MAX_TOKEN_READS: usize = 40;
const MAX_RAISED_ALERTS: usize = 20;
const STARTING: &str = "starting…";
const INTERRUPTED: &str = "interrupted";

pub enum Event {
    Broadcast(Arc<Vec<u8>>),
    Reply(BridgeMsg),
    Holder { generation: u64, message: Option<HolderMsg> },
    Replayed { generation: u64, parser: Option<Box<vt100::Parser>> },
    Inbound(PhoneMsg),
}

enum Link {
    Pending,
    Connecting,
    Live(Arc<Connection>),
    Exited(ExitInfo),
    Lost(Option<u64>),
}

struct Tracked {
    record: AgentRecord,
    link: Link,
    status: Option<StatusReport>,
    generation: u64,
    changes: Option<Changes>,
    subagents: Vec<Subagent>,
    model: Option<String>,
    launch_model: Option<String>,
    child_pid: Option<u32>,
    queue: Queue,
    pr_status: Option<Status>,
}

impl Tracked {
    fn is_dead(&self) -> bool {
        matches!(self.link, Link::Exited(_) | Link::Lost(_))
    }

    fn state(&self) -> AgentState {
        match self.link {
            Link::Exited(_) => AgentState::Exited,
            Link::Lost(_) => AgentState::Lost,
            _ => self.status.as_ref().map_or(AgentState::Idle, |status| status.state),
        }
    }

    fn shown_state(&self) -> AgentState {
        match self.state() {
            AgentState::Done | AgentState::Idle if !self.subagents.is_empty() => AgentState::Working,
            state => state,
        }
    }

    fn drainable(&self) -> bool {
        let kind = self.status.as_ref().map_or(self.record.kind, |status| status.running_kind(self.record.kind));
        !self.is_dead() && kind.is_ai()
    }

    fn launching(&self) -> bool {
        self.record.launches <= 1 && now_ms().saturating_sub(self.record.created_at_ms) < FRESH_RECORD_MS
    }

    fn starting(&self) -> bool {
        self.launching() && self.status.is_none() && !self.is_dead()
    }

    fn attaching(&self) -> bool {
        matches!(self.link, Link::Connecting | Link::Live(_)) && self.status.is_none()
    }

    fn settling(&self) -> bool {
        matches!(self.link, Link::Connecting) || self.attaching()
    }

    fn view(&self) -> AgentView {
        let live = self.status.as_ref().filter(|_| !self.is_dead());
        let starting = self.starting();
        let task = bots::visible_task(&self.record.task);
        let activity = match &self.link {
            _ if starting => STARTING.to_string(),
            Link::Lost(_) => INTERRUPTED.to_string(),
            Link::Exited(info) => info.describe(),
            _ => live
                .map(|status| status.activity.clone())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| task.split_whitespace().collect::<Vec<_>>().join(" ")),
        };
        let project = project_label(self.record.project_dir());
        AgentView {
            id: self.record.id,
            session: self.record.session.clone(),
            name: self.record.name.clone(),
            kind: live.map_or(self.record.kind, |status| status.running_kind(self.record.kind)),
            state: self.shown_state(),
            starting,
            activity,
            task,
            cwd: self.record.cwd.to_string_lossy().into_owned(),
            color: hex(theme::project_color(&project)),
            project,
            started_at: live.map(|status| status.started_at_ms),
            state_since: live.map(|status| status.state_since_ms),
            turn_started: live.and_then(|status| status.turn_started_ms),
            last_turn: live.and_then(|status| status.last_turn_ms),
            branch: self.record.worktree.as_ref().map(|worktree| worktree.branch.clone()),
            exit: match &self.link {
                Link::Exited(info) => Some(info.describe()),
                _ => None,
            },
            changes: self.record.worktree.as_ref().and(self.changes.as_ref()).map(|changes| ChangeCount {
                files: changes.files,
                insertions: changes.insertions,
                deletions: changes.deletions,
            }),
            test: live.and_then(|status| status.test.as_ref()).map(|test| test.state),
            subagents: self
                .subagents
                .iter()
                .map(|sub| SubagentView {
                    role: sub.role.clone(),
                    description: sub.description.clone(),
                    activity: sub.activity.clone(),
                    started_at: sub.started_at_ms,
                })
                .collect(),
            model: live.and_then(|status| self.running_model(status)),
            race: self.record.race,
            queue: self.queue.items().to_vec(),
            continued_from: self.record.continued_from,
            continued_in: self.record.continued_in,
            pr: self.pr_view(),
            routine: None,
            notes: self.record.access.as_ref().map(|access| access.notes.clone()).unwrap_or_default(),
            tokens: self.token_view(),
            profile: self
                .record
                .profile
                .as_ref()
                .map(|profile| ProfileLink { id: profile.id, name: profile.name.clone() }),
        }
    }

    fn token_view(&self) -> Option<TokenView> {
        (tokens::supports(self.record.kind) && !self.record.tokens.is_empty()).then(|| self.record.tokens.view())
    }

    fn pr_view(&self) -> Option<PrView> {
        let pr = self.record.pr.as_ref()?;
        let known = self.pr_status.as_ref().filter(|status| status.number == pr.number);
        Some(PrView {
            number: pr.number,
            url: pr.url.clone(),
            state: known.map_or(PrState::Open, |status| status.state),
            checks: known.and_then(|status| status.checks),
            failing: known.map(|status| status.failing.clone()).unwrap_or_default(),
            alerted: pr.alerted.clone(),
        })
    }

    fn pr_dir(&self) -> PathBuf {
        self.record.worktree.as_ref().map_or_else(|| self.record.cwd.clone(), |worktree| worktree.path.clone())
    }

    fn pr_polled(&self) -> Option<u64> {
        let pr = self.record.pr.as_ref()?;
        let open = self
            .pr_status
            .as_ref()
            .filter(|status| status.number == pr.number)
            .is_none_or(|status| status.state == PrState::Open);
        open.then_some(pr.number)
    }

    fn running_model(&self, status: &StatusReport) -> Option<String> {
        let launched = self.launch_model.clone().filter(|_| status.nested.is_none());
        self.model.clone().or(launched)
    }

    fn sighting(&self) -> Sighting {
        let sight = match (&self.status, self.is_dead()) {
            (None, false) => Sight::Unknown,
            (Some(status), false) => {
                let turn_ended = status.running_kind(self.record.kind).is_ai()
                    && status.last_turn_ms.is_some()
                    && status.turn_started_ms.is_none()
                    && self.subagents.is_empty();
                Sight::of(status.state, status.state_since_ms, turn_ended)
            }
            (_, true) => Sight::Other,
        };
        (self.record.id, sight)
    }

    fn parent(&self) -> Option<subagents::Parent> {
        let live = self.status.as_ref().filter(|_| !self.is_dead())?;
        let kind = live.running_kind(self.record.kind);
        subagents::parent_of(&self.record, kind, live.nested.as_ref(), self.state(), self.child_pid)
    }
}

const DRAIN_BACKOFF: Duration = Duration::from_secs(5);
const TAKEOVER_EVERY: Duration = Duration::from_secs(3);

struct Remembered {
    mutes: Mutes,
    stamp: mute::Stamp,
}

impl Remembered {
    fn read(home: &Home) -> Self {
        Self { stamp: mute::stamp(home), mutes: mute::load(home) }
    }

    fn refresh(&mut self, home: &Home) {
        if mute::stamp(home) != self.stamp {
            *self = Self::read(home);
        }
    }
}

struct RememberedViews {
    views: Views,
    stamp: views::Stamp,
}

impl RememberedViews {
    fn read(home: &Home) -> Self {
        Self { stamp: views::stamp(home), views: views::load(home) }
    }

    fn refresh(&mut self, home: &Home) {
        if views::stamp(home) != self.stamp {
            *self = Self::read(home);
        }
    }
}

struct RememberedProfiles {
    profiles: Profiles,
    stamp: profiles::Stamp,
}

impl RememberedProfiles {
    fn read(home: &Home) -> Self {
        Self { stamp: profiles::stamp(home), profiles: profiles::load(home) }
    }

    fn refresh(&mut self, home: &Home) {
        if profiles::stamp(home) != self.stamp {
            *self = Self::read(home);
        }
    }
}

struct RememberedTrash {
    trash: Trash,
    stamp: trash::Stamp,
}

impl RememberedTrash {
    fn read(home: &Home) -> Self {
        Self { stamp: trash::stamp(home), trash: trash::load(home) }
    }

    fn refresh(&mut self, home: &Home) {
        if trash::stamp(home) != self.stamp {
            *self = Self::read(home);
        }
    }
}

struct RememberedBots {
    bots: Bots,
    stamp: routines::Stamp,
}

impl RememberedBots {
    fn read(home: &Home) -> Self {
        let _ = bots::migrate(home, now_ms());
        Self { stamp: bots::stamp(home), bots: bots::load(home) }
    }

    fn refresh(&mut self, home: &Home) {
        if bots::stamp(home) != self.stamp {
            *self = Self::read(home);
        }
    }
}

#[derive(Default)]
struct Raised {
    seq: u64,
    list: Vec<RoutineAlertView>,
}

struct Scanners {
    changes: ChangeWatcher,
    subagents: SubagentWatcher,
    claude_home: Option<PathBuf>,
    codex_home: Option<PathBuf>,
}

pub fn hex(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => "#9696a0".to_string(),
    }
}

const MAX_DEVICE_TEXT: usize = 300;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Device {
    pub id: u64,
    pub agent: String,
    pub since_ms: u64,
    pub model: Option<String>,
    pub os_version: Option<String>,
    pub standalone: bool,
    #[serde(skip)]
    pub client: Option<String>,
}

pub fn device_text(text: &str) -> Option<String> {
    let clean: String = text.chars().filter(|c| !c.is_control()).take(MAX_DEVICE_TEXT).collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

#[derive(Default)]
struct Inner {
    phones: BTreeMap<u64, Sender<Event>>,
    devices: BTreeMap<u64, Device>,
    next_phone: u64,
    agents: BTreeMap<AgentId, Tracked>,
    sessions: Vec<Session>,
    ui: UiState,
    published: Option<Overview>,
    usage: Option<Vec<UsageEntry>>,
    limits: BTreeMap<AgentKind, Usage>,
    usage_at: Option<Instant>,
    usage_busy: bool,
    scan_at: Option<Instant>,
    scan_busy: bool,
    tokens_at: Option<Instant>,
    tokens_busy: bool,
    checks_at: Option<Instant>,
    checks_busy: bool,
    checks_after: AgentId,
    routines_at: Option<Instant>,
    chatting: Option<HashSet<u64>>,
    grouping: Option<HashSet<u64>>,
    trash_at: Option<Instant>,
    relaunching: HashSet<AgentId>,
    continuing: HashSet<AgentId>,
    drained: BTreeMap<AgentId, u64>,
    config_stamp: config::Stamp,
    watching: bool,
    holding: bool,
    draining: usize,
    due: bool,
}

pub struct Draining<'a>(&'a Hub);

impl Drop for Draining<'_> {
    fn drop(&mut self) {
        let mut inner = self.0.inner();
        inner.draining = inner.draining.saturating_sub(1);
    }
}

pub struct Relaunch {
    hub: Arc<Hub>,
    id: AgentId,
}

impl Drop for Relaunch {
    fn drop(&mut self) {
        self.hub.inner().relaunching.remove(&self.id);
        self.hub.nudge();
    }
}

pub struct Hub {
    store: Store,
    scanners: Mutex<Scanners>,
    tools: Mutex<Tools>,
    host: String,
    inner: Mutex<Inner>,
    wake: Condvar,
    orchestrator: OnceLock<Arc<Orchestrator>>,
    serving: AtomicBool,
    drafting: AtomicUsize,
    serving_lock: Mutex<Option<relay::Presence>>,
    follower: Mutex<Follower>,
    mutes: Mutex<Remembered>,
    views: Mutex<RememberedViews>,
    bots: Mutex<RememberedBots>,
    profiles: Mutex<RememberedProfiles>,
    trash: Mutex<RememberedTrash>,
    raised: Mutex<Raised>,
    jobs: Jobs,
    runner: Arc<dyn Runner>,
    searches: Mutex<crate::search::Tickets>,
}

struct Tools {
    launcher: Arc<Launcher>,
    kinds: Vec<AgentKind>,
}

impl Tools {
    fn new(launcher: Launcher) -> Self {
        let kinds = launch::installed_kinds(launcher.config());
        Self { launcher: Arc::new(launcher), kinds }
    }
}

enum ChatTurn {
    Waiting,
    Answered(AgentId),
    Failed(&'static str),
}

enum Check {
    Exited(ExitInfo),
    Running(RuntimeInfo),
    Absent,
}

impl Hub {
    pub fn new(launcher: Launcher, host: String) -> Arc<Self> {
        Self::build(launcher, host, None, Arc::new(System), false)
    }

    pub fn with_runner(launcher: Launcher, host: String, runner: Arc<dyn Runner>) -> Arc<Self> {
        Self::build(launcher, host, None, runner, false)
    }

    pub fn orchestrating(launcher: Launcher, host: String, engine: Arc<dyn Engine>) -> Arc<Self> {
        let orchestrator = Orchestrator::open(launcher.store().home(), engine);
        Self::build(launcher, host, Some(orchestrator), Arc::new(System), false)
    }

    pub fn serving(launcher: Launcher, host: String, engine: Option<Arc<dyn Engine>>) -> Arc<Self> {
        let orchestrator = engine.map(|engine| Orchestrator::open(launcher.store().home(), engine));
        let hub = Self::build(launcher, host, orchestrator, Arc::new(System), true);
        hub.keep_watching();
        hub
    }

    fn build(
        launcher: Launcher,
        host: String,
        orchestrator: Option<Arc<Orchestrator>>,
        runner: Arc<dyn Runner>,
        serving: bool,
    ) -> Arc<Self> {
        let config_stamp = config::stamp(launcher.store().home());
        Arc::new(Self {
            mutes: Mutex::new(Remembered::read(launcher.store().home())),
            views: Mutex::new(RememberedViews::read(launcher.store().home())),
            bots: Mutex::new(RememberedBots::read(launcher.store().home())),
            profiles: Mutex::new(RememberedProfiles::read(launcher.store().home())),
            trash: Mutex::new(RememberedTrash::read(launcher.store().home())),
            raised: Mutex::new(Raised::default()),
            store: launcher.store().clone(),
            scanners: Mutex::new(Scanners {
                changes: ChangeWatcher::default(),
                subagents: SubagentWatcher::new(launch::claude_home(), launch::codex_home()),
                claude_home: launch::claude_home(),
                codex_home: launch::codex_home(),
            }),
            tools: Mutex::new(Tools::new(launcher)),
            host,
            inner: Mutex::new(Inner { config_stamp, ..Inner::default() }),
            wake: Condvar::new(),
            orchestrator: orchestrator.map(OnceLock::from).unwrap_or_default(),
            serving: AtomicBool::new(serving),
            drafting: AtomicUsize::new(0),
            serving_lock: Mutex::new(None),
            follower: Mutex::new(Follower::default()),
            jobs: Jobs::default(),
            runner,
            searches: Mutex::new(crate::search::Tickets::default()),
        })
    }

    fn launcher_at(home: &Home) -> io::Result<(Launcher, String)> {
        let store = Store::open(home.clone())?;
        let config = Config::load_or_init(home)?;
        let launcher = Launcher::new(store, config, &std::env::current_exe()?)?;
        let host = gethostname::gethostname().to_string_lossy().to_lowercase();
        Ok((launcher, host))
    }

    pub fn open(home: &Home) -> io::Result<Arc<Self>> {
        let (launcher, host) = Self::launcher_at(home)?;
        Ok(Self::new(launcher, host))
    }

    pub fn open_orchestrating(home: &Home) -> io::Result<Arc<Self>> {
        let (launcher, host) = Self::launcher_at(home)?;
        let hub = Self::orchestrating(launcher, host, Arc::new(CliEngine::new(home)));
        crate::pwa::telegram::start(&hub);
        Ok(hub)
    }

    pub fn open_serving(home: &Home) -> io::Result<Arc<Self>> {
        let (launcher, host) = Self::launcher_at(home)?;
        let Ok(held) = relay::hold_serving(home) else {
            let hub = Self::new(launcher, host);
            Self::await_serving(&hub);
            return Ok(hub);
        };
        let hub = Self::serving(launcher, host, Self::serving_engine(home));
        *lock(&hub.serving_lock) = Some(held);
        crate::pwa::telegram::start(&hub);
        Ok(hub)
    }

    fn serving_engine(home: &Home) -> Option<Arc<dyn Engine>> {
        (!relay::desktop_present(home)).then(|| Arc::new(CliEngine::new(home)) as Arc<dyn Engine>)
    }

    fn await_serving(hub: &Arc<Self>) {
        let weak = Arc::downgrade(hub);
        let _ = thread::Builder::new().name("orkai-serving-takeover".into()).spawn(move || {
            loop {
                thread::sleep(TAKEOVER_EVERY);
                let Some(hub) = weak.upgrade() else { return };
                if hub.take_over_serving() {
                    return;
                }
            }
        });
    }

    fn take_over_serving(self: &Arc<Self>) -> bool {
        let home = self.store.home();
        let Ok(held) = relay::hold_serving(home) else { return false };
        *lock(&self.serving_lock) = Some(held);
        if let Some(engine) = Self::serving_engine(home) {
            let _ = self.orchestrator.set(Orchestrator::open(home, engine));
        }
        self.serving.store(true, Ordering::SeqCst);
        self.keep_watching();
        crate::pwa::telegram::start(self);
        true
    }

    pub fn orchestrator(&self) -> Option<&Arc<Orchestrator>> {
        self.orchestrator.get()
    }

    pub fn mutes(&self) -> Mutes {
        let mut remembered = lock(&self.mutes);
        remembered.refresh(self.store.home());
        remembered.mutes.clone()
    }

    pub fn mute(&self, target: Target, until: Option<u64>) -> Result<(), String> {
        self.change_mutes(|mutes, now| mutes.set(target, until, now))
    }

    pub fn unmute(&self, target: &Target) -> Result<(), String> {
        self.change_mutes(|mutes, now| {
            mutes.clear(target, now);
            Ok(())
        })
    }

    pub fn set_focus(&self, on: FocusOn, until: Option<u64>) -> Result<(), String> {
        let views = self.views();
        self.change_mutes(|mutes, now| mutes.set_focus(on, until, now, views.views()))
    }

    pub fn clear_focus(&self) -> Result<(), String> {
        self.change_mutes(|mutes, _| {
            mutes.clear_focus();
            Ok(())
        })
    }

    fn change_mutes(&self, change: impl FnOnce(&mut Mutes, u64) -> Result<(), String>) -> Result<(), String> {
        {
            let mut remembered = lock(&self.mutes);
            let home = self.store.home();
            remembered.mutes = mute::edit(home, |mutes| change(mutes, now_ms()))?;
            remembered.stamp = mute::stamp(home);
        }
        self.nudge();
        Ok(())
    }

    pub fn views(&self) -> Views {
        let mut remembered = lock(&self.views);
        remembered.refresh(self.store.home());
        remembered.views.clone()
    }

    pub fn save_view(&self, name: &str, filter: &str, sort: &str) -> Result<(), String> {
        self.change_views(|views| views.add(name, filter, sort).map(|_| ()))
    }

    pub fn update_view(&self, id: u64, filter: &str, sort: &str) -> Result<(), String> {
        self.change_views(|views| views.update(id, filter, sort))
    }

    pub fn rename_view(&self, id: u64, name: &str) -> Result<(), String> {
        self.change_views(|views| views.rename(id, name))
    }

    pub fn move_view(&self, id: u64, by: i32) -> Result<(), String> {
        self.change_views(|views| views.shift(id, by))
    }

    pub fn delete_view(&self, id: u64) -> Result<(), String> {
        self.change_views(|views| views.remove(id))?;
        self.change_mutes(|mutes, _| {
            mutes.end_focus_on_view(id);
            Ok(())
        })
    }

    fn change_views(&self, change: impl FnOnce(&mut Views) -> Result<(), String>) -> Result<(), String> {
        {
            let mut remembered = lock(&self.views);
            let home = self.store.home();
            remembered.views = views::edit(home, change)?;
            remembered.stamp = views::stamp(home);
        }
        self.nudge();
        Ok(())
    }

    pub fn profiles(&self) -> Profiles {
        let mut remembered = lock(&self.profiles);
        remembered.refresh(self.store.home());
        remembered.profiles.clone()
    }

    pub fn profile(&self, id: u64) -> Option<Profile> {
        self.profiles().find(id).cloned()
    }

    fn check_profile(&self, draft: &profiles::Draft) -> Result<(), String> {
        if self.kinds().contains(&draft.agent) {
            return Ok(());
        }
        Err(format!("{} is not installed on {}", draft.agent.label(), self.host))
    }

    pub fn save_profile(&self, draft: &profiles::Draft) -> Result<(), String> {
        self.check_profile(draft)?;
        self.change_profiles(|profiles| profiles.add(draft).map(|_| ()))
    }

    pub fn update_profile(&self, id: u64, draft: &profiles::Draft) -> Result<(), String> {
        self.check_profile(draft)?;
        self.change_profiles(|profiles| profiles.update(id, draft))
    }

    pub fn delete_profile(&self, id: u64) -> Result<(), String> {
        self.change_profiles(|profiles| profiles.remove(id))
    }

    fn change_profiles(&self, change: impl FnOnce(&mut Profiles) -> Result<(), String>) -> Result<(), String> {
        {
            let mut remembered = lock(&self.profiles);
            let home = self.store.home();
            remembered.profiles = profiles::edit(home, change)?.0;
            remembered.stamp = profiles::stamp(home);
        }
        self.nudge();
        Ok(())
    }

    pub fn trash_count(&self) -> usize {
        let mut remembered = lock(&self.trash);
        remembered.refresh(self.store.home());
        remembered.trash.count(now_ms())
    }

    pub fn trash_items(&self) -> Vec<trash::Item> {
        trash::load(self.store.home()).items(now_ms())
    }

    pub(crate) fn purge_in_background(&self, claimed: Vec<trash::Entry>, reply: Option<Sender<Event>>) {
        if claimed.is_empty() {
            return;
        }
        let store = self.store.clone();
        crate::pwa::actions::spawn("orkai-trash-purge", move || {
            for problem in trash::purge(&store, &claimed, now_ms()) {
                if let Some(reply) = &reply {
                    crate::pwa::actions::notice(reply, Tone::Error, problem);
                }
            }
        });
        self.nudge();
    }

    fn refresh_config(&self) {
        let home = self.store.home();
        let stamp = config::stamp(home);
        {
            let mut inner = self.inner();
            if inner.config_stamp == stamp {
                return;
            }
            inner.config_stamp = stamp;
        }
        let Ok(Some(config)) = fsutil::read_json_opt::<Config>(&home.config_file()) else { return };
        if config != *self.launcher().config() {
            let _ = self.reconfigure(config);
        }
    }

    fn run_trash(&self) {
        {
            let mut inner = self.inner();
            if inner.trash_at.is_some_and(|at| at.elapsed() < TRASH_EVERY) {
                return;
            }
            inner.trash_at = Some(Instant::now());
        }
        if let Ok(claimed) = trash::claim_expired(self.store.home(), now_ms(), trash::MAX_PURGES_PER_TICK) {
            self.purge_in_background(claimed, None);
        }
    }

    pub fn bots(&self) -> Bots {
        let mut remembered = lock(&self.bots);
        remembered.refresh(self.store.home());
        remembered.bots.clone()
    }

    pub fn routine(&self, id: u64) -> Option<Routine> {
        self.bots().find(id).map(Bot::as_routine)
    }

    fn check_routine(&self, draft: &Draft) -> Result<(), String> {
        self.check_place(draft.agent, &draft.folder)
    }

    fn check_place(&self, agent: AgentKind, folder: &str) -> Result<(), String> {
        if !self.kinds().contains(&agent) {
            return Err(format!("{} is not installed on {}", agent.label(), self.host));
        }
        let folder = crate::pwa::actions::resolve_dir(folder);
        if !folder.is_dir() {
            return Err(format!("{} is not a folder", folder.display()));
        }
        crate::worktree::toplevel(&folder).map(|_| ()).map_err(|err| err.to_string())
    }

    pub fn save_routine(&self, draft: &Draft) -> Result<(), String> {
        self.check_routine(draft)?;
        let now = now_ms();
        self.change_bots(|bots| bots.add(&bots::Draft::from_routine(draft), now, &local_offset_ms).map(|_| ()))
    }

    pub fn update_routine(&self, id: u64, draft: &Draft) -> Result<(), String> {
        self.check_routine(draft)?;
        let now = now_ms();
        self.change_bots(|bots| {
            let current = bots.find(id).ok_or_else(|| bots::UNKNOWN.to_string())?;
            let merged = bots::Draft::over(current, draft);
            bots.update(id, &merged, now, &local_offset_ms)
        })
    }

    pub fn toggle_routine(&self, id: u64, enabled: bool) -> Result<(), String> {
        let now = now_ms();
        self.change_bots(|bots| bots.set_enabled(id, enabled, now, &local_offset_ms))
    }

    pub fn delete_routine(self: &Arc<Self>, id: u64) -> Result<(), String> {
        let chat_agent = self.bots().find(id).and_then(|bot| bot.chat_agent);
        self.change_bots(|bots| bots.remove(id))?;
        let _ = bots::forget(self.store.home(), id);
        let _ = crate::groups::edit(self.store.home(), |groups| Ok(groups.forget_bot(id)));
        self.unmark_chatting(id);
        self.retire_chat_agent(chat_agent);
        Ok(())
    }

    pub fn run_routine_now(self: &Arc<Self>, id: u64) -> Result<(), String> {
        self.run_bot_now(id, false, None)
    }

    pub fn run_bot_now(
        self: &Arc<Self>,
        id: u64,
        skip_check: bool,
        reply: Option<Sender<Event>>,
    ) -> Result<(), String> {
        let now = now_ms();
        let spent = bots::spent_by_capped(self.store.home(), &self.bots(), now, &local_offset_ms, |bot| bot.id == id);
        let mut claimed = self.change_bots(|bots| bots.claim_now(id, now, &spent))?;
        if skip_check {
            claimed.check = None;
        }
        self.start_routine(claimed, now, reply);
        Ok(())
    }

    pub fn run_bot_telegram(self: &Arc<Self>, id: u64) -> Result<(), String> {
        let now = now_ms();
        let spent = bots::spent_by_capped(self.store.home(), &self.bots(), now, &local_offset_ms, |bot| bot.id == id);
        let claimed = self.change_bots(|bots| bots.claim_telegram(id, now, &spent))?;
        self.start_routine(claimed, now, None);
        Ok(())
    }

    pub fn run_bot_hook(self: &Arc<Self>, hook_id: &str, payload: &str) -> Result<u64, String> {
        let now = now_ms();
        let id = self.bots().find_hook(hook_id).map(|bot| bot.id).ok_or_else(|| bots::UNKNOWN.to_string())?;
        let spent = bots::spent_by_capped(self.store.home(), &self.bots(), now, &local_offset_ms, |bot| bot.id == id);
        let mut claimed = self.change_bots(|bots| bots.claim_hook(hook_id, now, &spent))?;
        claimed.instructions = hook::with_payload(&claimed.instructions, payload);
        self.start_routine(claimed, now, None);
        Ok(now)
    }

    pub fn set_bot_webhook(&self, id: u64, action: WebhookAction) -> Result<Option<String>, String> {
        let enable = action != WebhookAction::Off;
        let token = bots::set_webhook(self.store.home(), id, enable, action == WebhookAction::Rotate)?;
        self.nudge();
        Ok(token)
    }

    pub fn bot_view(&self, id: u64) -> Option<BotView> {
        let bots = self.bots();
        let bot = bots.find(id)?;
        let now = now_ms();
        let spent = bots::spent_today(self.store.home(), &[id], now, &local_offset_ms);
        Some(self.view_of_bot(bot, spent.get(&id).copied().unwrap_or_default(), now, true))
    }

    pub fn bot_views(&self) -> Vec<BotView> {
        let bots = self.bots();
        let now = now_ms();
        let ids: Vec<u64> = bots.bots().iter().map(|bot| bot.id).collect();
        let spent = bots::spent_today(self.store.home(), &ids, now, &local_offset_ms);
        bots.bots()
            .iter()
            .map(|bot| self.view_of_bot(bot, spent.get(&bot.id).copied().unwrap_or_default(), now, false))
            .collect()
    }

    fn view_of_bot(&self, bot: &Bot, spent: bots::DaySpend, now: u64, whole: bool) -> BotView {
        BotView {
            id: bot.id,
            name: bot.name.clone(),
            instructions: if whole { bot.instructions.clone() } else { String::new() },
            agent: bot.agent,
            model: bot.model.clone(),
            effort: bot.effort.clone(),
            folder: bot.folder.clone(),
            memory: bot.memory,
            autonomy: bot.autonomy,
            effective_autonomy: bot.effective_autonomy(),
            triggers: bot.triggers.clone(),
            connectors: bot.connectors.clone(),
            daily_cap: bot.daily_cap,
            check: bot.check.clone(),
            spent_today: spent.cost,
            unpriced_today: spent.unpriced,
            avatar_seed: bot.avatar_seed.clone(),
            avatar_color: bot.avatar_color.clone(),
            avatar_style: bot.avatar_style,
            paused_until: bot.paused_until.filter(|until| *until > now),
            webhook: bot.webhook.as_ref().map(|webhook| hook::view(self.store.home(), webhook)),
            enabled: bot.enabled,
            missed: bot.missed,
            next_due: bot.next_due,
            last_run: bot.last_run,
            running: bot.running(),
            waiting: self.waiting_agent(bot),
            last: bot.history.first().map(RunView::of),
            history: if whole { bot.history.iter().map(RunView::of).collect() } else { Vec::new() },
            created_at: bot.created_at,
            updated_at: bot.updated_at,
        }
    }

    pub(crate) fn waiting_agent(&self, bot: &Bot) -> Option<AgentId> {
        let running = bot.history.iter().find(|run| run.result == RunResult::Running).and_then(|run| run.agent);
        running.into_iter().chain(bot.chat_agent).find(|agent| self.state(*agent) == Some(AgentState::Paused))
    }

    pub(crate) fn pending_request(&self, agent: AgentId) -> String {
        let since = self
            .inner()
            .agents
            .get(&agent)
            .and_then(|tracked| tracked.status.as_ref())
            .map_or(0, |status| status.state_since_ms);
        let asked = hooks::read_ask(self.store.home(), agent).filter(|ask| ask.at_ms >= since);
        match asked {
            Some(ask) if !ask.detail.trim().is_empty() => format!("{}: {}", ask.tool, ask.detail.trim()),
            Some(ask) => ask.tool,
            None => question::question(None, &question::context_rows(&self.screen_text(agent))),
        }
    }

    pub fn save_bot(&self, draft: &bots::Draft, off: bool) -> Result<u64, String> {
        self.check_place(draft.agent, &draft.folder)?;
        let now = now_ms();
        self.change_bots(|bots| {
            let id = bots.add(draft, now, &local_offset_ms)?;
            if off {
                bots.set_enabled(id, false, now, &local_offset_ms)?;
            }
            Ok(id)
        })
    }

    pub fn update_bot(&self, id: u64, draft: &bots::Draft) -> Result<(), String> {
        self.check_place(draft.agent, &draft.folder)?;
        let now = now_ms();
        self.change_bots(|bots| bots.update(id, draft, now, &local_offset_ms))
    }

    pub fn resume_bot(&self, id: u64) -> Result<(), String> {
        let now = now_ms();
        self.change_bots(|bots| bots.resume(id, now, &local_offset_ms))
    }

    pub fn answer_bot(&self, id: u64, allow: bool) -> Result<(), String> {
        let bots = self.bots();
        let bot = bots.find(id).ok_or_else(|| bots::UNKNOWN.to_string())?;
        let agent = self.waiting_agent(bot).ok_or_else(|| NOT_WAITING.to_string())?;
        let input = if allow { APPROVE_INPUT } else { DENY_INPUT };
        self.send(agent, &ClientMsg::Input(input.to_vec()))
            .map_err(|err| format!("the answer did not reach the agent: {err}"))
    }

    pub fn set_bot_avatar(
        &self,
        id: u64,
        seed: Option<&str>,
        color: Option<&str>,
        style: AvatarStyle,
    ) -> Result<(), String> {
        let now = now_ms();
        self.change_bots(|bots| bots.set_avatar(id, seed, color, style, now))
    }

    pub fn bot_chat(self: &Arc<Self>, id: u64, limit: Option<usize>) -> Result<Vec<botchat::Message>, String> {
        self.bots().find(id).ok_or_else(|| bots::UNKNOWN.to_string())?;
        self.settle_bot_chat(id);
        Ok(botchat::load(self.store.home(), id).tail(limit))
    }

    pub fn say_to_bot(self: &Arc<Self>, id: u64, text: &str) -> Result<(), String> {
        let home = self.store.home();
        let now = now_ms();
        let bots = self.bots();
        let bot = bots.find(id).ok_or_else(|| bots::UNKNOWN.to_string())?.clone();
        let spent = bots::spent_by_capped(home, &bots, now, &local_offset_ms, |other| other.id == id);
        bot.chat_allowed(now, &spent)?;
        self.settle_bot_chat(id);
        if self.waiting_agent(&bot).is_some() {
            return Err(botchat::WAITING_FOR_YOU.to_string());
        }
        let alive = self.live_chat_agent(&bot);
        if alive.is_some_and(|agent| self.state(agent) == Some(AgentState::Working)) {
            return Err(botchat::STILL_ANSWERING.to_string());
        }
        if alive.is_none() && bot.chat_agent.is_some() {
            bots::attach_chat(home, id, None)?;
        }
        let before = botchat::load(home, id);
        botchat::edit(home, id, |chat| chat.say(text, now))?;
        self.mark_chatting(id);
        let text = text.trim();
        let delivered = match alive {
            Some(agent) => self.type_into_chat_agent(agent, text),
            None => {
                let task = botchat::opening(home, &bot, &before.recap(), text);
                crate::pwa::actions::start_bot_chat(self, &bot, task)
                    .and_then(|record| bots::attach_chat(home, id, Some(record.id)))
            }
        };
        if let Err(problem) = &delivered {
            let _ = botchat::edit(home, id, |chat| Ok(chat.answer(problem, ChatStatus::Failed, None, now_ms())));
            self.unmark_chatting(id);
        }
        self.broadcast_bot_chat(id);
        self.nudge();
        delivered
    }

    pub fn clear_bot_chat(self: &Arc<Self>, id: u64) -> Result<(), String> {
        let chat_agent = self.bots().find(id).ok_or_else(|| bots::UNKNOWN.to_string())?.chat_agent;
        botchat::edit(self.store.home(), id, |chat| {
            chat.clear();
            Ok(())
        })?;
        bots::attach_chat(self.store.home(), id, None)?;
        self.unmark_chatting(id);
        self.retire_chat_agent(chat_agent);
        self.broadcast_bot_chat(id);
        Ok(())
    }

    pub fn await_bot_turn(self: &Arc<Self>, id: u64, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        loop {
            if !self.settle_bot_chat(id) {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            thread::sleep(CHAT_POLL);
        }
    }

    fn live_chat_agent(self: &Arc<Self>, bot: &Bot) -> Option<AgentId> {
        let agent = bot.chat_agent?;
        if self.state(agent).is_none() {
            self.snapshot();
        }
        self.state(agent).filter(|state| !matches!(state, AgentState::Exited | AgentState::Lost)).map(|_| agent)
    }

    fn type_into_chat_agent(self: &Arc<Self>, agent: AgentId, text: &str) -> Result<(), String> {
        let view = self.agent_view(agent).ok_or_else(|| botchat::GONE.to_string())?;
        crate::orchestrator::runner::type_message(self, &view, text)
            .map_err(|failure| format!("the message did not reach the agent: {failure}"))
    }

    fn retire_chat_agent(self: &Arc<Self>, agent: Option<AgentId>) {
        if let Some(agent) = agent {
            let hub = Arc::clone(self);
            crate::pwa::actions::spawn("orkai-bot-retire", move || {
                crate::pwa::actions::retire_agents(&hub, &[agent]);
            });
        }
    }

    fn broadcast_bot_chat(&self, id: u64) {
        let messages = botchat::load(self.store.home(), id).tail(None);
        self.broadcast(&BridgeMsg::BotChat { id, messages });
    }

    fn open_chats(&self) -> Vec<u64> {
        if let Some(open) = &self.inner().chatting {
            return open.iter().copied().collect();
        }
        let home = self.store.home();
        let open: HashSet<u64> = self
            .bots()
            .bots()
            .iter()
            .filter(|bot| bot.chat_agent.is_some() && botchat::load(home, bot.id).thinking().is_some())
            .map(|bot| bot.id)
            .collect();
        let ids = open.iter().copied().collect();
        self.inner().chatting = Some(open);
        ids
    }

    fn mark_chatting(&self, id: u64) {
        self.open_chats();
        self.inner().chatting.get_or_insert_with(HashSet::new).insert(id);
    }

    fn unmark_chatting(&self, id: u64) {
        self.open_chats();
        self.inner().chatting.get_or_insert_with(HashSet::new).remove(&id);
    }

    fn settle_chats(self: &Arc<Self>) {
        for id in self.open_chats() {
            self.settle_bot_chat(id);
        }
    }

    fn settle_bot_chat(self: &Arc<Self>, id: u64) -> bool {
        let home = self.store.home();
        let Some(turn) = botchat::load(home, id).thinking().cloned() else {
            self.unmark_chatting(id);
            return false;
        };
        self.mark_chatting(id);
        let Some(agent) = self.bots().find(id).map(|bot| bot.chat_agent) else {
            self.unmark_chatting(id);
            return false;
        };
        if agent.is_some_and(|agent| self.state(agent).is_none()) {
            self.snapshot();
        }
        let now = now_ms();
        let (text, status, cost) = match self.chat_turn(agent, turn.at, now) {
            ChatTurn::Waiting => return true,
            ChatTurn::Failed(problem) => (problem.to_string(), ChatStatus::Failed, None),
            ChatTurn::Answered(answering) => {
                let Some(record) = self.record(answering) else { return true };
                let reply = self.chat_reply(&record);
                let cost = spendreport::turn_cost(home, &Prices::load(home), record.id, turn.at, now_ms())
                    .ok()
                    .map(|(cost, _)| cost)
                    .filter(|cost| *cost > 0);
                (reply, ChatStatus::Done, cost)
            }
        };
        let finished = botchat::edit(home, id, |chat| Ok(chat.answer(&text, status, cost, now_ms())));
        self.unmark_chatting(id);
        if finished.is_ok_and(|(_, finished)| finished) {
            self.broadcast_bot_chat(id);
        }
        false
    }

    fn chat_turn(&self, agent: Option<AgentId>, since: u64, now: u64) -> ChatTurn {
        if now.saturating_sub(since) > botchat::TURN_LIMIT_MS {
            return ChatTurn::Failed(botchat::TOO_SLOW);
        }
        let unseen = || {
            if now.saturating_sub(since) > routines::START_LIMIT_MS {
                ChatTurn::Failed(botchat::GONE)
            } else {
                ChatTurn::Waiting
            }
        };
        let Some(agent) = agent else { return unseen() };
        let inner = self.inner();
        let Some(tracked) = inner.agents.get(&agent) else { return unseen() };
        let state = tracked.shown_state();
        match (state, tracked.status.as_ref()) {
            (AgentState::Exited | AgentState::Lost, _) => ChatTurn::Failed(botchat::STOPPED),
            (AgentState::Idle | AgentState::Done, Some(status)) => {
                let finished = match state {
                    AgentState::Idle => status.last_turn_ms.is_some(),
                    _ => true,
                };
                let settled = status.state_since_ms >= since
                    && now.saturating_sub(status.state_since_ms) >= routines::SETTLE_AFTER_MS;
                if finished && settled { ChatTurn::Answered(agent) } else { ChatTurn::Waiting }
            }
            _ => ChatTurn::Waiting,
        }
    }

    fn chat_reply(&self, record: &AgentRecord) -> String {
        self.settle_spend(record);
        let said = self.said_by(record, botchat::MAX_REPLY_CHARS);
        let said = if said.is_empty() { self.screen_text(record.id) } else { said };
        if said.is_empty() { botchat::NO_ANSWER.to_string() } else { said }
    }

    fn screen_text(&self, agent: AgentId) -> String {
        crate::pwa::actions::preview(&self.store, agent, CHAT_SCREEN_ROWS)
            .map(|preview| {
                let lines: Vec<String> = preview
                    .lines
                    .iter()
                    .map(|runs| runs.iter().map(|run| run.0.as_str()).collect::<String>().trim_end().to_string())
                    .collect();
                lines.join("\n").trim().to_string()
            })
            .unwrap_or_default()
    }

    fn change_bots<T>(&self, change: impl FnOnce(&mut Bots) -> Result<T, String>) -> Result<T, String> {
        let made = {
            let mut remembered = lock(&self.bots);
            let home = self.store.home();
            let (bots, made) = bots::edit(home, change)?;
            remembered.bots = bots;
            remembered.stamp = bots::stamp(home);
            made
        };
        self.nudge();
        Ok(made)
    }

    pub(crate) fn routine_session(&self) -> String {
        let sessions = self.store.load_sessions().unwrap_or_default();
        let current = self.store.load_ui().session;
        if sessions.iter().any(|session| session.name == current) {
            return current;
        }
        sessions.first().map_or_else(|| DEFAULT_SESSION.to_string(), |session| session.name.clone())
    }

    fn start_routine(self: &Arc<Self>, bot: Bot, at: u64, reply: Option<Sender<Event>>) {
        let hub = Arc::clone(self);
        crate::pwa::actions::spawn("orkai-routine", move || {
            let home = hub.store.home();
            let mut bot = bot;
            let told = match botcheck::run(home, &bot) {
                Err(outcome) => {
                    let _ = bots::conclude(home, bot.id, at, &outcome);
                    let tone = if outcome.result.is_failure() { Tone::Error } else { Tone::Info };
                    (tone, format!("{}: {}", bot.name, outcome.note))
                }
                Ok(found) => {
                    bot.instructions = botcheck::with_found(&bot.instructions, &found);
                    match crate::pwa::actions::start_bot(&hub, &bot, at) {
                        Ok(record) => {
                            let access = record.access.as_ref();
                            let warning = access.map(|access| access.notes.join("; ")).unwrap_or_default();
                            let _ = bots::attach(home, bot.id, at, record.id, &warning);
                            (Tone::Success, format!("{} started as agent #{}", bot.name, record.id))
                        }
                        Err(problem) => {
                            let _ = bots::fail(home, bot.id, at, &problem);
                            (Tone::Error, problem)
                        }
                    }
                }
            };
            hub.raise_routine_alerts();
            hub.nudge();
            if let Some(reply) = reply {
                crate::pwa::actions::notice(&reply, told.0, told.1);
            }
        });
    }

    fn run_routines(self: &Arc<Self>) {
        self.raise_routine_alerts();
        self.settle_routines(false);
        {
            let mut inner = self.inner();
            if inner.routines_at.is_some_and(|at| at.elapsed() < ROUTINES_EVERY) {
                return;
            }
            inner.routines_at = Some(Instant::now());
        }
        self.settle_routines(true);
        let now = now_ms();
        if let Ok(claimed) = bots::claim_due(self.store.home(), now, &local_offset_ms, routines::MAX_LAUNCHES_PER_TICK)
        {
            for bot in claimed {
                self.start_routine(bot, now, None);
            }
        }
    }

    fn settle_routines(self: &Arc<Self>, check_removed: bool) {
        let running = {
            let mut remembered = lock(&self.bots);
            remembered.refresh(self.store.home());
            remembered.bots.running()
        };
        if running.is_empty() && !check_removed {
            return;
        }
        let now = now_ms();
        let started: HashMap<AgentId, u64> =
            running.iter().filter_map(|(_, at, agent)| agent.map(|agent| (agent, *at))).collect();
        let mut verdicts: HashMap<AgentId, (RunResult, String)> = HashMap::new();
        let mut untracked = Vec::new();
        {
            let inner = self.inner();
            for agent in running.iter().filter_map(|(_, _, agent)| *agent) {
                let Some(tracked) = inner.agents.get(&agent) else {
                    untracked.push(agent);
                    continue;
                };
                let status = tracked.status.as_ref().filter(|_| !tracked.is_dead());
                let since = status.map_or(now, |status| status.state_since_ms);
                let test = status.and_then(|status| status.test.as_deref());
                if let Some(verdict) = routines::verdict(tracked.shown_state(), since, now, test) {
                    verdicts.insert(agent, verdict);
                }
            }
        }
        if check_removed {
            for agent in untracked {
                if self.store.load_agent(agent).is_err_and(|err| err.kind() == io::ErrorKind::NotFound) {
                    verdicts.insert(agent, (RunResult::Failed, routines::REMOVED.to_string()));
                }
            }
        }
        if verdicts.is_empty() && !check_removed {
            return;
        }
        let outcomes: HashMap<AgentId, Outcome> = verdicts
            .into_iter()
            .map(|(agent, (result, note))| {
                let at = started.get(&agent).copied().unwrap_or(now);
                (agent, self.outcome_of(agent, at, result, note))
            })
            .collect();
        let Ok(settled) = bots::settle(self.store.home(), now, &outcomes) else { return };
        if settled.is_empty() && outcomes.is_empty() {
            return;
        }
        self.raise_routine_alerts();
        self.nudge();
        self.retire_routine_agents(&settled);
    }

    fn outcome_of(&self, agent: AgentId, started: u64, result: RunResult, note: String) -> Outcome {
        let record = self.store.load_agent(agent).ok();
        let summary = record.as_ref().map(|record| self.run_summary(record)).unwrap_or_default();
        let home = self.store.home();
        let (cost, unpriced) =
            spendreport::agent_cost(home, &Prices::load(home), agent, started, now_ms()).unwrap_or_default();
        Outcome { result, note, summary, cost: Some(cost), unpriced }
    }

    fn run_summary(&self, record: &AgentRecord) -> String {
        self.settle_spend(record);
        self.said_by(record, bots::MAX_SUMMARY_CHARS)
    }

    fn said_by(&self, record: &AgentRecord, max_chars: usize) -> String {
        let home = lock(&self.scanners).claude_home.clone();
        let found = home.zip(record.conversation_id.as_deref()).filter(|_| record.kind == AgentKind::Claude);
        let path = found.and_then(|(home, session)| chat::claude_transcript(&home, &record.cwd, session));
        path.map(|path| chat::last_turn(&path, max_chars).said).unwrap_or_default()
    }

    fn raise_routine_alerts(&self) {
        if !self.drains_queues() {
            return;
        }
        {
            let mut remembered = lock(&self.bots);
            remembered.refresh(self.store.home());
            if !remembered.bots.has_failures() {
                return;
            }
        }
        let Ok(failures) = bots::take_failures(self.store.home()) else { return };
        if failures.is_empty() {
            return;
        }
        let session = self.routine_session();
        let views: Vec<RoutineAlertView> = {
            let mut raised = lock(&self.raised);
            let views: Vec<RoutineAlertView> = failures
                .iter()
                .map(|failure| {
                    raised.seq += 1;
                    self.routine_alert_view(raised.seq, failure, &session)
                })
                .collect();
            raised.list.extend(views.iter().cloned());
            let excess = raised.list.len().saturating_sub(MAX_RAISED_ALERTS);
            raised.list.drain(..excess);
            views
        };
        let alerts: Vec<Alert> = views.iter().map(RoutineAlertView::alert).collect();
        push::notify(self.store.home(), &alerts, false);
        self.nudge();
    }

    fn routine_alert_view(&self, seq: u64, failure: &routines::Failure, session: &str) -> RoutineAlertView {
        let record = failure.run.agent.and_then(|agent| self.store.load_agent(agent).ok());
        let folder = crate::pwa::actions::resolve_dir(&failure.folder);
        let (id, name, kind, session, project, cwd) = match record {
            Some(record) => (
                record.id,
                record.name.clone(),
                record.kind,
                record.session.clone(),
                project_label(record.project_dir()),
                record.cwd.clone(),
            ),
            None => (0, failure.name.clone(), failure.kind, session.to_string(), project_label(&folder), folder),
        };
        RoutineAlertView {
            seq,
            id,
            name,
            kind,
            session,
            project,
            cwd: cwd.to_string_lossy().into_owned(),
            activity: failure.run.note.clone(),
        }
    }

    fn retire_routine_agents(self: &Arc<Self>, settled: &[u64]) {
        let stale = {
            let mut remembered = lock(&self.bots);
            remembered.refresh(self.store.home());
            remembered.bots.stale_agents(settled)
        };
        if stale.is_empty() {
            return;
        }
        let hub = Arc::clone(self);
        crate::pwa::actions::spawn("orkai-routine-retire", move || {
            crate::pwa::actions::retire_agents(&hub, &stale);
        });
    }

    pub fn resume_routines(self: &Arc<Self>) {
        if !self.drains_queues() {
            return;
        }
        let enabled = {
            let mut remembered = lock(&self.bots);
            remembered.refresh(self.store.home());
            remembered.bots.any_enabled()
        };
        let mut inner = self.inner();
        if !enabled || inner.watching || inner.routines_at.is_some_and(|at| at.elapsed() < ROUTINES_EVERY) {
            return;
        }
        inner.holding = true;
        inner.due = true;
        self.start_watching(&mut inner);
    }

    pub fn jobs(&self) -> &Jobs {
        &self.jobs
    }

    pub fn begin_search(&self, client: u64, want: Want, query: &str) -> u64 {
        lock(&self.searches).begin(client, want, query)
    }

    pub fn search_superseded(&self, client: u64, want: Want, ticket: u64) -> bool {
        lock(&self.searches).superseded(client, want, ticket)
    }

    pub fn recent_records(&self, limit: usize) -> Vec<AgentRecord> {
        let inner = self.inner();
        let mut all: Vec<&Tracked> = inner.agents.values().collect();
        all.sort_by_key(|tracked| Reverse(tracked.record.last_used_ms(tracked.status.as_ref())));
        all.into_iter().take(limit).map(|tracked| tracked.record.clone()).collect()
    }

    pub fn followed(&self) -> OrchestratorView {
        let (changed, view) = {
            let mut follower = lock(&self.follower);
            (follower.refresh(self.store.home(), true), follower.shown())
        };
        if changed {
            self.broadcast(&BridgeMsg::Orchestrator(view.clone()));
        }
        view
    }

    pub fn agent_view(&self, id: AgentId) -> Option<AgentView> {
        self.inner().agents.get(&id).map(Tracked::view)
    }

    pub fn agent_views(&self) -> Vec<AgentView> {
        self.inner().agents.values().map(Tracked::view).collect()
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn launcher(&self) -> Arc<Launcher> {
        Arc::clone(&lock(&self.tools).launcher)
    }

    pub fn reconfigure(&self, config: Config) -> io::Result<()> {
        let launcher = self.launcher().reconfigured(config)?;
        *lock(&self.tools) = Tools::new(launcher);
        self.nudge();
        Ok(())
    }

    pub fn recheck_kinds(&self) {
        let launcher = self.launcher();
        let kinds = launch::installed_kinds(launcher.config());
        {
            let mut tools = lock(&self.tools);
            if Arc::ptr_eq(&tools.launcher, &launcher) {
                tools.kinds = kinds;
            }
        }
        self.nudge();
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn kinds(&self) -> Vec<AgentKind> {
        lock(&self.tools).kinds.clone()
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        lock(&self.inner)
    }

    pub fn join(self: &Arc<Self>, tx: Sender<Event>) -> u64 {
        let mut inner = self.inner();
        inner.next_phone += 1;
        let id = inner.next_phone;
        if let Some(overview) = inner.published.clone() {
            let _ = tx.send(Event::Broadcast(Arc::new(encode(&stamped(overview)))));
        }
        if let Some(entries) = inner.usage.clone() {
            let _ = tx.send(Event::Broadcast(Arc::new(encode(&BridgeMsg::Usage { entries }))));
        }
        inner.phones.insert(id, tx);
        inner.due = true;
        self.start_watching(&mut inner);
        drop(inner);
        self.wake.notify_all();
        id
    }

    fn start_watching(self: &Arc<Self>, inner: &mut Inner) {
        if inner.watching {
            return;
        }
        inner.watching = true;
        let hub = Arc::clone(self);
        let spawned = thread::Builder::new().name("orkai-pwa-watch".into()).spawn(move || hub.watch());
        if spawned.is_err() {
            inner.watching = false;
        }
    }

    fn keep_watching(self: &Arc<Self>) {
        let mut inner = self.inner();
        inner.due = true;
        self.start_watching(&mut inner);
    }

    pub fn drains_queues(&self) -> bool {
        self.orchestrator.get().is_some() || !relay::desktop_present(self.store.home())
    }

    pub fn draining(&self) -> Draining<'_> {
        self.inner().draining += 1;
        Draining(self)
    }

    pub fn input_at(&self, id: AgentId) -> u64 {
        self.inner().agents.get(&id).and_then(|tracked| tracked.status.as_ref()).map_or(0, |status| status.input_at_ms)
    }

    pub fn queue_holds(&self, id: AgentId, since: u64) -> bool {
        let inner = self.inner();
        inner.drained.get(&id) == Some(&since)
            || inner.agents.get(&id).is_some_and(|tracked| tracked.drainable() && !tracked.queue.is_empty())
    }

    fn retry_drain(&self, id: AgentId, since: u64) {
        let mut inner = self.inner();
        if inner.drained.get(&id) == Some(&since) {
            inner.drained.remove(&id);
        }
    }

    pub fn resume_queues(self: &Arc<Self>) {
        if !self.drains_queues() || !self.store.any_queued() {
            return;
        }
        let mut inner = self.inner();
        if inner.watching {
            return;
        }
        inner.holding = true;
        inner.due = true;
        self.start_watching(&mut inner);
    }

    pub fn set_queue(&self, id: AgentId, queue: Queue) {
        let mut inner = self.inner();
        if let Some(tracked) = inner.agents.get_mut(&id) {
            tracked.queue = queue;
            inner.due = true;
        }
        drop(inner);
        self.wake.notify_all();
    }

    pub fn leave(&self, id: u64) {
        let mut inner = self.inner();
        inner.phones.remove(&id);
        inner.devices.remove(&id);
        drop(inner);
        lock(&self.searches).forget(id);
        self.wake.notify_all();
    }

    pub fn describe(&self, id: u64, device: Device) {
        let mut inner = self.inner();
        if inner.phones.contains_key(&id) {
            inner.devices.insert(id, Device { id, ..device });
        }
    }

    pub fn refine(
        &self,
        id: u64,
        model: Option<String>,
        os_version: Option<String>,
        standalone: bool,
        client: Option<String>,
    ) {
        let mut inner = self.inner();
        let client = client.as_deref().and_then(device_text);
        if client.is_some() {
            let stale: Vec<u64> = inner
                .devices
                .values()
                .filter(|device| device.id != id && device.client == client)
                .map(|device| device.id)
                .collect();
            for old in stale {
                inner.phones.remove(&old);
                inner.devices.remove(&old);
            }
        }
        if let Some(device) = inner.devices.get_mut(&id) {
            device.model = model.as_deref().and_then(device_text);
            device.os_version = os_version.as_deref().and_then(device_text);
            device.standalone = standalone;
            device.client = client;
        }
        drop(inner);
        self.wake.notify_all();
    }

    pub fn devices(&self) -> Vec<Device> {
        let inner = self.inner();
        inner.devices.values().filter(|device| inner.phones.contains_key(&device.id)).cloned().collect()
    }

    pub fn phones(&self) -> usize {
        self.inner().phones.len()
    }

    pub(crate) fn has_phone(&self, id: u64) -> bool {
        self.inner().phones.contains_key(&id)
    }

    pub fn nudge(&self) {
        self.inner().due = true;
        self.wake.notify_all();
    }

    pub fn record(&self, id: AgentId) -> Option<AgentRecord> {
        self.inner().agents.get(&id).map(|tracked| tracked.record.clone())
    }

    pub fn state(&self, id: AgentId) -> Option<AgentState> {
        self.inner().agents.get(&id).map(Tracked::state)
    }

    pub fn plan_warn(&self) -> u8 {
        self.launcher().config().plan_warn_percent
    }

    pub fn handoff_choices(&self, from: AgentKind) -> Vec<Choice> {
        let kinds = self.kinds();
        let threshold = self.plan_warn();
        handoff::choices(from, &kinds, &self.inner().limits, threshold, now_ms())
    }

    pub fn claim_continuation(&self, id: AgentId) -> bool {
        self.inner().continuing.insert(id)
    }

    pub fn try_relaunch(self: &Arc<Self>, id: AgentId) -> Option<Relaunch> {
        self.inner().relaunching.insert(id).then(|| Relaunch { hub: Arc::clone(self), id })
    }

    pub fn race_members(&self, id: AgentId) -> Vec<AgentRecord> {
        let inner = self.inner();
        let Some(record) = inner.agents.get(&id).map(|tracked| &tracked.record) else { return Vec::new() };
        let Some(race) = record.race else { return Vec::new() };
        inner
            .agents
            .values()
            .map(|tracked| &tracked.record)
            .filter(|other| other.race == Some(race) && other.worktree.is_some())
            .cloned()
            .collect()
    }

    pub fn child_pid(&self, id: AgentId) -> Option<u32> {
        self.inner().agents.get(&id).filter(|tracked| !tracked.is_dead()).and_then(|tracked| tracked.child_pid)
    }

    pub fn sight(&self, id: AgentId) -> Option<Sight> {
        self.inner().agents.get(&id).map(|tracked| tracked.sighting().1)
    }

    pub fn live_status(&self, id: AgentId) -> Option<StatusReport> {
        self.inner().agents.get(&id).filter(|tracked| !tracked.is_dead()).and_then(|tracked| tracked.status.clone())
    }

    pub fn worktrees(&self) -> Vec<(AgentId, String, Worktree)> {
        self.inner()
            .agents
            .values()
            .filter_map(|tracked| {
                tracked
                    .record
                    .worktree
                    .clone()
                    .map(|worktree| (tracked.record.id, tracked.record.name.clone(), worktree))
            })
            .collect()
    }

    pub fn lost(&self) -> Vec<AgentRecord> {
        self.inner()
            .agents
            .values()
            .filter(|tracked| matches!(tracked.link, Link::Lost(_)))
            .map(|tracked| tracked.record.clone())
            .collect()
    }

    pub fn lost_in(&self, session: &str) -> Vec<AgentRecord> {
        self.lost().into_iter().filter(|record| record.session == session).collect()
    }

    pub fn settled(&self) -> bool {
        let inner = self.inner();
        inner.published.is_some()
            && inner.agents.values().all(|tracked| !matches!(tracked.link, Link::Pending | Link::Connecting))
    }

    pub fn name_taken(&self, session: &str, name: &str) -> bool {
        self.inner().agents.values().any(|tracked| tracked.record.session == session && tracked.record.name == name)
    }

    pub fn send(&self, id: AgentId, message: &ClientMsg) -> io::Result<()> {
        let live = self.inner().agents.get(&id).and_then(|tracked| match &tracked.link {
            Link::Live(conn) => Some(Arc::clone(conn)),
            _ => None,
        });
        match live {
            Some(conn) => conn.send(message),
            None => {
                let runtime = self
                    .store
                    .read_runtime(id)?
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "the agent is not running"))?;
                client::deliver(&runtime, message)
            }
        }
    }

    pub fn broadcast(&self, message: &BridgeMsg) {
        let bytes = Arc::new(encode(message));
        self.inner().phones.retain(|_, tx| tx.send(Event::Broadcast(Arc::clone(&bytes))).is_ok());
    }

    fn watch(self: Arc<Self>) {
        let mut rescanned: Option<Instant> = None;
        loop {
            let watched = {
                let mut inner = self.inner();
                let waiting = inner.agents.values().any(|tracked| !tracked.queue.is_empty() && tracked.drainable());
                let kept = self.serving.load(Ordering::SeqCst)
                    || inner.holding
                    || inner.draining > 0
                    || (waiting && self.drains_queues());
                if inner.phones.is_empty() && !kept {
                    inner.watching = false;
                    inner.agents.clear();
                    inner.published = None;
                    return;
                }
                !inner.phones.is_empty()
            };
            let due = std::mem::take(&mut self.inner().due);
            let rescan = due || rescanned.is_none_or(|at| at.elapsed() >= RESCAN_EVERY);
            if rescan {
                self.rescan();
                rescanned = Some(Instant::now());
            }
            self.publish();
            self.orchestrate(rescan);
            self.drain_queues();
            self.inner().holding = false;
            self.refresh_usage();
            self.refresh_checks();
            self.continue_exhausted();
            self.run_routines();
            self.settle_chats();
            self.settle_groups();
            self.run_trash();
            self.refresh_config();
            self.refresh_scan();
            self.refresh_tokens();
            let inner = self.inner();
            let _ = self
                .wake
                .wait_timeout_while(inner, WATCH_EVERY, |inner| !inner.due && inner.phones.is_empty() != watched);
        }
    }

    fn orchestrate(self: &Arc<Self>, rescanned: bool) {
        let Some(orchestrator) = self.orchestrator.get() else { return self.follow(rescanned) };
        if !orchestrator.is_awake() {
            return;
        }
        orchestrator.relay(self, rescanned);
        if !orchestrator.is_enabled() {
            return;
        }
        let seen: Vec<Sighting> = self.inner().agents.values().map(Tracked::sighting).collect();
        orchestrator.observe(self, &seen);
    }

    fn drain_queues(self: &Arc<Self>) {
        if !self.drains_queues() {
            return;
        }
        let now = now_ms();
        let due: Vec<(AgentId, u64)> = {
            let mut inner = self.inner();
            let Inner { agents, drained, .. } = &mut *inner;
            let due: Vec<(AgentId, u64)> = agents
                .values()
                .filter_map(|tracked| {
                    let (id, sight) = tracked.sighting();
                    let input_at = tracked.status.as_ref().map_or(0, |status| status.input_at_ms);
                    queue::due(sight, now, drained.get(&id).copied(), !tracked.queue.is_empty(), input_at)
                        .map(|since| (id, since))
                })
                .collect();
            drained.extend(due.iter().copied());
            due
        };
        for (id, since) in due {
            let hub = Arc::clone(self);
            crate::pwa::actions::spawn("orkai-queue-drain", move || {
                if let Err(problem) = queue::drain(&hub, id, since) {
                    if problem != queue::RETRY {
                        thread::sleep(DRAIN_BACKOFF);
                    }
                    hub.retry_drain(id, since);
                }
            });
        }
    }

    fn continue_exhausted(self: &Arc<Self>) {
        if !self.launcher().config().plan_auto_continue || !self.drains_queues() {
            return;
        }
        let now = now_ms();
        let exhausted: Vec<(AgentId, AgentKind)> = {
            let inner = self.inner();
            inner
                .agents
                .values()
                .filter(|tracked| {
                    !inner.continuing.contains(&tracked.record.id)
                        && handoff::exhausted(
                            &tracked.record,
                            tracked.state(),
                            tracked.status.as_ref().map_or(0, |status| status.state_since_ms),
                            inner.limits.get(&tracked.record.kind),
                            now,
                        )
                })
                .map(|tracked| (tracked.record.id, tracked.record.kind))
                .collect()
        };
        for (id, kind) in exhausted {
            if self.handoff_choices(kind).is_empty() || !self.claim_continuation(id) {
                continue;
            }
            let hub = Arc::clone(self);
            crate::pwa::actions::spawn("orkai-pwa-handoff", move || {
                let (tx, heard) = std::sync::mpsc::channel();
                crate::pwa::actions::continue_agent(&hub, id, None, &tx);
                drop(tx);
                for event in heard {
                    if let Event::Reply(message) = event {
                        hub.broadcast(&message);
                    }
                }
            });
        }
    }

    fn follow(&self, rescanned: bool) {
        let changed = {
            let mut follower = lock(&self.follower);
            follower.refresh(self.store.home(), rescanned).then(|| follower.shown())
        };
        if let Some(view) = changed {
            self.broadcast(&BridgeMsg::Orchestrator(view));
        }
    }

    fn rescan(self: &Arc<Self>) {
        let Ok(records) = self.store.list_agents() else { return };
        let sessions = self.store.peek_sessions_with(&records).map(|(sessions, _)| sessions).unwrap_or_default();
        let ui = self.store.load_ui();
        if let Some(orchestrator) = self.orchestrator.get() {
            orchestrator.set_relaying(ui.pwa || self.serving.load(Ordering::SeqCst));
        }
        let unsettled: Vec<AgentId> = {
            let inner = self.inner();
            records
                .iter()
                .filter(|record| {
                    inner.agents.get(&record.id).is_none_or(|t| !matches!(t.link, Link::Live(_) | Link::Connecting))
                })
                .map(|record| record.id)
                .collect()
        };
        let checks: BTreeMap<AgentId, Check> = unsettled
            .into_iter()
            .map(|id| {
                let check = match (self.store.read_exit(id), self.store.read_runtime(id)) {
                    (Ok(Some(exit)), _) => Check::Exited(exit),
                    (_, Ok(Some(runtime))) => Check::Running(runtime),
                    _ => Check::Absent,
                };
                (id, check)
            })
            .collect();
        let mut queues: BTreeMap<AgentId, Queue> =
            records.iter().map(|record| (record.id, self.store.read_queue(record.id).unwrap_or_default())).collect();
        let now = now_ms();
        let mut connect = Vec::new();
        {
            let mut inner = self.inner();
            inner.sessions = sessions;
            inner.ui = ui;
            let ids: HashSet<AgentId> = records.iter().map(|record| record.id).collect();
            inner.agents.retain(|id, _| ids.contains(id));
            inner.drained.retain(|id, _| ids.contains(id));
            inner.continuing.retain(|id| ids.contains(id));
            for record in records {
                let id = record.id;
                let fresh = now.saturating_sub(record.created_at_ms) < FRESH_RECORD_MS;
                let tracked = inner.agents.entry(id).or_insert_with(|| Tracked {
                    record: record.clone(),
                    link: Link::Pending,
                    status: None,
                    generation: 0,
                    changes: None,
                    subagents: Vec::new(),
                    model: None,
                    launch_model: None,
                    child_pid: None,
                    queue: Queue::default(),
                    pr_status: None,
                });
                tracked.record = record;
                tracked.queue = queues.remove(&id).unwrap_or_default();
                match checks.get(&id) {
                    None => {}
                    Some(Check::Exited(exit)) => tracked.link = Link::Exited(exit.clone()),
                    Some(Check::Running(runtime)) if !matches!(tracked.link, Link::Lost(Some(failed)) if failed == runtime.started_at_ms) =>
                    {
                        if tracked.status.as_ref().is_some_and(|old| old.started_at_ms != runtime.started_at_ms) {
                            tracked.status = None;
                        }
                        tracked.generation += 1;
                        tracked.link = Link::Connecting;
                        connect.push((id, tracked.generation, runtime.clone()));
                    }
                    Some(Check::Running(_)) => {}
                    Some(Check::Absent) => {
                        tracked.status = None;
                        if fresh {
                            tracked.link = Link::Pending;
                        } else if !matches!(tracked.link, Link::Lost(_)) {
                            tracked.link = Link::Lost(None);
                        }
                    }
                }
            }
        }
        for (id, generation, runtime) in connect {
            let hub = Arc::clone(self);
            let _ =
                thread::Builder::new().name("orkai-pwa-link".into()).spawn(move || hub.link(id, generation, &runtime));
        }
    }

    fn link(self: Arc<Self>, id: AgentId, generation: u64, runtime: &RuntimeInfo) {
        let result = client::connect(runtime);
        let launch_model = self.store.read_launch(id).ok().flatten().and_then(|spec| launch::launch_model(&spec));
        let mut inner = self.inner();
        let Some(tracked) = inner.agents.get_mut(&id).filter(|tracked| tracked.generation == generation) else {
            return;
        };
        match result {
            Ok((conn, reader, _)) => {
                tracked.link = Link::Live(Arc::new(conn));
                tracked.launch_model = launch_model;
                tracked.child_pid = runtime.child_pid;
                drop(inner);
                let hub = Arc::clone(&self);
                let _ = client::spawn_reader(reader, move |message| hub.on_holder(id, generation, message));
            }
            Err(err) => {
                let slow = matches!(err.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock);
                tracked.link =
                    if slow && tracked.launching() { Link::Pending } else { Link::Lost(Some(runtime.started_at_ms)) };
                inner.due = true;
                drop(inner);
                self.wake.notify_all();
            }
        }
    }

    fn on_holder(&self, id: AgentId, generation: u64, message: Option<HolderMsg>) -> bool {
        let mut inner = self.inner();
        let Some(tracked) = inner.agents.get_mut(&id).filter(|tracked| tracked.generation == generation) else {
            return false;
        };
        let keep = match message {
            Some(HolderMsg::Status(status)) => {
                let changed = tracked.status.as_ref().is_none_or(|old| old.state != status.state);
                tracked.status = Some(status);
                if changed {
                    inner.due = true;
                }
                true
            }
            Some(HolderMsg::Exited(info)) => {
                tracked.link = Link::Exited(info);
                inner.due = true;
                true
            }
            Some(_) => true,
            None => {
                if !matches!(tracked.link, Link::Exited(_)) {
                    tracked.link = Link::Pending;
                }
                inner.due = true;
                false
            }
        };
        let notify = inner.due;
        drop(inner);
        if notify {
            self.wake.notify_all();
        }
        keep
    }

    fn overview(&self, inner: &Inner) -> Overview {
        let mut tracked: Vec<&Tracked> = inner.agents.values().collect();
        tracked.sort_by_key(|t| Reverse(t.record.last_used_ms(t.status.as_ref())));
        let mut agents: Vec<AgentView> = tracked.into_iter().map(Tracked::view).collect();
        let (links, routines) = {
            let mut remembered = lock(&self.bots);
            remembered.refresh(self.store.home());
            let list = remembered.bots.bots();
            (remembered.bots.links(), list.iter().map(Bot::summary).collect())
        };
        for agent in &mut agents {
            agent.routine = links.get(&agent.id).map(|(id, result)| RoutineLink { id: *id, result: *result });
        }
        let sessions = inner
            .sessions
            .iter()
            .map(|session| SessionView {
                name: session.name.clone(),
                agents: agents.iter().filter(|a| a.session == session.name && a.state != AgentState::Exited).count(),
            })
            .collect();
        let home = crate::paths::user_home();
        let shown = |path: &std::path::Path| display_path(path, home.as_deref());
        let ui = &inner.ui;
        let session = if inner.sessions.iter().any(|session| session.name == ui.session) {
            ui.session.clone()
        } else {
            inner.sessions.first().map_or_else(|| ui.session.clone(), |session| session.name.clone())
        };
        let (mutes, now) = (self.mutes(), now_ms());
        let shares = plan_shares(inner, now);
        for agent in &mut agents {
            if let (Some(view), Some(share)) = (agent.tokens.as_mut(), shares.get(&agent.id)) {
                view.plan_share = Some(*share);
            }
        }
        Overview {
            host: self.host.clone(),
            now: 0,
            where_dir: ui
                .session_dirs
                .get(&session)
                .or(ui.where_dir.as_ref())
                .map(|dir| shown(dir))
                .unwrap_or_default(),
            session,
            sessions,
            agents,
            dirs: ui.session_dirs.iter().map(|(session, dir)| (session.clone(), shown(dir))).collect(),
            worktree: ui.worktree,
            kinds: self.kinds(),
            mutes: mutes.active(now),
            focus: mutes.focus(now),
            views: self.views().views().to_vec(),
            routines,
            profiles: self.profiles().profiles().iter().map(Profile::summary).collect(),
            trash: self.trash_count(),
            routine_alerts: lock(&self.raised).list.clone(),
            plan_warn: self.plan_warn(),
            handoff: self.handoff_views(inner),
        }
    }

    fn handoff_views(&self, inner: &Inner) -> BTreeMap<AgentKind, Vec<HandoffView>> {
        let kinds = self.kinds();
        let threshold = self.plan_warn();
        let now = now_ms();
        kinds
            .iter()
            .filter(|kind| kind.is_ai())
            .map(|kind| {
                let choices = handoff::choices(*kind, &kinds, &inner.limits, threshold, now)
                    .into_iter()
                    .map(|choice| HandoffView { kind: choice.kind, used: choice.used.map(|used| used.round() as u8) })
                    .collect();
                (*kind, choices)
            })
            .collect()
    }

    pub fn snapshot(self: &Arc<Self>) -> Overview {
        self.rescan();
        let deadline = Instant::now() + SNAPSHOT_SETTLE;
        while Instant::now() < deadline && self.inner().agents.values().any(Tracked::settling) {
            thread::sleep(SNAPSHOT_POLL);
        }
        let inner = self.inner();
        Overview { now: now_ms(), ..self.overview(&inner) }
    }

    fn publish(&self) {
        let overview = {
            let mut inner = self.inner();
            if inner.published.is_none() && inner.agents.values().any(Tracked::attaching) {
                return;
            }
            let overview = self.overview(&inner);
            if inner.published.as_ref() == Some(&overview) {
                return;
            }
            inner.published = Some(overview.clone());
            overview
        };
        self.broadcast(&stamped(overview));
    }

    fn refresh_scan(self: &Arc<Self>) {
        let (targets, parents) = {
            let mut inner = self.inner();
            if inner.scan_busy || inner.scan_at.is_some_and(|at| at.elapsed() < SCAN_EVERY) {
                return;
            }
            inner.scan_busy = true;
            let targets: Vec<(AgentId, Worktree)> = inner
                .agents
                .values()
                .filter_map(|tracked| tracked.record.worktree.clone().map(|worktree| (tracked.record.id, worktree)))
                .collect();
            let parents: Vec<subagents::Parent> = inner.agents.values().filter_map(Tracked::parent).collect();
            (targets, parents)
        };
        let hub = Arc::clone(self);
        let spawned = thread::Builder::new().name("orkai-pwa-scan".into()).spawn(move || {
            let (changes, mut found, mut models) = {
                let mut scanners = lock(&hub.scanners);
                let now = now_ms();
                let changes = scanners.changes.scan(&targets, now);
                let found = scanners.subagents.scan(&parents, now);
                let models = scanners.subagents.models(&parents);
                (changes, found, models)
            };
            let mut inner = hub.inner();
            for tracked in inner.agents.values_mut() {
                let id = tracked.record.id;
                if let Some(changed) = changes.get(&id) {
                    tracked.changes = Some(changed.clone());
                }
                tracked.subagents = found.remove(&id).unwrap_or_default();
                tracked.model = models.remove(&id);
            }
            inner.scan_busy = false;
            inner.scan_at = Some(Instant::now());
            inner.due = true;
            drop(inner);
            hub.wake.notify_all();
        });
        if spawned.is_err() {
            self.inner().scan_busy = false;
        }
    }

    pub fn check_pull_requests_now(&self) {
        let mut inner = self.inner();
        inner.checks_at = None;
        inner.due = true;
        drop(inner);
        self.wake.notify_all();
    }

    pub fn runner(&self) -> Arc<dyn Runner> {
        Arc::clone(&self.runner)
    }

    fn refresh_checks(self: &Arc<Self>) {
        let targets: Vec<(AgentId, PathBuf, u64)> = {
            let mut inner = self.inner();
            if inner.checks_busy || inner.checks_at.is_some_and(|at| at.elapsed() < pullrequest::CHECKS_EVERY) {
                return;
            }
            inner.checks_at = Some(Instant::now());
            let open: Vec<(AgentId, (PathBuf, u64))> = inner
                .agents
                .values()
                .filter_map(|tracked| Some((tracked.record.id, (tracked.pr_dir(), tracked.pr_polled()?))))
                .collect();
            let targets: Vec<(AgentId, PathBuf, u64)> =
                pullrequest::batch(open, inner.checks_after, pullrequest::MAX_POLLED)
                    .into_iter()
                    .map(|(id, (dir, number))| (id, dir, number))
                    .collect();
            let Some((last, _, _)) = targets.last() else { return };
            inner.checks_after = *last;
            inner.checks_busy = true;
            targets
        };
        let hub = Arc::clone(self);
        let spawned = thread::Builder::new().name("orkai-pwa-checks".into()).spawn(move || {
            let mut found: Vec<(AgentId, Status)> = Vec::new();
            for (id, dir, number) in targets {
                match pullrequest::status(hub.runner.as_ref(), &dir, number) {
                    Ok(status) => found.push((id, status)),
                    Err(Problem::Missing | Problem::SignedOut) => break,
                    Err(Problem::Failed(_)) => {}
                }
            }
            let mut inner = hub.inner();
            let mut changed = false;
            for (id, status) in found {
                if let Some(tracked) = inner.agents.get_mut(&id)
                    && tracked.pr_status.as_ref() != Some(&status)
                {
                    tracked.pr_status = Some(status);
                    changed = true;
                }
            }
            inner.checks_busy = false;
            inner.due |= changed;
            drop(inner);
            hub.wake.notify_all();
        });
        if spawned.is_err() {
            self.inner().checks_busy = false;
        }
    }

    pub fn consumption(&self) -> Breakdown {
        let inner = self.inner();
        let projects: Vec<(String, &Tracked)> =
            inner.agents.values().map(|tracked| (project_label(tracked.record.project_dir()), tracked)).collect();
        let sources: Vec<Source> = projects
            .iter()
            .map(|(project, tracked)| Source {
                id: tracked.record.id,
                name: &tracked.record.name,
                kind: tracked.record.kind,
                project,
                tokens: &tracked.record.tokens,
            })
            .collect();
        let now = now_ms();
        tokens::breakdown(&sources, now, local_offset_ms(now))
    }

    fn spend_who(&self, record: &AgentRecord) -> spend::Who {
        spend::who_of(record, &self.host)
    }

    pub(crate) fn settle_spend(&self, record: &AgentRecord) {
        let (claude, codex) = {
            let scanners = lock(&self.scanners);
            (scanners.claude_home.clone(), scanners.codex_home.clone())
        };
        let mut who = self.spend_who(record);
        who.bot = {
            let mut remembered = lock(&self.bots);
            remembered.refresh(self.store.home());
            remembered.bots.links().get(&record.id).map(|(bot, _)| bot.to_string())
        };
        spend::settle(&self.store, record, &who, claude.as_deref(), codex.as_deref());
    }

    fn refresh_tokens(self: &Arc<Self>) {
        let now = now_ms();
        let targets: Vec<(AgentId, AgentRecord)> = {
            let mut inner = self.inner();
            if inner.tokens_busy || inner.tokens_at.is_some_and(|at| at.elapsed() < TOKENS_EVERY) {
                return;
            }
            inner.tokens_at = Some(Instant::now());
            let mut live: Vec<&Tracked> = inner
                .agents
                .values()
                .filter(|tracked| tokens::supports(tracked.record.kind) && tracked.record.conversation_id.is_some())
                .filter(|tracked| {
                    !tracked.is_dead()
                        || now.saturating_sub(tracked.record.last_used_ms(tracked.status.as_ref())) < TOKENS_RECENT_MS
                })
                .collect();
            live.sort_by_key(|tracked| Reverse(tracked.record.last_used_ms(tracked.status.as_ref())));
            live.truncate(MAX_TOKEN_READS);
            let targets: Vec<(AgentId, AgentRecord)> =
                live.into_iter().map(|tracked| (tracked.record.id, tracked.record.clone())).collect();
            if !targets.is_empty() {
                inner.tokens_busy = true;
            }
            targets
        };
        self.backfill_spend();
        if targets.is_empty() {
            return;
        }
        let hub = Arc::clone(self);
        let spawned = thread::Builder::new().name("orkai-pwa-tokens".into()).spawn(move || {
            let (claude, codex) = {
                let scanners = lock(&hub.scanners);
                (scanners.claude_home.clone(), scanners.codex_home.clone())
            };
            let mut read: Vec<(AgentId, spend::Reading, spend::Who)> = Vec::new();
            for (id, record) in targets {
                if let Some(reading) = spend::read_agent(&hub.store, &record, claude.as_deref(), codex.as_deref()) {
                    read.push((id, reading, hub.spend_who(&record)));
                }
            }
            let links = if read.iter().any(|(_, reading, _)| !reading.usages.is_empty()) {
                let mut remembered = lock(&hub.bots);
                remembered.refresh(hub.store.home());
                remembered.bots.links()
            } else {
                HashMap::new()
            };
            let mut saved: Vec<(AgentId, Tokens)> = Vec::new();
            for (id, reading, mut who) in read {
                who.bot = links.get(&id).map(|(bot, _)| bot.to_string());
                if spend::persist(&hub.store, &who, &reading) {
                    saved.push((id, reading.next));
                }
            }
            let mut inner = hub.inner();
            let changed = !saved.is_empty();
            for (id, next) in saved {
                if let Some(tracked) = inner.agents.get_mut(&id) {
                    tracked.record.tokens = next;
                }
            }
            inner.tokens_busy = false;
            inner.due |= changed;
            drop(inner);
            hub.wake.notify_all();
        });
        if spawned.is_err() {
            self.inner().tokens_busy = false;
        }
    }

    fn backfill_spend(&self) {
        let _ = spend::backfill_stored(&self.store, &self.host);
    }

    fn refresh_usage(self: &Arc<Self>) {
        {
            let mut inner = self.inner();
            if inner.usage_busy || inner.usage_at.is_some_and(|at| at.elapsed() < usage::REFRESH_EVERY) {
                return;
            }
            inner.usage_busy = true;
        }
        let hub = Arc::clone(self);
        let _ = thread::Builder::new().name("orkai-pwa-usage".into()).spawn(move || {
            let entries = hub.fetch_usage();
            hub.inner().usage_busy = false;
            hub.broadcast(&BridgeMsg::Usage { entries });
        });
    }

    pub fn fetch_usage(&self) -> Vec<UsageEntry> {
        let launcher = self.launcher();
        let config = launcher.config();
        let results: Vec<_> = thread::scope(|scope| {
            let fetches: Vec<_> =
                usage::PROVIDERS.iter().map(|kind| (*kind, scope.spawn(move || usage::fetch(*kind, config)))).collect();
            fetches.into_iter().filter_map(|(kind, fetch)| fetch.join().ok().map(|result| (kind, result))).collect()
        });
        let mut inner = self.inner();
        let now = now_ms();
        let entries: Vec<UsageEntry> = results
            .into_iter()
            .filter_map(|(kind, result)| {
                let usage = inner.limits.entry(kind).or_default();
                usage.apply(result, now);
                usage_entry(kind, usage)
            })
            .collect();
        inner.usage = Some(entries.clone());
        inner.usage_at = Some(Instant::now());
        entries
    }
}

fn stamped(overview: Overview) -> BridgeMsg {
    BridgeMsg::State(Overview { now: now_ms(), ..overview })
}

pub fn encode(message: &BridgeMsg) -> Vec<u8> {
    serde_json::to_vec(message).unwrap_or_default()
}

fn plan_shares(inner: &Inner, now: u64) -> BTreeMap<AgentId, u8> {
    let mut shares = BTreeMap::new();
    for entry in inner.usage.iter().flatten() {
        let Some(window) = entry.windows.iter().find(|window| window.label == USAGE_SESSION_LABEL) else { continue };
        let Some(resets_at) = window.resets_at.filter(|at| *at > now) else { continue };
        let from = resets_at.saturating_sub(tokens::SESSION_WINDOW_MS);
        let spent: Vec<(AgentId, u64)> = inner
            .agents
            .values()
            .filter(|tracked| tracked.record.kind == entry.kind)
            .map(|tracked| (tracked.record.id, tracked.record.tokens.fresh_since(from)))
            .collect();
        let observed = spent.iter().fold(0u64, |sum, (_, own)| sum.saturating_add(*own));
        for (id, own) in spent {
            if let Some(share) = tokens::plan_share(window.used, own, observed) {
                shares.insert(id, share);
            }
        }
    }
    shares
}

pub fn usage_entry(kind: AgentKind, usage: &Usage) -> Option<UsageEntry> {
    if !usage.is_signed_in() {
        return None;
    }
    let Some(limits) = usage.limits else {
        return Some(UsageEntry {
            kind,
            windows: Vec::new(),
            credits: None,
            problem: usage.problem.map(|problem| problem.label().to_string()),
        });
    };
    let windows = [
        (USAGE_SESSION_LABEL, limits.session),
        (USAGE_WEEKLY_LABEL, limits.weekly),
        (USAGE_MONTHLY_LABEL, limits.monthly),
    ]
    .into_iter()
    .filter_map(|(label, window)| {
        window.map(|w| UsageWindow { label: label.to_string(), used: w.used_percent, resets_at: w.resets_at_ms })
    })
    .collect();
    Some(UsageEntry { kind, windows, credits: limits.credits, problem: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TestState;
    use crate::usage::{Limits, Problem, Window};

    #[test]
    fn after_a_reboot_the_hub_settles_with_the_interrupted_agents_and_not_the_finished_ones() {
        use crate::model::{ExitInfo, NewAgent, RuntimeInfo};
        use crate::protocol::PROTOCOL_VERSION;

        let dir = std::env::temp_dir().join(format!("orkai-hub-settle-{}-{}", std::process::id(), now_ms()));
        let store = Store::open(Home::at(dir.join("home"))).unwrap();
        let agent = |name: &str, session: &str| {
            let draft = NewAgent {
                session: session.into(),
                name: name.into(),
                kind: AgentKind::Terminal,
                cwd: dir.clone(),
                task: String::new(),
            };
            store.create_session(session).ok();
            let mut record = store.create_agent(draft).unwrap();
            record.created_at_ms = 1;
            store.save_agent(&record).unwrap();
            record
        };
        let interrupted = agent("interrupted", "default");
        let finished = agent("finished", "other");
        let dead_port =
            std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        let runtime = RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port: dead_port,
            token: "gone".into(),
            started_at_ms: now_ms(),
            protocol: PROTOCOL_VERSION,
            version: "test".into(),
            exe: None,
        };
        crate::fsutil::write_json_atomic(&store.home().runtime_file(interrupted.id), &runtime).unwrap();
        let exit = ExitInfo { code: Some(0), error: None, at_ms: now_ms() };
        crate::fsutil::write_json_atomic(&store.home().exit_file(finished.id), &exit).unwrap();

        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        assert!(!hub.settled(), "nothing is settled before the first scan");
        let (tx, _rx) = std::sync::mpsc::channel();
        hub.join(tx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !hub.settled() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(hub.settled());
        let lost: Vec<AgentId> = hub.lost().iter().map(|record| record.id).collect();
        assert_eq!(lost, [interrupted.id]);
        assert_eq!(hub.lost_in("default").len(), 1);
        assert!(hub.lost_in("other").is_empty(), "a finished agent is not recovered");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tracked_with_status(nested: Option<crate::model::NestedAgent>) -> Tracked {
        let record = AgentRecord {
            id: 1,
            session: "default".into(),
            name: "a".into(),
            kind: AgentKind::Claude,
            cwd: "/work".into(),
            task: String::new(),
            created_at_ms: 0,
            conversation_id: None,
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
        };
        let status = StatusReport {
            state: AgentState::Working,
            state_since_ms: 0,
            turn_started_ms: None,
            last_turn_ms: None,
            started_at_ms: 0,
            title: String::new(),
            activity: String::new(),
            rows: 24,
            cols: 80,
            exit: None,
            nested,
            viewers: None,
            test: None,
            input_at_ms: 0,
        };
        Tracked {
            record,
            link: Link::Pending,
            status: Some(status),
            generation: 0,
            changes: None,
            subagents: Vec::new(),
            model: None,
            launch_model: None,
            child_pid: None,
            queue: Queue::default(),
            pr_status: None,
        }
    }

    #[test]
    fn an_agent_shows_the_model_its_session_reports_before_the_one_it_was_launched_with() {
        let mut tracked = tracked_with_status(None);
        assert_eq!(tracked.view().model, None, "nothing known means nothing shown");
        tracked.launch_model = Some("opus".into());
        assert_eq!(tracked.view().model.as_deref(), Some("opus"));
        tracked.model = Some("claude-sonnet-4-5".into());
        assert_eq!(tracked.view().model.as_deref(), Some("claude-sonnet-4-5"), "/model wins over the launch");
        tracked.link = Link::Lost(None);
        assert_eq!(tracked.view().model, None, "a dead agent runs no model");
    }

    #[test]
    fn a_tool_started_by_hand_in_a_terminal_never_takes_the_launch_model() {
        let nested = crate::model::NestedAgent {
            kind: AgentKind::Claude,
            pid: 2,
            conversation_id: None,
            cwd: None,
            since_ms: 0,
        };
        let mut tracked = tracked_with_status(Some(nested));
        tracked.launch_model = Some("opus".into());
        assert_eq!(tracked.view().model, None);
        tracked.model = Some("claude-opus-5-5".into());
        assert_eq!(tracked.view().model.as_deref(), Some("claude-opus-5-5"));
    }

    fn running_subagent() -> Subagent {
        Subagent {
            id: "a1".into(),
            role: "general-purpose".into(),
            description: "run the e2e suite".into(),
            activity: "Bash · cargo test".into(),
            started_at_ms: 0,
        }
    }

    #[test]
    fn an_agent_whose_subagents_still_run_is_shown_working_after_its_turn() {
        let mut tracked = tracked_with_status(None);
        for state in [AgentState::Done, AgentState::Idle] {
            tracked.status.as_mut().unwrap().state = state;
            tracked.subagents = vec![running_subagent()];
            assert_eq!(tracked.view().state, AgentState::Working, "{state:?} with a subagent running");
            assert_eq!(tracked.state(), state, "the holder's own state is kept for the subagent scan");
            tracked.subagents.clear();
            assert_eq!(tracked.view().state, state);
        }
        tracked.status.as_mut().unwrap().state = AgentState::Paused;
        tracked.subagents = vec![running_subagent()];
        assert_eq!(tracked.view().state, AgentState::Paused, "a question still waits for you");
        tracked.link = Link::Exited(ExitInfo { code: Some(0), error: None, at_ms: 0 });
        assert_eq!(tracked.view().state, AgentState::Exited);
    }

    fn tracked_agent(record: AgentRecord, link: Link, status: Option<StatusReport>) -> Tracked {
        Tracked {
            record,
            link,
            status,
            generation: 1,
            changes: None,
            subagents: Vec::new(),
            model: None,
            launch_model: None,
            child_pid: None,
            queue: Queue::default(),
            pr_status: None,
        }
    }

    fn record_of(dir: &std::path::Path, launches: u32, created_at_ms: u64) -> (Store, AgentRecord) {
        use crate::model::NewAgent;
        let store = Store::open(Home::at(dir.join("home"))).unwrap();
        let draft = NewAgent {
            session: "default".into(),
            name: "agent".into(),
            kind: AgentKind::Claude,
            cwd: dir.to_path_buf(),
            task: "fix the login".into(),
        };
        let mut record = store.create_agent(draft).unwrap();
        record.launches = launches;
        record.created_at_ms = created_at_ms;
        store.save_agent(&record).unwrap();
        (store, record)
    }

    fn report_of_a_run(started_at: u64, state: AgentState) -> StatusReport {
        use crate::holder::term::TermState;
        use crate::protocol::TermSize;
        let term = TermState::new(AgentKind::Claude, TermSize::new(24, 80), started_at, String::new(), None);
        StatusReport { state, ..term.report(None) }
    }

    fn live_link() -> Link {
        use crate::model::RuntimeInfo;
        use crate::protocol::{PROTOCOL_VERSION, Welcome};
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            ClientMsg::read(&mut stream).unwrap();
            let welcome = Welcome { agent_id: 1, protocol: PROTOCOL_VERSION, version: "test".into(), holder_pid: 1 };
            std::io::Write::write_all(&mut stream, &HolderMsg::Welcome(welcome).to_frame()).unwrap();
            let _ = ClientMsg::read(&mut stream);
        });
        let runtime = RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port,
            token: "test".into(),
            started_at_ms: 1,
            protocol: PROTOCOL_VERSION,
            version: "test".into(),
            exe: None,
        };
        let (conn, _, _) = client::connect(&runtime).unwrap();
        Link::Live(Arc::new(conn))
    }

    #[test]
    fn a_launch_is_starting_until_the_first_status_arrives_even_once_it_is_linked() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-starting-{}-{}", std::process::id(), now_ms()));
        let (_store, record) = record_of(&dir, 1, now_ms());
        for link in [Link::Pending, Link::Connecting, live_link()] {
            let view = tracked_agent(record.clone(), link, None).view();
            assert!(view.starting, "nothing has reported yet");
            assert_eq!(view.activity, STARTING);
        }
        let reported = report_of_a_run(now_ms(), AgentState::Working);
        let view = tracked_agent(record.clone(), Link::Connecting, Some(reported)).view();
        assert!(!view.starting);
        assert_eq!(view.state, AgentState::Working);
        let info = ExitInfo { code: Some(3), error: None, at_ms: now_ms() };
        assert!(!tracked_agent(record.clone(), Link::Exited(info), None).view().starting, "a crash ends it");
        assert!(!tracked_agent(record, Link::Lost(None), None).view().starting);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovered_restarted_and_old_agents_are_not_shown_as_starting() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-not-starting-{}-{}", std::process::id(), now_ms()));
        let (_store, restarted) = record_of(&dir, 2, now_ms());
        let (_store, old) = record_of(&dir, 1, now_ms().saturating_sub(FRESH_RECORD_MS));
        for record in [restarted, old] {
            for link in [Link::Pending, Link::Connecting, live_link()] {
                let view = tracked_agent(record.clone(), link, None).view();
                assert!(!view.starting, "launch {} of a record from {}", record.launches, record.created_at_ms);
                assert_ne!(view.state, AgentState::Working);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_run_forgets_the_status_of_the_last_one_and_a_reconnection_keeps_its_own() {
        use crate::model::RuntimeInfo;
        use crate::protocol::PROTOCOL_VERSION;

        let dir = std::env::temp_dir().join(format!("orkai-hub-new-run-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 2, now_ms());
        let dead_port =
            std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        let runtime = RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port: dead_port,
            token: "gone".into(),
            started_at_ms: 500,
            protocol: PROTOCOL_VERSION,
            version: "test".into(),
            exe: None,
        };
        crate::fsutil::write_json_atomic(&store.home().runtime_file(record.id), &runtime).unwrap();
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        let run_status = |started: u64| {
            let report = report_of_a_run(started, AgentState::Working);
            let tracked = tracked_agent(record.clone(), Link::Pending, Some(report));
            hub.inner().agents.insert(record.id, tracked);
            hub.rescan();
            hub.inner().agents[&record.id].status.as_ref().map(|status| status.started_at_ms)
        };
        assert_eq!(run_status(400), None, "the run that was stopped while working says nothing about this one");
        assert_eq!(run_status(500), Some(500), "a dropped link to the same run keeps what it reported");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_overview_waits_for_the_agents_being_linked_to_report() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-first-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let id = record.id;
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        hub.inner().agents.insert(id, tracked_agent(record, Link::Connecting, None));
        hub.publish();
        assert!(hub.inner().published.is_none(), "the board does not open on a state nobody reported");
        hub.on_holder(id, 1, Some(HolderMsg::Status(report_of_a_run(1, AgentState::Working))));
        hub.publish();
        let published = hub.inner().published.clone().expect("every linked agent has reported");
        assert_eq!(published.agents[0].state, AgentState::Working);
        hub.inner().agents.get_mut(&id).unwrap().status = None;
        hub.publish();
        assert!(hub.inner().published.is_some(), "only the first overview waits");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_views_are_kept_across_hubs_shown_in_the_overview_and_follow_changes_made_elsewhere() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-views-{}-{}", std::process::id(), now_ms()));
        let (store, _) = record_of(&dir, 1, 1);
        let open = || {
            Hub::new(
                Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap(),
                "host".into(),
            )
        };
        let desktop = open();
        desktop.save_view("Waiting", "is:waiting", "waiting").unwrap();
        desktop.save_view("Claude", "agent:claude", "manual").unwrap();
        assert!(desktop.save_view("waiting", "is:done", "manual").is_err(), "a repeated name changes nothing");
        let bridge = open();
        let id = bridge.views().views()[1].id;
        bridge.update_view(id, "agent:codex", "name").unwrap();
        bridge.rename_view(id, "Codex").unwrap();
        bridge.move_view(id, -1).unwrap();
        let shown = desktop.overview(&desktop.inner()).views;
        let names: Vec<&str> = shown.iter().map(|view| view.name.as_str()).collect();
        assert_eq!(names, ["Codex", "Waiting"], "the desktop reads what the bridge changed");
        assert_eq!((shown[0].filter.as_str(), shown[0].sort.as_str()), ("agent:codex", "name"));
        desktop.delete_view(shown[1].id).unwrap();
        assert_eq!(bridge.views().views().len(), 1);
        assert_eq!(views::load(store.home()).views().len(), 1);
        assert!(desktop.delete_view(shown[1].id).is_err(), "it is already gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_trash_count_follows_other_hubs_and_the_expired_are_deleted_by_one_hub_only() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-trash-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let open = || {
            Hub::new(
                Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap(),
                "host".into(),
            )
        };
        let (desktop, bridge) = (open(), open());
        assert_eq!(desktop.trash_count(), 0);
        let trashed_at = now_ms();
        let put = trash::put(&store, None, &[(record.id, None)], trashed_at).unwrap();
        assert_eq!(desktop.trash_count(), 1, "the other hub sees what was trashed");
        assert_eq!(desktop.overview(&desktop.inner()).trash, 1);
        assert_eq!(bridge.trash_items()[0].name, "agent");

        desktop.run_trash();
        assert_eq!(trash::load(store.home()).entries().len(), 1, "a week has not passed yet");
        assert!(store.home().trashed_dir(put.item).is_dir());

        let later = trashed_at + trash::KEEP_MS;
        let claimed = trash::claim_expired(store.home(), later, trash::MAX_PURGES_PER_TICK).unwrap();
        assert_eq!(claimed.len(), 1, "the first hub to claim it takes it");
        assert!(trash::claim_expired(store.home(), later, trash::MAX_PURGES_PER_TICK).unwrap().is_empty());
        desktop.purge_in_background(claimed, None);
        let deadline = Instant::now() + Duration::from_secs(20);
        while store.home().trashed_dir(put.item).exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!store.home().trashed_dir(put.item).exists());
        assert_eq!(bridge.trash_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_agent_removed_elsewhere_leaves_the_mutes_of_a_running_hub_too() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-forget-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        hub.rescan();
        hub.mute(Target::Agent(record.id), None).unwrap();
        hub.mute(Target::Channel(crate::mute::Channel::Phone), None).unwrap();
        store.remove_agent(record.id).unwrap();
        hub.rescan();
        assert_eq!(hub.mutes().rules().len(), 1, "only the rule of the channel is left");
        assert_eq!(mute::load(store.home()), hub.mutes(), "and the file agrees");
        hub.rescan();
        assert_eq!(hub.mutes().rules().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn muted_alerts_are_kept_across_hubs_shown_in_the_overview_and_expire_by_themselves() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-mutes-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        hub.inner().agents.insert(record.id, tracked_agent(record.clone(), Link::Pending, None));
        let hour = now_ms() + 60 * 60 * 1000;
        hub.mute(Target::Agent(record.id), Some(hour)).unwrap();
        hub.mute(Target::Channel(crate::mute::Channel::Phone), None).unwrap();
        assert!(
            hub.mute(Target::Agent(record.id), Some(1)).is_err(),
            "a time in the past is refused and changes nothing"
        );
        let shown = hub.overview(&hub.inner()).mutes;
        assert_eq!(shown.len(), 2);
        assert!(shown.iter().any(|rule| rule.target == Target::Agent(record.id) && rule.until == Some(hour)));
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let reopened = Hub::new(launcher, "host".into());
        assert_eq!(reopened.mutes(), hub.mutes(), "a new run of the app still knows what is muted");
        hub.unmute(&Target::Agent(record.id)).unwrap();
        assert_eq!(reopened.mutes().rules().len(), 1, "the other hub reads the change from the file");
        assert_eq!(hub.overview(&hub.inner()).mutes.len(), 1);
        assert_eq!(mute::load(hub.store().home()).rules().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_focus_is_kept_across_hubs_shown_in_the_overview_and_refused_for_a_view_that_is_gone() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-focus-{}-{}", std::process::id(), now_ms()));
        let (store, _) = record_of(&dir, 1, 1);
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        assert!(hub.overview(&hub.inner()).focus.is_none());
        assert!(hub.set_focus(FocusOn::View(9), None).is_err(), "a view that does not exist");
        assert!(hub.set_focus(FocusOn::Filter("is:waiting".into()), Some(1)).is_err(), "a time in the past");
        hub.save_view("Work", "project:dev/app", "manual").unwrap();
        let view = hub.views().views()[0].id;
        hub.set_focus(FocusOn::View(view), None).unwrap();
        assert_eq!(hub.overview(&hub.inner()).focus.map(|focus| focus.on), Some(FocusOn::View(view)));
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let reopened = Hub::new(launcher, "host".into());
        assert_eq!(reopened.mutes().focus(now_ms()).map(|focus| focus.on), Some(FocusOn::View(view)));
        hub.set_focus(FocusOn::Filter("is:done".into()), None).unwrap();
        assert_eq!(reopened.mutes().focus(now_ms()).map(|focus| focus.on), Some(FocusOn::Filter("is:done".into())));
        hub.clear_focus().unwrap();
        assert!(hub.overview(&hub.inner()).focus.is_none());
        assert!(!mute::path(hub.store().home()).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_view_made_after_the_focused_one_was_deleted_does_not_inherit_its_focus() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-focus-id-{}-{}", std::process::id(), now_ms()));
        let (store, _) = record_of(&dir, 1, 1);
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        hub.save_view("Work", "project:dev/app", "manual").unwrap();
        let first = hub.views().views()[0].id;
        hub.set_focus(FocusOn::View(first), None).unwrap();
        hub.delete_view(first).unwrap();
        assert!(hub.overview(&hub.inner()).focus.is_none(), "the focus went with its view");
        hub.save_view("Other", "is:done", "manual").unwrap();
        let second = hub.views().views()[0].id;
        assert_ne!(first, second, "an id is not handed out twice");
        assert!(hub.mutes().focus(now_ms()).is_none());
        hub.set_focus(FocusOn::View(second), None).unwrap();
        hub.save_view("Third", "is:idle", "manual").unwrap();
        let third = hub.views().views()[1].id;
        hub.delete_view(third).unwrap();
        assert!(hub.mutes().focus(now_ms()).is_some(), "deleting another view leaves the focus alone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_holder_too_busy_to_answer_a_launch_is_asked_again_and_only_an_old_agent_is_lost() {
        use crate::model::RuntimeInfo;
        use crate::protocol::PROTOCOL_VERSION;

        let dir = std::env::temp_dir().join(format!("orkai-hub-slow-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, now_ms());
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let runtime = RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port: listener.local_addr().unwrap().port(),
            token: "test".into(),
            started_at_ms: 500,
            protocol: PROTOCOL_VERSION,
            version: "test".into(),
            exe: None,
        };
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        let after_a_silent_holder = |record: AgentRecord| {
            let id = record.id;
            hub.inner().agents.insert(id, tracked_agent(record, Link::Connecting, None));
            Arc::clone(&hub).link(id, 1, &runtime);
            matches!(hub.inner().agents[&id].link, Link::Pending)
        };
        assert!(after_a_silent_holder(record.clone()), "a launch stays starting and the next scan links it");
        let old = AgentRecord { created_at_ms: 1, ..record };
        assert!(!after_a_silent_holder(old), "an old agent that does not answer is lost");
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn colors_become_css_hex() {
        assert_eq!(hex(Color::Rgb(255, 95, 135)), "#ff5f87");
        assert_eq!(hex(Color::Reset), "#9696a0");
    }

    #[test]
    fn a_racer_moved_to_another_session_stays_in_its_race() {
        use crate::model::NewAgent;

        let dir = std::env::temp_dir().join(format!("orkai-hub-race-{}-{}", std::process::id(), now_ms()));
        let store = Store::open(Home::at(dir.join("home"))).unwrap();
        store.create_session("work").unwrap();
        let racer = |name: &str| {
            let draft = NewAgent {
                session: "default".into(),
                name: name.into(),
                kind: AgentKind::Claude,
                cwd: dir.clone(),
                task: String::new(),
            };
            let mut record = store.create_agent(draft).unwrap();
            record.race = Some(7);
            record.worktree = Some(Worktree {
                repo: dir.clone(),
                path: dir.join(name),
                branch: name.into(),
                base: "HEAD".into(),
                source: dir.clone(),
                base_branch: None,
            });
            store.save_agent(&record).unwrap();
            record
        };
        let (first, second) = (racer("first"), racer("second"));
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        store.move_agent(second.id, "work").unwrap();
        hub.rescan();
        let ids = |of| hub.race_members(of).into_iter().map(|record| record.id).collect::<Vec<_>>();
        assert_eq!(ids(first.id), [first.id, second.id]);
        assert_eq!(ids(second.id), [first.id, second.id]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn connected_devices_are_bounded_and_reconnecting_tabs_replace_old_entries() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-devices-{}-{}", std::process::id(), now_ms()));
        let store = Store::open(Home::at(dir.join("home"))).unwrap();
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        let (tx, _rx) = std::sync::mpsc::channel();
        let id = hub.join(tx);
        hub.describe(id, Device { agent: "Safari".into(), since_ms: 5, ..Device::default() });
        hub.refine(id, Some(format!(" {}\u{7} ", "A".repeat(400))), None, true, Some("tab-1".into()));
        assert!(hub.devices()[0].model.as_ref().unwrap().len() <= 300);
        assert!(!hub.devices()[0].model.as_ref().unwrap().contains('\u{7}'));
        let (next_tx, _next_rx) = std::sync::mpsc::channel();
        let next = hub.join(next_tx);
        hub.describe(next, Device { agent: "Chrome".into(), ..Device::default() });
        hub.refine(next, None, None, false, Some("tab-1".into()));
        assert_eq!(hub.phones(), 1);
        assert!(!hub.has_phone(id));
        assert_eq!(hub.devices().iter().map(|device| device.id).collect::<Vec<_>>(), vec![next]);
        hub.leave(id);
        assert_eq!(hub.phones(), 1);
        hub.leave(next);
        assert!(hub.devices().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fetched(results: &[Result<Limits, Problem>]) -> Usage {
        let mut usage = Usage::default();
        for (at, result) in results.iter().enumerate() {
            usage.apply(*result, u64::try_from(at).unwrap());
        }
        usage
    }

    #[test]
    fn a_signed_out_provider_is_left_out_of_the_usage() {
        assert_eq!(usage_entry(AgentKind::Claude, &fetched(&[Err(Problem::SignedOut)])), None);
        let expired = usage_entry(AgentKind::Codex, &fetched(&[Err(Problem::Expired)])).unwrap();
        assert_eq!(expired.problem.as_deref(), Some(Problem::Expired.label()));
        assert!(expired.windows.is_empty());
    }

    #[test]
    fn a_rate_limited_check_keeps_the_last_numbers_instead_of_showing_unavailable() {
        let limits = Limits { session: Some(Window { used_percent: 4.0, resets_at_ms: None }), ..Limits::default() };
        let kept = usage_entry(AgentKind::Claude, &fetched(&[Ok(limits), Err(Problem::Unavailable)])).unwrap();
        assert_eq!(kept.windows.iter().map(|w| w.used).collect::<Vec<_>>(), [4.0]);
        assert_eq!(kept.problem, None, "a failed refresh between two good ones is not news");

        let never = usage_entry(AgentKind::Claude, &fetched(&[Err(Problem::Unavailable)])).unwrap();
        assert!(never.windows.is_empty());
        assert_eq!(never.problem.as_deref(), Some(Problem::Unavailable.label()), "with no number yet it says so");

        let expired = usage_entry(AgentKind::Claude, &fetched(&[Ok(limits), Err(Problem::Expired)])).unwrap();
        assert!(expired.windows.is_empty(), "an expired login drops numbers it can no longer refresh");
        assert_eq!(expired.problem.as_deref(), Some(Problem::Expired.label()));
    }

    #[test]
    fn the_usage_keeps_the_windows_the_plan_has_in_the_overview_order() {
        let limits = Limits {
            session: Some(Window { used_percent: 42.0, resets_at_ms: Some(9) }),
            weekly: None,
            monthly: Some(Window { used_percent: 7.5, resets_at_ms: None }),
            credits: Some(3.25),
        };
        let entry = usage_entry(AgentKind::Claude, &fetched(&[Ok(limits)])).unwrap();
        let labels: Vec<&str> = entry.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, [USAGE_SESSION_LABEL, USAGE_MONTHLY_LABEL]);
        assert_eq!(entry.windows[0].resets_at, Some(9));
        assert_eq!(entry.credits, Some(3.25));
    }

    mod orchestration {
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc::{Receiver, channel};

        use super::*;
        use crate::hooks::{self, Ask};
        use crate::model::NewAgent;
        use crate::orchestrator::engine::Call;
        use crate::orchestrator::runner::{
            MAX_ANSWERS_IN_A_ROW, MAX_REPLIES_IN_A_ROW, SETTLE as FOLLOW_AFTER, too_many_replies,
        };
        use crate::orchestrator::{
            By, ChatRole, Decision, DecisionStatus, How, MAX_ENGINE_PROCESSES, Mode, OrchestratorView, Outcome,
            ProjectChange, SettingsChange, UserAnswer, instructions, relay,
        };
        use crate::protocol::{PROTOCOL_VERSION, Snapshot, TermSize, Welcome};
        use crate::pwa::actions;
        use crate::pwa::protocol::Tone;
        use crate::pwa::server::{Outbox, Peer};

        const QUESTION: &str = "Do you want to run the tests?";
        const SCREEN: &str = "$ agent\r\nDo you want to run the tests?\r\n\u{276f} 1. Yes\r\n  2. No\r\n\r\n";
        const PRESS_ONE: &str = r#"```json
{"action":"answer","keys":["1"],"text":null,"summary":"Allowed the tests","reason":"the task asks for them","tag":null,"deny":false}
```"#;
        const TYPE_YES: &str = r#"{"action":"answer","text":"yes","summary":"Told it to go on","reason":"safe"}"#;
        const ESCALATE: &str = r#"{"action":"escalate","keys":["2"],"summary":"Refuse the tests","reason":"they deploy","tag":"irreversible"}"#;
        const UNSURE: &str = r#"{"action":"escalate","summary":"","reason":"the screen says too little"}"#;
        const TURN_ENDED: &str = "ended its turn and went quiet";
        const REPLY: &str = r#"{"action":"reply","text":"use postgres and go on","question":"Which database should it use?","summary":"Chose postgres","reason":"the task says so","tag":null,"report":"It asked which database; I told it postgres."}"#;
        const FINISHED: &str = r#"{"action":"done","summary":"Fixed the login","reason":"nothing is pending","report":"The login fix is done and tested."}"#;
        const KILLED: &[u8] = b"<kill>";
        const CODEX_SUBMIT: &[u8] = if cfg!(windows) { b"\x1b[F\r" } else { b"\r" };
        const WAIT: Duration = Duration::from_secs(60);
        const SETTLE: Duration = Duration::from_millis(300);

        type Script = Box<dyn Fn(AgentKind, &str) -> Result<String, String> + Send + Sync>;
        type Screens = Arc<dyn Fn(usize) -> String + Send + Sync>;

        struct FakeEngine {
            script: Script,
            delay: Duration,
            calls: Mutex<Vec<(AgentKind, Option<String>, String)>>,
            running: AtomicUsize,
            peak: AtomicUsize,
            stopped: Mutex<Vec<u64>>,
            stopped_all: AtomicUsize,
        }

        impl FakeEngine {
            fn calls(&self) -> Vec<(AgentKind, Option<String>, String)> {
                lock(&self.calls).clone()
            }
        }

        impl Engine for FakeEngine {
            fn ask(&self, _config: &Config, call: &Call) -> Result<String, String> {
                let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(running, Ordering::SeqCst);
                lock(&self.calls).push((call.kind, call.model.map(str::to_string), call.prompt.to_string()));
                thread::sleep(self.delay);
                self.running.fetch_sub(1, Ordering::SeqCst);
                (self.script)(call.kind, call.prompt)
            }

            fn stop(&self, ticket: u64) {
                lock(&self.stopped).push(ticket);
            }

            fn stop_all(&self) {
                self.stopped_all.fetch_add(1, Ordering::SeqCst);
            }
        }

        struct Fixture {
            dir: PathBuf,
            store: Store,
            hub: Arc<Hub>,
            engine: Arc<FakeEngine>,
            window: Receiver<Event>,
            reply: Sender<Event>,
            replies: Receiver<Event>,
        }

        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.dir);
            }
        }

        fn fixture_with(tag: &str, delay: Duration, script: Script) -> Fixture {
            fixture_built(tag, delay, script, false)
        }

        fn fixture_built(tag: &str, delay: Duration, script: Script, serving: bool) -> Fixture {
            let dir = std::env::temp_dir().join(format!("orkai-hub-octo-{tag}-{}-{}", std::process::id(), now_ms()));
            let store = Store::open(Home::at(dir.join("home"))).unwrap();
            let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
            let engine = Arc::new(FakeEngine {
                script,
                delay,
                calls: Mutex::new(Vec::new()),
                running: AtomicUsize::new(0),
                peak: AtomicUsize::new(0),
                stopped: Mutex::new(Vec::new()),
                stopped_all: AtomicUsize::new(0),
            });
            let engine_for_hub = Arc::clone(&engine) as Arc<dyn Engine>;
            let (tx, window) = channel();
            let hub = if serving {
                Hub::serving(launcher, "host".into(), Some(engine_for_hub))
            } else {
                let hub = Hub::orchestrating(launcher, "host".into(), engine_for_hub);
                hub.inner().phones.insert(1, tx);
                hub
            };
            let (reply, replies) = channel();
            Fixture { dir, store, hub, engine, window, reply, replies }
        }

        fn fixture(tag: &str, answer: &'static str) -> Fixture {
            fixture_with(tag, Duration::ZERO, Box::new(move |_, _| Ok(answer.to_string())))
        }

        impl Fixture {
            fn octo(&self) -> &Arc<Orchestrator> {
                self.hub.orchestrator().unwrap()
            }

            fn set(&self, change: SettingsChange) {
                self.octo().set(&self.hub, change, &self.reply);
            }

            fn enable(&self, mode: Mode) {
                self.set(SettingsChange {
                    enabled: Some(true),
                    mode: Some(mode),
                    primary: Some(Some(AgentKind::Claude)),
                    ..SettingsChange::default()
                });
            }

            fn paused(&self, name: &str, kind: AgentKind, since: u64) -> AgentId {
                let draft = NewAgent {
                    session: "default".into(),
                    name: name.into(),
                    kind,
                    cwd: self.dir.join("project"),
                    task: format!("task of {name}"),
                };
                let record = self.store.create_agent(draft).unwrap();
                let status = StatusReport {
                    state: AgentState::Paused,
                    state_since_ms: since,
                    ..report_of_a_run(1, AgentState::Paused)
                };
                let id = record.id;
                self.hub.inner().agents.insert(id, tracked_agent(record, Link::Pending, Some(status)));
                id
            }

            fn agent(&self, name: &str, kind: AgentKind, since: u64) -> (AgentId, Receiver<Vec<u8>>) {
                self.agent_showing(name, kind, since, Arc::new(|_| SCREEN.to_string()))
            }

            fn agent_showing(
                &self,
                name: &str,
                kind: AgentKind,
                since: u64,
                screens: Screens,
            ) -> (AgentId, Receiver<Vec<u8>>) {
                let id = self.paused(name, kind, since);
                (id, fake_holder(&self.store, id, screens))
            }

            fn status(&self, id: AgentId, state: AgentState, since: u64) {
                let mut inner = self.hub.inner();
                let status = inner.agents.get_mut(&id).unwrap().status.as_mut().unwrap();
                (status.state, status.state_since_ms) = (state, since);
            }

            fn ended(&self, id: AgentId, since: u64) {
                let mut inner = self.hub.inner();
                let status = inner.agents.get_mut(&id).unwrap().status.as_mut().unwrap();
                (status.state, status.state_since_ms) = (AgentState::Done, since);
                (status.turn_started_ms, status.last_turn_ms) = (None, Some(1_000));
            }

            fn view(&self) -> OrchestratorView {
                self.octo().view()
            }

            fn decision_of(&self, agent: AgentId) -> Option<Decision> {
                self.view().decisions.into_iter().find(|decision| decision.agent == agent)
            }

            fn waits_for_you(&self, agent: AgentId) -> Decision {
                until("the decision waits for the user", || {
                    self.decision_of(agent).filter(|decision| decision.status == DecisionStatus::NeedsYou)
                })
            }

            fn broadcasts(&self) -> Vec<OrchestratorView> {
                let mut views = Vec::new();
                while let Ok(event) = self.window.try_recv() {
                    if let Event::Broadcast(bytes) = event
                        && let Ok(BridgeMsg::Orchestrator(view)) = serde_json::from_slice(&bytes)
                    {
                        views.push(view);
                    }
                }
                views
            }

            fn reply_where<T>(&self, wanted: impl Fn(BridgeMsg) -> Option<T>) -> T {
                let deadline = Instant::now() + WAIT;
                while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                    if let Ok(Event::Reply(message)) = self.replies.recv_timeout(left)
                        && let Some(found) = wanted(message)
                    {
                        return found;
                    }
                }
                panic!("the reply did not arrive in time");
            }

            fn notice(&self) -> (Tone, String) {
                self.reply_where(|message| match message {
                    BridgeMsg::Notice { text, tone } => Some((tone, text)),
                    _ => None,
                })
            }
        }

        fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
            let deadline = Instant::now() + WAIT;
            while Instant::now() < deadline {
                if let Some(found) = check() {
                    return found;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("{what}: it did not happen in time");
        }

        fn fake_holder(store: &Store, id: AgentId, screens: Screens) -> Receiver<Vec<u8>> {
            let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
            let runtime = RuntimeInfo {
                holder_pid: 1,
                child_pid: None,
                port: listener.local_addr().unwrap().port(),
                token: "test".into(),
                started_at_ms: 1,
                protocol: PROTOCOL_VERSION,
                version: "test".into(),
                exe: None,
            };
            crate::fsutil::write_json_atomic(&store.home().runtime_file(id), &runtime).unwrap();
            let (typed, received) = channel();
            let inputs = Arc::new(AtomicUsize::new(0));
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { return };
                    let (typed, inputs, screens) = (typed.clone(), Arc::clone(&inputs), Arc::clone(&screens));
                    thread::spawn(move || {
                        if ClientMsg::read(&mut stream).is_err() {
                            return;
                        }
                        let welcome =
                            Welcome { agent_id: id, protocol: PROTOCOL_VERSION, version: "test".into(), holder_pid: 1 };
                        let _ = std::io::Write::write_all(&mut stream, &HolderMsg::Welcome(welcome).to_frame());
                        while let Ok(message) = ClientMsg::read(&mut stream) {
                            match message {
                                ClientMsg::Peek => {
                                    let data = screens(inputs.load(Ordering::SeqCst)).into_bytes();
                                    let screen = Snapshot { size: TermSize::new(24, 80), data };
                                    let _ =
                                        std::io::Write::write_all(&mut stream, &HolderMsg::Snapshot(screen).to_frame());
                                }
                                ClientMsg::Input(bytes) => {
                                    inputs.fetch_add(1, Ordering::SeqCst);
                                    let _ = typed.send(bytes);
                                }
                                ClientMsg::Kill => {
                                    let _ = typed.send(KILLED.to_vec());
                                }
                                _ => {}
                            }
                        }
                    });
                }
            });
            received
        }

        fn typed_into(holder: &Receiver<Vec<u8>>, count: usize) -> Vec<Vec<u8>> {
            (0..count).map(|_| holder.recv_timeout(WAIT).expect("the agent was not typed into")).collect()
        }

        fn nothing_typed(holder: &Receiver<Vec<u8>>) {
            assert_eq!(holder.recv_timeout(SETTLE).ok(), None, "nothing may be typed into the agent");
        }

        fn sent(messages: &[&[u8]]) -> Vec<Vec<u8>> {
            messages.iter().map(|message| message.to_vec()).collect()
        }

        fn prompts_about(engine: &FakeEngine, name: &str) -> usize {
            engine.calls().iter().filter(|(_, _, prompt)| prompt.contains(&format!("Agent: {name} ("))).count()
        }

        #[test]
        fn an_agent_is_seen_as_paused_working_or_not_known_yet() {
            let dir = std::env::temp_dir().join(format!("orkai-hub-sight-{}-{}", std::process::id(), now_ms()));
            let (_store, record) = record_of(&dir, 2, 1);
            let paused = StatusReport { state_since_ms: 70, ..report_of_a_run(1, AgentState::Paused) };
            let sight = |link, status| tracked_agent(record.clone(), link, status).sighting();
            assert_eq!(sight(Link::Pending, Some(paused.clone())), (record.id, Sight::Paused(70)));
            assert_eq!(sight(Link::Pending, Some(report_of_a_run(1, AgentState::Working))), (record.id, Sight::Other));
            assert_eq!(
                sight(Link::Connecting, None),
                (record.id, Sight::Unknown),
                "nothing is decided before it reports"
            );
            assert_eq!(sight(Link::Lost(None), Some(paused.clone())).1, Sight::Other, "a dead agent asks nothing");
            let over = |state| StatusReport {
                state,
                state_since_ms: 90,
                last_turn_ms: Some(4_000),
                ..report_of_a_run(1, state)
            };
            assert_eq!(sight(Link::Pending, Some(over(AgentState::Done))).1, Sight::Ended(90));
            assert_eq!(
                sight(Link::Pending, Some(over(AgentState::Idle))).1,
                Sight::Ended(90),
                "a turn the user already looked at ended all the same"
            );
            let fresh = StatusReport { last_turn_ms: None, ..over(AgentState::Idle) };
            assert_eq!(sight(Link::Pending, Some(fresh)).1, Sight::Other, "an agent that never worked ended nothing");
            let running = StatusReport { turn_started_ms: Some(80), ..over(AgentState::Done) };
            assert_eq!(sight(Link::Pending, Some(running)).1, Sight::Other);
            let mut helped = tracked_agent(record.clone(), Link::Pending, Some(over(AgentState::Done)));
            helped.subagents = vec![Subagent {
                id: "a1".into(),
                role: "explore".into(),
                description: String::new(),
                activity: String::new(),
                started_at_ms: 1,
            }];
            assert_eq!(helped.sighting().1, Sight::Other, "its subagents are still at work");
            let shell = AgentRecord { kind: AgentKind::Terminal, ..record.clone() };
            let quiet = tracked_agent(shell, Link::Pending, Some(over(AgentState::Idle)));
            assert_eq!(quiet.sighting().1, Sight::Other, "a terminal that went quiet waits for nobody");
            let exit = ExitInfo { code: Some(0), error: None, at_ms: 1 };
            assert_eq!(sight(Link::Exited(exit), Some(paused)).1, Sight::Other);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_disabled_orchestrator_does_nothing_and_touches_no_file() {
            let fx = fixture("disabled", PRESS_ONE);
            let (_, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            assert!(!fx.octo().is_enabled());
            for _ in 0..3 {
                fx.hub.orchestrate(true);
            }
            thread::sleep(SETTLE);
            assert!(fx.engine.calls().is_empty(), "no engine runs");
            assert!(fx.broadcasts().is_empty(), "nothing is broadcast");
            assert!(fx.view().decisions.is_empty());
            let written: Vec<_> = std::fs::read_dir(fx.store.home().orchestrator_dir()).unwrap().flatten().collect();
            assert_eq!(written.len(), 1, "only the lock that says the desktop is here exists: {written:?}");
            nothing_typed(&holder);
        }

        #[test]
        fn observe_opens_a_decision_with_what_octo_would_answer_and_never_types() {
            let fx = fixture("observe", PRESS_ONE);
            fx.enable(Mode::Observe);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            let decision = fx.waits_for_you(id);
            assert_eq!((decision.agent, decision.name.as_str(), decision.kind), (id, "alpha", AgentKind::Codex));
            assert_eq!((decision.session.as_str(), decision.since), ("default", 100));
            assert_eq!(decision.project, fx.hub.agent_view(id).unwrap().project, "the project the hub groups it under");
            assert_eq!(decision.question, QUESTION);
            assert_eq!(
                decision.context,
                ["$ agent", QUESTION, "\u{276f} 1. Yes", "  2. No"],
                "the screen without blank rows"
            );
            assert_eq!(decision.tool, None);
            let suggestion = decision.suggestion.expect("what Octo would answer");
            assert_eq!((suggestion.keys, suggestion.text), (Some(vec!["1".to_string()]), None));
            assert_eq!(suggestion.summary, "Allowed the tests");
            assert_eq!(decision.problem, None);
            nothing_typed(&holder);

            let calls = fx.engine.calls();
            assert_eq!(calls.len(), 1);
            assert_eq!((calls[0].0, calls[0].1.clone()), (AgentKind::Claude, None));
            assert!(calls[0].2.contains("Mode: observe.") && calls[0].2.contains(QUESTION), "{}", calls[0].2);
            assert!(calls[0].2.contains("Task: task of alpha"));
            let logged = fx.view().handled;
            assert_eq!(
                (logged[0].by, logged[0].outcome, logged[0].mode),
                (By::Octo, Outcome::Escalated, Mode::Observe)
            );
            assert_eq!((logged[0].summary.as_str(), logged[0].question.as_str()), ("Allowed the tests", QUESTION));
            assert_eq!(fx.view().handled_today, 0, "a question left for you is not one Octo handled");

            fx.hub.orchestrate(true);
            assert_eq!(fx.engine.calls().len(), 1, "the same pause is judged once");
            fx.status(id, AgentState::Working, 200);
            fx.hub.orchestrate(true);
            assert!(fx.view().decisions.is_empty(), "the decision closes when the agent goes on");
            let closed = &fx.view().handled[0];
            assert_eq!(
                (closed.by, closed.outcome, closed.summary.as_str()),
                (By::You, Outcome::Answered, "Answered in the agent")
            );
            assert_eq!(fx.view().handled.len(), 2);
            nothing_typed(&holder);
        }

        #[test]
        fn a_new_pause_of_the_same_agent_is_a_new_decision() {
            let fx = fixture("again", ESCALATE);
            fx.enable(Mode::Moderate);
            let (id, _holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            let first = fx.waits_for_you(id);
            fx.status(id, AgentState::Paused, 900);
            fx.hub.orchestrate(true);
            let second = until("the new pause opens its own decision", || {
                fx.decision_of(id)
                    .filter(|decision| decision.since == 900 && decision.status == DecisionStatus::NeedsYou)
            });
            assert!(second.id > first.id);
            assert_eq!(fx.view().decisions.len(), 1);
            assert_eq!(fx.engine.calls().len(), 2);
        }

        #[test]
        fn an_agent_that_has_not_reported_yet_keeps_its_decision_and_a_removed_one_loses_it() {
            let fx = fixture("unknown", ESCALATE);
            fx.enable(Mode::Moderate);
            let (id, _holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            fx.waits_for_you(id);
            let status = fx.hub.inner().agents.get_mut(&id).unwrap().status.take();
            fx.hub.orchestrate(true);
            assert!(fx.decision_of(id).is_some(), "a window that just reopened has not heard from the agent yet");
            fx.hub.inner().agents.get_mut(&id).unwrap().status = status;
            fx.hub.orchestrate(true);
            assert_eq!(fx.engine.calls().len(), 1, "and the same pause is not judged again");
            let logged = fx.view().handled.len();
            fx.hub.inner().agents.remove(&id);
            fx.hub.orchestrate(true);
            assert!(fx.view().decisions.is_empty());
            assert_eq!(fx.view().handled.len(), logged, "an agent that was removed answered nothing");
        }

        #[test]
        fn moderate_answers_what_is_settled_and_leaves_what_is_open() {
            let fx = fixture_with(
                "moderate",
                Duration::ZERO,
                Box::new(|_, prompt| {
                    let answer = if prompt.contains("Agent: alpha (") { PRESS_ONE } else { ESCALATE };
                    Ok(answer.to_string())
                }),
            );
            fx.enable(Mode::Moderate);
            let (alpha, alpha_holder) = fx.agent("alpha", AgentKind::Codex, 100);
            let (beta, beta_holder) = fx.agent("beta", AgentKind::Kimi, 100);
            fx.hub.orchestrate(true);
            assert_eq!(typed_into(&alpha_holder, 1), sent(&[b"1"]), "the answer reaches the agent");
            let escalated = fx.waits_for_you(beta);
            assert_eq!(escalated.tag.as_deref(), Some("irreversible"));
            assert_eq!(escalated.suggestion.unwrap().keys, Some(vec!["2".to_string()]), "with what Octo would do");
            nothing_typed(&beta_holder);
            until("the answer is logged", || fx.view().handled.iter().any(|entry| entry.agent == alpha).then_some(()));
            assert_eq!(fx.decision_of(alpha), None, "an answered decision leaves the queue");
            let view = fx.view();
            let of = |agent| view.handled.iter().find(|entry| entry.agent == agent).unwrap();
            assert_eq!(
                (of(alpha).by, of(alpha).outcome, of(alpha).mode),
                (By::Octo, Outcome::Answered, Mode::Moderate)
            );
            assert_eq!(of(alpha).summary, "Allowed the tests");
            assert_eq!((of(beta).by, of(beta).outcome), (By::Octo, Outcome::Escalated));
            assert_eq!(view.handled_today, 1);
            assert_eq!(view.handled_by_project.len(), 1);
            assert_eq!(
                (view.handled_by_project[0].path.as_str(), view.handled_by_project[0].count),
                (of(alpha).project.as_str(), 1)
            );

            fx.hub.orchestrate(true);
            thread::sleep(SETTLE);
            assert_eq!(
                prompts_about(&fx.engine, "alpha"),
                1,
                "a pause Octo answered is not judged again while it lasts"
            );
            nothing_typed(&alpha_holder);
            let journal = fx.store.home().orchestrator_dir().join("activity.jsonl");
            until("both entries are on disk", || {
                std::fs::read_to_string(&journal).ok().filter(|text| text.lines().count() == 2)
            });
        }

        #[test]
        fn a_project_in_observe_is_never_answered_even_when_the_default_mode_answers() {
            let fx = fixture("project-mode", PRESS_ONE);
            fx.enable(Mode::Bypass);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            let project = fx.hub.agent_view(id).unwrap().project;
            fx.set(SettingsChange {
                project: Some(ProjectChange { path: project, mode: Some(Mode::Observe) }),
                ..SettingsChange::default()
            });
            fx.hub.orchestrate(true);
            fx.waits_for_you(id);
            assert!(fx.engine.calls()[0].2.contains("Mode: observe."));
            nothing_typed(&holder);
        }

        #[test]
        fn bypass_allows_a_claude_permission_by_rule_and_asks_the_engine_for_everything_else() {
            let fx = fixture("bypass", TYPE_YES);
            fx.enable(Mode::Bypass);
            let (claude, claude_holder) = fx.agent("alpha", AgentKind::Claude, 100);
            let asked = Ask { tool: "Bash".into(), detail: "npm test\nRun the suite".into(), at_ms: 100 };
            hooks::write_ask(fx.store.home(), claude, &asked).unwrap();
            let (codex, codex_holder) = fx.agent("beta", AgentKind::Codex, 100);
            let (plan, plan_holder) = fx.agent("gamma", AgentKind::Claude, 100);
            let planned = Ask { tool: "ExitPlanMode".into(), detail: "1. write the tests".into(), at_ms: 100 };
            hooks::write_ask(fx.store.home(), plan, &planned).unwrap();
            fx.hub.orchestrate(true);

            assert_eq!(typed_into(&claude_holder, 1), sent(&[b"\r"]), "a permission is allowed with Enter");
            assert_eq!(typed_into(&codex_holder, 2), sent(&[b"yes", b"\r"]), "text is typed and then submitted");
            assert_eq!(typed_into(&plan_holder, 2), sent(&[b"yes", b"\r"]), "a question tool goes to the engine");
            until("the three answers are logged", || (fx.view().handled.len() == 3).then_some(()));
            let view = fx.view();
            let of = |agent| view.handled.iter().find(|entry| entry.agent == agent).unwrap();
            assert_eq!((of(claude).by, of(claude).outcome), (By::Rule, Outcome::Answered));
            assert_eq!(
                (of(claude).summary.as_str(), of(claude).question.as_str()),
                ("Allowed Bash: npm test", "npm test")
            );
            assert_eq!((of(codex).by, of(codex).summary.as_str()), (By::Octo, "Told it to go on"));
            assert_eq!(of(plan).question, "1. write the tests");
            assert_eq!(prompts_about(&fx.engine, "alpha"), 0, "the rule needs no engine");
            assert_eq!(fx.engine.calls().len(), 2);
            let plan_prompt = fx.engine.calls().into_iter().find(|call| call.2.contains("Agent: gamma (")).unwrap().2;
            assert!(
                plan_prompt.contains("Tool waiting for permission (ExitPlanMode):\n1. write the tests"),
                "{plan_prompt}"
            );
            assert!(plan_prompt.contains("Mode: bypass."));
            assert!(view.decisions.is_empty());
            assert_eq!(view.handled_today, 3);
        }

        #[test]
        fn an_ask_left_by_an_earlier_pause_is_not_taken_for_this_one() {
            let fx = fixture("stale-ask", UNSURE);
            fx.enable(Mode::Bypass);
            let (id, holder) = fx.agent("alpha", AgentKind::Claude, 500);
            let old = Ask { tool: "Bash".into(), detail: "rm -rf build".into(), at_ms: 499 };
            hooks::write_ask(fx.store.home(), id, &old).unwrap();
            fx.hub.orchestrate(true);
            let decision = fx.waits_for_you(id);
            assert_eq!(decision.tool, None);
            assert_eq!(decision.question, QUESTION, "the screen is what says what it asks now");
            assert!(
                decision.problem.unwrap().starts_with("Octo could not decide"),
                "bypass waits only when Octo names no answer at all"
            );
            nothing_typed(&holder);
        }

        #[test]
        fn an_answer_for_a_pause_that_already_ended_is_dropped() {
            let fx = fixture_with("stale", Duration::from_millis(400), Box::new(|_, _| Ok(PRESS_ONE.to_string())));
            fx.enable(Mode::Moderate);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            until("the engine is asked", || (fx.engine.calls().len() == 1).then_some(()));
            fx.status(id, AgentState::Paused, 700);
            until("the stale decision is dropped", || fx.decision_of(id).is_none().then_some(()));
            nothing_typed(&holder);
            assert!(fx.view().handled.is_empty(), "an answer that was never sent is not logged as sent");
            fx.hub.orchestrate(true);
            assert_eq!(typed_into(&holder, 1), sent(&[b"1"]), "the new pause gets its own answer");
            assert_eq!(fx.engine.calls().len(), 2);
        }

        #[test]
        fn switching_to_observe_while_the_engine_thinks_keeps_its_answer_from_being_typed() {
            let fx = fixture_with("switch", Duration::from_millis(400), Box::new(|_, _| Ok(PRESS_ONE.to_string())));
            fx.enable(Mode::Moderate);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            until("the engine is asked", || (fx.engine.calls().len() == 1).then_some(()));
            fx.set(SettingsChange { mode: Some(Mode::Observe), ..SettingsChange::default() });
            let decision = fx.waits_for_you(id);
            assert!(decision.suggestion.is_some());
            nothing_typed(&holder);
        }

        #[test]
        fn an_engine_that_fails_leaves_the_decision_with_the_problem_and_the_secondary_is_tried_once() {
            let fx = fixture_with(
                "failure",
                Duration::ZERO,
                Box::new(|kind, _| match kind {
                    AgentKind::Claude => Err("claude: Please run /login".to_string()),
                    _ => Ok(PRESS_ONE.to_string()),
                }),
            );
            fx.enable(Mode::Moderate);
            let (alpha, alpha_holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            let failed = fx.waits_for_you(alpha);
            assert_eq!(failed.problem.as_deref(), Some("claude: Please run /login"));
            assert_eq!(failed.suggestion, None);
            assert_eq!(fx.view().problem.as_deref(), Some("claude: Please run /login"));
            let logged = &fx.view().handled[0];
            assert_eq!(
                (logged.by, logged.outcome, logged.summary.as_str()),
                (By::Octo, Outcome::Failed, "claude: Please run /login")
            );
            assert_eq!(fx.engine.calls().len(), 1);
            nothing_typed(&alpha_holder);

            fx.set(SettingsChange {
                secondary: Some(Some(AgentKind::Codex)),
                secondary_model: Some(Some("gpt-6".into())),
                ..SettingsChange::default()
            });
            let (beta, beta_holder) = fx.agent("beta", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            assert_eq!(typed_into(&beta_holder, 1), sent(&[b"1"]), "the secondary engine answered");
            let calls = fx.engine.calls();
            let about_beta: Vec<_> = calls.iter().filter(|call| call.2.contains("Agent: beta (")).collect();
            assert_eq!(
                about_beta.iter().map(|call| (call.0, call.1.as_deref())).collect::<Vec<_>>(),
                [(AgentKind::Claude, None), (AgentKind::Codex, Some("gpt-6"))]
            );
            assert_eq!(about_beta[0].2, about_beta[1].2, "with the same prompt");
            until("the problem is cleared", || fx.view().problem.is_none().then_some(()));
            assert_eq!(fx.decision_of(beta), None);
            assert!(fx.decision_of(alpha).is_some(), "a decision that failed is not judged again by itself");
        }

        #[test]
        fn both_engines_failing_or_an_answer_in_no_format_or_no_engine_chosen_all_wait_for_you() {
            let fx = fixture_with(
                "no-format",
                Duration::ZERO,
                Box::new(|kind, _| match kind {
                    AgentKind::Claude => Ok("I think you should allow it.".to_string()),
                    _ => Err("codex gave no answer".to_string()),
                }),
            );
            fx.set(SettingsChange { enabled: Some(true), mode: Some(Mode::Bypass), ..SettingsChange::default() });
            let (alpha, _alpha_holder) = fx.agent("alpha", AgentKind::Kimi, 100);
            fx.hub.orchestrate(true);
            assert_eq!(fx.waits_for_you(alpha).problem.as_deref(), Some("choose an engine for Octo in its settings"));
            assert!(fx.engine.calls().is_empty());

            fx.set(SettingsChange {
                primary: Some(Some(AgentKind::Claude)),
                secondary: Some(Some(AgentKind::Codex)),
                ..SettingsChange::default()
            });
            let (beta, beta_holder) = fx.agent("beta", AgentKind::Kimi, 100);
            fx.hub.orchestrate(true);
            assert_eq!(
                fx.waits_for_you(beta).problem.as_deref(),
                Some("claude did not answer in the expected format; codex gave no answer")
            );
            assert_eq!(fx.engine.calls().len(), 2);
            nothing_typed(&beta_holder);
        }

        #[test]
        fn the_decisions_are_bounded_and_a_paused_agent_beyond_the_limit_waits_for_room() {
            use crate::orchestrator::MAX_DECISIONS;
            let fx = fixture("bounded", ESCALATE);
            fx.enable(Mode::Observe);
            let agents: Vec<AgentId> = (0..MAX_DECISIONS + 2)
                .map(|index| fx.paused(&format!("agent-{index}"), AgentKind::Codex, 100))
                .collect();
            fx.hub.orchestrate(true);
            assert_eq!(fx.view().decisions.len(), MAX_DECISIONS);
            let last = *agents.last().unwrap();
            assert_eq!(fx.decision_of(last), None, "the agents beyond the limit have no decision yet");
            fx.hub.orchestrate(true);
            assert_eq!(fx.view().decisions.len(), MAX_DECISIONS, "another tick does not grow the queue");
            for agent in &agents[..2] {
                fx.waits_for_you(*agent);
                fx.status(*agent, AgentState::Working, 200);
            }
            fx.hub.orchestrate(true);
            assert_eq!(fx.view().decisions.len(), MAX_DECISIONS);
            assert!(fx.decision_of(last).is_some(), "room made by an agent that went on is taken");
            until("every decision is judged once", || (fx.engine.calls().len() == MAX_DECISIONS + 2).then_some(()));
            assert!(fx.engine.peak.load(Ordering::SeqCst) <= MAX_ENGINE_PROCESSES);
        }

        #[test]
        fn ten_paused_agents_never_run_more_than_two_engines_at_once() {
            let fx = fixture_with("queue", Duration::from_millis(60), Box::new(|_, _| Ok(ESCALATE.to_string())));
            fx.enable(Mode::Moderate);
            let agents: Vec<(AgentId, Receiver<Vec<u8>>)> =
                (0..10).map(|index| fx.agent(&format!("agent-{index}"), AgentKind::Codex, 100)).collect();
            fx.hub.orchestrate(true);
            until("every question is judged", || {
                let waiting = fx.view().decisions.iter().filter(|d| d.status == DecisionStatus::NeedsYou).count();
                (waiting == agents.len()).then_some(())
            });
            assert_eq!(fx.engine.calls().len(), agents.len(), "each question is judged once");
            assert_eq!(fx.engine.peak.load(Ordering::SeqCst), MAX_ENGINE_PROCESSES, "the others wait in the queue");
            let decisions = fx.view().decisions;
            assert!(decisions.windows(2).all(|pair| pair[0].id < pair[1].id), "oldest first");
            assert!(decisions.iter().all(|decision| decision.question == QUESTION));
        }

        #[test]
        fn a_change_of_the_view_is_broadcast_once() {
            let fx = fixture("broadcast", ESCALATE);
            fx.enable(Mode::Moderate);
            let enabled = fx.broadcasts();
            assert_eq!(enabled.len(), 1);
            assert!(
                enabled[0].enabled
                    && enabled[0].mode == Mode::Moderate
                    && enabled[0].primary == Some(AgentKind::Claude)
            );
            assert_eq!(
                enabled[0].engines.iter().map(|engine| engine.kind).collect::<Vec<_>>(),
                crate::orchestrator::ENGINES
            );
            fx.enable(Mode::Moderate);
            assert!(fx.broadcasts().is_empty(), "settings that did not change say nothing");

            let (id, _holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            fx.waits_for_you(id);
            let views = fx.broadcasts();
            let stages: Vec<(DecisionStatus, bool)> =
                views.iter().map(|view| (view.decisions[0].status, view.decisions[0].question.is_empty())).collect();
            assert_eq!(
                stages,
                [
                    (DecisionStatus::Deciding, true),
                    (DecisionStatus::Deciding, false),
                    (DecisionStatus::NeedsYou, false)
                ],
                "opened, read, judged"
            );
            assert_eq!(views[2], fx.view(), "the last broadcast is the current view");
            for _ in 0..3 {
                fx.hub.orchestrate(true);
            }
            thread::sleep(SETTLE);
            assert!(fx.broadcasts().is_empty(), "a tick that changes nothing broadcasts nothing");

            fx.octo().show(&fx.hub, &fx.reply);
            let shown = fx.reply_where(|message| match message {
                BridgeMsg::Orchestrator(view) => Some(view),
                _ => None,
            });
            assert_eq!(shown, fx.view(), "asking for the view answers only the one who asked");
            assert!(fx.broadcasts().is_empty());
        }

        #[test]
        fn turning_octo_off_drops_the_decisions_and_keeps_the_choice_for_the_next_run() {
            let fx = fixture("off", ESCALATE);
            fx.enable(Mode::Moderate);
            let (id, _holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            fx.waits_for_you(id);
            fx.set(SettingsChange { enabled: Some(false), ..SettingsChange::default() });
            assert!(!fx.octo().is_enabled());
            assert!(fx.view().decisions.is_empty());
            fx.hub.orchestrate(true);
            thread::sleep(SETTLE);
            assert_eq!(fx.engine.calls().len(), 1);
            let reopened = Orchestrator::open(fx.store.home(), Arc::clone(&fx.engine) as Arc<dyn Engine>);
            assert!(!reopened.is_enabled());
            assert_eq!((reopened.view().mode, reopened.view().primary), (Mode::Moderate, Some(AgentKind::Claude)));
            assert_eq!(reopened.view().handled.len(), 0, "a disabled Octo reads no log when it opens");

            fx.set(SettingsChange { primary: Some(Some(AgentKind::Terminal)), ..SettingsChange::default() });
            let (tone, text) = fx.notice();
            assert_eq!(tone, Tone::Error);
            assert!(text.contains("terminal"), "{text}");
            assert_eq!(fx.view().primary, Some(AgentKind::Claude));
        }

        #[test]
        fn the_user_answers_a_decision_with_the_suggestion_with_text_with_keys_or_by_allowing_it() {
            let fx = fixture("you", ESCALATE);
            fx.enable(Mode::Observe);
            let answer = |decision: u64, how, text: Option<&str>, keys: Option<&[&str]>, remember: Option<&str>| {
                let answer = UserAnswer {
                    decision,
                    how,
                    text: text.map(str::to_string),
                    keys: keys.map(|keys| keys.iter().map(|key| (*key).to_string()).collect()),
                    remember: remember.map(str::to_string),
                };
                fx.octo().answer_from_user(&fx.hub, answer, &fx.reply);
            };
            let logged = |agent: AgentId| {
                until("the answer of the user is logged", || {
                    fx.view().handled.into_iter().find(|entry| entry.agent == agent && entry.by == By::You)
                })
            };
            let waiting = |name: &str| {
                let (id, holder) = fx.agent(name, AgentKind::Codex, 100);
                fx.hub.orchestrate(true);
                (id, fx.waits_for_you(id), holder)
            };

            let (alpha, decision, holder) = waiting("alpha");
            answer(decision.id, How::Suggestion, None, None, None);
            assert_eq!(typed_into(&holder, 1), sent(&[b"2"]));
            assert_eq!(
                (logged(alpha).outcome, logged(alpha).summary),
                (Outcome::Answered, "Refuse the tests".to_string())
            );
            assert_eq!(fx.decision_of(alpha), None);

            let (beta, decision, holder) = waiting("beta");
            answer(decision.id, How::Text, Some(" keep the old endpoint "), None, Some(" always keep\nold endpoints "));
            assert_eq!(typed_into(&holder, 2), sent(&[b"keep the old endpoint", b"\r"]));
            assert_eq!(logged(beta).summary, "Typed: keep the old endpoint");
            assert_eq!(
                instructions::read(fx.store.home(), Some(&decision.project)).unwrap(),
                "- always keep old endpoints\n",
                "the rule is remembered for the project"
            );

            let (gamma, decision, holder) = waiting("gamma");
            answer(decision.id, How::Keys, None, Some(&["ArrowDown", "Enter"]), None);
            assert_eq!(typed_into(&holder, 2), sent(&[b"\x1b[B", b"\r"]), "each key is its own keystroke");
            assert_eq!(logged(gamma).summary, "Pressed ArrowDown Enter");

            let (delta, decision, holder) = waiting("delta");
            answer(decision.id, How::Keys, None, Some(&["Bogus"]), None);
            assert_eq!(fx.notice(), (Tone::Warn, "those keys cannot be pressed".to_string()));
            answer(decision.id, How::Text, Some("  "), None, None);
            assert_eq!(fx.notice(), (Tone::Warn, "write what to answer".to_string()));
            assert!(fx.decision_of(delta).is_some(), "an answer that says nothing leaves the decision waiting");
            answer(decision.id, How::Allow, None, None, None);
            assert_eq!(typed_into(&holder, 1), sent(&[b"\r"]));
            assert_eq!(logged(delta).summary, "Allowed it");

            let (epsilon, decision, holder) = waiting("epsilon");
            answer(decision.id, How::Dismiss, None, None, Some("ask me about deploys"));
            until("the dismissed decision leaves the queue", || fx.decision_of(epsilon).is_none().then_some(()));
            nothing_typed(&holder);
            until("the rule of a dismissed decision is remembered", || {
                let rules = instructions::read(fx.store.home(), Some(&decision.project)).unwrap();
                rules.ends_with("- ask me about deploys\n").then_some(())
            });
            fx.hub.orchestrate(true);
            thread::sleep(SETTLE);
            assert_eq!(fx.decision_of(epsilon), None, "a dismissed pause does not come back while it lasts");
            assert_eq!(prompts_about(&fx.engine, "epsilon"), 1);
            answer(decision.id, How::Allow, None, None, None);
            assert_eq!(fx.notice(), (Tone::Warn, "that decision is no longer pending".to_string()));
            answer(999, How::Allow, None, None, None);
            assert_eq!(fx.notice().0, Tone::Warn);

            let (zeta, decision, holder) = waiting("zeta");
            fx.status(zeta, AgentState::Working, 300);
            answer(decision.id, How::Allow, None, None, None);
            assert_eq!(fx.notice(), (Tone::Info, "the agent had already moved on".to_string()));
            nothing_typed(&holder);
            assert_eq!(fx.decision_of(zeta), None);
        }

        #[test]
        fn an_answer_that_cannot_reach_the_agent_stays_with_the_user_and_says_why() {
            let fx = fixture("unreachable", PRESS_ONE);
            fx.enable(Mode::Moderate);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            drop(holder);
            std::fs::remove_file(fx.store.home().runtime_file(id)).unwrap();
            fx.hub.orchestrate(true);
            let decision = fx.waits_for_you(id);
            assert!(decision.problem.unwrap().starts_with("the answer did not reach the agent"), "the send failed");
            assert!(decision.context.is_empty(), "a screen that cannot be read is no context");
            assert_eq!(
                decision.suggestion.unwrap().keys,
                Some(vec!["1".to_string()]),
                "what Octo wanted to answer stays"
            );
            assert!(fx.view().handled.is_empty());
        }

        #[test]
        fn in_bypass_octo_answers_an_agent_that_ended_its_turn_waiting_and_tells_the_chat() {
            let reviews = AtomicUsize::new(0);
            let script: Script = Box::new(move |_, _| {
                Ok(if reviews.fetch_add(1, Ordering::SeqCst) == 0 { REPLY } else { FINISHED }.to_string())
            });
            let fx = fixture_with("ended", Duration::ZERO, script);
            fx.enable(Mode::Bypass);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            let first = now_ms() + 1;
            fx.ended(id, first);
            fx.hub.orchestrate(true);
            assert_eq!(typed_into(&holder, 2), sent(&[b"use postgres and go on", CODEX_SUBMIT]));
            let told = until("the chat is told", || Some(fx.view().chat).filter(|chat| chat.len() == 1));
            assert_eq!(told[0].role, ChatRole::Octo);
            assert_eq!(told[0].text, format!("alpha (#{id}): It asked which database; I told it postgres."));
            assert_eq!(told[0].actions, ["Sent to alpha: use postgres and go on"]);
            let logged = fx.view().handled;
            assert_eq!((logged[0].by, logged[0].outcome, logged[0].mode), (By::Octo, Outcome::Answered, Mode::Bypass));
            assert_eq!(
                (logged[0].summary.as_str(), logged[0].question.as_str()),
                ("Chose postgres", "Which database should it use?")
            );
            let calls = fx.engine.calls();
            assert_eq!(calls.len(), 1);
            assert!(calls[0].2.contains(TURN_ENDED) && calls[0].2.contains("Mode: bypass."), "{}", calls[0].2);
            assert!(calls[0].2.contains("Task: task of alpha") && calls[0].2.contains(QUESTION), "{}", calls[0].2);

            fx.status(id, AgentState::Working, first + 10);
            fx.hub.orchestrate(true);
            assert!(fx.view().decisions.is_empty(), "the agent went on with the answer");
            fx.ended(id, first + 20);
            fx.hub.orchestrate(true);
            let done = until("the end is logged", || Some(fx.view()).filter(|view| view.handled.len() == 2));
            assert_eq!(
                (done.handled[0].by, done.handled[0].outcome, done.handled[0].summary.as_str()),
                (By::Octo, Outcome::Finished, "Fixed the login")
            );
            assert_eq!(done.handled[0].question, "Finished its turn", "nothing was asked, so nothing is quoted");
            assert_eq!(done.chat[1].text, format!("alpha (#{id}): The login fix is done and tested."));
            assert_eq!(done.chat[1].actions, ["Fixed the login"]);
            assert!(done.decisions.is_empty(), "a finished agent leaves nothing pending");
            assert_eq!(done.handled_today, 1, "a turn that only ended is not a decision Octo took");
            fx.hub.orchestrate(true);
            nothing_typed(&holder);
            assert_eq!(fx.engine.calls().len(), 2, "the same end is reviewed once");
        }

        #[test]
        fn a_reply_reaches_an_agent_that_takes_pastes_as_one_paste_with_its_lines_kept() {
            const LINES: &str =
                r#"{"action":"reply","text":"1) use @postgres\n2) then deploy","summary":"Chose postgres"}"#;
            let fx = fixture("ended-paste", LINES);
            fx.enable(Mode::Bypass);
            let pasting: Screens = Arc::new(|_| format!("\u{1b}[?2004h{SCREEN}"));
            let (id, holder) = fx.agent_showing("alpha", AgentKind::Codex, 100, pasting);
            fx.ended(id, now_ms() + 1);
            fx.hub.orchestrate(true);
            assert_eq!(
                typed_into(&holder, 2),
                sent(&[b"\x1b[200~1) use @postgres\n2) then deploy\x1b[201~", CODEX_SUBMIT]),
                "nothing in it is read as a key, and it is submitted once"
            );
            let told = until("the chat is told", || Some(fx.view().chat).filter(|chat| chat.len() == 1));
            assert_eq!(told[0].actions, ["Sent to alpha: 1) use @postgres 2) then deploy"]);
            assert_eq!(told[0].text, format!("alpha (#{id}): Chose postgres"), "with no report the summary is told");
        }

        #[test]
        fn in_observe_a_turn_that_ended_waiting_is_left_for_you_with_what_octo_would_reply() {
            let fx = fixture("ended-observe", REPLY);
            fx.enable(Mode::Observe);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            let since = now_ms() + 1;
            fx.ended(id, since);
            fx.hub.orchestrate(true);
            let decision = fx.waits_for_you(id);
            assert!(decision.ended, "the window can tell it from a pause");
            assert_eq!((decision.since, decision.question.as_str()), (since, "Which database should it use?"));
            assert_eq!(decision.suggestion.as_ref().unwrap().text.as_deref(), Some("use postgres and go on"));
            assert_eq!(decision.problem, None);
            nothing_typed(&holder);
            let view = fx.view();
            assert_eq!(view.chat[0].actions, ["Left for you: Which database should it use?"]);
            assert_eq!((view.handled[0].by, view.handled[0].outcome), (By::Octo, Outcome::Escalated));
            let answer = UserAnswer { decision: decision.id, how: How::Allow, text: None, keys: None, remember: None };
            fx.octo().answer_from_user(&fx.hub, answer, &fx.reply);
            assert_eq!(typed_into(&holder, 2), sent(&[b"use postgres and go on", CODEX_SUBMIT]));
            thread::sleep(FOLLOW_AFTER + SETTLE);
            let stuck = fx.waits_for_you(id);
            assert_eq!(
                stuck.problem.as_deref(),
                Some("Octo's answer did not take; answer it yourself"),
                "an agent that stays quiet after the reply comes back to the user"
            );
        }

        #[test]
        fn a_turn_that_ended_before_octo_was_watching_is_not_reviewed() {
            let fx = fixture("ended-old", REPLY);
            let (old, holder) = fx.agent("old", AgentKind::Codex, 100);
            fx.ended(old, now_ms().saturating_sub(60_000));
            fx.enable(Mode::Bypass);
            for _ in 0..2 {
                fx.hub.orchestrate(true);
            }
            thread::sleep(SETTLE);
            assert!(fx.engine.calls().is_empty(), "what ended while Octo was off is not Octo's to answer");
            assert!(fx.view().decisions.is_empty() && fx.view().chat.is_empty());
            nothing_typed(&holder);
        }

        #[test]
        fn after_twenty_replies_in_a_row_the_next_turn_end_is_left_to_the_user_until_they_speak() {
            let fx = fixture("ended-limit", REPLY);
            fx.enable(Mode::Bypass);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            let mut since = now_ms() + 1;
            let mut end_turn = || {
                fx.status(id, AgentState::Working, since);
                fx.hub.orchestrate(true);
                since += 10;
                fx.ended(id, since);
                fx.hub.orchestrate(true);
            };
            let limit = usize::from(MAX_REPLIES_IN_A_ROW);
            for round in 1..=limit {
                end_turn();
                assert_eq!(typed_into(&holder, 2)[0], b"use postgres and go on");
                until("the reply is counted", || (fx.view().chat.len() == round).then_some(()));
            }
            end_turn();
            assert_eq!(fx.waits_for_you(id).problem, Some(too_many_replies()));
            nothing_typed(&holder);
            assert_eq!(fx.engine.calls().len(), limit, "the turn end beyond the limit is not judged");
            fx.octo().chat(&fx.hub, "go on with it", &fx.reply);
            until("octo answered the user", || (!fx.view().thinking).then_some(()));
            end_turn();
            assert_eq!(typed_into(&holder, 2)[0], b"use postgres and go on", "the user spoke: Octo replies again");
        }

        #[test]
        fn a_turn_end_with_a_queued_message_is_left_to_the_queue_and_reviewed_once_it_is_empty() {
            let fx = fixture("ended-queued", REPLY);
            fx.enable(Mode::Bypass);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            let since = now_ms() + 1;
            fx.status(id, AgentState::Working, since);
            fx.hub.orchestrate(true);
            let mut queue = Queue::default();
            queue.add("the user's own next message", 1).unwrap();
            fx.hub.inner().agents.get_mut(&id).unwrap().queue = queue;
            fx.ended(id, since + 10);
            for _ in 0..2 {
                fx.hub.orchestrate(true);
            }
            thread::sleep(SETTLE);
            assert!(
                fx.engine.calls().is_empty(),
                "the queued message of the user goes first, Octo does not answer too"
            );
            nothing_typed(&holder);
            fx.hub.inner().agents.get_mut(&id).unwrap().queue = Queue::default();
            fx.hub.orchestrate(true);
            until("octo reviews the turn once nothing is queued", || (!fx.engine.calls().is_empty()).then_some(()));
        }

        const CHAT_PROMPT: &str = "The user is talking to you";
        const SECOND_ROUND: &str = "you cannot ask to read again";

        fn id_on_board<'a>(prompt: &'a str, name: &str) -> &'a str {
            let line = prompt.lines().find(|line| line.starts_with('#') && line.contains(&format!(" {name} (")));
            line.and_then(|line| line.trim_start_matches('#').split_whitespace().next()).unwrap_or("0")
        }

        fn chat_script() -> Script {
            Box::new(|_, prompt| {
                if !prompt.contains(CHAT_PROMPT) {
                    return Ok(ESCALATE.to_string());
                }
                if prompt.contains("The user says:\nplease fail") {
                    return Err("claude: boom".to_string());
                }
                let (alpha, gamma) = (id_on_board(prompt, "alpha"), id_on_board(prompt, "gamma"));
                let pending = prompt.lines().find(|line| line.starts_with("decision ") && line.contains(" beta "));
                let decision = pending.and_then(|line| line.split_whitespace().nth(1)).unwrap_or("0");
                if !prompt.contains(SECOND_ROUND) {
                    return Ok(format!(r#"{{"reply":"let me look","read":[{alpha}]}}"#));
                }
                Ok(format!(
                    r#"Here it is:
{{"reply":"Done.","read":[{alpha}],"actions":[
 {{"type":"send","agent":{alpha},"text":"run the tests"}},
 {{"type":"answer","decision":{decision},"keys":["1"]}},
 {{"type":"answer","decision":{decision},"text":"again"}},
 {{"type":"stop","agent":{gamma}}},
 {{"type":"start","kind":"claude","cwd":"~","task":"fix it","session":null}},
 {{"type":"start","kind":"notepad","cwd":"~"}},
 {{"type":"send","agent":999,"text":"hello"}},
 {{"type":"dance"}}
]}}"#
                ))
            })
        }

        #[test]
        fn a_chat_turn_reads_the_screens_it_asks_for_once_and_runs_each_action() {
            let fx = fixture_with("chat", Duration::from_millis(150), chat_script());
            let missing = Config { claude_command: "orkai-definitely-missing-agent".into(), ..Config::default() };
            fx.hub.reconfigure(missing).unwrap();
            fx.enable(Mode::Observe);
            let (alpha, alpha_holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.status(alpha, AgentState::Working, 100);
            let (beta, beta_holder) = fx.agent("beta", AgentKind::Codex, 100);
            let (gamma, gamma_holder) = fx.agent("gamma", AgentKind::Codex, 100);
            fx.status(gamma, AgentState::Idle, 100);
            fx.hub.orchestrate(true);
            let pending = fx.waits_for_you(beta);
            fx.broadcasts();

            fx.octo().chat(&fx.hub, "  what is alpha doing?  ", &fx.reply);
            let asked = fx.view();
            assert!(asked.thinking);
            assert_eq!(asked.chat.len(), 1);
            assert_eq!((asked.chat[0].role, asked.chat[0].text.as_str()), (ChatRole::You, "what is alpha doing?"));
            fx.octo().chat(&fx.hub, "and beta?", &fx.reply);
            assert_eq!(fx.notice(), (Tone::Warn, "Octo is still answering your last message".to_string()));
            fx.octo().chat(&fx.hub, "   ", &fx.reply);
            let view = until("Octo answers", || Some(fx.view()).filter(|view| !view.thinking));

            assert_eq!(view.chat.len(), 2, "one turn at a time");
            let said = &view.chat[1];
            assert_eq!((said.role, said.text.as_str(), said.failed), (ChatRole::Octo, "Done.", false));
            assert_eq!(
                said.actions,
                [
                    "Sent to alpha: run the tests".to_string(),
                    format!("Answered decision {}: Pressed 1", pending.id),
                    format!("Decision {} is no longer pending", pending.id),
                    "Stopping gamma".to_string(),
                    "Could not start claude: claude is not installed on host".to_string(),
                    "Could not start notepad: it is not an agent Octo knows".to_string(),
                    "Could not send to #999: it is not running".to_string(),
                    "Skipped an action Octo wrote wrongly".to_string(),
                ]
            );
            assert_eq!(typed_into(&alpha_holder, 2), sent(&[b"run the tests", CODEX_SUBMIT]));
            assert_eq!(typed_into(&beta_holder, 1), sent(&[b"1"]));
            assert_eq!(typed_into(&gamma_holder, 1), sent(&[KILLED]));
            assert_eq!(fx.decision_of(beta), None);
            let logged =
                view.handled.iter().find(|entry| entry.agent == beta && entry.outcome == Outcome::Answered).unwrap();
            assert_eq!((logged.by, logged.summary.as_str()), (By::Octo, "Pressed 1"));

            let turns: Vec<String> = fx
                .engine
                .calls()
                .into_iter()
                .map(|call| call.2)
                .filter(|prompt| prompt.contains(CHAT_PROMPT))
                .collect();
            assert_eq!(turns.len(), 2, "the screens are read in one extra round and no more");
            let board: Vec<&str> = turns[0].lines().filter(|line| line.contains(" (codex) project ")).collect();
            assert_eq!(board.len(), 3);
            assert!(board[0].starts_with(&format!("#{beta} beta (codex)")) && board[0].contains("paused"), "{board:?}");
            assert!(
                turns[0]
                    .contains(&format!("decision {} — agent #{beta} beta paused — waiting for the user", pending.id))
            );
            assert!(turns[0].contains("The user says:\nwhat is alpha doing?") && !turns[0].contains(SECOND_ROUND));
            assert!(!turns[0].contains("User: what is alpha doing?"), "the message is not repeated as history");
            let screen = format!("Screen of agent #{alpha}, last rows:\n$ agent\n{QUESTION}");
            assert!(turns[1].starts_with(&turns[0]) && turns[1].contains(&screen), "{}", turns[1]);
            let pushed = fx.broadcasts();
            assert!(
                pushed.first().is_some_and(|view| view.thinking && view.chat.len() == 1),
                "the window sees it thinking"
            );
            assert!(pushed.last().is_some_and(|view| !view.thinking && view.chat.len() == 2));

            fx.octo().chat(&fx.hub, "please fail", &fx.reply);
            let view =
                until("the failure is told", || Some(fx.view()).filter(|view| !view.thinking && view.chat.len() == 4));
            assert_eq!((view.chat[3].text.as_str(), view.chat[3].failed), ("claude: boom", true));
            assert!(view.chat[3].actions.is_empty());
            assert_eq!(view.problem.as_deref(), Some("claude: boom"));
            let history = fx.engine.calls().pop().unwrap().2;
            assert!(history.contains("User: what is alpha doing?\nOcto: Done."), "{history}");

            let journal = fx.store.home().orchestrator_dir().join("chat.jsonl");
            until("the conversation is on disk", || {
                std::fs::read_to_string(&journal).ok().filter(|text| text.lines().count() == 4)
            });
            fx.octo().clear_chat(&fx.hub);
            assert!(fx.view().chat.is_empty());
            until("the cleared conversation leaves the disk", || (!journal.exists()).then_some(()));
        }

        #[test]
        fn from_the_chat_octo_renames_removes_and_restarts_agents_and_says_what_really_happened() {
            let fx = fixture_with(
                "crud",
                Duration::ZERO,
                Box::new(|_, prompt| {
                    if !prompt.contains(CHAT_PROMPT) {
                        return Ok(ESCALATE.to_string());
                    }
                    let (alpha, gamma) = (id_on_board(prompt, "alpha"), id_on_board(prompt, "gamma"));
                    Ok(format!(
                        r#"{{"reply":"On it.","actions":[
 {{"type":"rename","agent":{alpha},"name":"   "}},
 {{"type":"remove","agent":{alpha}}},
 {{"type":"restart","agent":{alpha}}},
 {{"type":"remove","agent":{gamma}}},
 {{"type":"remove","agent":999}},
 {{"type":"restart","agent":999}},
 {{"type":"rename","agent":999,"name":"x"}},
 {{"type":"rename","agent":{alpha},"name":"  api  "}}
]}}"#
                    ))
                }),
            );
            fx.enable(Mode::Observe);
            let (alpha, _alpha_holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.status(alpha, AgentState::Working, 100);
            let (gamma, _gamma_holder) = fx.agent("gamma", AgentKind::Codex, 100);
            fx.status(gamma, AgentState::Exited, 100);

            fx.octo().chat(&fx.hub, "tidy up", &fx.reply);
            let view = until("Octo answers", || Some(fx.view()).filter(|view| !view.thinking && view.chat.len() == 2));
            assert_eq!(
                view.chat[1].actions,
                [
                    "Could not rename alpha: agent name cannot be empty",
                    "Could not remove alpha: stop it first",
                    "Could not restart alpha: it is still running",
                    "Removed gamma",
                    "Could not remove #999: there is no such agent",
                    "Could not restart #999: there is no such agent",
                    "Could not rename #999: there is no such agent",
                    "Renamed alpha to api",
                ]
            );
            assert_eq!(fx.store.load_agent(alpha).unwrap().name, "api");
            assert!(fx.store.load_agent(gamma).is_err(), "the stopped agent left the store");
            assert!(fx.store.load_agent(alpha).is_ok(), "a running agent is never removed");
        }

        #[test]
        fn octo_talks_even_when_it_is_not_watching_and_says_when_it_has_no_engine() {
            let fx =
                fixture_with("talk", Duration::ZERO, Box::new(|_, _| Ok("Nothing is running right now.".to_string())));
            fx.octo().chat(&fx.hub, "anything running?", &fx.reply);
            let view = until("Octo says it has no engine", || Some(fx.view()).filter(|view| view.chat.len() == 2));
            assert_eq!(
                (view.chat[1].text.as_str(), view.chat[1].failed),
                ("choose an engine for Octo in its settings", true)
            );
            assert!(fx.engine.calls().is_empty());
            fx.set(SettingsChange { primary: Some(Some(AgentKind::Codex)), ..SettingsChange::default() });
            fx.octo().chat(&fx.hub, "anything running?", &fx.reply);
            let view = until("Octo answers in prose", || Some(fx.view()).filter(|view| view.chat.len() == 4));
            assert_eq!((view.chat[3].text.as_str(), view.chat[3].failed), ("Nothing is running right now.", false));
            assert_eq!(view.problem, None);
            assert!(!view.enabled && !fx.octo().is_enabled(), "talking does not turn the watching on");
            assert_eq!(fx.engine.calls()[0].0, AgentKind::Codex);
            assert!(fx.engine.calls()[0].2.contains("Agents:\n(none)"));
        }

        #[test]
        fn the_window_reads_and_saves_the_instructions_and_pages_the_activity() {
            let fx = fixture("files", ESCALATE);
            let rules = |fx: &Fixture| {
                fx.reply_where(|message| match message {
                    BridgeMsg::OrchestratorInstructions { project, text, path } => Some((project, text, path)),
                    _ => None,
                })
            };
            actions::handle(&fx.hub, PhoneMsg::OrchestratorInstructions { project: None }, &fx.reply);
            let (project, text, path) = rules(&fx);
            assert_eq!((project, text.as_str()), (None, instructions::DEFAULT));
            assert_eq!(Path::new(&path), instructions::file(fx.store.home(), None));
            actions::handle(
                &fx.hub,
                PhoneMsg::OrchestratorInstructions { project: Some("dev/octo".into()) },
                &fx.reply,
            );
            assert_eq!(rules(&fx).1, "", "a project starts without rules");
            let save = |project: Option<&str>, text: String| {
                let project = project.map(str::to_string);
                actions::handle(&fx.hub, PhoneMsg::OrchestratorSaveInstructions { project, text }, &fx.reply);
            };
            save(Some("dev/octo"), "- use pnpm\n".into());
            let (project, text, path) = rules(&fx);
            assert_eq!((project.as_deref(), text.as_str()), (Some("dev/octo"), "- use pnpm\n"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "- use pnpm\n");
            save(None, "x".repeat(instructions::MAX_BYTES + 1));
            let (tone, refused) = fx.notice();
            assert_eq!(tone, Tone::Error);
            assert!(refused.contains("64 KiB"), "{refused}");

            fx.enable(Mode::Moderate);
            let agents: Vec<AgentId> =
                (0..3).map(|index| fx.agent(&format!("agent-{index}"), AgentKind::Codex, 100).0).collect();
            fx.hub.orchestrate(true);
            for agent in &agents {
                fx.waits_for_you(*agent);
            }
            let page = |before| {
                actions::handle(&fx.hub, PhoneMsg::OrchestratorActivity { before }, &fx.reply);
                fx.reply_where(|message| match message {
                    BridgeMsg::OrchestratorActivity { items, next } => Some((items, next)),
                    _ => None,
                })
            };
            let (items, next) =
                until("the three entries are on disk", || Some(page(None)).filter(|page| page.0.len() == 3));
            assert_eq!((items.iter().map(|item| item.seq).collect::<Vec<_>>(), next), (vec![3, 2, 1], None));
            assert!(items.iter().all(|item| item.outcome == Outcome::Escalated));
            assert_eq!(page(Some(3)).0.len(), 2);
            assert_eq!(page(Some(1)), (Vec::new(), None));
        }

        fn asks(step: usize) -> String {
            format!("$ agent\r\nStep {step}: continue?\r\n\u{276f} 1. Yes\r\n  2. No\r\n")
        }

        #[test]
        fn a_new_question_inside_the_same_pause_gets_its_own_decision() {
            let fx = fixture("follow", PRESS_ONE);
            fx.enable(Mode::Moderate);
            let shown = Arc::new(Mutex::new(SCREEN.to_string()));
            let showing = Arc::clone(&shown);
            let (id, holder) =
                fx.agent_showing("alpha", AgentKind::Codex, 100, Arc::new(move |_| lock(&showing).clone()));
            fx.hub.orchestrate(true);
            assert_eq!(typed_into(&holder, 1), sent(&[b"1"]));
            *lock(&shown) = asks(2);
            assert_eq!(typed_into(&holder, 1), sent(&[b"1"]), "the next question of the same pause is answered too");
            let calls = fx.engine.calls();
            assert_eq!(calls.len(), 2);
            assert!(calls[1].2.contains("Step 2: continue?") && !calls[1].2.contains(QUESTION), "{}", calls[1].2);
            let logged =
                until("both answers are logged", || Some(fx.view().handled).filter(|handled| handled.len() == 2));
            assert_eq!((logged[0].question.as_str(), logged[1].question.as_str()), ("Step 2: continue?", QUESTION));
            assert!(logged.iter().all(|entry| entry.agent == id && entry.by == By::Octo));
            thread::sleep(FOLLOW_AFTER + SETTLE);
            assert_eq!(fx.engine.calls().len(), 2, "a screen that stays as it was asks nothing new");
            nothing_typed(&holder);
            let stuck = fx.waits_for_you(id);
            assert_eq!(stuck.problem.as_deref(), Some("Octo's answer did not take; answer it yourself"));
            assert_eq!(stuck.question, "Step 2: continue?", "an answer that changed nothing comes back to the user");
            assert!(stuck.suggestion.is_some(), "with what Octo had answered");
        }

        #[test]
        fn after_five_follow_ups_in_one_pause_the_next_question_is_left_to_the_user() {
            let fx = fixture("follow-limit", PRESS_ONE);
            fx.enable(Mode::Moderate);
            let (id, holder) = fx.agent_showing("alpha", AgentKind::Codex, 100, Arc::new(asks));
            fx.hub.orchestrate(true);
            let answers = usize::from(MAX_ANSWERS_IN_A_ROW);
            for answer in 0..answers {
                assert_eq!(typed_into(&holder, 1), sent(&[b"1"]), "answer {answer}");
            }
            let left = fx.waits_for_you(id);
            assert_eq!(left.question, format!("Step {answers}: continue?"));
            assert_eq!(
                left.problem.as_deref(),
                Some("Octo already answered 5 questions in a row here; this one is yours")
            );
            assert_eq!(left.suggestion, None);
            assert_eq!(fx.engine.calls().len(), answers, "the question beyond the limit is not judged");
            nothing_typed(&holder);
        }

        #[test]
        fn a_second_permission_asked_by_claude_in_the_same_pause_is_seen_through_its_hook() {
            let fx = fixture("follow-ask", PRESS_ONE);
            fx.enable(Mode::Bypass);
            let (id, holder) = fx.agent("alpha", AgentKind::Claude, 100);
            let asked = |detail: &str, at_ms| {
                let ask = Ask { tool: "Bash".into(), detail: detail.into(), at_ms };
                hooks::write_ask(fx.store.home(), id, &ask).unwrap();
            };
            asked("npm test", 100);
            fx.hub.orchestrate(true);
            assert_eq!(typed_into(&holder, 1), sent(&[b"\r"]));
            asked("npm run build", now_ms() + 1_000);
            assert_eq!(typed_into(&holder, 1), sent(&[b"\r"]), "the screen is the same but the hook asked again");
            let logged = until("both are logged", || Some(fx.view().handled).filter(|handled| handled.len() == 2));
            assert_eq!(logged[0].summary, "Allowed Bash: npm run build");
            assert_eq!(logged[1].summary, "Allowed Bash: npm test");
            assert!(logged.iter().all(|entry| entry.by == By::Rule));
            assert!(fx.engine.calls().is_empty());
        }

        #[test]
        fn a_judgement_whose_agent_went_on_is_stopped_and_its_second_engine_is_never_asked() {
            let fx = fixture_with("stop", Duration::from_millis(500), Box::new(|_, _| Err("claude: boom".to_string())));
            fx.enable(Mode::Moderate);
            fx.set(SettingsChange { secondary: Some(Some(AgentKind::Codex)), ..SettingsChange::default() });
            let (alpha, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            until("the engine is asked", || (fx.engine.calls().len() == 1).then_some(()));
            let judged = fx.decision_of(alpha).unwrap().id;
            fx.status(alpha, AgentState::Working, 200);
            fx.hub.orchestrate(true);
            until("its engine is stopped", || (*lock(&fx.engine.stopped) == [judged]).then_some(()));
            thread::sleep(Duration::from_millis(800));
            assert_eq!(fx.engine.calls().len(), 1, "the secondary engine is not asked about a question that is gone");
            assert_eq!(fx.view().problem, None, "a judgement that was stopped is not a failure to show");
            assert!(fx.view().handled.is_empty());
            nothing_typed(&holder);

            let (beta, _beta_holder) = fx.agent("beta", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            until("the engine is asked again", || (fx.engine.calls().len() == 2).then_some(()));
            let judged_beta = fx.decision_of(beta).unwrap().id;
            fx.set(SettingsChange { enabled: Some(false), ..SettingsChange::default() });
            until("turning Octo off stops what it was judging", || {
                lock(&fx.engine.stopped).contains(&judged_beta).then_some(())
            });
        }

        #[test]
        fn nothing_new_starts_once_octo_is_shutting_down() {
            let failing: Script = Box::new(|_, _| Err("claude: boom".to_string()));
            let fx = fixture_with("closing", Duration::from_millis(400), failing);
            fx.enable(Mode::Moderate);
            fx.set(SettingsChange { secondary: Some(Some(AgentKind::Codex)), ..SettingsChange::default() });
            for index in 0..4 {
                fx.paused(&format!("agent-{index}"), AgentKind::Codex, 100);
            }
            fx.hub.orchestrate(true);
            until("two engines run", || (fx.engine.calls().len() == MAX_ENGINE_PROCESSES).then_some(()));
            assert!(!fx.octo().is_stopping());
            fx.octo().shut_down();
            assert!(fx.octo().is_stopping());
            thread::sleep(Duration::from_millis(1_200));
            assert_eq!(
                fx.engine.calls().len(),
                MAX_ENGINE_PROCESSES,
                "neither the queued judgements nor the secondary engine start while the app closes"
            );
        }

        #[test]
        fn an_answer_or_a_dismissal_given_while_octo_still_judges_stops_its_engine_and_counts_once() {
            let fx = fixture_with("claim", Duration::from_millis(600), Box::new(|_, _| Ok(PRESS_ONE.to_string())));
            fx.enable(Mode::Moderate);
            let (alpha, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            let (beta, beta_holder) = fx.agent("beta", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            let read = |agent: AgentId| {
                until("the question is read", || fx.decision_of(agent).filter(|decision| !decision.question.is_empty()))
            };
            let (first, second) = (read(alpha), read(beta));
            until("both are being judged", || (fx.engine.calls().len() == 2).then_some(()));
            let typed = || UserAnswer {
                decision: first.id,
                how: How::Text,
                text: Some("mine".into()),
                keys: None,
                remember: Some("answer these yourself".into()),
            };
            fx.octo().answer_from_user(&fx.hub, typed(), &fx.reply);
            fx.octo().answer_from_user(&fx.hub, typed(), &fx.reply);
            let dismiss = UserAnswer { decision: second.id, how: How::Dismiss, text: None, keys: None, remember: None };
            fx.octo().answer_from_user(&fx.hub, dismiss, &fx.reply);
            assert_eq!(fx.notice(), (Tone::Warn, "that decision is no longer pending".to_string()), "the second tap");
            assert_eq!(typed_into(&holder, 2), sent(&[b"mine", b"\r"]));
            until("both engines are stopped", || {
                let stopped = lock(&fx.engine.stopped);
                (stopped.contains(&first.id) && stopped.contains(&second.id)).then_some(())
            });
            thread::sleep(Duration::from_millis(900));
            nothing_typed(&holder);
            nothing_typed(&beta_holder);
            assert_eq!(
                instructions::read(fx.store.home(), Some(&first.project)).unwrap(),
                "- answer these yourself\n",
                "a rule sent twice by a double tap is remembered once"
            );
            let logged = fx.view().handled;
            assert_eq!(logged.len(), 1, "the verdicts that came too late are neither applied nor logged");
            assert_eq!((logged[0].by, logged[0].summary.as_str()), (By::You, "Typed: mine"));
        }

        #[test]
        fn shutting_down_stops_every_engine_and_saves_what_was_not_yet_on_disk() {
            let fx = fixture("shutdown", ESCALATE);
            fx.enable(Mode::Moderate);
            let (id, _holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            fx.waits_for_you(id);
            assert_eq!(fx.engine.stopped_all.load(Ordering::SeqCst), 0);
            fx.octo().shut_down();
            assert_eq!(fx.engine.stopped_all.load(Ordering::SeqCst), 1);
            let journal = std::fs::read_to_string(fx.store.home().orchestrator_dir().join("activity.jsonl")).unwrap();
            assert_eq!(journal.lines().count(), 1, "nothing logged is lost when the app closes");
        }

        #[test]
        fn a_judgement_that_cannot_start_is_left_to_the_user_with_the_reason() {
            let fx = fixture_with("give-up", Duration::from_millis(500), Box::new(|_, _| Ok(PRESS_ONE.to_string())));
            fx.enable(Mode::Moderate);
            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(true);
            until("the question is read", || fx.decision_of(id).filter(|decision| !decision.question.is_empty()));
            let judged = fx.decision_of(id).unwrap().id;
            fx.octo().give_up(&fx.hub, Some(judged));
            let left = fx.waits_for_you(id);
            assert_eq!(left.problem.as_deref(), Some("Octo could not start judging this; answer it yourself"));
            thread::sleep(Duration::from_millis(800));
            nothing_typed(&holder);
            assert_eq!(fx.waits_for_you(id).suggestion, None, "an answer that comes for it later is not used");
        }

        struct Phone(Vec<BridgeMsg>);

        impl Outbox for Phone {
            fn deliver(&mut self, plain: &[u8]) -> std::io::Result<()> {
                self.0.push(serde_json::from_slice(plain).map_err(std::io::Error::other)?);
                Ok(())
            }
        }

        fn bridge_at(store: &Store) -> (Arc<Hub>, Peer, Phone) {
            let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
            let hub = Hub::new(launcher, "bridge".into());
            let peer = Peer::join(&hub);
            (hub, peer, Phone(Vec::new()))
        }

        fn phone_sees<T>(peer: &mut Peer, phone: &mut Phone, wanted: impl Fn(&BridgeMsg) -> Option<T>) -> T {
            let deadline = Instant::now() + WAIT;
            while Instant::now() < deadline {
                peer.wait(phone).unwrap();
                if let Some(found) = phone.0.iter().find_map(&wanted) {
                    return found;
                }
            }
            panic!("the phone never saw it; it saw {} messages", phone.0.len());
        }

        fn view_where(
            peer: &mut Peer,
            phone: &mut Phone,
            check: impl Fn(&OrchestratorView) -> bool,
        ) -> OrchestratorView {
            phone_sees(peer, phone, |message| match message {
                BridgeMsg::Orchestrator(view) if check(view) => Some(view.clone()),
                _ => None,
            })
        }

        fn turn_on() -> PhoneMsg {
            PhoneMsg::OrchestratorSet(SettingsChange {
                enabled: Some(true),
                mode: Some(Mode::Moderate),
                primary: Some(Some(AgentKind::Claude)),
                ..SettingsChange::default()
            })
        }

        #[test]
        fn a_phone_turns_octo_on_answers_and_talks_through_the_bridge() {
            let fx = fixture_with(
                "relay",
                Duration::ZERO,
                Box::new(|_, prompt| {
                    let answer = if prompt.contains(CHAT_PROMPT) { "All quiet." } else { ESCALATE };
                    Ok(answer.to_string())
                }),
            );
            let home = fx.store.home().clone();
            let (bridge, mut peer, mut phone) = bridge_at(&fx.store);
            assert!(bridge.orchestrator().is_none(), "the hub of the bridge never orchestrates");
            fx.octo().set_relaying(true);
            fx.hub.orchestrate(true);
            view_where(&mut peer, &mut phone, |view| view.online && !view.enabled);

            peer.handle(turn_on(), &mut phone).unwrap();
            assert!(relay::has_commands(&home), "the command waits in the inbox of the desktop");
            fx.hub.orchestrate(false);
            thread::sleep(SETTLE);
            assert!(!fx.octo().is_enabled(), "while Octo is off its inbox is only looked at when the hub rescans");
            fx.hub.orchestrate(true);
            until("the phone turned Octo on", || fx.octo().is_enabled().then_some(()));
            let on = view_where(&mut peer, &mut phone, |view| view.online && view.enabled);
            assert_eq!((on.mode, on.primary), (Mode::Moderate, Some(AgentKind::Claude)));

            let (id, holder) = fx.agent("alpha", AgentKind::Codex, 100);
            fx.hub.orchestrate(false);
            let pending = view_where(&mut peer, &mut phone, |view| {
                view.decisions.iter().any(|decision| {
                    decision.agent == id && decision.status == DecisionStatus::NeedsYou && !decision.question.is_empty()
                })
            });
            let decision = pending.decisions[0].clone();
            assert_eq!(decision.question, QUESTION);
            let allow = UserAnswer { decision: decision.id, how: How::Allow, text: None, keys: None, remember: None };
            peer.handle(PhoneMsg::OrchestratorAnswer(allow), &mut phone).unwrap();
            nothing_typed(&holder);
            fx.hub.orchestrate(false);
            assert_eq!(typed_into(&holder, 1), sent(&[b"\r"]), "the answer of the phone reaches the agent");
            let answered =
                view_where(&mut peer, &mut phone, |view| view.handled.iter().any(|entry| entry.by == By::You));
            assert_eq!(answered.handled[0].summary, "Allowed it");
            assert!(answered.decisions.is_empty());

            peer.handle(PhoneMsg::OrchestratorChat { text: "anything running?".into() }, &mut phone).unwrap();
            fx.hub.orchestrate(false);
            let talked = view_where(&mut peer, &mut phone, |view| view.chat.len() == 2 && !view.thinking);
            assert_eq!(
                (talked.chat[0].text.as_str(), talked.chat[1].text.as_str()),
                ("anything running?", "All quiet.")
            );
            peer.handle(PhoneMsg::OrchestratorClearChat, &mut phone).unwrap();
            fx.hub.orchestrate(false);
            until("the phone cleared the conversation", || fx.view().chat.is_empty().then_some(()));
            assert!(!relay::has_commands(&home), "every command was read once and deleted");

            peer.handle(PhoneMsg::OrchestratorInstructions { project: None }, &mut phone).unwrap();
            let rules = phone_sees(&mut peer, &mut phone, |message| match message {
                BridgeMsg::OrchestratorInstructions { project: None, text, .. } => Some(text.clone()),
                _ => None,
            });
            assert_eq!(rules, instructions::DEFAULT, "the bridge reads the file itself");
            let project = Some(decision.project.clone());
            let save =
                PhoneMsg::OrchestratorSaveInstructions { project: project.clone(), text: "- from the phone\n".into() };
            peer.handle(save, &mut phone).unwrap();
            phone_sees(&mut peer, &mut phone, |message| match message {
                BridgeMsg::OrchestratorInstructions { project: Some(_), text, .. } => Some(text.clone()),
                _ => None,
            });
            assert_eq!(
                instructions::read(&home, project.as_deref()).unwrap(),
                "- from the phone\n",
                "and writes the file the desktop reads before each judgement"
            );
            until("the activity is on disk", || {
                peer.handle(PhoneMsg::OrchestratorActivity { before: None }, &mut phone).unwrap();
                thread::sleep(Duration::from_millis(50));
                peer.pump(&mut phone).unwrap();
                phone.0.iter().find_map(|message| match message {
                    BridgeMsg::OrchestratorActivity { items, .. } if items.len() == 2 => Some(()),
                    _ => None,
                })
            });
        }

        #[test]
        fn a_phone_is_told_when_octo_is_not_open_on_the_computer() {
            let dir = std::env::temp_dir().join(format!("orkai-hub-offline-{}-{}", std::process::id(), now_ms()));
            let store = Store::open(Home::at(dir.join("home"))).unwrap();
            let home = store.home().clone();
            let last =
                OrchestratorView { online: true, enabled: true, mode: Mode::Bypass, ..OrchestratorView::default() };
            relay::write_view(&home, &last).unwrap();
            let (_bridge, mut peer, mut phone) = bridge_at(&store);
            let shown = view_where(&mut peer, &mut phone, |_| true);
            assert!(!shown.online, "nobody holds the lock of the desktop");
            assert_eq!((shown.enabled, shown.mode), (true, Mode::Bypass), "the last view it wrote is still shown");

            peer.handle(PhoneMsg::Orchestrator, &mut phone).unwrap();
            let allow = UserAnswer { decision: 1, how: How::Allow, text: None, keys: None, remember: None };
            let commands = [
                turn_on(),
                PhoneMsg::OrchestratorAnswer(allow),
                PhoneMsg::OrchestratorChat { text: "hi".into() },
                PhoneMsg::OrchestratorClearChat,
            ];
            let refused = commands.len();
            for command in commands {
                peer.handle(command, &mut phone).unwrap();
            }
            let warned = |message: &BridgeMsg| matches!(message, BridgeMsg::Notice { text, tone: Tone::Warn } if text == relay::OFFLINE);
            until("every command is refused", || {
                peer.wait(&mut phone).unwrap();
                (phone.0.iter().filter(|message| warned(message)).count() == refused).then_some(())
            });
            assert!(!relay::has_commands(&home), "nothing is queued for a desktop that is not there");

            peer.handle(PhoneMsg::OrchestratorInstructions { project: None }, &mut phone).unwrap();
            let rules = phone_sees(&mut peer, &mut phone, |message| match message {
                BridgeMsg::OrchestratorInstructions { text, .. } => Some(text.clone()),
                _ => None,
            });
            assert_eq!(rules, instructions::DEFAULT, "the files can be read without the desktop");
            peer.handle(PhoneMsg::OrchestratorActivity { before: None }, &mut phone).unwrap();
            let page = phone_sees(&mut peer, &mut phone, |message| match message {
                BridgeMsg::OrchestratorActivity { items, next } => Some((items.len(), *next)),
                _ => None,
            });
            assert_eq!(page, (0, None));

            let held = relay::hold(&home).unwrap();
            view_where(&mut peer, &mut phone, |view| view.online);
            drop(held);
            until("the desktop closing is noticed", || {
                peer.wait(&mut phone).unwrap();
                let mut views = phone.0.iter().filter_map(|message| match message {
                    BridgeMsg::Orchestrator(view) => Some(view.online),
                    _ => None,
                });
                (views.next_back() == Some(false)).then_some(())
            });
            drop(peer);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn the_desktop_reads_its_inbox_only_while_the_phone_bridge_is_on_and_drops_stale_commands() {
            let fx = fixture("inbox", ESCALATE);
            let home = fx.store.home().clone();
            relay::send_command(&home, &turn_on(), now_ms()).unwrap();
            for _ in 0..3 {
                fx.hub.orchestrate(true);
            }
            thread::sleep(SETTLE);
            assert!(!fx.octo().is_awake() && !fx.octo().is_enabled());
            assert!(relay::has_commands(&home), "with the bridge off nothing is read");
            assert!(!relay::view_file(&home).exists(), "and no view is written for a phone that cannot come");
            assert_eq!(relay::take_commands(&home, now_ms()).len(), 1);

            fx.octo().set_relaying(true);
            assert!(fx.octo().is_awake(), "a phone bridge that is on keeps the relay awake even with Octo off");
            relay::send_command(&home, &turn_on(), now_ms() - relay::COMMAND_TTL_MS - 1_000).unwrap();
            fx.hub.orchestrate(true);
            until("the stale command is taken", || (!relay::has_commands(&home)).then_some(()));
            thread::sleep(SETTLE);
            assert!(!fx.octo().is_enabled(), "a command that waited more than a minute is dropped");
            let written = until("the phone is told Octo is off", || std::fs::metadata(relay::view_file(&home)).ok());
            let told: OrchestratorView =
                serde_json::from_slice(&std::fs::read(relay::view_file(&home)).unwrap()).unwrap();
            assert!(told.online && !told.enabled);
            for _ in 0..3 {
                fx.hub.orchestrate(true);
            }
            thread::sleep(SETTLE);
            let after = std::fs::metadata(relay::view_file(&home)).unwrap();
            assert_eq!(after.modified().unwrap(), written.modified().unwrap(), "and it is told once, not every tick");

            relay::send_command(&home, &turn_on(), now_ms()).unwrap();
            fx.hub.orchestrate(true);
            until("a fresh command turns Octo on", || fx.octo().is_enabled().then_some(()));
            until("and the new view is written", || {
                let view: Option<OrchestratorView> =
                    std::fs::read(relay::view_file(&home)).ok().and_then(|data| serde_json::from_slice(&data).ok());
                view.filter(|view| view.enabled)
            });
            fx.octo().set_relaying(false);
            assert!(fx.octo().is_awake(), "Octo itself is on now");
            fx.set(SettingsChange { enabled: Some(false), ..SettingsChange::default() });
            assert!(!fx.octo().is_awake(), "off and without a phone bridge every tick is skipped again");
        }

        #[test]
        fn the_hub_learns_from_its_scan_whether_the_phone_bridge_is_on() {
            let fx = fixture("relaying", ESCALATE);
            let mut ui = fx.store.load_ui();
            ui.pwa = true;
            fx.store.save_ui(&ui).unwrap();
            assert!(!fx.octo().is_relaying());
            fx.hub.rescan();
            assert!(fx.octo().is_relaying() && fx.octo().is_awake());
            ui.pwa = false;
            fx.store.save_ui(&ui).unwrap();
            fx.hub.rescan();
            assert!(!fx.octo().is_relaying() && !fx.octo().is_awake());
        }

        #[test]
        fn a_serving_hub_holds_the_orchestrator_role_and_takes_commands_from_the_cli_with_no_phone_bridge() {
            let fx = fixture_built("serving", Duration::ZERO, Box::new(|_, _| Ok(ESCALATE.to_string())), true);
            let (home, server) = (fx.store.home().clone(), &fx.hub);
            assert_eq!(server.phones(), 0);
            assert!(relay::desktop_present(&home), "the server holds the role a desktop would hold");
            let launcher =
                Launcher::new(fx.store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
            let cli = Hub::new(launcher, "host".into());
            let (reply, replies) = channel();
            actions::handle(&cli, turn_on(), &reply);
            assert!(
                replies.try_iter().all(|event| !matches!(event, Event::Reply(BridgeMsg::Notice { .. }))),
                "the command is forwarded, not answered with the offline notice"
            );
            until("the server turns Octo on", || server.orchestrator().unwrap().is_enabled().then_some(()));
            until("and writes the view for the CLI", || {
                let view: Option<OrchestratorView> =
                    std::fs::read(relay::view_file(&home)).ok().and_then(|data| serde_json::from_slice(&data).ok());
                view.filter(|view| view.enabled && view.online)
            });
            assert!(!relay::has_commands(&home));

            let beside = Hub::open_serving(&home).unwrap();
            assert!(beside.orchestrator().is_none(), "only one Octo holds the role of a data folder");
        }
    }

    fn listening_link() -> (Link, std::sync::mpsc::Receiver<Vec<u8>>) {
        use crate::model::RuntimeInfo;
        use crate::protocol::{PROTOCOL_VERSION, Welcome};
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (typed, heard) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            ClientMsg::read(&mut stream).unwrap();
            let welcome = Welcome { agent_id: 1, protocol: PROTOCOL_VERSION, version: "test".into(), holder_pid: 1 };
            std::io::Write::write_all(&mut stream, &HolderMsg::Welcome(welcome).to_frame()).unwrap();
            while let Ok(message) = ClientMsg::read(&mut stream) {
                if let ClientMsg::Input(bytes) = message {
                    let _ = typed.send(bytes);
                }
            }
        });
        let runtime = RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port,
            token: "test".into(),
            started_at_ms: 1,
            protocol: PROTOCOL_VERSION,
            version: "test".into(),
            exe: None,
        };
        let (conn, _, _) = client::connect(&runtime).unwrap();
        (Link::Live(Arc::new(conn)), heard)
    }

    const HEARD_WITHIN: Duration = Duration::from_secs(30);

    struct QueueFixture {
        hub: Arc<Hub>,
        id: AgentId,
        heard: std::sync::mpsc::Receiver<Vec<u8>>,
        dir: std::path::PathBuf,
    }

    impl QueueFixture {
        fn new(tag: &str, kind: AgentKind) -> Self {
            Self::with_runner(tag, kind, Arc::new(pullrequest::System))
        }

        fn with_runner(tag: &str, kind: AgentKind, runner: Arc<dyn Runner>) -> Self {
            let dir = std::env::temp_dir().join(format!("orkai-hub-queue-{tag}-{}-{}", std::process::id(), now_ms()));
            let (store, mut record) = record_of(&dir, 1, 1);
            record.kind = kind;
            store.save_agent(&record).unwrap();
            let id = record.id;
            store
                .edit_queue(id, |queue| {
                    queue.add("first", 1)?;
                    queue.add("second", 2)?;
                    Ok(())
                })
                .unwrap();
            let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
            let hub = Hub::with_runner(launcher, "host".into(), runner);
            let (link, heard) = listening_link();
            let mut tracked = tracked_agent(record, link, Some(report_of_a_run(1, AgentState::Done)));
            tracked.queue = store.read_queue(id).unwrap();
            hub.inner().agents.insert(id, tracked);
            Self { hub, id, heard, dir }
        }

        fn status(&self, state: AgentState, since: u64, turn_ended: bool) {
            let mut inner = self.hub.inner();
            let status = inner.agents.get_mut(&self.id).unwrap().status.as_mut().unwrap();
            status.state = state;
            status.state_since_ms = since;
            status.last_turn_ms = Some(1_000);
            status.turn_started_ms = (!turn_ended).then_some(since);
        }

        fn typed(&self) -> Vec<String> {
            let mut lines = Vec::new();
            while let Ok(bytes) = self.heard.recv_timeout(HEARD_WITHIN) {
                if bytes != crate::pwa::server::SUBMIT {
                    lines.push(String::from_utf8(bytes).unwrap());
                } else {
                    break;
                }
            }
            lines
        }

        fn quiet(&self) -> bool {
            self.heard.recv_timeout(Duration::from_millis(600)).is_err()
        }

        fn waiting(&self) -> Vec<String> {
            self.hub.store().read_queue(self.id).unwrap().items().iter().map(|item| item.text.clone()).collect()
        }
    }

    impl Drop for QueueFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn the_next_queued_message_is_typed_once_per_end_of_turn() {
        let fx = QueueFixture::new("once", AgentKind::Claude);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        fx.hub.drain_queues();
        assert_eq!(fx.typed(), ["first"]);
        assert!(fx.quiet());
        fx.hub.drain_queues();
        fx.hub.drain_queues();
        assert!(fx.quiet(), "the same end of turn sends nothing more");
        assert_eq!(fx.waiting(), ["second"]);
        fx.status(AgentState::Idle, now_ms() - 30_000, true);
        fx.hub.drain_queues();
        assert_eq!(fx.typed(), ["second"]);
        assert!(fx.waiting().is_empty());
        assert!(fx.hub.inner().agents[&fx.id].queue.is_empty());
    }

    #[test]
    fn nothing_is_typed_while_the_agent_works_waits_on_you_or_has_only_just_stopped() {
        let fx = QueueFixture::new("quiet", AgentKind::Claude);
        fx.status(AgentState::Working, now_ms() - 60_000, false);
        fx.hub.drain_queues();
        fx.status(AgentState::Paused, now_ms() - 60_000, false);
        fx.hub.drain_queues();
        fx.status(AgentState::Done, now_ms(), true);
        fx.hub.drain_queues();
        assert!(fx.quiet());
        assert_eq!(fx.waiting(), ["first", "second"]);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        fx.hub.drain_queues();
        assert_eq!(fx.typed(), ["first"]);
    }

    #[test]
    fn a_shell_never_drains_its_queue() {
        let fx = QueueFixture::new("shell", AgentKind::Terminal);
        fx.status(AgentState::Idle, now_ms() - 60_000, true);
        fx.hub.drain_queues();
        assert!(fx.quiet());
        assert_eq!(fx.waiting(), ["first", "second"]);
    }

    #[test]
    fn sending_one_now_takes_it_out_of_the_queue_wherever_it_stands() {
        let fx = QueueFixture::new("now", AgentKind::Claude);
        fx.status(AgentState::Working, now_ms() - 60_000, false);
        let second = fx.hub.store().read_queue(fx.id).unwrap().items()[1].id;
        queue::send_next(&fx.hub, fx.id, Some(second)).unwrap();
        assert_eq!(fx.typed(), ["second"]);
        assert_eq!(fx.waiting(), ["first"]);
        assert_eq!(fx.hub.agent_view(fx.id).unwrap().queue.len(), 1);
        assert!(queue::send_next(&fx.hub, fx.id, Some(second)).is_err(), "it is gone now");
    }

    fn wait_until(secs: u64, done: impl Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if done() {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        done()
    }

    #[test]
    fn the_last_queued_message_is_typed_when_no_window_or_phone_is_connected() {
        let fx = QueueFixture::new("last", AgentKind::Claude);
        fx.hub.store().edit_queue(fx.id, |queue| queue.take(None).map(|_| ())).unwrap();
        fx.hub.inner().agents.get_mut(&fx.id).unwrap().queue = fx.hub.store().read_queue(fx.id).unwrap();
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        fx.hub.resume_queues();
        assert!(fx.hub.inner().watching, "the loop runs with nobody connected");
        assert_eq!(fx.typed(), ["second"], "the only queued message reaches the agent");
        assert!(fx.waiting().is_empty());
        assert!(wait_until(30, || !fx.hub.inner().watching), "with the queue empty the loop stops");
    }

    #[test]
    fn a_message_that_could_not_be_typed_goes_back_to_the_front_of_the_queue() {
        let fx = QueueFixture::new("back", AgentKind::Claude);
        {
            let mut inner = fx.hub.inner();
            let tracked = inner.agents.get_mut(&fx.id).unwrap();
            tracked.link = Link::Pending;
            tracked.status = None;
        }
        assert!(queue::send_next(&fx.hub, fx.id, None).is_err(), "nothing to type into yet");
        assert_eq!(fx.waiting(), ["first", "second"], "a message is never lost");
        assert_eq!(fx.hub.inner().draining, 0, "a failed send lets go of the loop");
    }

    #[test]
    fn nothing_is_typed_over_what_the_user_is_typing() {
        let fx = QueueFixture::new("draft", AgentKind::Claude);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        fx.hub.inner().agents.get_mut(&fx.id).unwrap().status.as_mut().unwrap().input_at_ms = now_ms() - 200;
        fx.hub.drain_queues();
        assert!(fx.quiet(), "a draft in progress is left alone");
        assert_eq!(fx.waiting(), ["first", "second"]);
        assert!(fx.hub.inner().drained.is_empty(), "it is tried again, not given up for this end of turn");
        assert!(queue::drain(&fx.hub, fx.id, 1).is_ok(), "an end of turn that is over is not drained");
        let since = fx.hub.inner().agents[&fx.id].status.as_ref().unwrap().state_since_ms;
        assert!(queue::drain(&fx.hub, fx.id, since).is_err(), "the pop itself checks for a draft again");
        assert!(fx.quiet());
        fx.hub.inner().agents.get_mut(&fx.id).unwrap().status.as_mut().unwrap().input_at_ms = now_ms() - 3_000;
        fx.hub.drain_queues();
        assert_eq!(fx.typed(), ["first"]);
    }

    #[test]
    fn an_end_of_turn_whose_send_failed_is_tried_again() {
        let fx = QueueFixture::new("retry", AgentKind::Claude);
        let since = 5_000;
        fx.hub.inner().drained.insert(fx.id, since);
        fx.hub.retry_drain(fx.id, since + 1);
        assert_eq!(fx.hub.inner().drained.get(&fx.id), Some(&since), "another end of turn is left alone");
        fx.hub.retry_drain(fx.id, since);
        assert!(fx.hub.inner().drained.is_empty());
    }

    #[test]
    fn a_queue_is_never_drained_by_a_second_process_while_a_desktop_is_open() {
        let fx = QueueFixture::new("presence", AgentKind::Claude);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        let _held = relay::hold(fx.hub.store().home()).unwrap();
        assert!(!fx.hub.drains_queues());
        assert!(queue::drain(&fx.hub, fx.id, 1).is_ok(), "another end of turn is not its business");
        let since = fx.hub.inner().agents[&fx.id].status.as_ref().unwrap().state_since_ms;
        assert!(queue::drain(&fx.hub, fx.id, since).is_err(), "the desktop that opened since owns the queue");
        assert!(fx.quiet());
        assert_eq!(fx.waiting(), ["first", "second"]);
    }

    #[test]
    fn the_queue_of_an_agent_that_is_gone_can_be_cleared_and_does_not_keep_the_loop_running() {
        let fx = QueueFixture::new("dead", AgentKind::Claude);
        {
            let mut inner = fx.hub.inner();
            let tracked = inner.agents.get_mut(&fx.id).unwrap();
            tracked.link = Link::Exited(ExitInfo { code: Some(0), error: None, at_ms: 1 });
            tracked.status = None;
        }
        let first = fx.hub.store().read_queue(fx.id).unwrap().items()[0].id;
        let (reply, rx) = std::sync::mpsc::channel();
        crate::pwa::actions::handle(&fx.hub, PhoneMsg::QueueRemove { agent: fx.id, id: first }, &reply);
        assert_eq!(rx.try_iter().count(), 0, "nothing refused");
        assert_eq!(fx.waiting(), ["second"]);
        assert_eq!(fx.hub.agent_view(fx.id).unwrap().queue.len(), 1);
        crate::pwa::actions::handle(
            &fx.hub,
            PhoneMsg::Enqueue { agent: fx.id, text: "more".into(), now: false },
            &reply,
        );
        assert_eq!(rx.try_iter().count(), 1, "but nothing new is queued for it");
        fx.hub.resume_queues();
        assert!(wait_until(30, || !fx.hub.inner().watching), "a queue that can never drain does not keep the loop");
    }

    #[test]
    fn review_comments_are_fetched_on_demand_queued_once_and_sent_to_a_free_agent() {
        let gh = Gh::saying(
            r#"{"data":{"repository":{"pullRequest":{"state":"OPEN",
            "reviewThreads":{"pageInfo":{"hasNextPage":false},"nodes":[{"isResolved":false,"isOutdated":false,"path":"a.rs","line":7,
                "comments":{"nodes":[{"author":{"login":"reviewer"},"body":"Fix the missing case"}]}}]},
            "reviews":{"nodes":[],"pageInfo":{"hasNextPage":false}}
        }}}}"#,
        );
        let fx = QueueFixture::with_runner("pr-comments", AgentKind::Claude, gh.clone());
        let mut record = fx.hub.store().load_agent(fx.id).unwrap();
        record.worktree = Some(Worktree {
            repo: fx.dir.clone(),
            path: fx.dir.clone(),
            branch: "test".into(),
            base: "HEAD".into(),
            source: fx.dir.clone(),
            base_branch: Some("main".into()),
        });
        record.pr = Some(crate::model::PullRequest {
            number: 42,
            url: "https://github.com/acme/app/pull/42".into(),
            alerted: None,
        });
        fx.hub.store().save_agent(&record).unwrap();
        fx.hub.inner().agents.get_mut(&fx.id).unwrap().record = record;
        fx.status(AgentState::Working, now_ms(), false);
        let request = || {
            let (tx, rx) = std::sync::mpsc::channel();
            crate::pwa::actions::handle(&fx.hub, PhoneMsg::PrComments { agent: fx.id }, &tx);
            drop(tx);
            replies(&rx)
        };
        assert_eq!(gh.calls(), 0, "there is no background fetch");
        let first = request();
        assert!(
            matches!(&first[..], [BridgeMsg::Notice { tone: Tone::Success, text }] if text.contains("1 review comments on PR #42"))
        );
        assert_eq!(fx.waiting().len(), 3);
        let task = fx.waiting().pop().unwrap();
        assert!(task.contains("a.rs:7 (reviewer): Fix the missing case"));
        assert!(task.contains("push to the same branch"));
        let again = request();
        assert!(matches!(&again[..], [BridgeMsg::Notice { tone: Tone::Info, .. }]));
        assert_eq!(fx.waiting().len(), 3, "an identical task is not added twice");
        let (_, queue) = fx
            .hub
            .store()
            .edit_queue(fx.id, |queue| queue.take(None).and_then(|_| queue.take(None)).and_then(|_| queue.take(None)))
            .unwrap();
        fx.hub.set_queue(fx.id, queue);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        request();
        let delivered = task.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(fx.typed(), std::slice::from_ref(&delivered));
        assert!(fx.waiting().is_empty());
        assert!(matches!(&request()[..], [BridgeMsg::Notice { tone: Tone::Info, .. }]));
        assert!(fx.quiet(), "an immediate repeat is not typed twice");
        let (_, queue) = fx
            .hub
            .store()
            .edit_queue(fx.id, |queue| {
                for _ in 0..queue::MAX_QUEUED {
                    queue.add("later", now_ms())?;
                }
                Ok(())
            })
            .unwrap();
        fx.hub.set_queue(fx.id, queue);
        assert!(queue::enqueue_unique(&fx.hub, fx.id, "changed review").unwrap());
        assert_eq!(fx.typed(), ["changed review"], "a full queue does not block immediate delivery");
        assert_eq!(fx.waiting().len(), queue::MAX_QUEUED);
        gh.says(r#"{"data":{"repository":{"pullRequest":{"state":"OPEN","reviewThreads":{"pageInfo":{"hasNextPage":false},"nodes":[]},"reviews":{"nodes":[],"pageInfo":{"hasNextPage":false}}}}}}"#);
        assert!(
            matches!(&request()[..], [BridgeMsg::Notice { tone: Tone::Info, text }] if text == "no open review comments on PR #42")
        );
        gh.says(r#"{"data":{"repository":{"pullRequest":{"state":"CLOSED"}}}}"#);
        assert!(
            matches!(&request()[..], [BridgeMsg::Notice { tone: Tone::Error, text }] if text.contains("PR #42 is not open"))
        );
        assert_eq!(fx.waiting().len(), queue::MAX_QUEUED, "a closed PR never adds a task");
        assert!(fx.quiet());
        assert!(gh.seen().iter().all(|line| line.starts_with("Gh api graphql ") && !line.contains("mutation")));
    }

    #[test]
    fn concurrent_unique_review_deliveries_type_only_one_message() {
        let fx = QueueFixture::new("unique-live", AgentKind::Claude);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let hub = Arc::clone(&fx.hub);
                let barrier = Arc::clone(&barrier);
                let id = fx.id;
                thread::spawn(move || {
                    barrier.wait();
                    queue::enqueue_unique(&hub, id, "fix review").unwrap()
                })
            })
            .collect();
        assert_eq!(workers.into_iter().map(|worker| usize::from(worker.join().unwrap())).sum::<usize>(), 1);
        assert_eq!(fx.typed(), ["fix review"]);
        assert!(fx.quiet());
        assert_eq!(fx.waiting(), ["first", "second"]);
    }

    #[test]
    fn a_unique_review_that_did_not_reach_the_terminal_can_be_retried() {
        let mut fx = QueueFixture::new("unique-failure", AgentKind::Claude);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        {
            let inner = fx.hub.inner();
            let Link::Live(conn) = &inner.agents[&fx.id].link else { panic!("live fixture") };
            conn.close();
        }
        assert!(
            queue::enqueue_unique(&fx.hub, fx.id, "fix review").is_err(),
            "a failed immediate delivery does not report success"
        );
        assert!(
            !fx.hub.store().read_queue(fx.id).unwrap().has_delivery_receipt(),
            "a failed send releases its reservation"
        );
        let (link, heard) = listening_link();
        fx.hub.inner().agents.get_mut(&fx.id).unwrap().link = link;
        fx.heard = heard;
        assert!(queue::enqueue_unique(&fx.hub, fx.id, "fix review").unwrap());
        assert_eq!(fx.typed(), ["fix review"]);
        assert!(!queue::enqueue_unique(&fx.hub, fx.id, "fix review").unwrap());
    }

    #[test]
    fn a_free_agent_gets_the_message_now_and_a_busy_one_queues_it_even_if_the_sender_thought_otherwise() {
        let fx = QueueFixture::new("now-state", AgentKind::Claude);
        let (reply, rx) = std::sync::mpsc::channel();
        let enqueue = |text: &str| PhoneMsg::Enqueue { agent: fx.id, text: text.into(), now: true };
        fx.status(AgentState::Working, now_ms() - 60_000, false);
        crate::pwa::actions::handle(&fx.hub, enqueue("third"), &reply);
        assert!(fx.quiet(), "a working agent is not typed into");
        assert_eq!(fx.waiting(), ["first", "second", "third"]);
        fx.status(AgentState::Paused, now_ms() - 60_000, false);
        crate::pwa::actions::handle(&fx.hub, enqueue("fourth"), &reply);
        assert!(fx.quiet(), "neither is one waiting for an answer");
        assert_eq!(fx.waiting(), ["first", "second", "third", "fourth"]);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        crate::pwa::actions::handle(&fx.hub, enqueue("fifth"), &reply);
        assert_eq!(fx.typed(), ["fifth"]);
        assert_eq!(fx.waiting().len(), 4);
        assert_eq!(rx.try_iter().count(), 0);
    }

    #[test]
    fn a_queue_asks_the_other_processes_for_the_file_before_changing_it() {
        let fx = QueueFixture::new("lock", AgentKind::Claude);
        let store = fx.hub.store().clone();
        let id = fx.id;
        let held = relay::lock_for(&store.home().queue_lock(id), Duration::from_secs(1)).unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let popped = store.edit_queue(id, |queue| queue.take(None)).map(|(item, _)| item.text);
            let _ = done.send(popped);
        });
        assert!(finished.recv_timeout(Duration::from_millis(300)).is_err(), "it waits while another process edits");
        assert_eq!(fx.waiting(), ["first", "second"]);
        drop(held);
        assert_eq!(finished.recv_timeout(HEARD_WITHIN).unwrap().unwrap(), "first");
        assert_eq!(fx.waiting(), ["second"]);
    }

    #[test]
    fn a_queue_holds_the_orchestrator_back_only_while_it_will_really_be_drained() {
        let fx = QueueFixture::new("holds", AgentKind::Claude);
        assert!(fx.hub.queue_holds(fx.id, 9));
        fx.hub.inner().agents.get_mut(&fx.id).unwrap().queue = Queue::default();
        assert!(!fx.hub.queue_holds(fx.id, 9), "nothing queued");
        fx.hub.inner().drained.insert(fx.id, 9);
        assert!(fx.hub.queue_holds(fx.id, 9), "the queue just typed at this end of turn");
        assert!(!fx.hub.queue_holds(fx.id, 10));
        let shell = QueueFixture::new("holds-shell", AgentKind::Terminal);
        assert!(!shell.hub.queue_holds(shell.id, 9), "a shell never drains");
    }

    fn closing_link() -> (Link, Arc<Connection>, std::sync::mpsc::Receiver<()>) {
        use crate::model::RuntimeInfo;
        let (typed, text_arrived) = std::sync::mpsc::channel();
        use crate::protocol::{PROTOCOL_VERSION, Welcome};
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            ClientMsg::read(&mut stream).unwrap();
            let welcome = Welcome { agent_id: 1, protocol: PROTOCOL_VERSION, version: "test".into(), holder_pid: 1 };
            std::io::Write::write_all(&mut stream, &HolderMsg::Welcome(welcome).to_frame()).unwrap();
            let _ = ClientMsg::read(&mut stream);
            let _ = typed.send(());
            while ClientMsg::read(&mut stream).is_ok() {}
        });
        let runtime = RuntimeInfo {
            holder_pid: 1,
            child_pid: None,
            port,
            token: "test".into(),
            started_at_ms: 1,
            protocol: PROTOCOL_VERSION,
            version: "test".into(),
            exe: None,
        };
        let (conn, _, _) = client::connect(&runtime).unwrap();
        let conn = Arc::new(conn);
        (Link::Live(Arc::clone(&conn)), conn, text_arrived)
    }

    #[test]
    fn a_message_whose_text_arrived_but_whose_enter_failed_is_not_queued_again() {
        let fx = QueueFixture::new("enterfail", AgentKind::Claude);
        let (link, conn, text_arrived) = closing_link();
        fx.hub.inner().agents.get_mut(&fx.id).unwrap().link = link;
        thread::spawn(move || {
            let _ = text_arrived.recv();
            conn.close();
        });
        assert!(queue::send_next(&fx.hub, fx.id, None).is_err());
        assert_eq!(fx.waiting(), ["second"], "typed text is never typed twice");
    }

    #[test]
    fn a_message_that_never_reached_the_agent_goes_back_first_in_the_queue() {
        let fx = QueueFixture::new("textfail", AgentKind::Claude);
        fx.hub.inner().agents.get_mut(&fx.id).unwrap().link = Link::Lost(None);
        assert!(queue::send_next(&fx.hub, fx.id, None).is_err());
        assert_eq!(fx.waiting(), ["first", "second"]);
    }

    #[test]
    fn two_processes_at_one_end_of_turn_pop_only_one_message() {
        let fx = QueueFixture::new("twoprocs", AgentKind::Claude);
        fx.status(AgentState::Done, now_ms() - 60_000, true);
        let launcher =
            Launcher::new(fx.hub.store().clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let other = Hub::new(launcher, "host".into());
        other.rescan();
        let (link, heard) = listening_link();
        {
            let status = fx.hub.inner().agents[&fx.id].status.clone();
            let mut inner = other.inner();
            let tracked = inner.agents.get_mut(&fx.id).unwrap();
            tracked.link = link;
            tracked.status = status;
        }
        let since = fx.hub.sight(fx.id).and_then(|sight| match sight {
            Sight::Ended(since) => Some(since),
            _ => None,
        });
        let since = since.unwrap();
        assert!(queue::drain(&fx.hub, fx.id, since).is_ok());
        assert!(queue::drain(&other, fx.id, since).is_ok());
        assert_eq!(fx.typed(), ["first"]);
        assert!(heard.recv_timeout(Duration::from_millis(800)).is_err(), "the other process typed nothing");
        assert_eq!(fx.waiting(), ["second"]);
    }

    #[test]
    fn a_hub_never_writes_back_rules_another_process_removed_or_drops_ones_it_added() {
        use crate::mute::Channel;
        let dir = std::env::temp_dir().join(format!("orkai-hub-stale-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let open = || {
            Hub::new(
                Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap(),
                "host".into(),
            )
        };
        let desktop = open();
        desktop.mute(Target::Agent(record.id), None).unwrap();
        let bridge = open();
        store.remove_agent(record.id).unwrap();
        desktop.mute(Target::Project("dev/new".into()), None).unwrap();
        bridge.mute(Target::Channel(Channel::Phone), None).unwrap();
        let targets: Vec<Target> = mute::load(store.home()).rules().iter().map(|rule| rule.target.clone()).collect();
        assert_eq!(targets, [Target::Project("dev/new".into()), Target::Channel(Channel::Phone)]);
        assert_eq!(desktop.mutes(), mute::load(store.home()), "the other hub's rule applies here too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rule_removed_by_another_process_stops_applying_and_an_unreadable_agent_does_not_lose_its_rules() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-fresh-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        hub.rescan();
        hub.mute(Target::Agent(record.id), None).unwrap();
        let agent_file = store.home().agent_file(record.id);
        let kept = std::fs::read(&agent_file).unwrap();
        std::fs::write(&agent_file, b"{").unwrap();
        hub.rescan();
        assert_eq!(hub.mutes().rules().len(), 1, "an agent.json that cannot be read for a moment keeps its rule");
        std::fs::write(&agent_file, kept).unwrap();
        mute::edit(store.home(), |mutes| {
            mutes.clear(&Target::Agent(record.id), now_ms());
            Ok(())
        })
        .unwrap();
        assert!(hub.mutes().rules().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn config_without_agents() -> Config {
        let commands = ["claude", "codex", "kilo", "opencode", "agy", "grok", "qwen", "kimi", "pi", "cursor", "kiro"];
        let fields: Vec<String> =
            commands.iter().map(|name| format!(r#""{name}_command":"orkai-no-such-program""#)).collect();
        serde_json::from_str(&format!("{{{},\"plan_auto_continue\":true}}", fields.join(","))).unwrap()
    }

    fn full_plan() -> Usage {
        let mut usage = Usage::default();
        let window = Window { used_percent: 100.0, resets_at_ms: Some(now_ms() + 3_600_000) };
        usage.apply(Ok(Limits { session: Some(window), ..Limits::default() }), now_ms());
        usage
    }

    #[test]
    fn a_continuation_is_claimed_once_per_agent_and_forgotten_with_the_agent() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-claim-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        assert!(hub.claim_continuation(record.id));
        assert!(!hub.claim_continuation(record.id), "the second claim for the same agent is refused");
        assert!(hub.claim_continuation(record.id + 1));
        store.remove_agent(record.id).unwrap();
        hub.rescan();
        assert!(hub.claim_continuation(record.id), "a number that is free again is a new agent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_exhausted_agent_is_only_continued_automatically_when_the_setting_is_on_and_another_agent_has_room() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-auto-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let launcher =
            Launcher::new(store.clone(), config_without_agents(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        let id = record.id;
        hub.inner()
            .agents
            .insert(id, tracked_agent(record, Link::Pending, Some(report_of_a_run(1, AgentState::Working))));
        hub.inner().limits.insert(AgentKind::Claude, full_plan());
        hub.continue_exhausted();
        assert!(!hub.inner().continuing.contains(&id), "nobody else is installed, so nothing is started or claimed");
        assert!(hub.handoff_choices(AgentKind::Claude).is_empty());

        let off = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        hub.reconfigure(off.config().clone()).unwrap();
        hub.continue_exhausted();
        assert!(!hub.inner().continuing.contains(&id), "the setting is off by default");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_continuation_starts_in_the_folder_of_the_agent_with_its_task_and_session() {
        use crate::pwa::actions::continuation;
        let dir = std::env::temp_dir().join(format!("orkai-hub-same-{}-{}", std::process::id(), now_ms()));
        let (store, mut record) = record_of(&dir, 1, 1);
        let tree = dir.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        record.cwd = tree.clone();
        record.bypass = true;
        record.worktree = Some(Worktree {
            repo: dir.clone(),
            path: tree.clone(),
            branch: "orkai/agent".into(),
            base: "HEAD".into(),
            source: dir.clone(),
            base_branch: None,
        });
        store.save_agent(&record).unwrap();
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        let next = continuation(&hub, &record, AgentKind::Codex);
        assert_eq!(next.draft.cwd, tree, "the same worktree, not a new one");
        assert_eq!(next.draft.session, record.session);
        assert_eq!(next.draft.kind, AgentKind::Codex);
        assert!(next.draft.task.contains("fix the login") && next.draft.task.contains("(#1)"), "{}", next.draft.task);
        assert!(next.draft.task.contains("- Branch: orkai/agent"));
        assert!(next.bypass, "it keeps the permission mode");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn both_agents_show_where_the_work_went_and_where_it_came_from() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-link-{}-{}", std::process::id(), now_ms()));
        let (store, old) = record_of(&dir, 1, 1);
        let mut next = store
            .create_agent(crate::model::NewAgent {
                session: "default".into(),
                name: "next".into(),
                kind: AgentKind::Codex,
                cwd: dir.clone(),
                task: String::new(),
            })
            .unwrap();
        next.continued_from = Some(old.id);
        store.save_agent(&next).unwrap();
        crate::pwa::actions::mark_continued(&store, old.id, next.id);
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        hub.rescan();
        let views = hub.agent_views();
        let of = |id: AgentId| views.iter().find(|view| view.id == id).unwrap();
        assert_eq!((of(old.id).continued_in, of(old.id).continued_from), (Some(next.id), None));
        assert_eq!((of(next.id).continued_from, of(next.id).continued_in), (Some(old.id), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct Gh {
        calls: Mutex<Vec<String>>,
        reply: Mutex<String>,
    }

    impl Gh {
        fn saying(json: &str) -> Arc<Self> {
            Arc::new(Self { calls: Mutex::new(Vec::new()), reply: Mutex::new(json.to_string()) })
        }

        fn says(&self, json: &str) {
            *self.reply.lock().unwrap() = json.to_string();
        }

        fn calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }

        fn seen(&self) -> std::collections::HashSet<String> {
            self.calls.lock().unwrap().iter().cloned().collect()
        }
    }

    impl Runner for Gh {
        fn run(
            &self,
            tool: pullrequest::Tool,
            _dir: &std::path::Path,
            args: &[&str],
            _timeout: Duration,
        ) -> io::Result<pullrequest::Output> {
            self.calls.lock().unwrap().push(format!("{tool:?} {}", args.join(" ")));
            Ok(pullrequest::Output { success: true, stdout: self.reply.lock().unwrap().clone(), stderr: String::new() })
        }
    }

    const FAILING: &str =
        r#"{"state":"OPEN","statusCheckRollup":[{"name":"build","status":"COMPLETED","conclusion":"FAILURE"}]}"#;

    fn hub_with_pr(name: &str, gh: &Arc<Gh>, prs: &[u64]) -> (Arc<Hub>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("orkai-hub-{name}-{}-{}", std::process::id(), now_ms()));
        let (store, first) = record_of(&dir, 1, 1);
        let mut records = vec![first];
        for _ in 1..prs.len() {
            records.push(
                store
                    .create_agent(crate::model::NewAgent {
                        session: "default".into(),
                        name: format!("agent-{}", records.len()),
                        kind: AgentKind::Claude,
                        cwd: dir.clone(),
                        task: String::new(),
                    })
                    .unwrap(),
            );
        }
        for (record, number) in records.iter_mut().zip(prs) {
            record.pr = Some(crate::model::PullRequest {
                number: *number,
                url: format!("https://github.com/acme/app/pull/{number}"),
                alerted: None,
            });
            store.save_agent(record).unwrap();
        }
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let runner: Arc<dyn Runner> = gh.clone();
        let hub = Hub::with_runner(launcher, "host".into(), runner);
        hub.rescan();
        (hub, dir)
    }

    fn polled(hub: &Arc<Hub>) {
        hub.refresh_checks();
        let deadline = Instant::now() + Duration::from_secs(5);
        while hub.inner().checks_busy && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn hub_reading_tokens(name: &str, fresh: bool) -> (Arc<Hub>, std::path::PathBuf, std::path::PathBuf) {
        let (hub, dir) = hub_with_pr(name, &Gh::saying(FAILING), &[1]);
        let id = hub.agent_views()[0].id;
        let mut record = hub.store().load_agent(id).unwrap();
        record.conversation_id = Some("abc-1".into());
        if fresh {
            record.created_at_ms = now_ms();
        }
        hub.store().save_agent(&record).unwrap();
        let project = dir.join("claude").join("projects").join("p");
        std::fs::create_dir_all(&project).unwrap();
        lock(&hub.scanners).claude_home = Some(dir.join("claude"));
        hub.rescan();
        (hub, dir, project.join("abc-1.jsonl"))
    }

    fn tokens_read(hub: &Arc<Hub>) {
        hub.inner().tokens_at = None;
        hub.refresh_tokens();
        let deadline = Instant::now() + Duration::from_secs(5);
        while hub.inner().tokens_busy && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn assistant_line(id: &str, stamp: &str, input: u64, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{stamp}","message":{{"id":"{id}","model":"claude-opus","usage":{{"input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":50,"cache_creation_input_tokens":0}}}}}}"#
        )
    }

    #[test]
    fn the_tokens_of_a_live_claude_agent_are_read_from_its_log_saved_and_shown() {
        let (hub, dir, log) = hub_reading_tokens("tokens", true);
        assert_eq!(hub.agent_views()[0].tokens, None, "nothing to show before the log exists");
        let iso = "2025-10-09T08:53:20Z";
        std::fs::write(
            &log,
            format!(
                "{}
",
                assistant_line("m1", iso, 10, 5)
            ),
        )
        .unwrap();
        tokens_read(&hub);
        let shown = hub.agent_views()[0].tokens.clone().expect("tokens are shown");
        assert_eq!((shown.total.input, shown.total.output, shown.total.cache_read), (10, 5, 50));
        assert_eq!(shown.model.as_deref(), Some("claude-opus"));
        assert_eq!(shown.plan_share, None, "no plan window known yet");
        let id = hub.agent_views()[0].id;
        assert_eq!(hub.store().load_agent(id).unwrap().tokens.total.input, 10, "kept for the next start");
        std::fs::OpenOptions::new()
            .append(true)
            .open(&log)
            .and_then(|mut file| {
                std::io::Write::write_all(
                    &mut file,
                    format!(
                        "{}
",
                        assistant_line("m2", iso, 1, 1)
                    )
                    .as_bytes(),
                )
            })
            .unwrap();
        tokens_read(&hub);
        assert_eq!(hub.agent_views()[0].tokens.as_ref().unwrap().total.input, 11, "only the new lines were added");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_tokens_read_from_a_log_are_also_written_to_the_ledger_once() {
        let (hub, dir, log) = hub_reading_tokens("tokens-ledger", true);
        let iso = "2025-10-09T08:53:20Z";
        std::fs::write(
            &log,
            format!(
                "{}
",
                assistant_line("m1", iso, 10, 5)
            ),
        )
        .unwrap();
        tokens_read(&hub);
        let spent = |hub: &Arc<Hub>| spend::totals(hub.store().home(), "2025-10-08", "2025-10-10").unwrap();
        assert!(spend::backfilled(hub.store().home()));
        assert_eq!((spent(&hub).lines, spent(&hub).counts.input, spent(&hub).counts.cache_read), (1, 10, 50));
        let id = hub.agent_views()[0].id;
        let mut again = hub.store().load_agent(id).unwrap();
        again.tokens = Tokens::default();
        hub.store().save_agent(&again).unwrap();
        std::fs::remove_file(hub.store().home().token_state_file(id)).unwrap();
        hub.rescan();
        tokens_read(&hub);
        assert_eq!(spent(&hub).lines, 1, "reading the whole log again adds no line");
        let mut grown = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        std::io::Write::write_all(
            &mut grown,
            format!(
                "{}
",
                assistant_line("m2", iso, 1, 1)
            )
            .as_bytes(),
        )
        .unwrap();
        tokens_read(&hub);
        assert_eq!((spent(&hub).lines, spent(&hub).counts.input), (2, 11));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_message_ids_live_in_a_sidecar_and_the_dedupe_survives_a_restart() {
        let (hub, dir, log) = hub_reading_tokens("tokens-sidecar", true);
        let iso = "2025-10-09T08:53:20Z";
        std::fs::write(&log, format!("{}\n", assistant_line("m1", iso, 10, 5))).unwrap();
        tokens_read(&hub);
        let id = hub.agent_views()[0].id;
        let agent_json = std::fs::read_to_string(hub.store().home().agent_file(id)).unwrap();
        assert!(!agent_json.contains("m1") && !agent_json.contains("anchor"), "{agent_json}");
        assert!(hub.store().home().token_state_file(id).is_file());
        let mut restarted = hub.store().load_agent(id).unwrap();
        assert!(!restarted.tokens.has_state());
        restarted.tokens.restore(hub.store().read_token_state(id).unwrap().unwrap());
        assert!(restarted.tokens.has_state());
        let mut next = restarted.tokens.clone();
        let mut grown = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        std::io::Write::write_all(&mut grown, format!("{}\n", assistant_line("m1", iso, 10, 9)).as_bytes()).unwrap();
        assert!(next.advance(AgentKind::Claude, &log, now_ms()));
        assert_eq!(next.total.output, 9, "the same message is counted once, only its growth is added");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_session_window_share_goes_to_the_agent_by_what_was_observed() {
        let (hub, dir, log) = hub_reading_tokens("share", true);
        let now = crate::util::now_ms();
        std::fs::write(
            &log,
            format!(
                "{}
",
                assistant_line("m1", "", 30, 10)
            ),
        )
        .unwrap();
        tokens_read(&hub);
        {
            let mut inner = hub.inner();
            inner.usage = Some(vec![UsageEntry {
                kind: AgentKind::Claude,
                windows: vec![UsageWindow {
                    label: USAGE_SESSION_LABEL.into(),
                    used: 20.0,
                    resets_at: Some(now + 3_600_000),
                }],
                credits: None,
                problem: None,
            }]);
        }
        let share = hub.overview(&hub.inner()).agents[0].tokens.as_ref().unwrap().plan_share;
        assert_eq!(share, Some(20), "the only agent observed carries the whole window");
        let breakdown = hub.consumption();
        assert_eq!((breakdown.today > 0, breakdown.agents.len(), breakdown.projects.len()), (true, 1, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_an_agent_used_since_the_last_tick_reaches_the_ledger_when_it_is_trashed_or_erased() {
        let iso = "2025-10-09T08:53:20Z";
        for erase in [false, true] {
            let (hub, dir, log) = hub_reading_tokens(if erase { "settle-erase" } else { "settle-trash" }, true);
            std::fs::write(
                &log,
                format!(
                    "{}
",
                    assistant_line("m1", iso, 10, 5)
                ),
            )
            .unwrap();
            let id = hub.agent_views()[0].id;
            let record = hub.store().load_agent(id).unwrap();
            let (quiet, _) = std::sync::mpsc::channel();
            if erase {
                crate::pwa::actions::remove_stopped(&hub, record, &quiet).unwrap();
            } else {
                crate::pwa::actions::trash_stopped(&hub, record, &quiet).unwrap();
            }
            let found = spend::totals(hub.store().home(), "2025-10-08", "2025-10-10").unwrap();
            assert_eq!((found.lines, found.counts.input), (1, 10), "erase: {erase}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_long_lost_agent_is_not_read_again() {
        let (hub, dir, log) = hub_reading_tokens("unread", false);
        std::fs::write(
            &log,
            format!(
                "{}
",
                assistant_line("m1", "", 1, 1)
            ),
        )
        .unwrap();
        tokens_read(&hub);
        assert_eq!(hub.agent_views()[0].tokens, None);
        assert!(!hub.inner().tokens_busy);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_checks_of_an_open_pull_request_are_polled_in_the_background_and_shown_on_the_agent() {
        let gh = Gh::saying(FAILING);
        let (hub, dir) = hub_with_pr("checks", &gh, &[42]);
        assert_eq!(hub.agent_views()[0].pr.as_ref().map(|pr| pr.checks), Some(None), "unknown until polled");
        polled(&hub);
        let pr = hub.agent_views()[0].pr.clone().unwrap();
        assert_eq!((pr.number, pr.state, pr.checks), (42, PrState::Open, Some(pullrequest::CheckState::Failing)));
        assert_eq!(pr.failing, ["build"]);
        assert_eq!(gh.calls(), 1);
        polled(&hub);
        assert_eq!(gh.calls(), 1, "not again before the interval passes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_merged_pull_request_is_no_longer_polled() {
        let gh = Gh::saying(r#"{"state":"MERGED","statusCheckRollup":[]}"#);
        let (hub, dir) = hub_with_pr("merged", &gh, &[7]);
        polled(&hub);
        assert_eq!(hub.agent_views()[0].pr.as_ref().map(|pr| pr.state), Some(PrState::Merged));
        hub.check_pull_requests_now();
        polled(&hub);
        assert_eq!(gh.calls(), 1, "a closed pull request has nothing more to report");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_checks_are_asked_for_a_bounded_number_of_pull_requests_and_never_for_agents_without_one() {
        let gh = Gh::saying(FAILING);
        let numbers: Vec<u64> = (1..=(pullrequest::MAX_POLLED as u64 + 5)).collect();
        let (hub, dir) = hub_with_pr("bounded", &gh, &numbers);
        polled(&hub);
        assert_eq!(gh.calls(), pullrequest::MAX_POLLED);
        let (idle, other) = hub_with_pr("none", &gh, &[]);
        let before = gh.calls();
        polled(&idle);
        assert_eq!(gh.calls(), before);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn a_new_state_of_the_checks_reaches_the_agent_on_the_next_poll() {
        let gh = Gh::saying(FAILING);
        let (hub, dir) = hub_with_pr("again", &gh, &[3]);
        polled(&hub);
        gh.says(
            r#"{"state":"OPEN","statusCheckRollup":[{"name":"build","status":"COMPLETED","conclusion":"SUCCESS"}]}"#,
        );
        hub.check_pull_requests_now();
        polled(&hub);
        let pr = hub.agent_views()[0].pr.clone().unwrap();
        assert_eq!((pr.checks, pr.failing.is_empty()), (Some(pullrequest::CheckState::Passing), true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct Scripted {
        dirty: bool,
        calls: Mutex<Vec<String>>,
    }

    impl Runner for Scripted {
        fn run(
            &self,
            tool: pullrequest::Tool,
            _dir: &std::path::Path,
            args: &[&str],
            _timeout: Duration,
        ) -> io::Result<pullrequest::Output> {
            let line = args.join(" ");
            self.calls.lock().unwrap().push(format!("{tool:?} {line}"));
            let (success, stdout, stderr) = match line.as_str() {
                l if l.starts_with("pr view") => (false, "", "no pull requests found for branch"),
                "status --porcelain -z --untracked-files=all" if self.dirty => {
                    (true, " M a.rs\0?? notes.txt\0?? .env\0", "")
                }
                "remote" => (true, "origin\n", ""),
                l if l.starts_with("pr create") => (true, "https://github.com/acme/app/pull/17\n", ""),
                _ => (true, "", ""),
            };
            Ok(pullrequest::Output { success, stdout: stdout.into(), stderr: stderr.into() })
        }
    }

    fn replies(heard: &std::sync::mpsc::Receiver<Event>) -> Vec<BridgeMsg> {
        let mut out = Vec::new();
        while let Ok(Event::Reply(message)) = heard.recv_timeout(Duration::from_secs(2)) {
            out.push(message);
        }
        out
    }

    fn pr_hub(name: &str, dirty: bool) -> (Arc<Hub>, Arc<Scripted>, Store, AgentId, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("orkai-hub-{name}-{}-{}", std::process::id(), now_ms()));
        let (store, mut record) = record_of(&dir, 1, 1);
        record.task = "Fix the login redirect\nand its tests".into();
        record.worktree = Some(Worktree {
            repo: dir.clone(),
            path: dir.clone(),
            branch: "octo/fix-login".into(),
            base: "HEAD".into(),
            source: dir.clone(),
            base_branch: Some("main".into()),
        });
        store.save_agent(&record).unwrap();
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let gh = Arc::new(Scripted { dirty, calls: Mutex::new(Vec::new()) });
        let runner: Arc<dyn Runner> = gh.clone();
        let hub = Hub::with_runner(launcher, "host".into(), runner);
        hub.rescan();
        (hub, gh, store, record.id, dir)
    }

    fn open_request(agent: AgentId, commit: Option<&str>, files: Option<Vec<String>>) -> PhoneMsg {
        PhoneMsg::OpenPr {
            agent,
            commit: commit.map(str::to_string),
            title: Some("Fix login".into()),
            body: Some("my body".into()),
            files,
        }
    }

    #[test]
    fn opening_a_pull_request_shows_what_would_be_published_first_and_pushes_nothing_until_the_answer() {
        let (hub, gh, store, id, dir) = pr_hub("open-pr", true);
        let (tx, heard) = std::sync::mpsc::channel();

        crate::pwa::actions::handle(
            &hub,
            PhoneMsg::OpenPr { agent: id, commit: None, title: None, body: None, files: None },
            &tx,
        );
        let said = replies(&heard);
        let preview = said.iter().find_map(|message| match message {
            BridgeMsg::PrPreview { message, title, body, files, .. } => Some((message, title, body, files)),
            _ => None,
        });
        let (message, title, body, files) = preview.unwrap_or_else(|| panic!("no preview: {said:?}"));
        assert_eq!((message.as_str(), title.as_str()), ("Fix the login redirect", "Fix the login redirect"));
        assert!(body.contains("and its tests"), "the proposed body is editable text: {body}");
        let listed: Vec<(&str, bool, bool)> =
            files.iter().map(|file| (file.path.as_str(), file.untracked, file.sensitive)).collect();
        assert_eq!(listed, [("a.rs", false, false), ("notes.txt", true, false), (".env", true, true)]);
        let calls = gh.calls.lock().unwrap().clone();
        assert!(
            !calls.iter().any(|call| call.contains("push") || call.contains("commit") || call.contains(" add ")),
            "{calls:?}"
        );
        assert_eq!(calls.iter().filter(|call| call.contains("auth status")).count(), 1);
        assert_eq!(calls.iter().filter(|call| call.contains("pr view")).count(), 1);
        assert_eq!(store.load_agent(id).unwrap().pr, None);

        let chosen = vec!["a.rs".to_string(), "notes.txt".to_string()];
        crate::pwa::actions::handle(&hub, open_request(id, Some("Fix login commit"), Some(chosen)), &tx);
        let said = replies(&heard);
        assert!(
            said.iter()
                .any(|message| matches!(message, BridgeMsg::Notice { tone: crate::pwa::protocol::Tone::Success, .. })),
            "{said:?}"
        );
        let calls = gh.calls.lock().unwrap().clone();
        let at = |needle: &str| calls.iter().position(|call| call.contains(needle)).unwrap_or(usize::MAX);
        assert!(at("commit -m Fix login commit") < at("push -u origin octo/fix-login"), "{calls:?}");
        assert!(at("push") < at("pr create"), "{calls:?}");
        assert!(calls.iter().any(|call| call.contains("add -A -- a.rs notes.txt")), "{calls:?}");
        assert!(!calls.iter().any(|call| call.contains(".env")), "the unchecked secret is never staged: {calls:?}");
        assert!(
            calls.iter().any(|call| call.contains("--title Fix login --body my body") && call.contains("--base main"))
        );
        assert_eq!(calls.iter().filter(|call| call.contains("auth status")).count(), 1, "gh is asked once per open");
        assert_eq!(calls.iter().filter(|call| call.contains("pr view")).count(), 1, "and so is the pull request");
        let saved = store.load_agent(id).unwrap().pr.unwrap();
        assert_eq!((saved.number, saved.url.as_str()), (17, "https://github.com/acme/app/pull/17"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edited_title_that_is_empty_is_refused_and_a_long_body_is_clipped_before_gh_sees_it() {
        let (hub, gh, _store, id, dir) = pr_hub("edited-pr", false);
        let (tx, heard) = std::sync::mpsc::channel();
        let blank = PhoneMsg::OpenPr { agent: id, commit: None, title: Some("  ".into()), body: None, files: None };
        crate::pwa::actions::handle(&hub, blank, &tx);
        assert!(matches!(
            replies(&heard).last(),
            Some(BridgeMsg::Notice { tone: crate::pwa::protocol::Tone::Warn, .. })
        ));
        assert!(gh.calls.lock().unwrap().iter().all(|call| !call.contains("push")));
        let long = "x".repeat(pullrequest::MAX_EDITED_BODY_CHARS + 500);
        let big = PhoneMsg::OpenPr { agent: id, commit: None, title: Some("T".into()), body: Some(long), files: None };
        crate::pwa::actions::handle(&hub, big, &tx);
        replies(&heard);
        let calls = gh.calls.lock().unwrap().clone();
        let create = calls.iter().find(|call| call.contains("pr create")).unwrap();
        assert!(create.len() < pullrequest::MAX_EDITED_BODY_CHARS + 300, "the body was clipped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_branch_that_already_has_a_pull_request_is_linked_at_the_preview_without_asking_anything() {
        let (hub, gh, store, id, dir) = pr_hub("linked-pr", true);
        struct Existing(Arc<Scripted>);
        impl Runner for Existing {
            fn run(
                &self,
                tool: pullrequest::Tool,
                dir: &std::path::Path,
                args: &[&str],
                timeout: Duration,
            ) -> io::Result<pullrequest::Output> {
                if args.first() == Some(&"pr") && args.get(1) == Some(&"view") {
                    return Ok(pullrequest::Output {
                        success: true,
                        stdout: r#"{"number":5,"url":"https://github.com/acme/app/pull/5","state":"OPEN"}"#.into(),
                        stderr: String::new(),
                    });
                }
                self.0.run(tool, dir, args, timeout)
            }
        }
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let runner: Arc<dyn Runner> = Arc::new(Existing(gh));
        let hub2 = Hub::with_runner(launcher, "host".into(), runner);
        hub2.rescan();
        drop(hub);
        let (tx, heard) = std::sync::mpsc::channel();
        crate::pwa::actions::handle(
            &hub2,
            PhoneMsg::OpenPr { agent: id, commit: None, title: None, body: None, files: None },
            &tx,
        );
        let said = replies(&heard);
        assert!(
            said.iter()
                .any(|message| matches!(message, BridgeMsg::Notice { tone: crate::pwa::protocol::Tone::Success, .. })),
            "{said:?}"
        );
        assert!(!said.iter().any(|message| matches!(message, BridgeMsg::PrPreview { .. })));
        assert_eq!(store.load_agent(id).unwrap().pr.unwrap().number, 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_failing_state_already_alerted_is_remembered_on_the_agent_and_cleared_when_it_passes() {
        let gh = Gh::saying(FAILING);
        let (hub, dir) = hub_with_pr("alerted", &gh, &[42]);
        let id = hub.agent_views()[0].id;
        let (tx, _heard) = std::sync::mpsc::channel();
        crate::pwa::actions::handle(&hub, PhoneMsg::PrAlerted { agent: id, signature: "build".into() }, &tx);
        assert_eq!(hub.store().load_agent(id).unwrap().pr.unwrap().alerted.as_deref(), Some("build"));
        hub.rescan();
        assert_eq!(
            hub.agent_views()[0].pr.as_ref().unwrap().alerted.as_deref(),
            Some("build"),
            "a restarted app sees it"
        );
        crate::pwa::actions::handle(&hub, PhoneMsg::PrAlerted { agent: id, signature: String::new() }, &tx);
        assert_eq!(hub.store().load_agent(id).unwrap().pr.unwrap().alerted, None);
        let long = "n".repeat(5_000);
        crate::pwa::actions::handle(&hub, PhoneMsg::PrAlerted { agent: id, signature: long }, &tx);
        assert!(hub.store().load_agent(id).unwrap().pr.unwrap().alerted.unwrap().len() <= 1_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_open_pull_request_gets_its_turn_when_there_are_more_than_one_poll_can_take() {
        let gh = Gh::saying(FAILING);
        let total = pullrequest::MAX_POLLED as u64 + 5;
        let numbers: Vec<u64> = (1..=total).collect();
        let (hub, dir) = hub_with_pr("rotate", &gh, &numbers);
        polled(&hub);
        let first: std::collections::HashSet<String> = gh.seen();
        hub.check_pull_requests_now();
        polled(&hub);
        let both = gh.seen();
        assert_eq!(first.len(), pullrequest::MAX_POLLED);
        assert_eq!(both.len(), total as usize, "the second poll reached the ones the first left out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pull_request_is_only_for_agents_in_a_worktree() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-pr-plain-{}-{}", std::process::id(), now_ms()));
        let (store, record) = record_of(&dir, 1, 1);
        let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let gh = Arc::new(Scripted { dirty: false, calls: Mutex::new(Vec::new()) });
        let runner: Arc<dyn Runner> = gh.clone();
        let hub = Hub::with_runner(launcher, "host".into(), runner);
        hub.rescan();
        let (tx, heard) = std::sync::mpsc::channel();
        crate::pwa::actions::handle(
            &hub,
            PhoneMsg::OpenPr { agent: record.id, commit: None, title: None, body: None, files: None },
            &tx,
        );
        assert!(matches!(
            replies(&heard).as_slice(),
            [BridgeMsg::Notice { tone: crate::pwa::protocol::Tone::Warn, .. }]
        ));
        assert!(gh.calls.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    fn hub_with_kinds(dir: &std::path::Path, kinds: Vec<AgentKind>) -> (Store, AgentRecord, Arc<Hub>) {
        let (store, record) = record_of(dir, 1, 1);
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        lock(&hub.tools).kinds = kinds;
        (store, record, hub)
    }

    #[test]
    fn the_overview_carries_the_ranking_of_the_backend_so_every_screen_offers_the_same_agents() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-rank-{}-{}", std::process::id(), now_ms()));
        let kinds = vec![AgentKind::Claude, AgentKind::Codex, AgentKind::Opencode, AgentKind::Terminal];
        let (_store, _record, hub) = hub_with_kinds(&dir, kinds);
        let window = |used: f64| Window { used_percent: used, resets_at_ms: Some(now_ms() + 3_600_000) };
        let mut codex = Usage::default();
        codex.apply(Ok(Limits { session: Some(window(42.4)), ..Limits::default() }), now_ms());
        hub.inner().limits.insert(AgentKind::Codex, codex);
        hub.inner().limits.insert(AgentKind::Claude, full_plan());
        let overview = hub.overview(&hub.inner());
        let from_claude = &overview.handoff[&AgentKind::Claude];
        let seen: Vec<(AgentKind, Option<u8>)> = from_claude.iter().map(|choice| (choice.kind, choice.used)).collect();
        assert_eq!(
            seen,
            [(AgentKind::Codex, Some(42)), (AgentKind::Opencode, None)],
            "measured first, then the ones without a usage reading; a kind without a usage entry is still offered"
        );
        assert!(!overview.handoff.contains_key(&AgentKind::Terminal), "a terminal has nothing to continue");
        let backend: Vec<AgentKind> = hub.handoff_choices(AgentKind::Claude).iter().map(|choice| choice.kind).collect();
        assert_eq!(backend, seen.iter().map(|choice| choice.0).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_continuation_is_refused_while_the_first_one_is_alive() {
        use crate::model::NewAgent;
        let dir = std::env::temp_dir().join(format!("orkai-hub-twice-{}-{}", std::process::id(), now_ms()));
        let (store, mut old, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude, AgentKind::Codex]);
        let next = store
            .create_agent(NewAgent {
                session: "default".into(),
                name: "next".into(),
                kind: AgentKind::Codex,
                cwd: dir.clone(),
                task: String::new(),
            })
            .unwrap();
        old.continued_in = Some(next.id);
        store.save_agent(&old).unwrap();
        hub.inner()
            .agents
            .insert(old.id, tracked_agent(old.clone(), Link::Pending, Some(report_of_a_run(1, AgentState::Done))));
        hub.inner()
            .agents
            .insert(next.id, tracked_agent(next.clone(), Link::Pending, Some(report_of_a_run(1, AgentState::Working))));
        let (tx, heard) = std::sync::mpsc::channel();
        crate::pwa::actions::continue_agent(&hub, old.id, Some(AgentKind::Codex), &tx);
        let said: Vec<String> = heard
            .try_iter()
            .filter_map(|event| match event {
                Event::Reply(BridgeMsg::Notice { text, .. }) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains(&format!("already continues in #{}", next.id)), "{said:?}");
        assert_eq!(store.list_agents().unwrap().len(), 2, "no third agent was started");
        assert_eq!(store.load_agent(old.id).unwrap().continued_in, Some(next.id), "the link was not overwritten");

        assert_eq!(crate::pwa::actions::live_continuation(&hub, &old), Some(next.id));
        hub.inner().agents.get_mut(&next.id).unwrap().link =
            Link::Exited(ExitInfo { code: Some(0), error: None, at_ms: 1 });
        assert_eq!(crate::pwa::actions::live_continuation(&hub, &old), None, "a stopped continuation does not block");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn nightly(dir: &std::path::Path, agent: AgentKind) -> Draft {
        if dir.is_dir() && !dir.join(".git").exists() {
            let status = std::process::Command::new("git").arg("-C").arg(dir).args(["init", "-q"]).status().unwrap();
            assert!(status.success());
        }
        plain_nightly(dir, agent)
    }

    fn plain_nightly(dir: &std::path::Path, agent: AgentKind) -> Draft {
        Draft {
            name: "Nightly".into(),
            folder: dir.to_string_lossy().into_owned(),
            agent,
            instruction: "update the dependencies".into(),
            schedule: routines::Schedule::Every { hours: 1 },
            missed: routines::Missed::Skip,
        }
    }

    fn bot_draft(dir: &std::path::Path, agent: AgentKind) -> bots::Draft {
        bots::Draft::from_routine(&nightly(dir, agent))
    }

    fn open_hub(store: &Store, kinds: Vec<AgentKind>) -> Arc<Hub> {
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::new(launcher, "host".into());
        lock(&hub.tools).kinds = kinds;
        hub
    }

    fn make_due(home: &Home, id: u64) {
        bots::edit(home, |bots| {
            let mut file = bots.clone();
            file.set_enabled(id, false, 1, &|_| 0)?;
            file.set_enabled(id, true, 1, &|_| 0)?;
            *bots = file;
            Ok(())
        })
        .unwrap();
        let path = bots::path(home);
        let text = std::fs::read_to_string(&path).unwrap();
        let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
        json["bots"][0]["nextDue"] = serde_json::json!(now_ms() - 1_000);
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    }

    #[test]
    fn routines_are_kept_across_hubs_shown_in_the_overview_and_refused_for_a_missing_folder_or_agent() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-routines-{}-{}", std::process::id(), now_ms()));
        let (store, _record, desktop) = hub_with_kinds(&dir, vec![AgentKind::Claude, AgentKind::Codex]);
        let bridge = open_hub(&store, vec![AgentKind::Claude]);
        desktop.save_routine(&nightly(&dir, AgentKind::Claude)).unwrap();
        assert!(desktop.save_routine(&nightly(&dir, AgentKind::Claude)).is_err(), "a repeated name changes nothing");
        assert!(bridge.save_routine(&nightly(&dir, AgentKind::Codex)).unwrap_err().contains("not installed"));
        let gone = dir.join("gone");
        let missing = Draft { name: "Elsewhere".into(), ..nightly(&gone, AgentKind::Claude) };
        assert!(desktop.save_routine(&missing).unwrap_err().ends_with("is not a folder"));
        let id = bridge.bots().bots()[0].id;
        bridge.toggle_routine(id, false).unwrap();
        bridge.update_routine(id, &Draft { name: "Weekly".into(), ..nightly(&dir, AgentKind::Claude) }).unwrap();
        let shown = desktop.overview(&desktop.inner()).routines;
        assert_eq!((shown.len(), shown[0].name.as_str(), shown[0].enabled), (1, "Weekly", false));
        assert_eq!(shown[0].next_due, None, "the desktop reads what the bridge changed");
        assert!(desktop.run_routine_now(99).is_err());
        desktop.delete_routine(id).unwrap();
        assert!(bridge.bots().bots().is_empty());
        assert!(desktop.delete_routine(id).is_err(), "it is already gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn reviewer(agent: AgentKind) -> profiles::Draft {
        profiles::Draft {
            name: "Reviewer".into(),
            agent,
            model: Some("claude-opus-5-5".into()),
            effort: Some("high".into()),
            instructions: "Review the diff, do not edit files.".into(),
        }
    }

    fn start_request(
        kind: AgentKind,
        dir: &std::path::Path,
        profile: Option<u64>,
    ) -> crate::pwa::protocol::StartRequest {
        crate::pwa::protocol::StartRequest {
            kind,
            session: "default".into(),
            cwd: dir.to_string_lossy().into_owned(),
            task: "check the login".into(),
            worktree: false,
            bypass: false,
            remote_control: false,
            model: None,
            effort: None,
            attachments: Vec::new(),
            profile,
        }
    }

    #[test]
    fn profiles_are_kept_across_hubs_shown_short_in_the_overview_and_refused_for_an_agent_that_is_not_installed() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-profiles-{}-{}", std::process::id(), now_ms()));
        let (store, _record, desktop) = hub_with_kinds(&dir, vec![AgentKind::Claude, AgentKind::Codex]);
        let bridge = open_hub(&store, vec![AgentKind::Claude]);
        desktop.save_profile(&reviewer(AgentKind::Claude)).unwrap();
        assert!(desktop.save_profile(&reviewer(AgentKind::Claude)).is_err(), "a repeated name changes nothing");
        let codex = profiles::Draft { name: "Tests".into(), model: None, effort: None, ..reviewer(AgentKind::Codex) };
        assert!(bridge.save_profile(&codex).unwrap_err().contains("not installed"));
        desktop.save_profile(&codex).unwrap();
        let id = bridge.profiles().profiles()[0].id;
        bridge
            .update_profile(id, &profiles::Draft { name: "Strict reviewer".into(), ..reviewer(AgentKind::Claude) })
            .unwrap();
        let shown = desktop.overview(&desktop.inner()).profiles;
        let names: Vec<&str> = shown.iter().map(|profile| profile.name.as_str()).collect();
        assert_eq!(names, ["Strict reviewer", "Tests"], "the desktop reads what the bridge changed");
        assert!(shown[0].has_instructions);
        assert!(!serde_json::to_string(&shown).unwrap().contains("Review the diff"), "the overview stays short");
        assert_eq!(desktop.profile(id).unwrap().instructions, "Review the diff, do not edit files.");
        desktop.delete_profile(id).unwrap();
        assert!(bridge.profile(id).is_none());
        assert!(desktop.delete_profile(id).is_err(), "it is already gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_profile_is_asked_for_by_id_and_answered_whole_and_a_missing_one_is_a_notice() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-profile-ask-{}-{}", std::process::id(), now_ms()));
        let (_store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        hub.save_profile(&reviewer(AgentKind::Claude)).unwrap();
        let id = hub.profiles().profiles()[0].id;
        let (tx, heard) = std::sync::mpsc::channel();
        crate::pwa::actions::handle(&hub, PhoneMsg::Profile { id }, &tx);
        crate::pwa::actions::handle(&hub, PhoneMsg::Profile { id: 99 }, &tx);
        match replies(&heard).as_slice() {
            [BridgeMsg::Profile(profile), BridgeMsg::Notice { tone: crate::pwa::protocol::Tone::Error, text }] => {
                assert_eq!(profile.instructions, "Review the diff, do not edit files.");
                assert_eq!(text, "that profile no longer exists");
            }
            other => panic!("unexpected replies: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn starting_with_a_profile_takes_its_model_effort_and_instructions_unless_the_request_chooses_its_own() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-profile-start-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude, AgentKind::Codex]);
        store.create_session("default").ok();
        hub.save_profile(&reviewer(AgentKind::Claude)).unwrap();
        let id = hub.profiles().profiles()[0].id;
        let plain = crate::pwa::actions::prepare(&hub, start_request(AgentKind::Claude, &dir, None)).unwrap();
        assert_eq!(plain.choice, crate::model::ModelChoice::default());
        let launch = crate::pwa::actions::prepare(&hub, start_request(AgentKind::Claude, &dir, Some(id))).unwrap();
        assert_eq!(launch.choice.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(launch.choice.effort.as_deref(), Some("high"));
        let used = launch.choice.profile.unwrap();
        assert_eq!((used.id, used.name.as_str()), (id, "Reviewer"));
        assert_eq!(used.instructions, "Review the diff, do not edit files.");
        assert_eq!(launch.draft.task, "check the login", "the task stays the one the person wrote");
        let own = crate::pwa::protocol::StartRequest {
            model: Some("claude-haiku-5".into()),
            effort: Some("low".into()),
            ..start_request(AgentKind::Claude, &dir, Some(id))
        };
        let launch = crate::pwa::actions::prepare(&hub, own).unwrap();
        assert_eq!(
            (launch.choice.model.as_deref(), launch.choice.effort.as_deref()),
            (Some("claude-haiku-5"), Some("low"))
        );
        let wrong = crate::pwa::actions::prepare(&hub, start_request(AgentKind::Codex, &dir, Some(id)));
        assert_eq!(wrong.err().unwrap(), "the profile Reviewer is for claude, not codex");
        let missing = crate::pwa::actions::prepare(&hub, start_request(AgentKind::Claude, &dir, Some(99)));
        assert_eq!(missing.err().unwrap(), "that profile no longer exists");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn started_run(store: &Store, hub: &Arc<Hub>, agent: AgentId) -> u64 {
        let at = now_ms();
        let home = store.home();
        let (_, id) = bots::edit(home, |bots| {
            let id = bots.add(
                &bots::Draft::from_routine(&plain_nightly(&std::env::temp_dir(), AgentKind::Claude)),
                at,
                &|_| 0,
            )?;
            bots.claim_now(id, at, &HashMap::new())?;
            bots.attach(id, at, agent, "");
            Ok(id)
        })
        .unwrap();
        hub.nudge();
        id
    }

    fn finished_with(test: Option<TestState>, since: u64) -> StatusReport {
        use crate::model::TestReport;
        let report = test.map(|state| {
            Box::new(TestReport {
                state,
                command: "cargo test".into(),
                started_at_ms: since,
                finished_at_ms: None,
                code: None,
            })
        });
        StatusReport {
            state: AgentState::Done,
            state_since_ms: since,
            test: report,
            ..report_of_a_run(1, AgentState::Done)
        }
    }

    #[test]
    fn a_failed_run_raises_one_alert_for_the_window_and_the_phone_even_when_it_never_got_an_agent() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-alert-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        hub.inner().agents.insert(
            record.id,
            tracked_agent(record.clone(), live_link(), Some(finished_with(Some(TestState::Failed), 1))),
        );
        hub.settle_routines(false);
        let raised = hub.overview(&hub.inner()).routine_alerts;
        assert_eq!(raised.len(), 1, "{raised:?}");
        assert_eq!((raised[0].id, raised[0].activity.as_str()), (record.id, routines::TESTS_FAILED));
        assert_eq!(raised[0].alert().cause, crate::notify::Cause::Routine);
        hub.settle_routines(false);
        hub.run_routines();
        assert_eq!(hub.overview(&hub.inner()).routine_alerts.len(), 1, "a run is announced once");
        assert!(!hub.bots().find(id).unwrap().history[0].pending_alert);

        let at = now_ms() + 5;
        let missed = bots::claim_now(store.home(), id, at).unwrap();
        bots::fail(store.home(), id, at, "could not start the agent: /work is not inside a git repository").unwrap();
        hub.run_routines();
        let raised = hub.overview(&hub.inner()).routine_alerts;
        assert_eq!(raised.len(), 2);
        assert_eq!((raised[1].id, raised[1].name.as_str(), raised[1].seq), (0, missed.name.as_str(), 2));
        assert!(raised[1].activity.contains("not inside a git repository"));
        let again = open_hub(&store, vec![AgentKind::Claude]);
        again.run_routines();
        assert!(again.overview(&again.inner()).routine_alerts.is_empty(), "a restart does not repeat it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_list_of_raised_alerts_stays_bounded() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-alert-cap-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        bots::settle(
            store.home(),
            now_ms(),
            &HashMap::from([(record.id, Outcome::new(RunResult::Passed, String::new()))]),
        )
        .unwrap();
        for step in 0..MAX_RAISED_ALERTS as u64 + 5 {
            let at = now_ms() + 10 + step;
            bots::claim_now(store.home(), id, at).unwrap();
            bots::fail(store.home(), id, at, "boom").unwrap();
            hub.raise_routine_alerts();
        }
        let raised = hub.overview(&hub.inner()).routine_alerts;
        assert!(raised.len() <= MAX_RAISED_ALERTS);
        assert_eq!(raised.last().unwrap().seq, raised.first().unwrap().seq + raised.len() as u64 - 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hub_beside_an_open_desktop_leaves_the_alert_to_the_desktop() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-alert-bridge-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        bots::settle(
            store.home(),
            now_ms(),
            &HashMap::from([(record.id, Outcome::new(RunResult::Passed, String::new()))]),
        )
        .unwrap();
        let at = now_ms() + 5;
        bots::claim_now(store.home(), id, at).unwrap();
        bots::fail(store.home(), id, at, "boom").unwrap();
        let _desktop = relay::hold(store.home()).unwrap();
        hub.raise_routine_alerts();
        assert!(hub.overview(&hub.inner()).routine_alerts.is_empty());
        assert!(hub.bots().find(id).unwrap().history[0].pending_alert, "still waiting for the desktop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn iso_now() -> String {
        let at = now_ms();
        let (year, month, day) = crate::util::civil_date_from_ms(at);
        let secs = at / 1_000;
        format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", secs / 3_600 % 24, secs / 60 % 60, secs % 60)
    }

    #[test]
    fn a_finished_bot_run_keeps_the_summary_the_duration_and_the_cost_and_tags_the_ledger_with_the_bot() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-botcost-{}-{}", std::process::id(), now_ms()));
        let (store, mut record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        record.conversation_id = Some("abc-1".into());
        record.created_at_ms = now_ms();
        store.save_agent(&record).unwrap();
        let project = dir.join("claude").join("projects").join("p");
        std::fs::create_dir_all(&project).unwrap();
        lock(&hub.scanners).claude_home = Some(dir.join("claude"));
        let stamp = iso_now();
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"go"}}"#.to_string(),
            format!(
                r#"{{"type":"assistant","timestamp":"{stamp}","message":{{"id":"m1","model":"claude-opus-4-7","content":[{{"type":"text","text":"Reviewed 3 pull requests"}}],"usage":{{"input_tokens":1000000,"output_tokens":100000,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#
            ),
            format!(
                r#"{{"type":"assistant","timestamp":"{stamp}","message":{{"id":"m2","model":"mystery-model","content":[],"usage":{{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#
            ),
        ];
        std::fs::write(
            project.join("abc-1.jsonl"),
            lines.join(
                "
",
            ) + "
",
        )
        .unwrap();
        let id = started_run(&store, &hub, record.id);
        hub.inner().agents.insert(record.id, tracked_agent(record.clone(), live_link(), Some(finished_with(None, 1))));
        hub.settle_routines(false);
        let run = hub.bots().find(id).unwrap().history[0].clone();
        let counts = crate::tokens::Counts { input: 1_000_000, output: 100_000, cache_read: 0, cache_write: 0 };
        let paid = Prices::builtin().cost("claude-opus-4-7", &counts).unwrap().total();
        assert_eq!((run.result, run.cost, run.unpriced), (RunResult::Done, Some(paid), true));
        assert_eq!(run.summary, "Reviewed 3 pull requests");
        assert!(run.ended.unwrap() >= run.at && run.agent == Some(record.id));
        let day = spend::day_text(now_ms());
        let mut tagged = Vec::new();
        spend::read(store.home(), &day, &day, |line| tagged.push(line.bot.clone())).unwrap();
        assert_eq!(tagged.len(), 2);
        assert!(tagged.iter().all(|bot| bot.as_deref() == Some(id.to_string().as_str())));
        let names = HashMap::from([(id.to_string(), "Nightly".to_string())]);
        let alive = HashSet::from([record.id]);
        let report = spendreport::build(store.home(), &Prices::builtin(), &day, &day, &alive, &names).unwrap();
        assert_eq!((report.bots.rows[0].name.as_str(), report.bots.rows[0].deleted), ("Nightly", false));
        assert_eq!(report.bots.rows[0].total.cost, paid);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn chat_bot(tag: &str) -> (Arc<Hub>, AgentRecord, u64, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("orkai-hub-{tag}-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let (_, id) =
            bots::edit(store.home(), |bots| bots.add(&bot_draft(&dir, AgentKind::Claude), now_ms(), &|_| 0)).unwrap();
        bots::attach_chat(store.home(), id, Some(record.id)).unwrap();
        (hub, record, id, dir)
    }

    fn chat_status(state: AgentState, since: u64) -> StatusReport {
        StatusReport { last_turn_ms: Some(5), state_since_ms: since, ..report_of_a_run(1, state) }
    }

    #[test]
    fn a_chat_that_waits_for_approval_shows_the_agent_like_a_run_is_answered_the_same_way_and_takes_no_message() {
        let (hub, record, id, dir) = chat_bot("chatwait");
        let tracked = tracked_agent(record.clone(), live_link(), Some(chat_status(AgentState::Paused, now_ms())));
        hub.inner().agents.insert(record.id, tracked);
        assert_eq!(hub.bot_view(id).unwrap().waiting, Some(record.id));
        assert_eq!(hub.bots().links().get(&record.id).map(|link| link.0), Some(id), "its spend is tagged with the bot");
        assert_eq!(hub.say_to_bot(id, "hello").unwrap_err(), botchat::WAITING_FOR_YOU);
        assert!(botchat::load(hub.store().home(), id).messages().is_empty());
        assert!(hub.answer_bot(id, true).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chat_turn_ends_when_the_agent_is_idle_after_it_and_not_before() {
        let (hub, record, id, dir) = chat_bot("chatturn");
        let home = hub.store().home().clone();
        let past = now_ms() - 20_000;
        botchat::edit(&home, id, |chat| chat.say("hello", past)).unwrap();
        let working = tracked_agent(record.clone(), live_link(), Some(chat_status(AgentState::Working, past + 1)));
        hub.inner().agents.insert(record.id, working);
        assert!(hub.settle_bot_chat(id), "a working agent has not answered");
        assert!(!hub.await_bot_turn(id, Duration::from_millis(300)));
        let before = chat_status(AgentState::Idle, past - 5_000);
        hub.inner().agents.get_mut(&record.id).unwrap().status = Some(before);
        assert!(hub.settle_bot_chat(id), "an idle state from before the message is not an answer");
        let recent = chat_status(AgentState::Idle, now_ms());
        hub.inner().agents.get_mut(&record.id).unwrap().status = Some(recent);
        assert!(hub.settle_bot_chat(id), "the answer is read once the agent has been idle for a moment");
        let after = chat_status(AgentState::Idle, past + 1);
        hub.inner().agents.get_mut(&record.id).unwrap().status = Some(after);
        assert!(!hub.settle_bot_chat(id));
        let kept = botchat::load(&home, id);
        assert_eq!(
            (kept.messages()[1].status, kept.messages()[1].text.as_str()),
            (ChatStatus::Done, botchat::NO_ANSWER)
        );
        assert!(hub.open_chats().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chat_turn_fails_when_the_agent_stops_is_gone_or_takes_too_long() {
        let (hub, record, id, dir) = chat_bot("chatfail");
        let home = hub.store().home().clone();
        let failed = |expected: &str| {
            let chat = botchat::load(&home, id);
            let last = chat.messages().last().unwrap();
            assert_eq!((last.status, last.text.as_str()), (ChatStatus::Failed, expected));
        };
        botchat::edit(&home, id, |chat| chat.say("one", now_ms())).unwrap();
        let mut stopped = tracked_agent(record.clone(), live_link(), None);
        stopped.link = Link::Exited(ExitInfo { code: Some(1), error: None, at_ms: now_ms() });
        hub.inner().agents.insert(record.id, stopped);
        assert!(!hub.settle_bot_chat(id));
        failed(botchat::STOPPED);
        botchat::edit(&home, id, |chat| chat.say("two", now_ms() - botchat::TURN_LIMIT_MS - 1)).unwrap();
        let idle = tracked_agent(record.clone(), live_link(), Some(chat_status(AgentState::Working, now_ms())));
        hub.inner().agents.insert(record.id, idle);
        assert!(!hub.settle_bot_chat(id));
        failed(botchat::TOO_SLOW);
        bots::attach_chat(&home, id, None).unwrap();
        botchat::edit(&home, id, |chat| chat.say("three", now_ms() - routines::START_LIMIT_MS - 1)).unwrap();
        assert!(!hub.settle_bot_chat(id));
        failed(botchat::GONE);
        botchat::edit(&home, id, |chat| chat.say("four", now_ms())).unwrap();
        assert!(hub.settle_bot_chat(id), "a bot that is still starting its agent is given time");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_chat_is_refused_for_a_paused_bot_or_one_past_its_cap_and_an_unknown_bot() {
        let (hub, _record, id, dir) = chat_bot("chatrefuse");
        assert_eq!(hub.say_to_bot(99, "hello").unwrap_err(), bots::UNKNOWN);
        assert_eq!(hub.bot_chat(99, None).unwrap_err(), bots::UNKNOWN);
        assert_eq!(hub.clear_bot_chat(99).unwrap_err(), bots::UNKNOWN);
        hub.toggle_routine(id, false).unwrap();
        assert_eq!(hub.say_to_bot(id, "hello").unwrap_err(), botchat::PAUSED);
        assert!(botchat::load(hub.store().home(), id).messages().is_empty(), "nothing is kept for a refused message");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_a_bot_removes_its_memory_folder_and_a_routine_edit_keeps_what_the_routine_does_not_have() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-botmem-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let (_, id) = bots::edit(store.home(), |bots| {
            let draft = bots::Draft { model: Some("claude-opus-5-5".into()), ..bot_draft(&dir, AgentKind::Claude) };
            bots.add(&draft, now_ms(), &|_| 0)
        })
        .unwrap();
        let bot = hub.bots().find(id).unwrap().clone();
        let memory = bots::task(store.home(), &bot);
        assert!(memory.contains("## Memory of this bot") && bot.memory_dir(store.home()).is_dir());
        hub.update_routine(id, &Draft { name: "Weekly".into(), ..nightly(&dir, AgentKind::Claude) }).unwrap();
        let kept = hub.bots().find(id).unwrap().clone();
        assert_eq!((kept.name.as_str(), kept.model.as_deref()), ("Weekly", Some("claude-opus-5-5")));
        assert_eq!(hub.routine(id).unwrap().instruction, "update the dependencies");
        hub.delete_routine(id).unwrap();
        assert!(!bot.memory_dir(store.home()).exists(), "the notes go with the bot");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_routine_saved_after_the_migration_is_a_bot_and_one_from_before_it_is_still_a_routine_to_the_phone() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-alias-{}-{}", std::process::id(), now_ms()));
        let (store, _record) = record_of(&dir, 1, 1);
        std::fs::write(
            routines::path(store.home()),
            r#"{"routines":[{"id":3,"name":"Old","folder":"/w","agent":"claude","instruction":"tidy","schedule":{"kind":"daily","at":60},"enabled":true}],"next":3}"#,
        )
        .unwrap();
        let hub = open_hub(&store, vec![AgentKind::Claude]);
        assert_eq!(hub.routine(3).unwrap().instruction, "tidy", "a routine from before the bots is read as one");
        hub.save_routine(&nightly(&dir, AgentKind::Claude)).unwrap();
        let bots = bots::load(store.home());
        assert_eq!(bots.bots().len(), 2, "the new routine is a bot");
        assert_eq!(bots.bots()[1].id, 4);
        assert_eq!(hub.overview(&hub.inner()).routines.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_overview_lists_routines_in_short_and_a_routine_is_fetched_whole_on_demand() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-summary-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        let sent = serde_json::to_value(hub.overview(&hub.inner())).unwrap();
        let listed = sent["routines"][0].as_object().unwrap();
        assert!(
            listed.get("instruction").is_none() && listed.get("history").is_none() && listed.get("folder").is_none()
        );
        assert_eq!((listed["running"].clone(), listed["last"]["result"].clone()), (true.into(), "running".into()));
        assert_eq!(hub.routine(id).unwrap().instruction, "update the dependencies");
        assert!(hub.routine(id + 1).is_none());
        let (tx, heard) = std::sync::mpsc::channel();
        crate::pwa::actions::handle(&hub, PhoneMsg::Routine { id }, &tx);
        crate::pwa::actions::handle(&hub, PhoneMsg::Routine { id: id + 1 }, &tx);
        let said: Vec<Event> = heard.try_iter().collect();
        assert!(matches!(&said[0], Event::Reply(BridgeMsg::Routine(routine)) if routine.history.len() == 1));
        assert!(matches!(&said[1], Event::Reply(BridgeMsg::Notice { tone: crate::pwa::protocol::Tone::Error, .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_search_reads_the_session_log_of_the_agents_the_hub_tracks_and_a_newer_one_supersedes_the_older() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-search-{}-{}", std::process::id(), now_ms()));
        let (store, mut record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let log = dir.join("0f6f1d4e-8a55-4b0c-9d53-2f0c6f7a9b11.jsonl");
        let said = |text: &str| {
            format!(
                "{}\n",
                serde_json::json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": text }] } })
            )
        };
        std::fs::write(&log, [said("the Stripe webhook is in billing.rs"), said("nothing here")].concat()).unwrap();
        record.conversation_id = Some("0f6f1d4e-8a55-4b0c-9d53-2f0c6f7a9b11".into());
        record.tokens.file = Some(log.to_string_lossy().into_owned());
        store.save_agent(&record).unwrap();
        hub.inner().agents.insert(record.id, tracked_agent(record.clone(), Link::Connecting, None));
        let (tx, heard) = std::sync::mpsc::channel();
        let ask = |id: u64, query: &str| {
            crate::pwa::actions::handle(&hub, PhoneMsg::Search { id, query: query.into(), want: Want::Hits }, &tx);
            match heard.recv_timeout(Duration::from_secs(10)).unwrap() {
                Event::Reply(BridgeMsg::SearchResults { id: answered, hits, truncated, .. }) => {
                    (answered, hits, truncated)
                }
                _ => panic!("a search is answered with its results"),
            }
        };
        let (answered, hits, truncated) = ask(7, "STRIPE webhook");
        assert_eq!((answered, truncated), (7, false));
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].agent, hits[0].source), (record.id, crate::search::Origin::Log));
        assert_eq!(hits[0].snippet, "the Stripe webhook is in billing.rs");
        assert_eq!(ask(8, "no such words").1, []);
        let first = hub.begin_search(1, Want::Hits, "a");
        let second = hub.begin_search(1, Want::Hits, "ab");
        assert!(hub.search_superseded(1, Want::Hits, first) && !hub.search_superseded(1, Want::Hits, second));
        let other = hub.begin_search(2, Want::Hits, "ab");
        assert!(!hub.search_superseded(1, Want::Hits, second), "another client's search does not cancel it");
        assert!(!hub.search_superseded(2, Want::Hits, other));
        hub.leave(2);
        assert!(hub.search_superseded(2, Want::Hits, other), "a client that left cancels what it asked");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn git_here(dir: &std::path::Path, args: &[&str]) {
        let status = std::process::Command::new("git").arg("-C").arg(dir).args(args).status().unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn routine_agent_in_a_worktree(store: &Store, hub: &Arc<Hub>, dir: &std::path::Path, id: AgentId) -> AgentRecord {
        use crate::model::NewAgent;
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        if !repo.join(".git").exists() {
            git_here(&repo, &["init", "-q", "-b", "main"]);
            git_here(&repo, &["config", "user.email", "a@b.c"]);
            git_here(&repo, &["config", "user.name", "orkai"]);
            git_here(&repo, &["config", "core.autocrlf", "false"]);
            std::fs::write(repo.join("a.txt"), "one\n").unwrap();
            git_here(&repo, &["add", "."]);
            git_here(&repo, &["commit", "-q", "-m", "init"]);
        }
        let draft = NewAgent {
            session: "default".into(),
            name: format!("Nightly {id}"),
            kind: AgentKind::Claude,
            cwd: repo.clone(),
            task: "update".into(),
        };
        let mut record = store.create_agent(draft).unwrap();
        let (worktree, cwd) = crate::worktree::create(store.home(), record.id, &record.name, &repo).unwrap();
        record.worktree = Some(worktree);
        record.cwd = cwd;
        store.save_agent(&record).unwrap();
        hub.inner().agents.insert(
            record.id,
            tracked_agent(record.clone(), Link::Exited(ExitInfo { code: Some(0), error: None, at_ms: 1 }), None),
        );
        record
    }

    #[test]
    fn old_routine_agents_are_removed_only_when_their_worktree_has_nothing_to_review() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-retire-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let clean = routine_agent_in_a_worktree(&store, &hub, &dir, 11);
        let dirty = routine_agent_in_a_worktree(&store, &hub, &dir, 12);
        let committed = routine_agent_in_a_worktree(&store, &hub, &dir, 13);
        let dirty_tree = dirty.worktree.clone().unwrap();
        std::fs::write(dirty_tree.path.join("new.txt"), "work").unwrap();
        let committed_tree = committed.worktree.clone().unwrap();
        std::fs::write(committed_tree.path.join("done.txt"), "work").unwrap();
        git_here(&committed_tree.path, &["add", "."]);
        git_here(&committed_tree.path, &["commit", "-q", "-m", "work"]);
        crate::pwa::actions::retire_agents(&hub, &[clean.id, dirty.id, committed.id, 999]);
        assert!(store.load_agent(clean.id).is_err(), "nothing to review: gone");
        assert!(wait_until(10, || !clean.worktree.as_ref().unwrap().path.exists()), "and so is its worktree");
        assert!(
            store.load_agent(dirty.id).is_ok() && dirty_tree.path.join("new.txt").exists(),
            "uncommitted work stays"
        );
        assert!(store.load_agent(committed.id).is_ok(), "commits that were not merged stay");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_routine_agent_that_is_still_working_or_whose_worktree_is_shared_is_never_retired() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-retire-keep-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let working = routine_agent_in_a_worktree(&store, &hub, &dir, 21);
        hub.inner().agents.insert(
            working.id,
            tracked_agent(working.clone(), live_link(), Some(report_of_a_run(1, AgentState::Working))),
        );
        let shared = routine_agent_in_a_worktree(&store, &hub, &dir, 22);
        let mut follower = store
            .create_agent(crate::model::NewAgent {
                session: "default".into(),
                name: "follows".into(),
                kind: AgentKind::Claude,
                cwd: shared.cwd.clone(),
                task: String::new(),
            })
            .unwrap();
        follower.worktree = shared.worktree.clone();
        store.save_agent(&follower).unwrap();
        crate::pwa::actions::retire_agents(&hub, &[working.id, shared.id]);
        assert!(store.load_agent(working.id).is_ok(), "a working agent is not touched");
        assert!(store.load_agent(shared.id).is_ok(), "another agent still uses that worktree");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn trashed_follower(store: &Store, shared: &AgentRecord) -> AgentRecord {
        let mut follower = store
            .create_agent(crate::model::NewAgent {
                session: "default".into(),
                name: "follows".into(),
                kind: AgentKind::Claude,
                cwd: shared.cwd.clone(),
                task: String::new(),
            })
            .unwrap();
        follower.worktree = shared.worktree.clone();
        store.save_agent(&follower).unwrap();
        trash::put(store, None, &[(follower.id, None)], now_ms()).unwrap();
        follower
    }

    #[test]
    fn a_worktree_a_trashed_agent_still_uses_is_not_deleted_by_retention_or_erasing() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-trash-share-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let shared = routine_agent_in_a_worktree(&store, &hub, &dir, 31);
        let path = shared.worktree.clone().unwrap().path;
        trashed_follower(&store, &shared);
        crate::pwa::actions::retire_agents(&hub, &[shared.id]);
        assert!(store.load_agent(shared.id).is_ok(), "retention leaves it, the trashed agent may come back");
        let (quiet, _) = std::sync::mpsc::channel();
        crate::pwa::actions::remove_stopped(&hub, shared.clone(), &quiet).unwrap();
        assert!(store.load_agent(shared.id).is_err(), "the agent itself is erased");
        std::thread::sleep(Duration::from_millis(500));
        assert!(path.exists(), "but the worktree stays for the trashed agent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_a_session_never_trashes_an_agent_that_started_during_the_wait() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-trash-late-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        store.create_session("work").unwrap();
        let make = |name: &str| {
            store
                .create_agent(crate::model::NewAgent {
                    session: "work".into(),
                    name: name.into(),
                    kind: AgentKind::Claude,
                    cwd: dir.clone(),
                    task: String::new(),
                })
                .unwrap()
        };
        let old = make("old");
        hub.inner().agents.insert(
            old.id,
            tracked_agent(old.clone(), Link::Exited(ExitInfo { code: Some(0), error: None, at_ms: 1 }), None),
        );
        let late = make("late");
        let (reply, _events) = std::sync::mpsc::channel();
        crate::pwa::actions::trash_session(&hub, "work", &[old.id], &reply).unwrap();
        assert!(store.load_agent(old.id).is_err(), "the agent that was stopped went to the trash");
        assert_eq!(store.load_agent(late.id).unwrap().name, "late", "the newcomer is left alone");
        assert!(store.load_sessions().unwrap().iter().any(|session| session.name == "work"), "so is its session");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn many_due_routines_start_two_per_check_and_not_all_at_once() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-stagger-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        for number in 0..5 {
            let draft = Draft {
                name: format!("r{number}"),
                missed: routines::Missed::RunOnOpen,
                ..nightly(&dir, AgentKind::Claude)
            };
            hub.save_routine(&draft).unwrap();
        }
        let due = now_ms() - routines::ON_TIME_MS - 1_000;
        bots::edit(store.home(), |file| {
            let mut changed = file.clone();
            for number in 0..5 {
                changed.set_enabled(file.bots()[number].id, false, 1, &|_| 0)?;
                changed.set_enabled(file.bots()[number].id, true, 1, &|_| 0)?;
            }
            *file = changed;
            Ok(())
        })
        .unwrap();
        let text = std::fs::read_to_string(bots::path(store.home())).unwrap();
        let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
        for number in 0..5 {
            json["bots"][number]["nextDue"] = serde_json::json!(due);
        }
        std::fs::write(bots::path(store.home()), serde_json::to_vec(&json).unwrap()).unwrap();
        let started = |hub: &Hub| hub.bots().bots().iter().filter(|routine| !routine.history.is_empty()).count();
        hub.run_routines();
        assert_eq!(started(&hub), 2);
        hub.inner().routines_at = None;
        hub.run_routines();
        assert_eq!(started(&hub), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn last_result(hub: &Hub, id: u64) -> RunResult {
        hub.bots().find(id).unwrap().history[0].result
    }

    #[test]
    fn a_routine_run_ends_when_the_turn_ends_and_the_tests_have_the_last_word() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-run-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        let track = |status: StatusReport| {
            hub.inner().agents.insert(record.id, tracked_agent(record.clone(), live_link(), Some(status)));
            hub.settle_routines(false);
        };
        track(report_of_a_run(1, AgentState::Working));
        assert_eq!(last_result(&hub, id), RunResult::Running);
        track(finished_with(None, now_ms()));
        assert_eq!(last_result(&hub, id), RunResult::Running, "the tests may still be about to start");
        track(finished_with(Some(TestState::Running), 1));
        assert_eq!(last_result(&hub, id), RunResult::Running, "tests that are still going are not a result");
        track(finished_with(Some(TestState::Failed), 1));
        let failed = hub.bots().find(id).unwrap().history[0].clone();
        assert_eq!((failed.result, failed.agent), (RunResult::TestsFailed, Some(record.id)));
        let shown = hub.overview(&hub.inner());
        assert_eq!(shown.agents[0].routine, Some(RoutineLink { id, result: RunResult::TestsFailed }));
        assert_eq!(shown.routines[0].last.unwrap().result, RunResult::TestsFailed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bot_agent_asking_for_permission_waits_for_you_as_a_run_that_is_still_going_and_carries_its_bot() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-ask-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        hub.inner().agents.insert(
            record.id,
            tracked_agent(record.clone(), live_link(), Some(report_of_a_run(1, AgentState::Paused))),
        );
        hub.settle_routines(false);
        assert_eq!(last_result(&hub, id), RunResult::Running, "waiting for an answer is not the end of the run");
        let shown = hub.overview(&hub.inner());
        assert_eq!(shown.agents[0].state, AgentState::Paused);
        assert_eq!(shown.agents[0].routine, Some(RoutineLink { id, result: RunResult::Running }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bot_is_shown_whole_or_in_short_with_its_spend_and_the_agent_that_waits_and_only_that_agent_is_answered() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-bot-view-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        assert_eq!(hub.answer_bot(id, true).unwrap_err(), NOT_WAITING, "nothing is tracked yet");
        assert_eq!(hub.answer_bot(id + 1, true).unwrap_err(), bots::UNKNOWN);
        hub.inner().agents.insert(
            record.id,
            tracked_agent(record.clone(), live_link(), Some(report_of_a_run(1, AgentState::Working))),
        );
        assert_eq!(hub.bot_view(id).unwrap().waiting, None);
        assert_eq!(hub.answer_bot(id, false).unwrap_err(), NOT_WAITING, "a working agent is not asked anything");
        hub.inner().agents.insert(
            record.id,
            tracked_agent(record.clone(), live_link(), Some(report_of_a_run(1, AgentState::Paused))),
        );
        let whole = hub.bot_view(id).unwrap();
        assert_eq!((whole.waiting, whole.running, whole.history.len()), (Some(record.id), true, 1));
        assert_eq!(whole.instructions, "update the dependencies");
        assert_eq!((whole.last.as_ref().map(|run| run.result), whole.spent_today), (Some(RunResult::Running), 0));
        let short = hub.bot_views();
        assert_eq!(short.len(), 1);
        assert!(short[0].instructions.is_empty() && short[0].history.is_empty());
        assert_eq!((short[0].waiting, short[0].last.clone()), (whole.waiting, whole.last.clone()));
        hub.answer_bot(id, true).unwrap();
        assert!(hub.bot_view(id + 1).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bot_or_routine_in_a_folder_outside_a_git_repository_is_refused_when_saved() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-bot-norepo-{}-{}", std::process::id(), now_ms()));
        let (_store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let plain = plain_nightly(&dir, AgentKind::Claude);
        let refused = hub.save_bot(&bots::Draft::from_routine(&plain), false).unwrap_err();
        assert!(refused.ends_with("is not inside a git repository"), "{refused}");
        assert!(hub.save_routine(&plain).unwrap_err().ends_with("is not inside a git repository"));
        assert!(hub.bots().bots().is_empty());
        hub.save_bot(&bots::Draft::from_routine(&nightly(&dir, AgentKind::Claude)), false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bot_saved_updated_paused_and_resumed_through_the_hub_keeps_one_record_and_refuses_what_cannot_run() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-bot-save-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let draft = bots::Draft { daily_cap: Some(2_500_000), ..bot_draft(&dir, AgentKind::Claude) };
        let id = hub.save_bot(&draft, false).unwrap();
        assert!(hub.save_bot(&draft, false).is_err(), "a repeated name changes nothing");
        assert!(
            hub.save_bot(&bots::Draft { agent: AgentKind::Codex, ..draft.clone() }, false)
                .unwrap_err()
                .contains("not installed")
        );
        assert!(
            hub.save_bot(&bots::Draft { folder: dir.join("nowhere").to_string_lossy().into(), ..draft.clone() }, false)
                .is_err()
        );
        hub.update_bot(id, &bots::Draft { name: "Weekly".into(), memory: false, ..draft.clone() }).unwrap();
        let view = hub.bot_view(id).unwrap();
        assert_eq!((view.name.as_str(), view.memory, view.daily_cap), ("Weekly", false, Some(2_500_000)));
        hub.toggle_routine(id, false).unwrap();
        assert!(!hub.bot_view(id).unwrap().enabled);
        hub.resume_bot(id).unwrap();
        let resumed = hub.bot_view(id).unwrap();
        assert!(resumed.enabled && resumed.paused_until.is_none());
        assert!(hub.resume_bot(id + 1).is_err());
        assert_eq!(hub.bot_views().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bot_saved_off_never_runs_has_no_next_due_and_gets_one_when_resumed() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-bot-off-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let scheduled = bots::Triggers { manual: true, schedules: vec![routines::Schedule::Every { hours: 1 }] };
        let draft = bots::Draft { triggers: scheduled, ..bot_draft(&dir, AgentKind::Claude) };
        let off = hub.save_bot(&bots::Draft { name: "Off".into(), ..draft.clone() }, true).unwrap();
        let on = hub.save_bot(&bots::Draft { name: "On".into(), ..draft.clone() }, false).unwrap();
        let (off_view, on_view) = (hub.bot_view(off).unwrap(), hub.bot_view(on).unwrap());
        assert_eq!((off_view.enabled, off_view.next_due), (false, None));
        assert_eq!(off_view.triggers.schedules.len(), 1, "the schedule is kept for when it is turned on");
        assert!(on_view.enabled && on_view.next_due.is_some());
        hub.resume_bot(off).unwrap();
        let resumed = hub.bot_view(off).unwrap();
        assert!(resumed.enabled && resumed.next_due.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn at_most_two_drafts_are_written_at_once_and_a_finished_one_frees_its_place() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-draft-slots-{}-{}", std::process::id(), now_ms()));
        let (_store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let first = hub.take_draft_slot().unwrap();
        let _second = hub.take_draft_slot().unwrap();
        assert_eq!(hub.take_draft_slot().err().as_deref(), Some(bot_drafts::DRAFT_BUSY));
        assert_eq!(hub.take_draft_slot().err().as_deref(), Some(bot_drafts::DRAFT_BUSY), "a refusal takes no place");
        drop(first);
        assert!(hub.take_draft_slot().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_routine_run_without_a_test_command_or_with_passing_tests_is_done_and_a_dead_agent_is_a_failure() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-run-ok-{}-{}", std::process::id(), now_ms()));
        for (test, wanted) in [(None, RunResult::Done), (Some(TestState::Passed), RunResult::Passed)] {
            let (store, record, hub) = hub_with_kinds(&dir.join(format!("{wanted:?}")), vec![AgentKind::Claude]);
            let id = started_run(&store, &hub, record.id);
            hub.inner()
                .agents
                .insert(record.id, tracked_agent(record.clone(), live_link(), Some(finished_with(test, 1))));
            hub.settle_routines(false);
            assert_eq!(last_result(&hub, id), wanted);
        }
        let (store, record, hub) = hub_with_kinds(&dir.join("dead"), vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        let exit = ExitInfo { code: Some(1), error: None, at_ms: 1 };
        hub.inner().agents.insert(record.id, tracked_agent(record.clone(), Link::Exited(exit), None));
        hub.settle_routines(false);
        let run = hub.bots().find(id).unwrap().history[0].clone();
        assert_eq!((run.result, run.note.as_str()), (RunResult::Failed, routines::STOPPED));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_whose_agent_was_removed_fails_but_one_not_seen_yet_keeps_running() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-run-gone-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        hub.settle_routines(true);
        assert_eq!(last_result(&hub, id), RunResult::Running, "the agent is in the store, only not scanned yet");
        store.remove_agent(record.id).unwrap();
        hub.settle_routines(false);
        assert_eq!(last_result(&hub, id), RunResult::Running, "removal is only checked on the slow pass");
        hub.settle_routines(true);
        let run = hub.bots().find(id).unwrap().history[0].clone();
        assert_eq!((run.result, run.note.as_str()), (RunResult::Failed, routines::REMOVED));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_due_routine_whose_last_run_is_still_working_is_skipped_and_not_started_again() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-skip-{}-{}", std::process::id(), now_ms()));
        let (store, record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let id = started_run(&store, &hub, record.id);
        make_due(store.home(), id);
        let agents_before = store.list_agents().unwrap().len();
        hub.run_routines();
        let routine = hub.bots().find(id).unwrap().clone();
        assert_eq!(routine.history[0].result, RunResult::SkippedRunning);
        assert_eq!(routine.history[1].result, RunResult::Running);
        assert!(routine.next_due.unwrap() > now_ms(), "the schedule moved on");
        assert_eq!(store.list_agents().unwrap().len(), agents_before, "nothing was launched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_hubs_checking_the_same_due_routine_start_it_once_and_the_check_runs_at_a_modest_pace() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-claim-{}-{}", std::process::id(), now_ms()));
        let (store, _record, desktop) = hub_with_kinds(&dir, vec![AgentKind::Codex]);
        let bridge = open_hub(&store, vec![AgentKind::Codex]);
        desktop.inner().agents.clear();
        let id = {
            let (_, id) = bots::edit(store.home(), |bots| {
                bots.add(&bots::Draft::from_routine(&plain_nightly(&dir, AgentKind::Codex)), now_ms(), &|_| 0)
            })
            .unwrap();
            id
        };
        make_due(store.home(), id);
        let workers: Vec<_> = [desktop.clone(), bridge.clone()]
            .into_iter()
            .map(|hub| thread::spawn(move || hub.run_routines()))
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        assert!(
            wait_until(20, || desktop.bots().find(id).is_some_and(|routine| !routine.running())),
            "the run that could not start, here for want of a repository, was recorded"
        );
        let routine = desktop.bots().find(id).unwrap().clone();
        assert_eq!(routine.history.len(), 1, "one run, not one per hub: {:?}", routine.history);
        assert_eq!(routine.history[0].result, RunResult::Failed);
        assert!(routine.history[0].note.contains("not inside a git repository"), "{}", routine.history[0].note);
        make_due(store.home(), id);
        desktop.run_routines();
        assert_eq!(desktop.bots().find(id).unwrap().history.len(), 1, "the next check waits its 30 seconds");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_background_bridge_keeps_watching_only_while_a_routine_is_on_and_no_desktop_is_open() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-resume-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        hub.resume_routines();
        assert!(!hub.inner().watching, "no routine, no watching");
        hub.save_routine(&nightly(&dir, AgentKind::Claude)).unwrap();
        let id = hub.bots().bots()[0].id;
        hub.toggle_routine(id, false).unwrap();
        hub.resume_routines();
        assert!(!hub.inner().watching, "a routine that is off needs no watching");
        hub.toggle_routine(id, true).unwrap();
        hub.resume_routines();
        assert!(hub.inner().watching, "a routine that is on is checked even with no phone connected");
        assert!(wait_until(20, || !hub.inner().watching), "and the watching stops by itself after the check");
        assert!(hub.inner().routines_at.is_some());
        let _ = (store, std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn a_serving_hub_runs_its_due_routines_with_no_phone_connected_and_no_desktop() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-serving-{}-{}", std::process::id(), now_ms()));
        let (store, _record) = record_of(&dir, 1, 1);
        let launcher = Launcher::new(store.clone(), Config::default(), &std::env::current_exe().unwrap()).unwrap();
        let hub = Hub::serving(launcher, "host".into(), None);
        lock(&hub.tools).kinds = vec![AgentKind::Claude];
        assert!(hub.inner().watching, "a serving hub watches from the start");
        assert_eq!(hub.phones(), 0);
        hub.save_routine(&nightly(&dir, AgentKind::Claude)).unwrap();
        let id = hub.bots().bots()[0].id;
        make_due(store.home(), id);
        hub.inner().routines_at = None;
        hub.nudge();
        assert!(
            wait_until(30, || hub.bots().find(id).is_some_and(|routine| !routine.history.is_empty())),
            "the routine was fired by the watch loop"
        );
        thread::sleep(WATCH_EVERY * 3);
        assert!(hub.inner().watching, "and the watching goes on with nobody connected");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_serving_hubs_on_one_home_run_the_watch_loop_and_hold_the_role_in_one_of_them_and_both_serve() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-twice-{}-{}", std::process::id(), now_ms()));
        let (store, _record) = record_of(&dir, 1, 1);
        let home = store.home();
        let first = Hub::open_serving(home).unwrap();
        let second = Hub::open_serving(home).unwrap();
        for hub in [&first, &second] {
            lock(&hub.tools).kinds = vec![AgentKind::Claude];
        }
        assert!(first.inner().watching && first.orchestrator().is_some(), "the first one watches and holds the role");
        assert!(!second.inner().watching && second.orchestrator().is_none(), "the second one does neither");

        first.save_routine(&nightly(&dir, AgentKind::Claude)).unwrap();
        let id = first.bots().bots()[0].id;
        make_due(home, id);
        for hub in [&first, &second] {
            hub.inner().routines_at = None;
            hub.nudge();
        }
        assert!(
            wait_until(30, || first.bots().find(id).is_some_and(|routine| !routine.history.is_empty())),
            "the routine was fired"
        );
        thread::sleep(WATCH_EVERY * 3);
        assert_eq!(second.bots().find(id).unwrap().history.len(), 1, "once, not once per hub");

        let (tx, _window) = std::sync::mpsc::channel();
        second.join(tx);
        assert_eq!(second.phones(), 1, "the second hub still serves its link");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_serving_hub_without_the_lock_takes_over_the_watch_loop_and_the_role_when_the_holder_is_gone() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-takeover-{}-{}", std::process::id(), now_ms()));
        let (store, _record) = record_of(&dir, 1, 1);
        let home = store.home();
        let holder = relay::hold_serving(home).unwrap();
        let waiting = Hub::open_serving(home).unwrap();
        lock(&waiting.tools).kinds = vec![AgentKind::Claude];
        assert!(!waiting.inner().watching && waiting.orchestrator().is_none());

        drop(holder);
        assert!(
            wait_until(40, || waiting.inner().watching && waiting.orchestrator().is_some()),
            "the waiting hub starts watching and takes the role"
        );
        assert!(lock(&waiting.serving_lock).is_some());

        waiting.save_routine(&nightly(&dir, AgentKind::Claude)).unwrap();
        let id = waiting.bots().bots()[0].id;
        make_due(home, id);
        waiting.inner().routines_at = None;
        waiting.nudge();
        assert!(
            wait_until(30, || waiting.bots().find(id).is_some_and(|routine| !routine.history.is_empty())),
            "the routine is fired by the hub that took over"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hub_that_takes_over_serving_holds_no_role_while_a_desktop_is_present() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-takeover-desk-{}-{}", std::process::id(), now_ms()));
        let (store, _record) = record_of(&dir, 1, 1);
        let home = store.home();
        let holder = relay::hold_serving(home).unwrap();
        let desktop = relay::hold(home).unwrap();
        let waiting = Hub::open_serving(home).unwrap();
        drop(holder);
        assert!(wait_until(40, || waiting.inner().watching), "the watch loop is taken over");
        assert!(waiting.orchestrator().is_none(), "but the desktop keeps the role");
        drop(desktop);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_running_hub_picks_up_a_config_written_by_another_process_and_does_not_rebuild_for_its_own_save() {
        let dir = std::env::temp_dir().join(format!("orkai-hub-config-{}-{}", std::process::id(), now_ms()));
        let (store, _record, hub) = hub_with_kinds(&dir, vec![AgentKind::Claude]);
        let (tx, _window) = std::sync::mpsc::channel();
        hub.join(tx);
        assert!(hub.launcher().config().notify_sound);
        hub.refresh_config();
        let before = hub.launcher();
        hub.refresh_config();
        assert!(Arc::ptr_eq(&before, &hub.launcher()), "with no file there is nothing to reload");

        let changed =
            Config { notify_sound: false, claude_args: vec!["--model".into(), "opus".into()], ..Config::default() };
        fsutil::write_json_atomic(&store.home().config_file(), &changed).unwrap();
        assert!(
            wait_until(20, || !hub.launcher().config().notify_sound),
            "the watch loop reloads what the CLI wrote, with no restart"
        );
        assert_eq!(hub.launcher().config().claude_args, ["--model", "opus"]);

        let kept = hub.launcher();
        hub.refresh_config();
        assert!(Arc::ptr_eq(&kept, &hub.launcher()), "a config the hub already has is not rebuilt");

        std::fs::write(store.home().config_file(), b"{ half").unwrap();
        hub.refresh_config();
        assert!(!hub.launcher().config().notify_sound, "a file that cannot be read keeps the config in memory");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
