import { wire } from './pairing';

export const { UNPAIRED, OUTDATED, REPLACED } = wire;

export type AgentKind = 'claude' | 'codex' | 'kilo' | 'opencode' | 'antigravity' | 'grok' | 'qwen' | 'kimi' | 'pi' | 'cursor' | 'kiro' | 'terminal';
export type AgentState = 'idle' | 'working' | 'paused' | 'done' | 'exited' | 'lost';
export type TestState = 'running' | 'passed' | 'failed' | 'untrusted';
export type Tone = 'info' | 'success' | 'warn' | 'error';
export type Run = [text: string, fg: number, bg: number, flags: number];

export type SubagentView = {
  role: string;
  description: string;
  activity: string;
  startedAt: number;
};

export type ChangeCount = {
  files: number;
  insertions: number;
  deletions: number;
};

export type QueuedView = {
  id: number;
  text: string;
  atMs: number;
};

export type AgentView = {
  id: number;
  session: string;
  name: string;
  kind: AgentKind;
  state: AgentState;
  starting: boolean;
  activity: string;
  task: string;
  cwd: string;
  project: string;
  color: string;
  startedAt: number | null;
  stateSince: number | null;
  turnStarted: number | null;
  lastTurn: number | null;
  branch: string | null;
  exit: string | null;
  notes?: string[];
  changes?: ChangeCount | null;
  test?: TestState | null;
  subagents?: SubagentView[];
  model?: string | null;
  queue?: QueuedView[];
  race?: number | null;
  profile?: ProfileLink | null;
};

export type ProfileLink = {
  id: number;
  name: string;
};

export type ProfileSummary = {
  id: number;
  name: string;
  agent: AgentKind;
  model: string | null;
  effort: string | null;
  hasInstructions: boolean;
};

export type SessionView = {
  name: string;
  agents: number;
};

export type SavedView = {
  id: number;
  name: string;
  filter: string;
  sort: string;
};

export type Overview = {
  host: string;
  now: number;
  session: string;
  sessions: SessionView[];
  agents: AgentView[];
  whereDir: string;
  dirs: Record<string, string>;
  worktree: boolean;
  kinds: AgentKind[];
  views?: SavedView[];
  profiles?: ProfileSummary[];
};

export type UsageWindow = {
  label: string;
  used: number;
  resetsAt: number | null;
};

export type UsageEntry = {
  kind: AgentKind;
  windows: UsageWindow[];
  credits: number | null;
  problem: string | null;
};

export type SpendCounts = {
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
};

export type SpendUse = {
  tokens: SpendCounts;
  cost: number;
  unpriced: boolean;
  runs: number;
};

export type SpendOthers = SpendUse & { keys: number };
export type SpendCut<T> = { rows: T[]; others: SpendOthers | null };
export type SpendDay = SpendUse & { day: string };
export type SpendModel = SpendUse & { model: string };
export type SpendAgent = SpendUse & { id: number; name: string; kind: AgentKind; project?: string; deleted: boolean };
export type SpendDayModel = { model: string; cost: number; unpriced: boolean };
export type SpendDayModels = { day: string; rows: SpendDayModel[]; others: { keys: number; cost: number; unpriced: boolean } | null };
export type SpendTotals = SpendUse & { lines: number; skipped: number; unpricedModels: string[] };

export type SpendReport = {
  from: string;
  to: string;
  totals: SpendTotals;
  days: SpendDay[];
  dayModels?: SpendDayModels[];
  models: SpendCut<SpendModel>;
  agents: SpendCut<SpendAgent>;
};

export type Screen = {
  agent: number;
  rows: number;
  cols: number;
  full: boolean;
  cursor: [row: number, col: number] | null;
  scroll: number;
  lines: [index: number, runs: Run[]][];
};

export type Dir = {
  name: string;
  path: string;
  git: boolean;
};

export type FolderHit = Dir & {
  rel: string;
  repo: string | null;
};

export type Preview = {
  agent: number;
  lines: Run[][];
};

export type ChatItem =
  | { kind: 'user'; text: string }
  | { kind: 'text'; text: string }
  | { kind: 'step'; id: string; tool: string; detail: string; body: string[] }
  | { kind: 'result'; id: string; failed: boolean; summary: string; body: string[] };

export type Mode = 'observe' | 'moderate' | 'bypass';
export type DecisionStatus = 'deciding' | 'needsYou';
export type AnswerHow = 'suggestion' | 'text' | 'keys' | 'allow' | 'dismiss';
export type ActivityBy = 'octo' | 'rule' | 'you';
export type ActivityOutcome = 'answered' | 'denied' | 'escalated' | 'failed';
export type OctoRole = 'you' | 'octo';

export type ProjectMode = {
  path: string;
  mode: Mode;
};

export type Engine = {
  kind: string;
  installed: boolean;
};

export type Suggestion = {
  keys: string[] | null;
  text: string | null;
  summary: string;
  reason: string;
};

export type AskedTool = {
  name: string;
  detail: string;
};

export type Decision = {
  id: number;
  agent: number;
  name: string;
  kind: string;
  session: string;
  project: string;
  since: number;
  status: DecisionStatus;
  question: string;
  context: string[];
  tool: AskedTool | null;
  suggestion: Suggestion | null;
  tag: string | null;
  problem: string | null;
};

export type ActivityEntry = {
  seq: number;
  at: number;
  agent: number;
  name: string;
  kind: string;
  project: string;
  question: string;
  summary: string;
  by: ActivityBy;
  outcome: ActivityOutcome;
  mode: Mode;
};

export type OctoChatEntry = {
  at: number;
  role: OctoRole;
  text: string;
  actions: string[];
  failed: boolean;
};

export type HandledCount = {
  path: string;
  count: number;
};

export type OrchestratorView = {
  online: boolean;
  enabled: boolean;
  mode: Mode;
  projects: ProjectMode[];
  primary: string | null;
  secondary: string | null;
  primaryModel: string | null;
  secondaryModel: string | null;
  engines: Engine[];
  decisions: Decision[];
  handled: ActivityEntry[];
  handledToday: number;
  handledByProject: HandledCount[];
  chat: OctoChatEntry[];
  thinking: boolean;
  problem: string | null;
};

export type BotAutonomy = 'folderOnly' | 'askBefore' | 'fullAccess';
export type BotRunResult = 'running' | 'done' | 'passed' | 'testsFailed' | 'failed' | 'skippedRunning' | 'skippedCap' | 'skippedCheck';
export type BotSchedule = { kind: 'daily'; at: number } | { kind: 'weekdays'; days: number[]; at: number } | { kind: 'every'; hours: number };
export type BotTriggers = { manual: boolean; schedules: BotSchedule[] };
export type BotRunTrigger = 'manual' | 'schedule' | 'webhook' | 'telegram';
export type BotCheck = { command: string; timeoutSecs: number };
export type BotWebhook = { path: string; url?: string | null };

export type BotRun = {
  at: number;
  agent?: number | null;
  result: BotRunResult;
  trigger?: BotRunTrigger | null;
  note: string;
  ended?: number | null;
  duration?: number | null;
  summary: string;
  cost?: number | null;
  unpriced: boolean;
};

export type TemplateCategory = 'engineering' | 'ops' | 'research' | 'personal';
export type Template = {
  id: string;
  name: string;
  category: TemplateCategory;
  description: string;
  instructions: string;
  schedule?: BotSchedule | null;
  autonomy: BotAutonomy;
  connectors: string[];
  avatarSeed: string;
  avatarColor: string;
};
export type BotDraftBody = {
  name: string;
  instructions: string;
  agent: AgentKind;
  model?: string | null;
  effort?: string | null;
  folder: string;
  memory?: boolean;
  autonomy: BotAutonomy;
  triggers: BotTriggers;
  connectors?: string[];
  dailyCap?: number | null;
  missed?: string;
  check?: BotCheck | null;
};

export type BotView = {
  id: number;
  name: string;
  instructions: string;
  agent: AgentKind;
  model?: string | null;
  folder: string;
  autonomy: BotAutonomy;
  effectiveAutonomy: BotAutonomy;
  triggers: BotTriggers;
  check?: BotCheck | null;
  webhook?: BotWebhook | null;
  dailyCap?: number | null;
  spentToday: number;
  avatarSeed?: string;
  avatarColor?: string | null;
  avatarStyle?: 'flat' | 'plush';
  pausedUntil?: number | null;
  enabled: boolean;
  nextDue?: number | null;
  lastRun?: number | null;
  running: boolean;
  waiting?: number | null;
  last?: BotRun | null;
  history: BotRun[];
};

export type BotAuthor = 'user' | 'bot';
export type BotMessageStatus = 'done' | 'thinking' | 'failed';

export type BotMessage = {
  id: number;
  at: number;
  author: BotAuthor;
  text: string;
  status: BotMessageStatus;
  cost?: number | null;
};

export type GroupAuthor = 'user' | 'bot' | 'coordinator';
export type GroupMessageStatus = 'done' | 'queued' | 'thinking' | 'failed';

export type GroupMessage = {
  id: number;
  at: number;
  author: GroupAuthor;
  bot?: { id: number; name: string } | null;
  text: string;
  status: GroupMessageStatus;
  cost?: number | null;
  root?: number | null;
  replyTo?: number | null;
  handoff?: boolean;
};

export type GroupView = {
  id: number;
  name: string;
  instructions: string;
  members: number[];
  lead?: number | null;
  archived: boolean;
  spentToday: number;
  working: number[];
  queued: number;
  createdAt: number;
  updatedAt: number;
};

export type Welcome = { type: 'welcome'; host: string; version: string };
export type StateMsg = { type: 'state' } & Overview;
export type UsageMsg = { type: 'usage'; entries: UsageEntry[] };
export type SpendMsg = { type: 'spend' } & SpendReport;
export type ScreenMsg = { type: 'screen' } & Screen;
export type NoticeMsg = { type: 'notice'; text: string; tone: Tone };
export type FoldersMsg = { type: 'folders'; seq: number; path: string; parent: string | null; dirs: Dir[]; repo: string | null; missing: boolean; truncated: boolean };
export type FolderSearchMsg = { type: 'folderSearch'; seq: number; root: string; query: string; hits: FolderHit[]; truncated: boolean };
export type DiffMsg = { type: 'diff'; agent: number; branch: string; text: string; truncated: boolean };
export type PeekMsg = { type: 'peek'; previews: Preview[] };
export type ChatMsg = { type: 'chat'; agent: number; session: string | null; next: number; reset: boolean; items: ChatItem[] };
export type OrchestratorMsg = { type: 'orchestrator' } & OrchestratorView;
export type OrchestratorInstructionsMsg = { type: 'orchestratorInstructions'; project: string | null; text: string; path: string };
export type OrchestratorActivityMsg = { type: 'orchestratorActivity'; items: ActivityEntry[]; next: number | null };
export type BotsMsg = { type: 'bots'; bots: BotView[] };
export type BotTemplatesMsg = { type: 'botTemplates'; templates: Template[] };
export type BotDraftMsg = { type: 'botDraft'; draft: BotDraftBody; notes: string[] };
export type BotMsg = { type: 'bot' } & BotView;
export type BotChatMsg = { type: 'botChat'; id: number; messages: BotMessage[] };
export type GroupsMsg = { type: 'groups'; groups: GroupView[] };
export type GroupMsg = { type: 'group' } & GroupView;
export type GroupChatMsg = { type: 'groupChat'; id: number; messages: GroupMessage[] };
export type ConnectorStatus = 'connected' | 'needs_login' | 'disabled';
export type ConnectorAuth = 'oauth' | 'api_key' | 'none';
export type CatalogEntry = { id: string; name: string; category: string; url: string; transport: string; auth: ConnectorAuth; docs: string };
export type ConnectionView = {
  id: string;
  name: string;
  url: string;
  transport: string;
  auth: ConnectorAuth;
  status: ConnectorStatus;
  header?: string;
  scopes: string[];
  expiresAt: number | null;
  createdAt: number;
  updatedAt: number;
};
export type TelegramContact = { id: number; name: string };
export type TelegramMsg = {
  type: 'telegram';
  configured: boolean;
  enabled: boolean;
  username: string;
  defaultBot?: number | null;
  approvals: boolean;
  contacts: TelegramContact[];
  linkingUntil?: number | null;
  problem?: string;
};
export type ConnectorsMsg = { type: 'connectors'; catalog: CatalogEntry[]; connections: ConnectionView[] };
export type ConnectorLoginMsg = { type: 'connectorLogin'; id: string; url: string };
export type ConnectorTestMsg = { type: 'connectorTest'; id: string; tools: number };
export type AttachedMsg = { type: 'attached'; seq: number; path: string | null; problem: string | null };

export type BridgeMsg =
  | Welcome
  | StateMsg
  | UsageMsg
  | SpendMsg
  | ScreenMsg
  | NoticeMsg
  | FoldersMsg
  | FolderSearchMsg
  | DiffMsg
  | PeekMsg
  | ChatMsg
  | OrchestratorMsg
  | OrchestratorInstructionsMsg
  | OrchestratorActivityMsg
  | BotsMsg
  | BotTemplatesMsg
  | BotDraftMsg
  | BotMsg
  | BotChatMsg
  | GroupsMsg
  | GroupMsg
  | GroupChatMsg
  | ConnectorsMsg
  | ConnectorLoginMsg
  | ConnectorTestMsg
  | TelegramMsg
  | AttachedMsg;

export type PushTo = { token: string; device: string };

export type DeviceMsg = { type: 'device'; model: string | null; osVersion: string | null; standalone: boolean; client: string | null; push?: PushTo | null };

export type StartMsg = { type: 'start'; kind: AgentKind; session: string; cwd: string; task: string; worktree: boolean; bypass: boolean; attachments?: string[]; profile?: number };
export type AttachMsg = { type: 'attach'; seq: number; name: string; part: number; last: boolean; data: string };
export type OrchestratorSetMsg = {
  type: 'orchestratorSet';
  enabled?: boolean;
  mode?: Mode;
  project?: { path: string; mode: Mode | null };
  primary?: string | null;
  secondary?: string | null;
  primaryModel?: string | null;
  secondaryModel?: string | null;
};
export type OrchestratorAnswerMsg = { type: 'orchestratorAnswer'; decision: number; how: AnswerHow; text?: string; keys?: string[]; remember?: string };
export type OrchestratorChatMsg = { type: 'orchestratorChat'; text: string };
export type OrchestratorAskInstructionsMsg = { type: 'orchestratorInstructions'; project: string | null };
export type OrchestratorSaveInstructionsMsg = { type: 'orchestratorSaveInstructions'; project: string | null; text: string };
export type OrchestratorAskActivityMsg = { type: 'orchestratorActivity'; before: number | null };

export type PhoneMsg =
  | DeviceMsg
  | { type: 'open'; agent: number; rows: number; cols: number }
  | { type: 'close' }
  | { type: 'size'; rows: number; cols: number }
  | { type: 'keys'; data: string }
  | { type: 'send'; text: string }
  | { type: 'enqueue'; agent: number; text: string; now?: boolean }
  | { type: 'queueEdit'; agent: number; id: number; text: string }
  | { type: 'queueMove'; agent: number; id: number; by: number }
  | { type: 'queueRemove'; agent: number; id: number }
  | { type: 'queueSendNow'; agent: number; id: number }
  | { type: 'scroll'; lines: number }
  | { type: 'stop'; agent: number }
  | { type: 'remove'; agent: number }
  | { type: 'rename'; agent: number; name: string }
  | StartMsg
  | { type: 'session'; name: string }
  | { type: 'recover'; session: string }
  | { type: 'folders'; path: string; seq: number }
  | { type: 'folderSearch'; root: string; query: string; seq: number }
  | { type: 'diff'; agent: number }
  | { type: 'merge'; agent: number }
  | { type: 'peek'; agents: number[]; rows: number }
  | { type: 'chat'; agent: number; session: string | null; from: number }
  | AttachMsg
  | { type: 'spend'; days: number }
  | { type: 'orchestrator' }
  | OrchestratorSetMsg
  | OrchestratorAnswerMsg
  | OrchestratorChatMsg
  | { type: 'orchestratorClearChat' }
  | OrchestratorAskInstructionsMsg
  | OrchestratorSaveInstructionsMsg
  | OrchestratorAskActivityMsg
  | { type: 'bots' }
  | { type: 'botTemplates' }
  | { type: 'draftFromTemplate'; template: string; folder: string; agent: AgentKind }
  | { type: 'draftFromSentence'; sentence: string; folder: string; agent: AgentKind }
  | { type: 'saveBot'; bot: BotDraftBody; off?: boolean }
  | { type: 'setBotAvatar'; id: number; seed?: string | null; color?: string | null }
  | { type: 'bot'; id: number }
  | { type: 'runBot' | 'pauseBot' | 'resumeBot' | 'approveBot' | 'denyBot' | 'botChatClear'; id: number }
  | { type: 'botChat'; id: number; limit?: number }
  | { type: 'botSay'; id: number; text: string }
  | { type: 'groups' }
  | { type: 'group'; id: number; limit?: number }
  | { type: 'archiveGroup' | 'restoreGroup' | 'deleteGroup' | 'groupChatClear'; id: number }
  | { type: 'groupSay'; id: number; text: string }
  | { type: 'connectors' }
  | { type: 'connectConnector' | 'disconnectConnector' | 'testConnector'; id: string }
  | { type: 'setConnectorEnabled'; id: string; enabled: boolean }
  | { type: 'setBotWebhook'; id: number; action: 'off' }
  | { type: 'telegram' }
  | { type: 'setTelegram'; enabled?: boolean; defaultBot?: number; approvals?: boolean };
