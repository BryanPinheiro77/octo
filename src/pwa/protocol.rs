use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

use crate::botchat;
use crate::botcheck::Check;
use crate::bots::{self, Autonomy, AvatarStyle, Triggers};
use crate::channels::TelegramView;
use crate::chat::ChatItem;
use crate::config::DEFAULT_PLAN_WARN_PERCENT;
use crate::connectors::connections::ConnectionView;
use crate::connectors::{ApiKey, Auth, CatalogEntry};
use crate::folders::{MakeProblem, PlaceKind};
use crate::groupchat;
use crate::groups;
use crate::model::{AgentId, AgentKind, AgentState, TestState};
use crate::mute::{Focus, FocusOn, Rule, Target};
use crate::notify::{Alert, Cause, Facts};
use crate::orchestrator::{ActivityEntry, OrchestratorView, SettingsChange, UserAnswer};
use crate::profiles::{self, Profile};
use crate::pullrequest::{CheckState, PendingFile, PrState};
use crate::queue::Queued;
use crate::routines::{Draft, Missed, Routine, RunResult, RunTrigger, Summary};
use crate::search::{Hit, Want};
use crate::spendreport::SpendReport;
use crate::templates::Template;
use crate::tokens::{Breakdown, TokenView};
use crate::trash;
use crate::views::SavedView;

pub const VERSION: u32 = 2;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DiffNote {
    pub path: String,
    pub line: u32,
    #[serde(default)]
    pub old: bool,
    #[serde(default)]
    pub quote: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Greeting {
    Hello { version: u32, key: String },
    Refused { reason: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PhoneMsg {
    Sync,
    Call {
        id: u64,
        message: Box<PhoneMsg>,
    },
    Device {
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        os_version: Option<String>,
        #[serde(default)]
        standalone: bool,
        #[serde(default)]
        client: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
        push: Option<Option<Push>>,
    },
    Open {
        agent: AgentId,
        rows: u16,
        cols: u16,
    },
    Close,
    Size {
        rows: u16,
        cols: u16,
    },
    Keys {
        data: String,
    },
    Send {
        text: String,
    },
    Enqueue {
        agent: AgentId,
        text: String,
        #[serde(default)]
        now: bool,
    },
    QueueEdit {
        agent: AgentId,
        id: u64,
        text: String,
    },
    QueueMove {
        agent: AgentId,
        id: u64,
        by: i32,
    },
    QueueRemove {
        agent: AgentId,
        id: u64,
    },
    QueueSendNow {
        agent: AgentId,
        id: u64,
    },
    Mute {
        target: Target,
        #[serde(default)]
        until: Option<u64>,
    },
    Unmute {
        target: Target,
    },
    SetFocus {
        on: FocusOn,
        #[serde(default)]
        until: Option<u64>,
    },
    ClearFocus,
    SaveView {
        name: String,
        filter: String,
        sort: String,
    },
    UpdateView {
        id: u64,
        filter: String,
        sort: String,
    },
    RenameView {
        id: u64,
        name: String,
    },
    MoveView {
        id: u64,
        by: i32,
    },
    DeleteView {
        id: u64,
    },
    SaveRoutine {
        routine: Draft,
    },
    UpdateRoutine {
        id: u64,
        routine: Draft,
    },
    DeleteRoutine {
        id: u64,
    },
    ToggleRoutine {
        id: u64,
        enabled: bool,
    },
    Routine {
        id: u64,
    },
    RunRoutine {
        id: u64,
    },
    Bots,
    Bot {
        id: u64,
    },
    SaveBot {
        bot: bots::Draft,
        #[serde(default)]
        off: bool,
    },
    UpdateBot {
        id: u64,
        bot: bots::Draft,
    },
    DeleteBot {
        id: u64,
    },
    RunBot {
        id: u64,
        #[serde(default)]
        skip_check: bool,
    },
    PauseBot {
        id: u64,
    },
    ResumeBot {
        id: u64,
    },
    ApproveBot {
        id: u64,
    },
    DenyBot {
        id: u64,
    },
    SetBotWebhook {
        id: u64,
        action: WebhookAction,
    },
    SetBotAvatar {
        id: u64,
        #[serde(default)]
        seed: Option<String>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        style: AvatarStyle,
    },
    BotChat {
        id: u64,
        #[serde(default)]
        limit: Option<usize>,
    },
    BotSay {
        id: u64,
        text: String,
    },
    BotChatClear {
        id: u64,
    },
    BotTemplates,
    DraftFromTemplate {
        template: String,
        folder: String,
        agent: AgentKind,
    },
    DraftFromSentence {
        sentence: String,
        folder: String,
        agent: AgentKind,
    },
    Groups,
    Group {
        id: u64,
        #[serde(default)]
        limit: Option<usize>,
    },
    SaveGroup {
        group: groups::Draft,
    },
    UpdateGroup {
        id: u64,
        group: groups::Change,
    },
    DeleteGroup {
        id: u64,
    },
    ArchiveGroup {
        id: u64,
    },
    RestoreGroup {
        id: u64,
    },
    GroupSay {
        id: u64,
        text: String,
    },
    GroupChatClear {
        id: u64,
    },
    SaveProfile {
        profile: profiles::Draft,
    },
    UpdateProfile {
        id: u64,
        profile: profiles::Draft,
    },
    DeleteProfile {
        id: u64,
    },
    Profile {
        id: u64,
    },
    Consumption,
    Spend {
        #[serde(default)]
        from: Option<String>,
        #[serde(default)]
        to: Option<String>,
        #[serde(default)]
        days: Option<u32>,
    },
    Trash,
    RestoreTrash {
        id: u64,
    },
    PurgeTrash {
        id: u64,
    },
    EmptyTrash,
    Search {
        id: u64,
        query: String,
        #[serde(default)]
        want: Want,
    },
    Paste {
        text: String,
    },
    Key {
        key: String,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        shift: bool,
    },
    Scroll {
        lines: i32,
    },
    Stop {
        agent: AgentId,
    },
    Remove {
        agent: AgentId,
    },
    Erase {
        agent: AgentId,
    },
    Seen {
        agent: AgentId,
    },
    Rename {
        agent: AgentId,
        name: String,
    },
    Start(StartRequest),
    Session {
        name: String,
    },
    Recover {
        session: String,
    },
    Folders {
        path: String,
        #[serde(default)]
        hidden: bool,
        #[serde(default)]
        places: bool,
        #[serde(default)]
        seq: u64,
    },
    FolderSearch {
        root: String,
        query: String,
        #[serde(default)]
        hidden: bool,
        seq: u64,
    },
    MakeFolder {
        parent: String,
        name: String,
        seq: u64,
    },
    Diff {
        agent: AgentId,
    },
    Merge {
        agent: AgentId,
    },
    ReviewNotes {
        agent: AgentId,
        notes: Vec<DiffNote>,
        #[serde(default)]
        summary: String,
    },
    Peek {
        agents: Vec<AgentId>,
        rows: u16,
    },
    Details {
        agent: AgentId,
    },
    Chat {
        agent: AgentId,
        #[serde(default)]
        session: Option<String>,
        #[serde(default)]
        from: u64,
    },
    Restart {
        agent: AgentId,
    },
    Continue {
        agent: AgentId,
        #[serde(default)]
        kind: Option<AgentKind>,
    },
    OpenPr {
        agent: AgentId,
        #[serde(default)]
        commit: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        files: Option<Vec<String>>,
    },
    PrAlerted {
        agent: AgentId,
        signature: String,
    },
    CrossReview {
        agent: AgentId,
        #[serde(default)]
        reviewer: String,
    },
    Tests {
        agent: AgentId,
    },
    LinkAt {
        row: u16,
        col: u16,
    },
    Skills {
        kind: AgentKind,
        cwd: String,
    },
    Models {
        kind: AgentKind,
    },
    Skill {
        kind: AgentKind,
        session: String,
        cwd: String,
        name: String,
        #[serde(default)]
        args: String,
        #[serde(default)]
        worktree: bool,
        #[serde(default)]
        bypass: bool,
        #[serde(default)]
        remote_control: bool,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
    },
    Race {
        session: String,
        cwd: String,
        race: String,
        #[serde(default)]
        bypass: bool,
        #[serde(default)]
        remote_control: bool,
    },
    Compare {
        agent: AgentId,
    },
    Pick {
        agent: AgentId,
    },
    RenameSession {
        name: String,
        to: String,
    },
    DeleteSession {
        name: String,
    },
    MoveAgent {
        agent: AgentId,
        session: String,
    },
    Trust {
        cwd: String,
        #[serde(default)]
        command: Option<String>,
    },
    Attach {
        seq: u64,
        name: String,
        part: u32,
        last: bool,
        data: String,
    },
    Orchestrator,
    OrchestratorSet(SettingsChange),
    OrchestratorAnswer(UserAnswer),
    OrchestratorChat {
        text: String,
    },
    OrchestratorClearChat,
    OrchestratorInstructions {
        project: Option<String>,
    },
    OrchestratorSaveInstructions {
        project: Option<String>,
        text: String,
    },
    OrchestratorActivity {
        before: Option<u64>,
    },
    Connectors,
    ConnectConnector {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        auth: Option<Auth>,
        #[serde(default)]
        api_key: Option<ApiKey>,
        #[serde(default)]
        header: Option<String>,
    },
    DisconnectConnector {
        id: String,
    },
    SetConnectorEnabled {
        id: String,
        enabled: bool,
    },
    TestConnector {
        id: String,
    },
    Telegram,
    SetTelegramToken {
        token: ApiKey,
    },
    TelegramLink,
    SetTelegram {
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default)]
        default_bot: Option<u64>,
        #[serde(default)]
        approvals: Option<bool>,
    },
    RemoveTelegramContact {
        id: i64,
    },
    RemoveTelegram,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Push {
    pub token: String,
    pub device: String,
}

fn parse_kind(name: &str) -> Option<AgentKind> {
    serde_json::from_value(serde_json::Value::String(name.to_string())).ok()
}

fn known_kind<'de, D: Deserializer<'de>>(deserializer: D) -> Result<AgentKind, D::Error> {
    let name = String::deserialize(deserializer)?;
    Ok(parse_kind(&name).unwrap_or(AgentKind::Terminal))
}

fn known_kinds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<AgentKind>, D::Error> {
    let names = Vec::<String>::deserialize(deserializer)?;
    Ok(names.iter().filter_map(|name| parse_kind(name)).collect())
}

fn known_handoff<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<AgentKind, Vec<HandoffView>>, D::Error> {
    let named = BTreeMap::<String, Vec<HandoffView>>::deserialize(deserializer)?;
    Ok(named.into_iter().filter_map(|(name, views)| Some((parse_kind(&name)?, views))).collect())
}

pub fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StartRequest {
    pub kind: AgentKind,
    pub session: String,
    pub cwd: String,
    pub task: String,
    pub worktree: bool,
    #[serde(default)]
    pub bypass: bool,
    #[serde(default)]
    pub remote_control: bool,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub attachments: Vec<String>,
    #[serde(default)]
    pub profile: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BridgeMsg {
    Welcome {
        host: String,
        version: String,
    },
    State(Overview),
    Usage {
        entries: Vec<UsageEntry>,
    },
    Screen(Screen),
    Notice {
        text: String,
        tone: Tone,
    },
    Folders {
        seq: u64,
        path: String,
        parent: Option<String>,
        dirs: Vec<Dir>,
        repo: Option<String>,
        missing: bool,
        truncated: bool,
        places: Option<Vec<PlaceView>>,
    },
    FolderSearch {
        seq: u64,
        root: String,
        query: String,
        hits: Vec<FolderHit>,
        truncated: bool,
    },
    FolderMade {
        seq: u64,
        path: String,
        problem: Option<MakeProblem>,
    },
    Diff {
        agent: AgentId,
        branch: String,
        text: String,
        truncated: bool,
    },
    Peek {
        previews: Vec<Preview>,
    },
    Details(Details),
    Chat {
        agent: AgentId,
        session: Option<String>,
        next: u64,
        reset: bool,
        items: Vec<ChatItem>,
    },
    Tests {
        agent: AgentId,
        command: String,
        state: TestState,
        text: String,
        truncated: bool,
    },
    Link {
        url: String,
    },
    Done {
        id: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tagged: bool,
    },
    Reply {
        id: u64,
        message: Box<BridgeMsg>,
    },
    Started {
        agent: AgentId,
    },
    Skills {
        kind: AgentKind,
        cwd: String,
        skills: Vec<SkillView>,
    },
    Models {
        kind: AgentKind,
        models: Vec<ModelView>,
    },
    Compare {
        agent: AgentId,
        title: String,
        text: String,
    },
    TrustAsk {
        cwd: String,
        repo: String,
        command: String,
    },
    PrPreview {
        agent: AgentId,
        message: String,
        title: String,
        body: String,
        files: Vec<PendingFile>,
    },
    Attached {
        seq: u64,
        path: Option<String>,
        problem: Option<String>,
    },
    Routine(Routine),
    Bot(Box<BotView>),
    Bots {
        bots: Vec<BotView>,
    },
    BotTemplates {
        templates: Vec<Template>,
    },
    BotDraft {
        draft: bots::Draft,
        notes: Vec<String>,
    },
    BotChat {
        id: u64,
        messages: Vec<botchat::Message>,
    },
    Groups {
        groups: Vec<GroupView>,
    },
    Group(Box<GroupView>),
    GroupChat {
        id: u64,
        messages: Vec<groupchat::Message>,
    },
    Profile(Profile),
    Consumption(Breakdown),
    Spend(Box<SpendReport>),
    Trash {
        items: Vec<trash::Item>,
    },
    Trashed {
        item: u64,
        name: String,
        agents: usize,
    },
    SearchResults {
        id: u64,
        hits: Vec<Hit>,
        truncated: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        searched: Vec<AgentId>,
    },
    Orchestrator(OrchestratorView),
    OrchestratorInstructions {
        project: Option<String>,
        text: String,
        path: String,
    },
    OrchestratorActivity {
        items: Vec<ActivityEntry>,
        next: Option<u64>,
    },
    Connectors {
        catalog: Vec<CatalogEntry>,
        connections: Vec<ConnectionView>,
    },
    ConnectorLogin {
        id: String,
        url: String,
    },
    ConnectorTest {
        id: String,
        tools: usize,
    },
    BotWebhook {
        id: u64,
        token: ApiKey,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
    },
    Telegram(TelegramView),
    TelegramLink {
        code: String,
        expires_at: u64,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WebhookAction {
    On,
    Off,
    Rotate,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WebhookView {
    pub path: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillView {
    pub name: String,
    pub owner: AgentKind,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelView {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub efforts: Vec<EffortView>,
    #[serde(default)]
    pub default_effort: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EffortView {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub host: String,
    pub now: u64,
    pub session: String,
    pub sessions: Vec<SessionView>,
    pub agents: Vec<AgentView>,
    pub where_dir: String,
    pub dirs: BTreeMap<String, String>,
    pub worktree: bool,
    #[serde(deserialize_with = "known_kinds")]
    pub kinds: Vec<AgentKind>,
    #[serde(default)]
    pub mutes: Vec<Rule>,
    #[serde(default)]
    pub focus: Option<Focus>,
    #[serde(default)]
    pub views: Vec<SavedView>,
    #[serde(default)]
    pub routines: Vec<Summary>,
    #[serde(default)]
    pub profiles: Vec<profiles::Summary>,
    #[serde(default)]
    pub trash: usize,
    #[serde(default)]
    pub routine_alerts: Vec<RoutineAlertView>,
    #[serde(default = "default_plan_warn")]
    pub plan_warn: u8,
    #[serde(default, deserialize_with = "known_handoff")]
    pub handoff: BTreeMap<AgentKind, Vec<HandoffView>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineAlertView {
    pub seq: u64,
    pub id: AgentId,
    pub name: String,
    #[serde(deserialize_with = "known_kind")]
    pub kind: AgentKind,
    pub session: String,
    pub project: String,
    pub cwd: String,
    pub activity: String,
}

impl RoutineAlertView {
    pub fn alert(&self) -> Alert {
        Alert {
            id: self.id,
            name: self.name.clone(),
            kind: self.kind,
            state: AgentState::Done,
            cause: Cause::Routine,
            session: self.session.clone(),
            project: self.project.clone(),
            cwd: PathBuf::from(&self.cwd),
            activity: self.activity.clone(),
            facts: Facts::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HandoffView {
    #[serde(deserialize_with = "known_kind")]
    pub kind: AgentKind,
    pub used: Option<u8>,
}

fn default_plan_warn() -> u8 {
    DEFAULT_PLAN_WARN_PERCENT
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub name: String,
    pub agents: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentView {
    pub id: AgentId,
    pub session: String,
    pub name: String,
    #[serde(deserialize_with = "known_kind")]
    pub kind: AgentKind,
    pub state: AgentState,
    pub starting: bool,
    pub activity: String,
    pub task: String,
    pub cwd: String,
    pub project: String,
    pub color: String,
    pub started_at: Option<u64>,
    pub state_since: Option<u64>,
    pub turn_started: Option<u64>,
    pub last_turn: Option<u64>,
    pub branch: Option<String>,
    pub exit: Option<String>,
    #[serde(default)]
    pub changes: Option<ChangeCount>,
    #[serde(default)]
    pub test: Option<TestState>,
    #[serde(default)]
    pub subagents: Vec<SubagentView>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub race: Option<u64>,
    #[serde(default)]
    pub queue: Vec<Queued>,
    #[serde(default)]
    pub continued_from: Option<AgentId>,
    #[serde(default)]
    pub continued_in: Option<AgentId>,
    #[serde(default)]
    pub pr: Option<PrView>,
    #[serde(default)]
    pub routine: Option<RoutineLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default)]
    pub tokens: Option<TokenView>,
    #[serde(default)]
    pub profile: Option<ProfileLink>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileLink {
    pub id: u64,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineLink {
    pub id: u64,
    pub result: RunResult,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunView {
    pub at: u64,
    #[serde(default)]
    pub trigger: Option<RunTrigger>,
    #[serde(default)]
    pub agent: Option<AgentId>,
    pub result: RunResult,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub ended: Option<u64>,
    #[serde(default)]
    pub duration: Option<u64>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub cost: Option<u64>,
    #[serde(default)]
    pub unpriced: bool,
}

impl RunView {
    pub fn of(run: &crate::routines::Run) -> Self {
        RunView {
            at: run.at,
            trigger: run.trigger,
            agent: run.agent,
            result: run.result,
            note: run.note.clone(),
            ended: run.ended,
            duration: run.ended.map(|ended| ended.saturating_sub(run.at)),
            summary: run.summary.clone(),
            cost: run.cost,
            unpriced: run.unpriced,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupView {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub instructions: String,
    pub members: Vec<u64>,
    #[serde(default)]
    pub lead: Option<u64>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub spent_today: u64,
    #[serde(default)]
    pub working: Vec<u64>,
    #[serde(default)]
    pub queued: usize,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BotView {
    pub id: u64,
    pub name: String,
    pub instructions: String,
    pub agent: AgentKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    pub folder: String,
    pub memory: bool,
    pub autonomy: Autonomy,
    pub effective_autonomy: Autonomy,
    pub triggers: Triggers,
    #[serde(default)]
    pub connectors: Vec<String>,
    #[serde(default)]
    pub daily_cap: Option<u64>,
    #[serde(default)]
    pub check: Option<Check>,
    #[serde(default)]
    pub spent_today: u64,
    #[serde(default)]
    pub unpriced_today: bool,
    #[serde(default)]
    pub avatar_seed: String,
    #[serde(default)]
    pub avatar_color: Option<String>,
    #[serde(default)]
    pub avatar_style: AvatarStyle,
    #[serde(default)]
    pub paused_until: Option<u64>,
    #[serde(default)]
    pub webhook: Option<WebhookView>,
    pub enabled: bool,
    pub missed: Missed,
    #[serde(default)]
    pub next_due: Option<u64>,
    #[serde(default)]
    pub last_run: Option<u64>,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub waiting: Option<AgentId>,
    #[serde(default)]
    pub last: Option<RunView>,
    #[serde(default)]
    pub history: Vec<RunView>,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

impl BotView {
    pub fn draft(&self) -> bots::Draft {
        bots::Draft {
            name: self.name.clone(),
            instructions: self.instructions.clone(),
            agent: self.agent,
            model: self.model.clone(),
            effort: self.effort.clone(),
            folder: self.folder.clone(),
            memory: self.memory,
            autonomy: self.autonomy,
            triggers: self.triggers.clone(),
            connectors: self.connectors.clone(),
            daily_cap: self.daily_cap,
            missed: self.missed,
            check: self.check.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PrView {
    pub number: u64,
    pub url: String,
    pub state: PrState,
    #[serde(default)]
    pub checks: Option<CheckState>,
    #[serde(default)]
    pub failing: Vec<String>,
    #[serde(default)]
    pub alerted: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeCount {
    pub files: usize,
    pub insertions: usize,
    pub deletions: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageEntry {
    #[serde(deserialize_with = "known_kind")]
    pub kind: AgentKind,
    pub windows: Vec<UsageWindow>,
    pub credits: Option<f64>,
    pub problem: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    pub label: String,
    pub used: f64,
    pub resets_at: Option<u64>,
}

pub type Run = (String, i32, i32, u8);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub agent: AgentId,
    pub rows: u16,
    pub cols: u16,
    pub full: bool,
    pub cursor: Option<(u16, u16)>,
    pub scroll: usize,
    pub lines: Vec<(u16, Vec<Run>)>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub agent: AgentId,
    pub subagents: Vec<SubagentView>,
    pub changes: Option<Vec<FileView>>,
    pub overlaps: Vec<OverlapView>,
    pub test: Option<TestView>,
    #[serde(default)]
    pub commits: Option<Vec<CommitView>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommitView {
    pub hash: String,
    pub subject: String,
    pub author: String,
    pub at: u64,
    pub on_branch: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SubagentView {
    pub role: String,
    pub description: String,
    pub activity: String,
    pub started_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    pub path: String,
    pub insertions: usize,
    pub deletions: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OverlapView {
    pub agent: AgentId,
    pub name: String,
    pub paths: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TestView {
    pub state: TestState,
    pub command: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub code: Option<i32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub agent: AgentId,
    pub lines: Vec<Vec<Run>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Dir {
    pub name: String,
    pub path: String,
    pub git: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct FolderHit {
    pub name: String,
    pub path: String,
    pub rel: String,
    pub git: bool,
    pub repo: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PlaceView {
    pub kind: PlaceKind,
    pub name: String,
    pub path: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mute::Channel;
    use crate::routines::{LastRun, Missed, Schedule};

    #[test]
    fn review_notes_round_trip_and_default_optional_fields() {
        let text = r#"{"type":"reviewNotes","agent":7,"notes":[{"path":"a.rs","line":10,"text":"fix"}]}"#;
        let message: PhoneMsg = serde_json::from_str(text).unwrap();
        assert_eq!(
            message,
            PhoneMsg::ReviewNotes {
                agent: 7,
                notes: vec![DiffNote {
                    path: "a.rs".into(),
                    line: 10,
                    old: false,
                    quote: String::new(),
                    text: "fix".into()
                }],
                summary: String::new()
            }
        );
        let message = PhoneMsg::ReviewNotes {
            agent: 7,
            notes: vec![DiffNote {
                path: "a.rs".into(),
                line: 10,
                old: true,
                quote: "removed".into(),
                text: "fix".into(),
            }],
            summary: "overall".into(),
        };
        assert_eq!(serde_json::from_str::<PhoneMsg>(&serde_json::to_string(&message).unwrap()).unwrap(), message);
    }

    #[test]
    fn a_phone_has_no_message_that_installs_an_agent() {
        for text in [
            r#"{"type":"install","kind":"kilo"}"#,
            r#"{"type":"installAgent","kind":"kilo","session":"default"}"#,
            r#"{"type":"install_agent","kind":"kilo","session":"default"}"#,
            r#"{"type":"recheckAgents"}"#,
        ] {
            assert!(serde_json::from_str::<PhoneMsg>(text).is_err(), "{text}");
        }
    }

    #[test]
    fn the_greeting_is_plain_camel_case_json() {
        let hello = Greeting::Hello { version: VERSION, key: "pk".into() };
        assert_eq!(serde_json::to_string(&hello).unwrap(), r#"{"type":"hello","version":2,"key":"pk"}"#);
    }

    #[test]
    fn the_end_of_a_call_is_told_by_its_id() {
        assert_eq!(
            serde_json::to_string(&BridgeMsg::Done { id: 7, tagged: false }).unwrap(),
            r#"{"type":"done","id":7}"#
        );
        assert_eq!(
            serde_json::from_str::<BridgeMsg>(r#"{"type":"done","id":7}"#).unwrap(),
            BridgeMsg::Done { id: 7, tagged: false }
        );
        assert_eq!(
            serde_json::from_str::<BridgeMsg>(r#"{"type":"done","id":7,"tagged":true}"#).unwrap(),
            BridgeMsg::Done { id: 7, tagged: true }
        );
        let wrapped = BridgeMsg::Reply { id: 7, message: Box::new(BridgeMsg::Done { id: 1, tagged: false }) };
        assert_eq!(serde_json::from_str::<BridgeMsg>(&serde_json::to_string(&wrapped).unwrap()).unwrap(), wrapped);
    }

    #[test]
    fn phone_messages_read_the_way_the_app_writes_them() {
        let cases = [
            (r#"{"type":"sync"}"#, PhoneMsg::Sync),
            (
                r#"{"type":"call","id":7,"message":{"type":"session","name":"team"}}"#,
                PhoneMsg::Call { id: 7, message: Box::new(PhoneMsg::Session { name: "team".into() }) },
            ),
            (
                r#"{"type":"device","model":"Pixel 8","osVersion":"14","standalone":true,"client":"tab-1"}"#,
                PhoneMsg::Device {
                    model: Some("Pixel 8".into()),
                    os_version: Some("14".into()),
                    standalone: true,
                    client: Some("tab-1".into()),
                    push: None,
                },
            ),
            (
                r#"{"type":"device","model":"Pixel 8","client":"c1","push":{"token":"ExponentPushToken[abc]","device":"d1"}}"#,
                PhoneMsg::Device {
                    model: Some("Pixel 8".into()),
                    os_version: None,
                    standalone: false,
                    client: Some("c1".into()),
                    push: Some(Some(Push { token: "ExponentPushToken[abc]".into(), device: "d1".into() })),
                },
            ),
            (
                r#"{"type":"device","client":"c1","push":null}"#,
                PhoneMsg::Device {
                    model: None,
                    os_version: None,
                    standalone: false,
                    client: Some("c1".into()),
                    push: Some(None),
                },
            ),
            (r#"{"type":"open","agent":3,"rows":30,"cols":48}"#, PhoneMsg::Open { agent: 3, rows: 30, cols: 48 }),
            (r#"{"type":"keys","data":"\u001b[A"}"#, PhoneMsg::Keys { data: "\x1b[A".into() }),
            (r#"{"type":"send","text":"fix it"}"#, PhoneMsg::Send { text: "fix it".into() }),
            (
                r#"{"type":"enqueue","agent":3,"text":"then add tests"}"#,
                PhoneMsg::Enqueue { agent: 3, text: "then add tests".into(), now: false },
            ),
            (
                r#"{"type":"enqueue","agent":3,"text":"now","now":true}"#,
                PhoneMsg::Enqueue { agent: 3, text: "now".into(), now: true },
            ),
            (
                r#"{"type":"queueEdit","agent":3,"id":2,"text":"better"}"#,
                PhoneMsg::QueueEdit { agent: 3, id: 2, text: "better".into() },
            ),
            (r#"{"type":"queueMove","agent":3,"id":2,"by":-1}"#, PhoneMsg::QueueMove { agent: 3, id: 2, by: -1 }),
            (r#"{"type":"queueRemove","agent":3,"id":2}"#, PhoneMsg::QueueRemove { agent: 3, id: 2 }),
            (r#"{"type":"queueSendNow","agent":3,"id":2}"#, PhoneMsg::QueueSendNow { agent: 3, id: 2 }),
            (
                r#"{"type":"mute","target":{"kind":"agent","value":3},"until":1700000000000}"#,
                PhoneMsg::Mute { target: Target::Agent(3), until: Some(1_700_000_000_000) },
            ),
            (
                r#"{"type":"mute","target":{"kind":"project","value":"dev/app"}}"#,
                PhoneMsg::Mute { target: Target::Project("dev/app".into()), until: None },
            ),
            (
                r#"{"type":"unmute","target":{"kind":"channel","value":"phone"}}"#,
                PhoneMsg::Unmute { target: Target::Channel(Channel::Phone) },
            ),
            (
                r#"{"type":"setFocus","on":{"kind":"filter","value":"is:waiting"},"until":1700000000000}"#,
                PhoneMsg::SetFocus { on: FocusOn::Filter("is:waiting".into()), until: Some(1_700_000_000_000) },
            ),
            (
                r#"{"type":"setFocus","on":{"kind":"view","value":4}}"#,
                PhoneMsg::SetFocus { on: FocusOn::View(4), until: None },
            ),
            (r#"{"type":"clearFocus"}"#, PhoneMsg::ClearFocus),
            (
                r#"{"type":"saveView","name":"Waiting","filter":"is:waiting","sort":"waiting"}"#,
                PhoneMsg::SaveView { name: "Waiting".into(), filter: "is:waiting".into(), sort: "waiting".into() },
            ),
            (
                r#"{"type":"updateView","id":2,"filter":"agent:claude","sort":"manual"}"#,
                PhoneMsg::UpdateView { id: 2, filter: "agent:claude".into(), sort: "manual".into() },
            ),
            (r#"{"type":"renameView","id":2,"name":"Claude"}"#, PhoneMsg::RenameView { id: 2, name: "Claude".into() }),
            (r#"{"type":"moveView","id":2,"by":-1}"#, PhoneMsg::MoveView { id: 2, by: -1 }),
            (r#"{"type":"deleteView","id":2}"#, PhoneMsg::DeleteView { id: 2 }),
            (
                r#"{"type":"saveRoutine","routine":{"name":"Nightly","folder":"/w","agent":"claude","instruction":"update deps","schedule":{"kind":"every","hours":6},"missed":"runOnOpen"}}"#,
                PhoneMsg::SaveRoutine { routine: routine_draft(Schedule::Every { hours: 6 }, Missed::RunOnOpen) },
            ),
            (
                r#"{"type":"updateRoutine","id":2,"routine":{"name":"Nightly","folder":"/w","agent":"claude","instruction":"update deps","schedule":{"kind":"weekdays","days":[1,5],"at":540}}}"#,
                PhoneMsg::UpdateRoutine {
                    id: 2,
                    routine: routine_draft(Schedule::Weekdays { days: vec![1, 5], at: 540 }, Missed::Skip),
                },
            ),
            (r#"{"type":"deleteRoutine","id":2}"#, PhoneMsg::DeleteRoutine { id: 2 }),
            (r#"{"type":"toggleRoutine","id":2,"enabled":false}"#, PhoneMsg::ToggleRoutine { id: 2, enabled: false }),
            (r#"{"type":"runRoutine","id":2}"#, PhoneMsg::RunRoutine { id: 2 }),
            (r#"{"type":"bots"}"#, PhoneMsg::Bots),
            (r#"{"type":"connectors"}"#, PhoneMsg::Connectors),
            (
                r#"{"type":"connectConnector","id":"github"}"#,
                PhoneMsg::ConnectConnector {
                    id: Some("github".into()),
                    url: None,
                    name: None,
                    auth: None,
                    api_key: None,
                    header: None,
                },
            ),
            (
                r#"{"type":"connectConnector","url":"https://x.example.com/mcp","name":"Mine","auth":"api_key","apiKey":"k","header":"X-Key"}"#,
                PhoneMsg::ConnectConnector {
                    id: None,
                    url: Some("https://x.example.com/mcp".into()),
                    name: Some("Mine".into()),
                    auth: Some(Auth::ApiKey),
                    api_key: Some(ApiKey::new("k")),
                    header: Some("X-Key".into()),
                },
            ),
            (r#"{"type":"disconnectConnector","id":"github"}"#, PhoneMsg::DisconnectConnector { id: "github".into() }),
            (
                r#"{"type":"setConnectorEnabled","id":"github","enabled":false}"#,
                PhoneMsg::SetConnectorEnabled { id: "github".into(), enabled: false },
            ),
            (r#"{"type":"testConnector","id":"github"}"#, PhoneMsg::TestConnector { id: "github".into() }),
            (r#"{"type":"telegram"}"#, PhoneMsg::Telegram),
            (
                r#"{"type":"setTelegramToken","token":"1:abc"}"#,
                PhoneMsg::SetTelegramToken { token: ApiKey::new("1:abc") },
            ),
            (r#"{"type":"telegramLink"}"#, PhoneMsg::TelegramLink),
            (
                r#"{"type":"setTelegram","enabled":true,"defaultBot":3}"#,
                PhoneMsg::SetTelegram { enabled: Some(true), default_bot: Some(3), approvals: None },
            ),
            (r#"{"type":"setTelegram"}"#, PhoneMsg::SetTelegram { enabled: None, default_bot: None, approvals: None }),
            (r#"{"type":"removeTelegramContact","id":-4}"#, PhoneMsg::RemoveTelegramContact { id: -4 }),
            (r#"{"type":"removeTelegram"}"#, PhoneMsg::RemoveTelegram),
            (r#"{"type":"bot","id":2}"#, PhoneMsg::Bot { id: 2 }),
            (
                r#"{"type":"saveBot","bot":{"name":"Nightly","instructions":"update deps","agent":"claude","folder":"/w"}}"#,
                PhoneMsg::SaveBot { bot: bot_draft(), off: false },
            ),
            (
                r#"{"type":"updateBot","id":2,"bot":{"name":"Nightly","instructions":"update deps","agent":"claude","folder":"/w"}}"#,
                PhoneMsg::UpdateBot { id: 2, bot: bot_draft() },
            ),
            (r#"{"type":"deleteBot","id":2}"#, PhoneMsg::DeleteBot { id: 2 }),
            (r#"{"type":"runBot","id":2}"#, PhoneMsg::RunBot { id: 2, skip_check: false }),
            (r#"{"type":"runBot","id":2,"skipCheck":true}"#, PhoneMsg::RunBot { id: 2, skip_check: true }),
            (r#"{"type":"pauseBot","id":2}"#, PhoneMsg::PauseBot { id: 2 }),
            (r#"{"type":"resumeBot","id":2}"#, PhoneMsg::ResumeBot { id: 2 }),
            (r#"{"type":"approveBot","id":2}"#, PhoneMsg::ApproveBot { id: 2 }),
            (r#"{"type":"denyBot","id":2}"#, PhoneMsg::DenyBot { id: 2 }),
            (
                r#"{"type":"setBotWebhook","id":2,"action":"rotate"}"#,
                PhoneMsg::SetBotWebhook { id: 2, action: WebhookAction::Rotate },
            ),
            (
                r##"{"type":"setBotAvatar","id":2,"seed":"fox","color":"#3b93f0","style":"plush"}"##,
                PhoneMsg::SetBotAvatar {
                    id: 2,
                    seed: Some("fox".into()),
                    color: Some("#3b93f0".into()),
                    style: AvatarStyle::Plush,
                },
            ),
            (
                r#"{"type":"setBotAvatar","id":2}"#,
                PhoneMsg::SetBotAvatar { id: 2, seed: None, color: None, style: AvatarStyle::Flat },
            ),
            (r#"{"type":"botChat","id":2}"#, PhoneMsg::BotChat { id: 2, limit: None }),
            (r#"{"type":"botChat","id":2,"limit":20}"#, PhoneMsg::BotChat { id: 2, limit: Some(20) }),
            (r#"{"type":"botSay","id":2,"text":"hello"}"#, PhoneMsg::BotSay { id: 2, text: "hello".into() }),
            (r#"{"type":"botChatClear","id":2}"#, PhoneMsg::BotChatClear { id: 2 }),
            (r#"{"type":"botTemplates"}"#, PhoneMsg::BotTemplates),
            (
                r#"{"type":"draftFromTemplate","template":"standup-summary","folder":"/w","agent":"codex"}"#,
                PhoneMsg::DraftFromTemplate {
                    template: "standup-summary".into(),
                    folder: "/w".into(),
                    agent: AgentKind::Codex,
                },
            ),
            (
                r#"{"type":"draftFromSentence","sentence":"watch my PRs","folder":"/w","agent":"claude"}"#,
                PhoneMsg::DraftFromSentence {
                    sentence: "watch my PRs".into(),
                    folder: "/w".into(),
                    agent: AgentKind::Claude,
                },
            ),
            (r#"{"type":"groups"}"#, PhoneMsg::Groups),
            (r#"{"type":"group","id":3}"#, PhoneMsg::Group { id: 3, limit: None }),
            (r#"{"type":"group","id":3,"limit":10}"#, PhoneMsg::Group { id: 3, limit: Some(10) }),
            (
                r#"{"type":"saveGroup","group":{"name":"Crew","members":[1,2],"lead":1}}"#,
                PhoneMsg::SaveGroup {
                    group: groups::Draft {
                        name: "Crew".into(),
                        instructions: String::new(),
                        members: vec![1, 2],
                        lead: Some(1),
                    },
                },
            ),
            (
                r#"{"type":"updateGroup","id":3,"group":{"name":"Team","clearLead":true}}"#,
                PhoneMsg::UpdateGroup {
                    id: 3,
                    group: groups::Change { name: Some("Team".into()), clear_lead: true, ..groups::Change::default() },
                },
            ),
            (r#"{"type":"deleteGroup","id":3}"#, PhoneMsg::DeleteGroup { id: 3 }),
            (r#"{"type":"archiveGroup","id":3}"#, PhoneMsg::ArchiveGroup { id: 3 }),
            (r#"{"type":"restoreGroup","id":3}"#, PhoneMsg::RestoreGroup { id: 3 }),
            (
                r#"{"type":"groupSay","id":3,"text":"@everyone hi"}"#,
                PhoneMsg::GroupSay { id: 3, text: "@everyone hi".into() },
            ),
            (r#"{"type":"groupChatClear","id":3}"#, PhoneMsg::GroupChatClear { id: 3 }),
            (
                r#"{"type":"saveProfile","profile":{"name":"Reviewer","agent":"claude","model":"claude-opus-5-5","effort":"high","instructions":"review"}}"#,
                PhoneMsg::SaveProfile { profile: profile_draft() },
            ),
            (
                r#"{"type":"updateProfile","id":2,"profile":{"name":"Reviewer","agent":"claude","model":"claude-opus-5-5","effort":"high","instructions":"review"}}"#,
                PhoneMsg::UpdateProfile { id: 2, profile: profile_draft() },
            ),
            (r#"{"type":"deleteProfile","id":2}"#, PhoneMsg::DeleteProfile { id: 2 }),
            (r#"{"type":"profile","id":2}"#, PhoneMsg::Profile { id: 2 }),
            (r#"{"type":"scroll","lines":-3}"#, PhoneMsg::Scroll { lines: -3 }),
            (r#"{"type":"peek","agents":[2,5],"rows":6}"#, PhoneMsg::Peek { agents: vec![2, 5], rows: 6 }),
            (r#"{"type":"details","agent":4}"#, PhoneMsg::Details { agent: 4 }),
            (
                r#"{"type":"race","session":"s","cwd":"/w","race":"cc,codex fix"}"#,
                PhoneMsg::Race {
                    session: "s".into(),
                    cwd: "/w".into(),
                    race: "cc,codex fix".into(),
                    bypass: false,
                    remote_control: false,
                },
            ),
            (
                r#"{"type":"race","session":"s","cwd":"/w","race":"cc,codex fix","remoteControl":true}"#,
                PhoneMsg::Race {
                    session: "s".into(),
                    cwd: "/w".into(),
                    race: "cc,codex fix".into(),
                    bypass: false,
                    remote_control: true,
                },
            ),
            (r#"{"type":"trust","cwd":"/w"}"#, PhoneMsg::Trust { cwd: "/w".into(), command: None }),
            (
                r#"{"type":"renameSession","name":"a","to":"b"}"#,
                PhoneMsg::RenameSession { name: "a".into(), to: "b".into() },
            ),
            (
                r#"{"type":"moveAgent","agent":4,"session":"work"}"#,
                PhoneMsg::MoveAgent { agent: 4, session: "work".into() },
            ),
            (r#"{"type":"crossReview","agent":4}"#, PhoneMsg::CrossReview { agent: 4, reviewer: String::new() }),
            (
                r#"{"type":"crossReview","agent":4,"reviewer":"cc"}"#,
                PhoneMsg::CrossReview { agent: 4, reviewer: "cc".into() },
            ),
            (
                r#"{"type":"start","kind":"claude","session":"default","cwd":"/w","task":"t","worktree":true}"#,
                PhoneMsg::Start(StartRequest {
                    kind: AgentKind::Claude,
                    session: "default".into(),
                    cwd: "/w".into(),
                    task: "t".into(),
                    worktree: true,
                    bypass: false,
                    remote_control: false,
                    model: None,
                    effort: None,
                    attachments: Vec::new(),
                    profile: None,
                }),
            ),
            (
                r#"{"type":"start","kind":"codex","session":"s","cwd":"~","task":"","worktree":false,"bypass":true}"#,
                PhoneMsg::Start(StartRequest {
                    kind: AgentKind::Codex,
                    session: "s".into(),
                    cwd: "~".into(),
                    task: String::new(),
                    worktree: false,
                    bypass: true,
                    remote_control: false,
                    model: None,
                    effort: None,
                    attachments: Vec::new(),
                    profile: None,
                }),
            ),
            (
                r#"{"type":"start","kind":"claude","session":"s","cwd":"~","task":"t","worktree":false,"remoteControl":true}"#,
                PhoneMsg::Start(StartRequest {
                    kind: AgentKind::Claude,
                    session: "s".into(),
                    cwd: "~".into(),
                    task: "t".into(),
                    worktree: false,
                    bypass: false,
                    remote_control: true,
                    model: None,
                    effort: None,
                    attachments: Vec::new(),
                    profile: None,
                }),
            ),
            (
                r#"{"type":"skill","kind":"claude","session":"s","cwd":"~","name":"review","remoteControl":true}"#,
                PhoneMsg::Skill {
                    kind: AgentKind::Claude,
                    session: "s".into(),
                    cwd: "~".into(),
                    name: "review".into(),
                    args: String::new(),
                    worktree: false,
                    bypass: false,
                    remote_control: true,
                    model: None,
                    effort: None,
                },
            ),
            (
                r#"{"type":"start","kind":"codex","session":"s","cwd":"~","task":"t","worktree":false,"model":"gpt-6-luna","effort":"xhigh"}"#,
                PhoneMsg::Start(StartRequest {
                    kind: AgentKind::Codex,
                    session: "s".into(),
                    cwd: "~".into(),
                    task: "t".into(),
                    worktree: false,
                    bypass: false,
                    remote_control: false,
                    model: Some("gpt-6-luna".into()),
                    effort: Some("xhigh".into()),
                    attachments: Vec::new(),
                    profile: None,
                }),
            ),
            (
                r#"{"type":"start","kind":"claude","session":"s","cwd":"~","task":"t","worktree":false,"attachments":["/w/a.png","/w/b.pdf"]}"#,
                PhoneMsg::Start(StartRequest {
                    kind: AgentKind::Claude,
                    session: "s".into(),
                    cwd: "~".into(),
                    task: "t".into(),
                    worktree: false,
                    bypass: false,
                    remote_control: false,
                    model: None,
                    effort: None,
                    attachments: vec!["/w/a.png".into(), "/w/b.pdf".into()],
                    profile: None,
                }),
            ),
            (
                r#"{"type":"skill","kind":"claude","session":"s","cwd":"~","name":"review","model":"claude-opus-5-5","effort":"max"}"#,
                PhoneMsg::Skill {
                    kind: AgentKind::Claude,
                    session: "s".into(),
                    cwd: "~".into(),
                    name: "review".into(),
                    args: String::new(),
                    worktree: false,
                    bypass: false,
                    remote_control: false,
                    model: Some("claude-opus-5-5".into()),
                    effort: Some("max".into()),
                },
            ),
            (r#"{"type":"models","kind":"claude"}"#, PhoneMsg::Models { kind: AgentKind::Claude }),
            (
                r#"{"type":"folders","path":"~"}"#,
                PhoneMsg::Folders { path: "~".into(), hidden: false, places: false, seq: 0 },
            ),
            (
                r#"{"type":"folders","path":"/w","hidden":true,"places":true,"seq":3}"#,
                PhoneMsg::Folders { path: "/w".into(), hidden: true, places: true, seq: 3 },
            ),
            (
                r#"{"type":"folderSearch","root":"~","query":"oc","seq":2}"#,
                PhoneMsg::FolderSearch { root: "~".into(), query: "oc".into(), hidden: false, seq: 2 },
            ),
            (
                r#"{"type":"makeFolder","parent":"~/dev","name":"app","seq":5}"#,
                PhoneMsg::MakeFolder { parent: "~/dev".into(), name: "app".into(), seq: 5 },
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(serde_json::from_str::<PhoneMsg>(text).unwrap(), expected, "{text}");
        }
    }

    #[test]
    fn the_messages_to_the_orchestrator_read_the_way_the_window_writes_them() {
        use crate::orchestrator::{How, Mode, ProjectChange};
        let answer = |how, text: Option<&str>, keys: Option<&[&str]>, remember: Option<&str>| {
            PhoneMsg::OrchestratorAnswer(UserAnswer {
                decision: 7,
                how,
                text: text.map(str::to_string),
                keys: keys.map(|keys| keys.iter().map(|key| (*key).to_string()).collect()),
                remember: remember.map(str::to_string),
            })
        };
        let cases = [
            (r#"{"type":"orchestrator"}"#, PhoneMsg::Orchestrator),
            (r#"{"type":"orchestratorSet"}"#, PhoneMsg::OrchestratorSet(SettingsChange::default())),
            (
                r#"{"type":"orchestratorSet","enabled":true,"mode":"moderate"}"#,
                PhoneMsg::OrchestratorSet(SettingsChange {
                    enabled: Some(true),
                    mode: Some(Mode::Moderate),
                    ..SettingsChange::default()
                }),
            ),
            (
                r#"{"type":"orchestratorSet","project":{"path":"dev/octo","mode":"bypass"},"primary":"claude","primaryModel":"opus"}"#,
                PhoneMsg::OrchestratorSet(SettingsChange {
                    project: Some(ProjectChange { path: "dev/octo".into(), mode: Some(Mode::Bypass) }),
                    primary: Some(Some(AgentKind::Claude)),
                    primary_model: Some(Some("opus".into())),
                    ..SettingsChange::default()
                }),
            ),
            (
                r#"{"type":"orchestratorSet","project":{"path":"dev/octo","mode":null},"secondary":null,"secondaryModel":null}"#,
                PhoneMsg::OrchestratorSet(SettingsChange {
                    project: Some(ProjectChange { path: "dev/octo".into(), mode: None }),
                    secondary: Some(None),
                    secondary_model: Some(None),
                    ..SettingsChange::default()
                }),
            ),
            (
                r#"{"type":"orchestratorAnswer","decision":7,"how":"suggestion"}"#,
                answer(How::Suggestion, None, None, None),
            ),
            (
                r#"{"type":"orchestratorAnswer","decision":7,"how":"text","text":"keep it","remember":"keep the old endpoint"}"#,
                answer(How::Text, Some("keep it"), None, Some("keep the old endpoint")),
            ),
            (
                r#"{"type":"orchestratorAnswer","decision":7,"how":"keys","keys":["ArrowDown","Enter"]}"#,
                answer(How::Keys, None, Some(&["ArrowDown", "Enter"]), None),
            ),
            (r#"{"type":"orchestratorAnswer","decision":7,"how":"allow"}"#, answer(How::Allow, None, None, None)),
            (r#"{"type":"orchestratorAnswer","decision":7,"how":"dismiss"}"#, answer(How::Dismiss, None, None, None)),
            (
                r#"{"type":"orchestratorChat","text":"what is running?"}"#,
                PhoneMsg::OrchestratorChat { text: "what is running?".into() },
            ),
            (r#"{"type":"orchestratorClearChat"}"#, PhoneMsg::OrchestratorClearChat),
            (
                r#"{"type":"orchestratorInstructions","project":null}"#,
                PhoneMsg::OrchestratorInstructions { project: None },
            ),
            (
                r#"{"type":"orchestratorInstructions","project":"dev/octo"}"#,
                PhoneMsg::OrchestratorInstructions { project: Some("dev/octo".into()) },
            ),
            (
                r#"{"type":"orchestratorSaveInstructions","project":null,"text":"- be brief"}"#,
                PhoneMsg::OrchestratorSaveInstructions { project: None, text: "- be brief".into() },
            ),
            (r#"{"type":"orchestratorActivity","before":null}"#, PhoneMsg::OrchestratorActivity { before: None }),
            (r#"{"type":"orchestratorActivity","before":51}"#, PhoneMsg::OrchestratorActivity { before: Some(51) }),
        ];
        for (text, expected) in cases {
            assert_eq!(serde_json::from_str::<PhoneMsg>(text).unwrap(), expected, "{text}");
        }
        for refused in [
            r#"{"type":"orchestratorSet","mode":"yolo"}"#,
            r#"{"type":"orchestratorSet","primary":"notepad"}"#,
            r#"{"type":"orchestratorAnswer","decision":7,"how":"force"}"#,
            r#"{"type":"orchestratorAnswer","how":"allow"}"#,
            r#"{"type":"orchestratorChat"}"#,
            r#"{"type":"orchestratorSaveInstructions","project":null}"#,
        ] {
            assert!(serde_json::from_str::<PhoneMsg>(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn the_orchestrator_view_flattens_into_its_message_and_the_replies_are_plain_camel_case() {
        use crate::orchestrator::{By, Mode, Outcome};
        let view =
            OrchestratorView { enabled: true, mode: Mode::Moderate, thinking: true, ..OrchestratorView::default() };
        let value = serde_json::to_value(BridgeMsg::Orchestrator(view.clone())).unwrap();
        assert_eq!(value["type"], "orchestrator");
        assert_eq!(
            (&value["enabled"], &value["mode"], &value["thinking"]),
            (&true.into(), &"moderate".into(), &true.into())
        );
        assert_eq!(value["handledToday"], 0);
        let back: BridgeMsg = serde_json::from_value(value).unwrap();
        assert_eq!(back, BridgeMsg::Orchestrator(view));

        let rules =
            BridgeMsg::OrchestratorInstructions { project: None, text: "- be brief".into(), path: "/h/OCTO.md".into() };
        assert_eq!(
            serde_json::to_string(&rules).unwrap(),
            r#"{"type":"orchestratorInstructions","project":null,"text":"- be brief","path":"/h/OCTO.md"}"#
        );
        let entry = ActivityEntry {
            seq: 51,
            at: 9,
            agent: 3,
            name: "api".into(),
            kind: AgentKind::Claude,
            project: "dev/octo".into(),
            question: "npm test".into(),
            summary: "Allowed npm test".into(),
            by: By::Octo,
            outcome: Outcome::Answered,
            mode: Mode::Moderate,
            report: String::new(),
            reason: String::new(),
        };
        let page = BridgeMsg::OrchestratorActivity { items: vec![entry], next: Some(51) };
        assert_eq!(
            serde_json::to_string(&page).unwrap(),
            r#"{"type":"orchestratorActivity","items":[{"seq":51,"at":9,"agent":3,"name":"api","kind":"claude","project":"dev/octo","question":"npm test","summary":"Allowed npm test","by":"octo","outcome":"answered","mode":"moderate","report":"","reason":""}],"next":51}"#
        );
        let last = BridgeMsg::OrchestratorActivity { items: Vec::new(), next: None };
        assert_eq!(serde_json::to_string(&last).unwrap(), r#"{"type":"orchestratorActivity","items":[],"next":null}"#);
    }

    #[test]
    fn a_file_travels_from_the_phone_in_numbered_parts_and_is_answered_once() {
        let part: PhoneMsg =
            serde_json::from_str(r#"{"type":"attach","seq":4,"name":"shot.png","part":0,"last":false,"data":"aGk="}"#)
                .unwrap();
        let expected = PhoneMsg::Attach { seq: 4, name: "shot.png".into(), part: 0, last: false, data: "aGk=".into() };
        assert_eq!(part, expected);
        assert!(
            serde_json::from_str::<PhoneMsg>(r#"{"type":"attach","seq":4,"name":"x","part":0,"data":""}"#).is_err()
        );
        let stored = BridgeMsg::Attached { seq: 4, path: Some("/h/attachments/ab/shot.png".into()), problem: None };
        assert_eq!(
            serde_json::to_string(&stored).unwrap(),
            r#"{"type":"attached","seq":4,"path":"/h/attachments/ab/shot.png","problem":null}"#
        );
        let refused =
            BridgeMsg::Attached { seq: 5, path: None, problem: Some("the file is larger than 25 MiB".into()) };
        assert_eq!(
            serde_json::to_string(&refused).unwrap(),
            r#"{"type":"attached","seq":5,"path":null,"problem":"the file is larger than 25 MiB"}"#
        );
    }

    #[test]
    fn an_unknown_phone_message_is_an_error() {
        assert!(serde_json::from_str::<PhoneMsg>(r#"{"type":"format","disk":"c"}"#).is_err());
    }

    #[test]
    fn the_overview_flattens_into_the_state_message() {
        let state = BridgeMsg::State(Overview { host: "pc".into(), where_dir: "/w".into(), ..Overview::default() });
        let value: serde_json::Value = serde_json::to_value(&state).unwrap();
        assert_eq!(value["type"], "state");
        assert_eq!(value["host"], "pc");
        assert_eq!(value["whereDir"], "/w");
    }

    #[test]
    fn an_overview_without_mutes_still_reads_and_one_with_them_carries_the_rules() {
        let old = r#"{"host":"pc","now":1,"session":"s","sessions":[],"agents":[],"whereDir":"/","dirs":{},"worktree":false,"kinds":[]}"#;
        let overview: Overview = serde_json::from_str(old).unwrap();
        assert!(overview.mutes.is_empty());
        let rule = Rule { target: Target::Agent(2), until: Some(9) };
        let sent = serde_json::to_value(Overview { mutes: vec![rule.clone()], ..overview }).unwrap();
        assert_eq!(sent["mutes"], serde_json::json!([{"target": {"kind": "agent", "value": 2}, "until": 9}]));
        let read: Overview = serde_json::from_value(sent).unwrap();
        assert_eq!(read.mutes, [rule]);
    }

    #[test]
    fn an_overview_without_a_focus_still_reads_and_one_with_it_carries_it() {
        let old = r#"{"host":"pc","now":1,"session":"s","sessions":[],"agents":[],"whereDir":"/","dirs":{},"worktree":false,"kinds":[]}"#;
        let overview: Overview = serde_json::from_str(old).unwrap();
        assert!(overview.focus.is_none());
        let focus = Focus { on: FocusOn::View(2), until: None };
        let sent = serde_json::to_value(Overview { focus: Some(focus.clone()), ..overview }).unwrap();
        assert_eq!(sent["focus"], serde_json::json!({"on": {"kind": "view", "value": 2}}));
        assert_eq!(serde_json::from_value::<Overview>(sent).unwrap().focus, Some(focus));
    }

    fn routine_draft(schedule: Schedule, missed: Missed) -> Draft {
        Draft {
            name: "Nightly".into(),
            folder: "/w".into(),
            agent: AgentKind::Claude,
            instruction: "update deps".into(),
            schedule,
            missed,
        }
    }

    #[test]
    fn an_api_key_in_a_request_is_masked_when_the_request_is_printed() {
        let message = PhoneMsg::ConnectConnector {
            id: Some("github".into()),
            url: None,
            name: None,
            auth: Some(Auth::ApiKey),
            api_key: Some(ApiKey::new("sk-very-secret")),
            header: None,
        };
        assert!(!format!("{message:?}").contains("sk-very-secret"));
    }

    #[test]
    fn the_telegram_state_and_a_link_code_are_camel_case_and_the_token_never_shows_in_a_debug_line() {
        let view = crate::channels::TelegramView {
            configured: true,
            enabled: true,
            username: "octo_bot".into(),
            default_bot: Some(2),
            approvals: false,
            contacts: vec![crate::channels::Contact { id: 5, name: "Ana".into() }],
            linking_until: None,
            problem: String::new(),
        };
        let value = serde_json::to_value(BridgeMsg::Telegram(view)).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "type": "telegram", "configured": true, "enabled": true, "username": "octo_bot", "defaultBot": 2,
                "approvals": false, "contacts": [{"id": 5, "name": "Ana"}], "linkingUntil": null
            })
        );
        let link = serde_json::to_value(BridgeMsg::TelegramLink { code: "012345".into(), expires_at: 9 }).unwrap();
        assert_eq!(link, serde_json::json!({ "type": "telegramLink", "code": "012345", "expiresAt": 9 }));
        let shown = format!("{:?}", PhoneMsg::SetTelegramToken { token: ApiKey::new("123:secret") });
        assert!(!shown.contains("secret"), "{shown}");
    }

    #[test]
    fn the_connector_list_carries_the_catalog_and_the_connections_without_any_secret() {
        let catalog = crate::connectors::load().unwrap();
        let connection = ConnectionView {
            id: "github".into(),
            name: "GitHub".into(),
            url: "https://api.githubcopilot.com/mcp/".into(),
            transport: crate::connectors::Transport::StreamableHttp,
            auth: Auth::Oauth,
            status: crate::connectors::connections::Status::NeedsLogin,
            header: None,
            scopes: vec!["repo".into()],
            expires_at: Some(9),
            created_at: 1,
            updated_at: 2,
        };
        let listed = BridgeMsg::Connectors { catalog: catalog.clone(), connections: vec![connection] };
        let value = serde_json::to_value(&listed).unwrap();
        assert_eq!(value["type"], "connectors");
        assert_eq!(value["connections"][0]["status"], "needs_login");
        assert_eq!(value["connections"][0]["expiresAt"], 9);
        assert_eq!(value["catalog"].as_array().unwrap().len(), catalog.len());
        let text = value.to_string();
        assert!(!text.contains("token") && !text.contains("secret") && !text.contains("apiKey"));
        assert_eq!(serde_json::from_value::<BridgeMsg>(value).unwrap(), listed);
        let login = serde_json::to_value(BridgeMsg::ConnectorLogin {
            id: "github".into(),
            url: "https://a.example.com/x".into(),
        });
        assert_eq!(
            login.unwrap(),
            serde_json::json!({ "type": "connectorLogin", "id": "github", "url": "https://a.example.com/x" })
        );
        let tested = serde_json::to_value(BridgeMsg::ConnectorTest { id: "github".into(), tools: 12 });
        assert_eq!(tested.unwrap(), serde_json::json!({ "type": "connectorTest", "id": "github", "tools": 12 }));
    }

    #[test]
    fn a_webhook_token_travels_in_one_reply_and_never_shows_in_a_debug_line_or_in_the_bot() {
        let reply = BridgeMsg::BotWebhook { id: 2, token: ApiKey::new("tok-secret"), warnings: Vec::new() };
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({ "type": "botWebhook", "id": 2, "token": "tok-secret" })
        );
        assert!(!format!("{reply:?}").contains("tok-secret"));
        let warned =
            BridgeMsg::BotWebhook { id: 2, token: ApiKey::new("tok-secret"), warnings: vec!["careful".into()] };
        assert_eq!(serde_json::to_value(&warned).unwrap()["warnings"], serde_json::json!(["careful"]));
        let bot = serde_json::to_string(&bot_view()).unwrap();
        assert!(bot.contains(r#""webhook":{"path":"/hook/abc","url":"https://x.octo.marujo.dev/hook/abc"}"#), "{bot}");
        assert!(bot.contains(r#""trigger":"webhook""#), "{bot}");
    }

    fn bot_draft() -> bots::Draft {
        bots::Draft {
            name: "Nightly".into(),
            instructions: "update deps".into(),
            agent: AgentKind::Claude,
            model: None,
            effort: None,
            folder: "/w".into(),
            memory: true,
            autonomy: Autonomy::FolderOnly,
            triggers: Triggers::default(),
            connectors: Vec::new(),
            daily_cap: None,
            missed: Missed::Skip,
            check: None,
        }
    }

    fn bot_view() -> BotView {
        let run = RunView {
            at: 1_000,
            trigger: Some(RunTrigger::Webhook),
            agent: Some(7),
            result: RunResult::Done,
            note: String::new(),
            ended: Some(4_500),
            duration: Some(3_500),
            summary: "bumped two crates".into(),
            cost: Some(120_000),
            unpriced: false,
        };
        BotView {
            id: 2,
            name: "Nightly".into(),
            instructions: "update deps".into(),
            agent: AgentKind::Claude,
            model: None,
            effort: None,
            folder: "/w".into(),
            memory: true,
            autonomy: Autonomy::FolderOnly,
            effective_autonomy: Autonomy::AskBefore,
            triggers: Triggers { manual: true, schedules: vec![Schedule::Daily { at: 60 }] },
            connectors: Vec::new(),
            daily_cap: Some(2_500_000),
            check: Some(Check { command: "./watch.sh".into(), timeout_secs: 60 }),
            spent_today: 120_000,
            unpriced_today: false,
            avatar_seed: "fox".into(),
            avatar_color: Some("#3b93f0".into()),
            avatar_style: AvatarStyle::Plush,
            paused_until: Some(9_000),
            webhook: Some(WebhookView {
                path: "/hook/abc".into(),
                url: Some("https://x.octo.marujo.dev/hook/abc".into()),
            }),
            enabled: true,
            missed: Missed::Skip,
            next_due: Some(8_000),
            last_run: Some(1_000),
            running: false,
            waiting: Some(7),
            last: Some(run.clone()),
            history: vec![run],
            created_at: 1,
            updated_at: 2,
        }
    }

    #[test]
    fn the_template_gallery_and_a_draft_are_sent_and_read_back() {
        let templates = crate::templates::load().unwrap();
        let listed = BridgeMsg::BotTemplates { templates: templates.clone() };
        let value = serde_json::to_value(&listed).unwrap();
        assert_eq!(value["type"], "botTemplates");
        assert_eq!(value["templates"].as_array().unwrap().len(), templates.len());
        assert_eq!(value["templates"][0]["avatarSeed"], templates[0].avatar_seed);
        assert_eq!(serde_json::from_value::<BridgeMsg>(value).unwrap(), listed);
        let drafted = BridgeMsg::BotDraft { draft: bot_draft(), notes: vec!["off".into()] };
        let value = serde_json::to_value(&drafted).unwrap();
        assert_eq!((value["type"].clone(), value["notes"][0].clone()), ("botDraft".into(), "off".into()));
        assert_eq!(value["draft"]["folder"], "/w");
        assert_eq!(serde_json::from_value::<BridgeMsg>(value).unwrap(), drafted);
    }

    #[test]
    fn a_bot_draft_without_options_reads_with_the_defaults_of_the_core() {
        let PhoneMsg::SaveBot { bot, off } = serde_json::from_str::<PhoneMsg>(
            r#"{"type":"saveBot","bot":{"name":"a","instructions":"x","agent":"claude","folder":"/w"}}"#,
        )
        .unwrap() else {
            panic!("not a save")
        };
        assert!(bot.memory && bot.triggers.manual && bot.triggers.schedules.is_empty());
        assert_eq!((bot.autonomy, bot.daily_cap, bot.missed), (Autonomy::FolderOnly, None, Missed::Skip));
        assert!(!off, "a message from an older app saves the bot on");
        let off_message =
            r#"{"type":"saveBot","off":true,"bot":{"name":"a","instructions":"x","agent":"claude","folder":"/w"}}"#;
        assert!(matches!(serde_json::from_str::<PhoneMsg>(off_message).unwrap(), PhoneMsg::SaveBot { off: true, .. }));
    }

    #[test]
    fn a_bot_is_sent_whole_with_its_history_effective_autonomy_spend_and_waiting_agent_and_reads_back() {
        let view = bot_view();
        let sent = serde_json::to_value(BridgeMsg::Bot(Box::new(view.clone()))).unwrap();
        assert_eq!(sent["type"], "bot");
        assert_eq!(
            (sent["autonomy"].clone(), sent["effectiveAutonomy"].clone()),
            ("folderOnly".into(), "askBefore".into())
        );
        assert_eq!(
            (sent["dailyCap"].clone(), sent["spentToday"].clone(), sent["pausedUntil"].clone()),
            (2_500_000.into(), 120_000.into(), 9_000.into())
        );
        assert_eq!(
            (sent["avatarSeed"].clone(), sent["avatarColor"].clone(), sent["avatarStyle"].clone()),
            ("fox".into(), "#3b93f0".into(), "plush".into())
        );
        assert_eq!(
            (sent["waiting"].clone(), sent["nextDue"].clone(), sent["lastRun"].clone()),
            (7.into(), 8_000.into(), 1_000.into())
        );
        let run = &sent["history"][0];
        assert_eq!(
            (
                run["result"].clone(),
                run["duration"].clone(),
                run["cost"].clone(),
                run["agent"].clone(),
                run["summary"].clone()
            ),
            ("done".into(), 3_500.into(), 120_000.into(), 7.into(), "bumped two crates".into())
        );
        assert!(
            sent.get("seenDue").is_none() && sent.get("pendingAlert").is_none() && run.get("pendingAlert").is_none()
        );
        assert_eq!(serde_json::from_value::<BridgeMsg>(sent).unwrap(), BridgeMsg::Bot(Box::new(view.clone())));
        let listed = serde_json::to_value(BridgeMsg::Bots { bots: vec![view.clone()] }).unwrap();
        assert_eq!(listed["type"], "bots");
        assert_eq!(serde_json::from_value::<BridgeMsg>(listed).unwrap(), BridgeMsg::Bots { bots: vec![view] });
    }

    #[test]
    fn a_bot_chat_is_sent_with_its_messages_and_reads_back() {
        let mut chat = botchat::Chat::default();
        chat.say("hello", 5).unwrap();
        chat.answer("hi", botchat::Status::Done, Some(90), 6);
        let reply = BridgeMsg::BotChat { id: 2, messages: chat.tail(None) };
        let sent = serde_json::to_value(&reply).unwrap();
        assert_eq!((sent["type"].clone(), sent["id"].clone()), ("botChat".into(), 2.into()));
        assert_eq!(
            (sent["messages"][1]["author"].clone(), sent["messages"][1]["cost"].clone()),
            ("bot".into(), 90.into())
        );
        assert_eq!(serde_json::from_value::<BridgeMsg>(sent).unwrap(), reply);
    }

    fn group_view() -> GroupView {
        GroupView {
            id: 3,
            name: "Crew".into(),
            instructions: "ship it".into(),
            members: vec![1, 2],
            lead: Some(1),
            archived: false,
            spent_today: 700,
            working: vec![2],
            queued: 1,
            created_at: 5,
            updated_at: 6,
        }
    }

    #[test]
    fn a_group_is_sent_with_its_members_and_what_is_working_and_reads_back() {
        let view = group_view();
        let sent = serde_json::to_value(BridgeMsg::Group(Box::new(view.clone()))).unwrap();
        assert_eq!(
            (sent["type"].clone(), sent["id"].clone(), sent["lead"].clone()),
            ("group".into(), 3.into(), 1.into())
        );
        assert_eq!(
            (sent["spentToday"].clone(), sent["working"].clone(), sent["queued"].clone()),
            (700.into(), serde_json::json!([2]), 1.into())
        );
        assert_eq!(serde_json::from_value::<BridgeMsg>(sent).unwrap(), BridgeMsg::Group(Box::new(view.clone())));
        let listed = serde_json::to_value(BridgeMsg::Groups { groups: vec![view.clone()] }).unwrap();
        assert_eq!(listed["type"], "groups");
        assert_eq!(serde_json::from_value::<BridgeMsg>(listed).unwrap(), BridgeMsg::Groups { groups: vec![view] });
        let minimal: GroupView = serde_json::from_str(r#"{"id":1,"name":"a","members":[]}"#).unwrap();
        assert_eq!((minimal.lead, minimal.archived, minimal.working.len(), minimal.queued), (None, false, 0, 0));
    }

    #[test]
    fn a_group_chat_is_sent_with_who_said_what_and_reads_back() {
        let mut chat = groupchat::Chat::default();
        let root = chat.say("@everyone hi", 5).unwrap();
        chat.note("Ann chose: Bob.", Some(root), 6);
        chat.queue(groupchat::BotRef { id: 2, name: "Bob".into() }, root, root, false, 7);
        let reply = BridgeMsg::GroupChat { id: 3, messages: chat.tail(None) };
        let sent = serde_json::to_value(&reply).unwrap();
        assert_eq!((sent["type"].clone(), sent["id"].clone()), ("groupChat".into(), 3.into()));
        let authors: Vec<&str> =
            sent["messages"].as_array().unwrap().iter().map(|m| m["author"].as_str().unwrap()).collect();
        assert_eq!(authors, ["user", "coordinator", "bot"]);
        assert_eq!(
            (sent["messages"][2]["bot"]["name"].clone(), sent["messages"][2]["status"].clone()),
            ("Bob".into(), "queued".into())
        );
        assert_eq!(serde_json::from_value::<BridgeMsg>(sent).unwrap(), reply);
    }

    #[test]
    fn a_bot_view_without_avatar_fields_still_reads() {
        let mut sent = serde_json::to_value(bot_view()).unwrap();
        for key in ["avatarSeed", "avatarColor", "avatarStyle"] {
            sent.as_object_mut().unwrap().remove(key);
        }
        let old: BotView = serde_json::from_value(sent).unwrap();
        assert_eq!((old.avatar_seed.as_str(), old.avatar_color, old.avatar_style), ("", None, AvatarStyle::Flat));
    }

    #[test]
    fn a_run_view_counts_the_duration_only_for_a_run_that_ended_and_a_view_gives_back_the_draft_it_came_from() {
        let mut run = crate::routines::Run::started(10);
        assert_eq!(RunView::of(&run).duration, None);
        run.ended = Some(25);
        assert_eq!(RunView::of(&run).duration, Some(15));
        run.ended = Some(5);
        assert_eq!(RunView::of(&run).duration, Some(0));
        let mut view = bot_view();
        view.daily_cap = None;
        assert_eq!(
            view.draft(),
            bots::Draft { triggers: view.triggers.clone(), check: view.check.clone(), ..bot_draft() }
        );
    }

    #[test]
    fn an_overview_without_routines_still_reads_and_an_agent_of_a_routine_carries_its_result() {
        let old = r#"{"host":"pc","now":1,"session":"s","sessions":[],"agents":[],"whereDir":"/","dirs":{},"worktree":false,"kinds":[]}"#;
        let overview: Overview = serde_json::from_str(old).unwrap();
        assert!(overview.routines.is_empty());
        let link = RoutineLink { id: 3, result: RunResult::TestsFailed };
        assert_eq!(serde_json::to_value(link).unwrap(), serde_json::json!({"id": 3, "result": "testsFailed"}));
        let summary = Summary {
            id: 3,
            name: "Nightly".into(),
            agent: AgentKind::Claude,
            enabled: true,
            schedule: Schedule::Daily { at: 60 },
            manual_only: false,
            next_due: Some(9),
            last: Some(LastRun { at: 5, agent: Some(2), result: RunResult::Running }),
            running: true,
        };
        let sent = serde_json::to_value(Overview { routines: vec![summary.clone()], ..overview }).unwrap();
        assert_eq!(sent["routines"][0]["nextDue"], 9);
        assert!(sent["routines"][0].get("instruction").is_none() && sent["routines"][0].get("history").is_none());
        let read: Overview = serde_json::from_value(sent).unwrap();
        assert_eq!(read.routines, [summary]);
        assert!(read.routine_alerts.is_empty());
    }

    #[test]
    fn a_routine_is_asked_for_by_id_and_answered_whole_and_an_alert_view_becomes_an_unmuteable_alert() {
        assert_eq!(
            serde_json::from_str::<PhoneMsg>(r#"{"type":"routine","id":4}"#).unwrap(),
            PhoneMsg::Routine { id: 4 }
        );
        let routine = Routine {
            id: 4,
            name: "Nightly".into(),
            folder: "/w".into(),
            agent: AgentKind::Claude,
            instruction: "update deps".into(),
            schedule: Schedule::Daily { at: 60 },
            enabled: true,
            missed: Missed::Skip,
            next_due: None,
            last_run: None,
            seen_due: None,
            history: Vec::new(),
        };
        let sent = serde_json::to_value(BridgeMsg::Routine(routine.clone())).unwrap();
        assert_eq!((sent["type"].clone(), sent["instruction"].clone()), ("routine".into(), "update deps".into()));
        assert_eq!(serde_json::from_value::<BridgeMsg>(sent).unwrap(), BridgeMsg::Routine(routine));
        let view = RoutineAlertView {
            seq: 3,
            id: 0,
            name: "Nightly".into(),
            kind: AgentKind::Claude,
            session: "s".into(),
            project: "dev/app".into(),
            cwd: "/w".into(),
            activity: "the agent never started".into(),
        };
        let alert = view.alert();
        assert_eq!((alert.cause, alert.state, alert.name.as_str()), (Cause::Routine, AgentState::Done, "Nightly"));
        assert!(crate::mute::asks_for_you(&alert));
        assert_eq!(serde_json::to_value(&view).unwrap()["seq"], 3);
    }

    #[test]
    fn an_overview_without_views_still_reads_and_one_with_them_carries_them() {
        let old = r#"{"host":"pc","now":1,"session":"s","sessions":[],"agents":[],"whereDir":"/","dirs":{},"worktree":false,"kinds":[]}"#;
        let overview: Overview = serde_json::from_str(old).unwrap();
        assert!(overview.views.is_empty());
        let view = SavedView { id: 2, name: "Waiting".into(), filter: "is:waiting".into(), sort: "waiting".into() };
        let sent = serde_json::to_value(Overview { views: vec![view.clone()], ..overview }).unwrap();
        assert_eq!(
            sent["views"],
            serde_json::json!([{"id": 2, "name": "Waiting", "filter": "is:waiting", "sort": "waiting"}])
        );
        let read: Overview = serde_json::from_value(sent).unwrap();
        assert_eq!(read.views, [view]);
    }

    fn profile_draft() -> profiles::Draft {
        profiles::Draft {
            name: "Reviewer".into(),
            agent: AgentKind::Claude,
            model: Some("claude-opus-5-5".into()),
            effort: Some("high".into()),
            instructions: "review".into(),
        }
    }

    #[test]
    fn a_profile_draft_without_model_effort_or_instructions_still_reads() {
        let draft: profiles::Draft = serde_json::from_str(r#"{"name":"Plain","agent":"codex"}"#).unwrap();
        assert_eq!((draft.model, draft.effort, draft.instructions.as_str()), (None, None, ""));
    }

    #[test]
    fn a_start_may_name_a_profile_and_an_old_one_does_not() {
        let old = r#"{"type":"start","kind":"claude","session":"s","cwd":"~","task":"t","worktree":false}"#;
        let PhoneMsg::Start(request) = serde_json::from_str::<PhoneMsg>(old).unwrap() else { panic!("not a start") };
        assert_eq!(request.profile, None);
        let named =
            r#"{"type":"start","kind":"claude","session":"s","cwd":"~","task":"t","worktree":false,"profile":3}"#;
        let PhoneMsg::Start(request) = serde_json::from_str::<PhoneMsg>(named).unwrap() else { panic!("not a start") };
        assert_eq!(request.profile, Some(3));
    }

    #[test]
    fn an_overview_without_profiles_still_reads_and_one_with_them_carries_only_the_summary() {
        let old = r#"{"host":"pc","now":1,"session":"s","sessions":[],"agents":[],"whereDir":"/","dirs":{},"worktree":false,"kinds":[]}"#;
        let overview: Overview = serde_json::from_str(old).unwrap();
        assert!(overview.profiles.is_empty());
        let profile = Profile {
            id: 2,
            name: "Reviewer".into(),
            agent: AgentKind::Claude,
            model: Some("claude-opus-5-5".into()),
            effort: None,
            instructions: "review".into(),
        };
        let sent = serde_json::to_value(Overview { profiles: vec![profile.summary()], ..overview }).unwrap();
        assert_eq!(
            sent["profiles"],
            serde_json::json!([{"id": 2, "name": "Reviewer", "agent": "claude", "model": "claude-opus-5-5", "effort": null, "hasInstructions": true}])
        );
        let reply = serde_json::to_value(BridgeMsg::Profile(profile.clone())).unwrap();
        assert_eq!(reply["type"], "profile");
        assert_eq!(reply["instructions"], "review");
        assert_eq!(serde_json::from_value::<BridgeMsg>(reply).unwrap(), BridgeMsg::Profile(profile));
    }

    #[test]
    fn the_models_of_an_agent_go_out_as_plain_camel_case_json() {
        let models = BridgeMsg::Models {
            kind: AgentKind::Codex,
            models: vec![ModelView {
                id: "gpt-6-luna".into(),
                name: "GPT-6-Luna".into(),
                description: "Newest".into(),
                efforts: vec![EffortView { id: "high".into(), name: "High".into(), description: "Deeper".into() }],
                default_effort: Some("high".into()),
            }],
        };
        assert_eq!(
            serde_json::to_string(&models).unwrap(),
            r#"{"type":"models","kind":"codex","models":[{"id":"gpt-6-luna","name":"GPT-6-Luna","description":"Newest","efforts":[{"id":"high","name":"High","description":"Deeper"}],"defaultEffort":"high"}]}"#
        );
    }

    #[test]
    fn an_overview_from_a_newer_octo_with_an_agent_kind_this_one_does_not_know_still_reads() {
        let agent = r#"{"id":1,"session":"s","name":"n","kind":"hologram","state":"idle","starting":false,"activity":"","task":"","cwd":"/","project":"p","color":"red","startedAt":null,"stateSince":null,"turnStarted":null,"lastTurn":null,"branch":null,"exit":null}"#;
        let text = format!(
            r#"{{"type":"state","host":"pc","now":1,"session":"s","sessions":[],"agents":[{agent}],"whereDir":"/","dirs":{{}},"worktree":false,"kinds":["claude","hologram","kiro"],"handoff":{{"hologram":[{{"kind":"hologram","used":3}}],"codex":[{{"kind":"hologram","used":4}}]}}}}"#
        );
        let BridgeMsg::State(overview) = serde_json::from_str(&text).unwrap() else { panic!("not a state") };
        assert_eq!(overview.agents[0].kind, AgentKind::Terminal, "an unknown agent is shown as a terminal");
        assert_eq!(overview.kinds, [AgentKind::Claude, AgentKind::Kiro], "an unknown kind cannot be started here");
        assert_eq!(overview.handoff.keys().copied().collect::<Vec<_>>(), [AgentKind::Codex]);
        assert!(
            serde_json::from_str::<BridgeMsg>(
                r#"{"type":"usage","entries":[{"kind":"hologram","windows":[],"credits":null}]}"#
            )
            .is_ok()
        );
    }

    #[test]
    fn an_agent_sent_without_a_model_still_reads() {
        let old = r#"{"id":1,"session":"s","name":"n","kind":"claude","state":"idle","starting":false,"activity":"","task":"","cwd":"/","project":"p","color":"red","startedAt":null,"stateSince":null,"turnStarted":null,"lastTurn":null,"branch":null,"exit":null}"#;
        let agent: AgentView = serde_json::from_str(old).unwrap();
        assert_eq!(agent.model, None);
        let sent = serde_json::to_value(AgentView { model: Some("gpt-5".into()), ..agent }).unwrap();
        assert_eq!(sent["model"], "gpt-5");
    }

    #[test]
    fn an_agent_sent_without_tokens_still_reads_and_the_breakdown_is_asked_for_by_name() {
        let old = r#"{"id":1,"session":"s","name":"n","kind":"claude","state":"idle","starting":false,"activity":"","task":"","cwd":"/","project":"p","color":"red","startedAt":null,"stateSince":null,"turnStarted":null,"lastTurn":null,"branch":null,"exit":null}"#;
        let agent: AgentView = serde_json::from_str(old).unwrap();
        assert_eq!(agent.tokens, None);
        let view = TokenView {
            total: crate::tokens::Counts { input: 1, output: 2, cache_read: 3, cache_write: 4 },
            model: Some("claude-opus".into()),
            plan_share: Some(12),
        };
        let sent = serde_json::to_value(AgentView { tokens: Some(view.clone()), ..agent }).unwrap();
        assert_eq!(
            sent["tokens"],
            serde_json::json!({"total":{"input":1,"output":2,"cacheRead":3,"cacheWrite":4},"model":"claude-opus","planShare":12})
        );
        assert_eq!(serde_json::from_value::<AgentView>(sent).unwrap().tokens, Some(view));
        assert_eq!(serde_json::from_str::<PhoneMsg>(r#"{"type":"consumption"}"#).unwrap(), PhoneMsg::Consumption);
        assert_eq!(
            serde_json::from_str::<PhoneMsg>(r#"{"type":"spend"}"#).unwrap(),
            PhoneMsg::Spend { from: None, to: None, days: None }
        );
        assert_eq!(
            serde_json::from_str::<PhoneMsg>(r#"{"type":"spend","days":7}"#).unwrap(),
            PhoneMsg::Spend { from: None, to: None, days: Some(7) }
        );
        let report = BridgeMsg::Spend(Box::default());
        assert_eq!(serde_json::from_str::<BridgeMsg>(&serde_json::to_string(&report).unwrap()).unwrap(), report);
        let reply = BridgeMsg::Consumption(Breakdown::default());
        assert_eq!(serde_json::from_value::<BridgeMsg>(serde_json::to_value(&reply).unwrap()).unwrap(), reply);
    }

    #[test]
    fn the_trash_is_asked_restored_and_emptied_by_item_and_listed_with_what_each_item_keeps() {
        for (text, message) in [
            (r#"{"type":"trash"}"#, PhoneMsg::Trash),
            (r#"{"type":"restoreTrash","id":4}"#, PhoneMsg::RestoreTrash { id: 4 }),
            (r#"{"type":"purgeTrash","id":4}"#, PhoneMsg::PurgeTrash { id: 4 }),
            (r#"{"type":"emptyTrash"}"#, PhoneMsg::EmptyTrash),
            (r#"{"type":"erase","agent":3}"#, PhoneMsg::Erase { agent: 3 }),
        ] {
            assert_eq!(serde_json::from_str::<PhoneMsg>(text).unwrap(), message, "{text}");
        }
        let item = trash::Item {
            id: 4,
            kind: trash::ItemKind::Session,
            name: "nightly".into(),
            agent: None,
            project: "me/app".into(),
            session: "nightly".into(),
            agents: 2,
            trashed_at: 10,
            expires_at: 20,
            worktrees: 1,
            branch: None,
            changed: Some(3),
        };
        let reply = BridgeMsg::Trash { items: vec![item] };
        let sent = serde_json::to_value(&reply).unwrap();
        assert_eq!(sent["type"], "trash");
        assert_eq!(sent["items"][0]["kind"], "session");
        assert_eq!(sent["items"][0]["expiresAt"], 20);
        assert_eq!(serde_json::from_value::<BridgeMsg>(sent).unwrap(), reply);
        let moved = serde_json::to_value(BridgeMsg::Trashed { item: 4, name: "nightly".into(), agents: 2 }).unwrap();
        assert_eq!(moved, serde_json::json!({"type": "trashed", "item": 4, "name": "nightly", "agents": 2}));
        let old = r#"{"host":"pc","now":1,"session":"s","sessions":[],"agents":[],"whereDir":"/","dirs":{},"worktree":false,"kinds":[]}"#;
        assert_eq!(
            serde_json::from_str::<Overview>(old).unwrap().trash,
            0,
            "an overview without a trash reads as empty"
        );
    }

    #[test]
    fn a_search_is_asked_by_id_for_hits_unless_it_wants_agents_and_answered_with_snippets() {
        assert_eq!(
            serde_json::from_str::<PhoneMsg>(r#"{"type":"search","id":4,"query":"stripe webhook"}"#).unwrap(),
            PhoneMsg::Search { id: 4, query: "stripe webhook".into(), want: Want::Hits }
        );
        assert_eq!(
            serde_json::from_str::<PhoneMsg>(r#"{"type":"search","id":5,"query":"x","want":"agents"}"#).unwrap(),
            PhoneMsg::Search { id: 5, query: "x".into(), want: Want::Agents }
        );
        let reply = BridgeMsg::SearchResults {
            id: 4,
            hits: vec![
                Hit {
                    agent: 2,
                    source: crate::search::Origin::Scrollback,
                    snippet: "a stripe b".into(),
                    line: Some(7),
                },
                Hit { agent: 3, source: crate::search::Origin::Log, snippet: "stripe".into(), line: None },
            ],
            truncated: true,
            searched: Vec::new(),
        };
        let sent = serde_json::to_value(&reply).unwrap();
        assert!(sent.get("searched").is_none(), "a plain search does not carry the coverage");
        assert_eq!(sent["type"], "searchResults");
        assert_eq!((sent["id"].clone(), sent["truncated"].clone()), (4.into(), true.into()));
        assert_eq!(
            sent["hits"][0],
            serde_json::json!({"agent":2,"source":"scrollback","snippet":"a stripe b","line":7})
        );
        assert!(sent["hits"][1].get("line").is_none());
        assert_eq!(serde_json::from_value::<BridgeMsg>(sent).unwrap(), reply);
    }

    #[test]
    fn an_agent_sent_without_a_race_still_reads_and_a_racer_carries_its_race() {
        let old = r#"{"id":1,"session":"s","name":"n","kind":"claude","state":"idle","starting":false,"activity":"","task":"","cwd":"/","project":"p","color":"red","startedAt":null,"stateSince":null,"turnStarted":null,"lastTurn":null,"branch":null,"exit":null}"#;
        let agent: AgentView = serde_json::from_str(old).unwrap();
        assert_eq!(agent.race, None);
        let sent = serde_json::to_value(AgentView { race: Some(7), ..agent }).unwrap();
        assert_eq!(sent["race"], 7);
    }

    #[test]
    fn an_agent_sent_without_a_queue_still_reads_and_a_queued_agent_carries_it() {
        let old = r#"{"id":1,"session":"s","name":"n","kind":"claude","state":"idle","starting":false,"activity":"","task":"","cwd":"/","project":"p","color":"red","startedAt":null,"stateSince":null,"turnStarted":null,"lastTurn":null,"branch":null,"exit":null}"#;
        let agent: AgentView = serde_json::from_str(old).unwrap();
        assert!(agent.queue.is_empty());
        let queued = Queued { id: 4, text: "then add tests".into(), at_ms: 9 };
        let sent = serde_json::to_value(AgentView { queue: vec![queued.clone()], ..agent }).unwrap();
        assert_eq!(sent["queue"], serde_json::json!([{"id": 4, "text": "then add tests", "atMs": 9}]));
        let read: AgentView = serde_json::from_value(sent).unwrap();
        assert_eq!(read.queue, [queued]);
    }

    #[test]
    fn an_agent_sent_without_a_handoff_still_reads_and_a_continued_one_carries_both_ends() {
        let old = r#"{"id":1,"session":"s","name":"n","kind":"claude","state":"idle","starting":false,"activity":"","task":"","cwd":"/","project":"p","color":"red","startedAt":null,"stateSince":null,"turnStarted":null,"lastTurn":null,"branch":null,"exit":null}"#;
        let agent: AgentView = serde_json::from_str(old).unwrap();
        assert_eq!((agent.continued_from, agent.continued_in), (None, None));
        let sent = serde_json::to_value(AgentView { continued_from: Some(3), continued_in: Some(8), ..agent }).unwrap();
        assert_eq!((&sent["continuedFrom"], &sent["continuedIn"]), (&serde_json::json!(3), &serde_json::json!(8)));
    }

    #[test]
    fn an_agent_without_a_profile_still_reads_and_one_with_it_carries_its_name_but_not_its_instructions() {
        let old = r#"{"id":1,"session":"s","name":"n","kind":"claude","state":"idle","starting":false,"activity":"","task":"","cwd":"/","project":"p","color":"red","startedAt":null,"stateSince":null,"turnStarted":null,"lastTurn":null,"branch":null,"exit":null}"#;
        let agent: AgentView = serde_json::from_str(old).unwrap();
        assert_eq!(agent.profile, None);
        let sent =
            serde_json::to_value(AgentView { profile: Some(ProfileLink { id: 2, name: "Reviewer".into() }), ..agent })
                .unwrap();
        assert_eq!(sent["profile"], serde_json::json!({"id": 2, "name": "Reviewer"}));
    }

    #[test]
    fn an_agent_without_a_pull_request_still_reads_and_one_with_it_carries_its_checks() {
        let old = r#"{"id":1,"session":"s","name":"n","kind":"claude","state":"idle","starting":false,"activity":"","task":"","cwd":"/","project":"p","color":"red","startedAt":null,"stateSince":null,"turnStarted":null,"lastTurn":null,"branch":null,"exit":null}"#;
        let agent: AgentView = serde_json::from_str(old).unwrap();
        assert_eq!(agent.pr, None);
        let pr = PrView {
            number: 42,
            url: "https://github.com/acme/app/pull/42".into(),
            state: PrState::Open,
            checks: Some(CheckState::Failing),
            failing: vec!["build".into()],
            alerted: Some("build".into()),
        };
        let sent = serde_json::to_value(AgentView { pr: Some(pr.clone()), ..agent }).unwrap();
        assert_eq!(
            sent["pr"],
            serde_json::json!({"number":42,"url":"https://github.com/acme/app/pull/42","state":"open","checks":"failing","failing":["build"],"alerted":"build"})
        );
        assert_eq!(serde_json::from_value::<AgentView>(sent).unwrap().pr, Some(pr));
        let old: PrView = serde_json::from_str(r#"{"number":1,"url":"u","state":"open"}"#).unwrap();
        assert_eq!(old.alerted, None, "a hub from before the alerts were remembered still reads");
    }

    #[test]
    fn the_phone_and_the_desktop_can_ask_for_a_pull_request_with_or_without_a_commit_message() {
        let plain: PhoneMsg = serde_json::from_str(r#"{"type":"openPr","agent":4}"#).unwrap();
        assert_eq!(plain, PhoneMsg::OpenPr { agent: 4, commit: None, title: None, body: None, files: None });
        let committing: PhoneMsg = serde_json::from_str(r#"{"type":"openPr","agent":4,"commit":"Fix it"}"#).unwrap();
        assert_eq!(
            committing,
            PhoneMsg::OpenPr { agent: 4, commit: Some("Fix it".into()), title: None, body: None, files: None }
        );
        let reviewed: PhoneMsg = serde_json::from_str(
            r#"{"type":"openPr","agent":4,"commit":"Fix it","title":"T","body":"B","files":["a.rs"]}"#,
        )
        .unwrap();
        assert_eq!(
            reviewed,
            PhoneMsg::OpenPr {
                agent: 4,
                commit: Some("Fix it".into()),
                title: Some("T".into()),
                body: Some("B".into()),
                files: Some(vec!["a.rs".into()]),
            }
        );
        let alerted: PhoneMsg = serde_json::from_str(r#"{"type":"prAlerted","agent":4,"signature":"build"}"#).unwrap();
        assert_eq!(alerted, PhoneMsg::PrAlerted { agent: 4, signature: "build".into() });
        let files = vec![PendingFile { path: ".env".into(), untracked: true, sensitive: true }];
        let ask = serde_json::to_value(BridgeMsg::PrPreview {
            agent: 4,
            message: "Fix it".into(),
            title: "T".into(),
            body: "B".into(),
            files,
        })
        .unwrap();
        assert_eq!(
            ask,
            serde_json::json!({"type":"prPreview","agent":4,"message":"Fix it","title":"T","body":"B","files":[{"path":".env","untracked":true,"sensitive":true}]})
        );
    }

    #[test]
    fn an_overview_without_the_plan_warning_reads_the_default_and_the_phone_can_ask_for_a_handoff() {
        let old = r#"{"host":"pc","now":1,"session":"s","sessions":[],"agents":[],"whereDir":"/","dirs":{},"worktree":false,"kinds":[]}"#;
        let overview: Overview = serde_json::from_str(old).unwrap();
        assert_eq!(overview.plan_warn, DEFAULT_PLAN_WARN_PERCENT);
        let any: PhoneMsg = serde_json::from_str(r#"{"type":"continue","agent":4}"#).unwrap();
        assert_eq!(any, PhoneMsg::Continue { agent: 4, kind: None });
        let chosen: PhoneMsg = serde_json::from_str(r#"{"type":"continue","agent":4,"kind":"codex"}"#).unwrap();
        assert_eq!(chosen, PhoneMsg::Continue { agent: 4, kind: Some(AgentKind::Codex) });
    }

    #[test]
    fn a_made_folder_goes_out_with_the_request_number_and_any_problem() {
        let made = BridgeMsg::FolderMade { seq: 5, path: "/w/app".into(), problem: None };
        assert_eq!(
            serde_json::to_string(&made).unwrap(),
            r#"{"type":"folderMade","seq":5,"path":"/w/app","problem":null}"#
        );
        let refused = BridgeMsg::FolderMade { seq: 6, path: "/w/app".into(), problem: Some(MakeProblem::Exists) };
        assert_eq!(serde_json::to_value(&refused).unwrap()["problem"], "exists");
    }

    #[test]
    fn screen_runs_are_compact_arrays() {
        let screen = BridgeMsg::Screen(Screen {
            agent: 1,
            rows: 2,
            cols: 10,
            full: true,
            cursor: Some((1, 4)),
            scroll: 0,
            lines: vec![(0, vec![("hi".into(), -1, 4, 1)])],
        });
        let text = serde_json::to_string(&screen).unwrap();
        assert!(text.contains(r#""lines":[[0,[["hi",-1,4,1]]]]"#), "{text}");
        assert!(text.contains(r#""cursor":[1,4]"#), "{text}");
    }

    #[test]
    fn previews_carry_the_last_lines_of_each_agent() {
        let peek = BridgeMsg::Peek { previews: vec![Preview { agent: 3, lines: vec![vec![("ok".into(), 2, -1, 0)]] }] };
        let text = serde_json::to_string(&peek).unwrap();
        assert_eq!(text, r#"{"type":"peek","previews":[{"agent":3,"lines":[[["ok",2,-1,0]]]}]}"#);
    }

    #[test]
    fn a_conversation_travels_as_items_the_phone_can_draw_and_is_asked_from_where_it_stopped() {
        let ask: PhoneMsg = serde_json::from_str(r#"{"type":"chat","agent":3}"#).unwrap();
        assert_eq!(ask, PhoneMsg::Chat { agent: 3, session: None, from: 0 });
        let more: PhoneMsg = serde_json::from_str(r#"{"type":"chat","agent":3,"session":"s1","from":120}"#).unwrap();
        assert_eq!(more, PhoneMsg::Chat { agent: 3, session: Some("s1".into()), from: 120 });
        let chat = BridgeMsg::Chat {
            agent: 3,
            session: Some("s1".into()),
            next: 240,
            reset: false,
            items: vec![
                ChatItem::User { text: "fix it".into() },
                ChatItem::Step { id: "t1".into(), tool: "Bash".into(), detail: "ls".into(), body: vec!["ls".into()] },
                ChatItem::Result { id: "t1".into(), failed: true, summary: "no".into(), body: vec![] },
            ],
        };
        assert_eq!(
            serde_json::to_string(&chat).unwrap(),
            r#"{"type":"chat","agent":3,"session":"s1","next":240,"reset":false,"items":[{"kind":"user","text":"fix it"},{"kind":"step","id":"t1","tool":"Bash","detail":"ls","body":["ls"]},{"kind":"result","id":"t1","failed":true,"summary":"no","body":[]}]}"#
        );
    }
}
