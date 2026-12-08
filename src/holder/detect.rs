use crate::hooks::HookSignal;
use crate::model::{AgentKind, AgentState};

pub const DONE_GRACE_MS: u64 = 2_500;
pub const TERMINAL_ACTIVE_MS: u64 = 1_500;
pub const LAUNCH_HOLD_MS: u64 = 30_000;
pub const TAIL_ROWS: usize = 24;

const BUSY_MARKERS: &[&str] = &["esc to interrupt", "esc to cancel", "ctrl+c to interrupt"];

const WAITING_MARKERS: &[&str] = &[
    "do you want to",
    "do you trust",
    "would you like to",
    "allow command",
    "approve this",
    "press enter to continue",
    "press enter to confirm",
    "enter to confirm",
    "enter to select",
    "enter to submit answer",
    "enter to submit all",
    "(y/n)",
    "[y/n]",
    "❯ 1. yes",
    "› 1. yes",
];

const CLAUDE_WAITING_MARKERS: &[&str] = &["running in bypass permissions mode"];
const CODEX_ACTION_REQUIRED: &[&str] = &["[ ! ] Action Required", "[ . ] Action Required"];
const CODEX_WAITING_LINES: &[&str] = &[
    "would you like to run the following command?",
    "would you like to make the following edits?",
    "do you trust",
    "continue anyway? [y/n]",
    "press enter to confirm",
    "enter to confirm",
    "enter to submit answer",
    "enter to submit all",
    "enter select · esc back",
];
const CODEX_FOOTER_ROWS: usize = 8;
const OPENCODE_BUSY_MARKERS: &[&str] = &["esc interrupt", "esc again to interrupt"];
const OPENCODE_WAITING_MARKERS: &[&str] = &["permission required", "type your own answer"];
const ANTIGRAVITY_WAITING_MARKERS: &[&str] = &[
    "run this command?",
    "allow creation of this file?",
    "accept this file edit",
    "allow access to this",
    "allow calling this tool?",
    "trust this folder?",
];
const GROK_BUSY_MARKERS: &[&str] = &["[stop]"];
const GROK_WAITING_MARKERS: &[&str] = &["tell grok what to do differently", "waiting on plan approval"];
const QWEN_WAITING_MARKERS: &[&str] = &["waiting for user confirmation", "yes, allow once"];
const KIMI_BUSY_MARKERS: &[&str] = &["working…", "🌑", "🌒", "🌓", "🌔", "🌕", "🌖", "🌗", "🌘"];
const KIMI_WAITING_MARKERS: &[&str] = &["approve once", "trust this folder?", "ready to submit your answers?"];
const PI_WAITING_MARKERS: &[&str] = &["trust project folder?"];
const PI_TITLE_PREFIX: &str = "π - ";
const CURSOR_BUSY_MARKERS: &[&str] = &["ctrl+c to stop"];
const CURSOR_WAITING_MARKERS: &[&str] = &[
    "run this command",
    "run this mcp tool?",
    "write to this file?",
    "read this file?",
    "delete this file?",
    "proceed with this edit?",
    "allow this web search?",
    "allow this web fetch?",
    "ready to proceed?",
    "ready to build?",
    "press any key to log in",
    "signing in with the browser",
];
const CURSOR_BUSY_TITLES: &[&str] = &["Working", "Planning", "Running shell command"];
const CURSOR_WAITING_TITLES: &[&str] = &["Waiting for you", "Waiting for confirmation"];
const CURSOR_OTHER_TITLES: &[&str] =
    &["Ready", "Queued", "Reviewing changes", "Loading conversation", "Reconnecting", "Moving to cloud"];
const KIRO_BUSY_MARKERS: &[&str] = &["thinking...", "kiro is working"];
const KIRO_PROMPT_PLACEHOLDER: &str = "ask a question or describe a task";
const KIRO_WAITING_MARKERS: &[&str] = &["don't trust, exit", "requires approval", "yes, i accept"];
const QWEN_BUSY_GLYPH: char = '◐';
const QWEN_WAITING_GLYPH: char = '✳';
const GROK_ATTENTION: &str = "Action Required";
const GROK_STATES: &[&str] = &["Thinking", "Responding", "Compacting", "Waiting", "Cancelling"];
const GROK_RUNNING: &str = "Running:";
const GROK_NAME: &str = "grok";
const TITLE_SEPARATOR: &str = " - ";
const CLAUDE_INPUT_BORDER: char = '─';
const CLAUDE_FOOTER_SEPARATORS: &[char] = &['·', ','];
const CLAUDE_BACKGROUND_TASKS: &[&str] = &["shell", "shells", "monitor", "monitors"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signals {
    pub busy: bool,
    pub waiting: bool,
    pub background: bool,
}

const SPINNER_GLYPHS: &[char] = &['◐', '◓', '◑', '◒', '◴', '◵', '◶', '◷', '✢', '✶', '✻', '✽', '·'];

fn is_braille_spinner(c: char) -> bool {
    ('\u{2801}'..='\u{28FF}').contains(&c)
}

pub fn title_is_busy(title: &str) -> bool {
    title.trim_start().chars().next().is_some_and(|c| is_braille_spinner(c) || SPINNER_GLYPHS.contains(&c))
}

fn busy_markers(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Kilo | AgentKind::Opencode => OPENCODE_BUSY_MARKERS,
        AgentKind::Grok => GROK_BUSY_MARKERS,
        AgentKind::Kimi => KIMI_BUSY_MARKERS,
        AgentKind::Cursor => CURSOR_BUSY_MARKERS,
        AgentKind::Kiro => KIRO_BUSY_MARKERS,
        _ => &[],
    }
}

fn waiting_markers(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Claude => CLAUDE_WAITING_MARKERS,
        AgentKind::Kilo | AgentKind::Opencode => OPENCODE_WAITING_MARKERS,
        AgentKind::Antigravity => ANTIGRAVITY_WAITING_MARKERS,
        AgentKind::Grok => GROK_WAITING_MARKERS,
        AgentKind::Qwen => QWEN_WAITING_MARKERS,
        AgentKind::Kimi => KIMI_WAITING_MARKERS,
        AgentKind::Pi => PI_WAITING_MARKERS,
        AgentKind::Cursor => CURSOR_WAITING_MARKERS,
        AgentKind::Kiro => KIRO_WAITING_MARKERS,
        _ => &[],
    }
}

fn title_signals(kind: AgentKind, title: &str) -> Signals {
    let lead = title.trim_start().chars().next();
    match kind {
        AgentKind::Claude => Signals { busy: title_is_busy(title), ..Signals::default() },
        AgentKind::Qwen => Signals {
            busy: lead == Some(QWEN_BUSY_GLYPH),
            waiting: lead == Some(QWEN_WAITING_GLYPH),
            ..Signals::default()
        },
        AgentKind::Grok => Signals {
            busy: lead.is_some_and(is_braille_spinner),
            waiting: title.contains(GROK_ATTENTION),
            ..Signals::default()
        },
        AgentKind::Cursor => {
            let status = cursor_status(title).map(|(_, status)| status);
            let shows = |states: &[&str]| status.as_deref().is_some_and(|status| names_state(status, states));
            Signals { busy: shows(CURSOR_BUSY_TITLES), waiting: shows(CURSOR_WAITING_TITLES), ..Signals::default() }
        }
        _ => Signals::default(),
    }
}

pub fn strip_title_glyphs(title: &str) -> String {
    title
        .trim()
        .trim_start_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '"' | '\'' | '(' | '['))
        .trim()
        .to_string()
}

pub fn prompt_is_drawn(kind: AgentKind, screen: &str) -> bool {
    match kind {
        AgentKind::Kiro => screen.to_lowercase().contains(KIRO_PROMPT_PLACEHOLDER),
        _ => true,
    }
}

pub fn analyze(kind: AgentKind, title: &str, tail: &str) -> Signals {
    if !kind.is_ai() {
        return Signals::default();
    }
    if kind == AgentKind::Codex {
        return analyze_codex(title, tail);
    }
    let lower = tail.to_lowercase();
    let title = title_signals(kind, title);
    let waiting = title.waiting || WAITING_MARKERS.iter().chain(waiting_markers(kind)).any(|m| lower.contains(m));
    let busy = !waiting && (title.busy || BUSY_MARKERS.iter().chain(busy_markers(kind)).any(|m| lower.contains(m)));
    Signals { busy, waiting, background: runs_in_background(kind, tail) }
}

fn analyze_codex(title: &str, tail: &str) -> Signals {
    let title = title.trim_start().trim_start_matches('●').trim_start();
    if CODEX_ACTION_REQUIRED.iter().any(|prefix| title.starts_with(prefix)) {
        return Signals { waiting: true, ..Signals::default() };
    }
    let footer = tail.lines().rev().map(str::trim).filter(|row| !row.is_empty()).take(CODEX_FOOTER_ROWS);
    let waiting = footer.clone().take_while(|row| !codex_composer(row)).any(|row| {
        let row = row.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
        CODEX_WAITING_LINES.iter().any(|marker| row.starts_with(marker))
    });
    let busy = !waiting
        && (title.chars().next().is_some_and(is_braille_spinner)
            || footer.filter(|row| !codex_composer(row)).any(|row| {
                let row = row.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                row.contains(" (") && row.contains(" to interrupt)")
            }));
    Signals { busy, waiting, ..Signals::default() }
}

fn codex_composer(row: &str) -> bool {
    row.strip_prefix('›').is_some_and(|text| !text.trim_start().as_bytes().first().is_some_and(u8::is_ascii_digit))
}

fn runs_in_background(kind: AgentKind, tail: &str) -> bool {
    match kind {
        AgentKind::Claude => claude_footer(tail)
            .iter()
            .flat_map(|line| line.split(CLAUDE_FOOTER_SEPARATORS))
            .any(|segment| counts_background_task(segment.trim())),
        _ => false,
    }
}

fn claude_footer(tail: &str) -> Vec<&str> {
    let lines: Vec<&str> = tail.lines().collect();
    let start = lines.iter().rposition(|line| is_input_border(line)).map_or(lines.len(), |border| border + 1);
    lines[start..].to_vec()
}

fn is_input_border(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && line.chars().all(|c| c == CLAUDE_INPUT_BORDER)
}

fn counts_background_task(segment: &str) -> bool {
    let Some((count, task)) = segment.split_once(' ') else { return false };
    count.parse::<u32>().is_ok_and(|count| count > 0) && CLAUDE_BACKGROUND_TASKS.contains(&task)
}

fn looks_like_program_path(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    let is_path = lower.contains('\\') || lower.contains('/');
    let is_program = [".exe", ".cmd", ".bat", ".com"].iter().any(|ext| lower.ends_with(ext));
    is_program || (is_path && !lower.contains(' '))
}

fn generic_titles(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Claude => &["claude code", "claude"],
        AgentKind::Codex => &["codex"],
        AgentKind::Kilo => &["kilo cli", "kilo"],
        AgentKind::Opencode => &["opencode"],
        AgentKind::Antigravity => &["antigravity cli", "antigravity", "agy"],
        AgentKind::Grok => &[GROK_NAME],
        AgentKind::Qwen => &["qwen"],
        AgentKind::Kimi => &["kimi code", "kimi"],
        AgentKind::Pi => &["pi", "π"],
        AgentKind::Cursor => &["cursor agent", "cursor"],
        AgentKind::Kiro => &["kiro cli", "kiro-cli", "kiro"],
        AgentKind::Terminal => &[],
    }
}

fn title_prefix(kind: AgentKind) -> Option<&'static str> {
    match kind {
        AgentKind::Kilo => Some("Kilo CLI | "),
        AgentKind::Opencode => Some("OC | "),
        _ => None,
    }
}

fn generic_prefix(kind: AgentKind) -> Option<&'static str> {
    match kind {
        AgentKind::Qwen => Some("Qwen - "),
        _ => None,
    }
}

fn pi_title(text: &str) -> String {
    match text.strip_prefix(PI_TITLE_PREFIX) {
        Some(rest) => rest.rsplit_once(TITLE_SEPARATOR).map(|(name, _)| name.trim().to_string()).unwrap_or_default(),
        None => text.trim().to_string(),
    }
}

fn names_state(status: &str, states: &[&str]) -> bool {
    states.iter().any(|state| status.starts_with(state))
}

fn cursor_status(title: &str) -> Option<(&str, String)> {
    let (name, status) = title.rsplit_once(TITLE_SEPARATOR)?;
    let status = strip_title_glyphs(status);
    let known = [CURSOR_BUSY_TITLES, CURSOR_WAITING_TITLES, CURSOR_OTHER_TITLES];
    known.iter().any(|states| names_state(&status, states)).then_some((name, status))
}

fn cursor_title(text: &str) -> String {
    cursor_status(text).map_or(text, |(name, _)| name).trim().to_string()
}

fn grok_title(text: &str) -> String {
    let parts: Vec<&str> = text
        .split(TITLE_SEPARATOR)
        .map(str::trim)
        .filter(|part| !strip_title_glyphs(part).is_empty())
        .filter(|part| !part.contains(GROK_ATTENTION) && !part.starts_with(GROK_RUNNING))
        .filter(|part| !GROK_STATES.iter().any(|state| part.trim_end_matches('…').eq_ignore_ascii_case(state)))
        .collect();
    let parts = match parts.split_last() {
        Some((last, rest)) if last.eq_ignore_ascii_case(GROK_NAME) => rest,
        _ => &parts[..],
    };
    parts.join(TITLE_SEPARATOR)
}

pub fn activity_from_title(kind: AgentKind, title: &str) -> Option<String> {
    let text = strip_title_glyphs(title);
    if text.is_empty() || looks_like_program_path(title) || looks_like_program_path(&text) {
        return None;
    }
    if generic_prefix(kind).is_some_and(|prefix| text.starts_with(prefix)) {
        return None;
    }
    let text = match kind {
        AgentKind::Grok => grok_title(&text),
        AgentKind::Pi => pi_title(&text),
        AgentKind::Cursor => cursor_title(&text),
        _ => title_prefix(kind).and_then(|prefix| text.strip_prefix(prefix)).unwrap_or(&text).trim().to_string(),
    };
    let generic = text.is_empty() || generic_titles(kind).iter().any(|name| text.eq_ignore_ascii_case(name));
    (!generic).then_some(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lease {
    Waiting,
    Finished { screen_settled: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Launch {
    TaskPending,
    TaskSent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detector {
    state: AgentState,
    since: u64,
    turn_started: Option<u64>,
    last_turn_ms: Option<u64>,
    last_signal_at: u64,
    lease: Option<Lease>,
    launch: Option<Launch>,
    background: bool,
}

impl Detector {
    pub fn new(now: u64) -> Self {
        Self {
            state: AgentState::Idle,
            since: now,
            turn_started: None,
            last_turn_ms: None,
            last_signal_at: 0,
            lease: None,
            launch: None,
            background: false,
        }
    }

    pub fn launching(now: u64) -> Self {
        Self {
            state: AgentState::Working,
            turn_started: Some(now),
            last_signal_at: now,
            launch: Some(Launch::TaskPending),
            ..Self::new(now)
        }
    }

    pub fn task_typed(&mut self, now: u64) {
        if self.launch.is_some() {
            self.last_signal_at = self.last_signal_at.max(now);
        }
    }

    pub fn task_sent(&mut self, now: u64) {
        if self.launch.is_some() {
            self.launch = Some(Launch::TaskSent);
            self.last_signal_at = self.last_signal_at.max(now);
        }
    }

    fn turn_began(&mut self) {
        if self.launch == Some(Launch::TaskSent) {
            self.launch = None;
        }
    }

    pub fn state(&self) -> AgentState {
        self.state
    }

    pub fn since(&self) -> u64 {
        self.since
    }

    pub fn turn_started(&self) -> Option<u64> {
        self.turn_started
    }

    pub fn last_turn_ms(&self) -> Option<u64> {
        self.last_turn_ms
    }

    pub fn is_busy_or_waiting(&self) -> bool {
        matches!(self.state, AgentState::Working | AgentState::Paused)
    }

    fn set(&mut self, state: AgentState, since: u64) -> bool {
        if self.state == state {
            return false;
        }
        self.state = state;
        self.since = since;
        true
    }

    pub fn observe(&mut self, kind: AgentKind, signals: Signals, last_output_at: u64, now: u64) -> bool {
        if kind.is_ai() { self.observe_ai(signals, now) } else { self.observe_terminal(last_output_at, now) }
    }

    fn begin_turn(&mut self, at: u64) {
        if !self.is_busy_or_waiting() {
            self.turn_started = Some(at);
        }
        self.last_signal_at = self.last_signal_at.max(at);
    }

    pub fn hook(&mut self, signal: HookSignal, at: u64) -> bool {
        match signal {
            HookSignal::Busy => {
                self.lease = None;
                self.turn_began();
                self.begin_turn(at);
                self.set(AgentState::Working, at)
            }
            HookSignal::Waiting => {
                self.lease = Some(Lease::Waiting);
                self.begin_turn(at);
                self.set(AgentState::Paused, at)
            }
            HookSignal::Finished => {
                if self.launch == Some(Launch::TaskPending) {
                    return false;
                }
                self.launch = None;
                if self.background {
                    self.lease = None;
                    self.last_signal_at = self.last_signal_at.max(at);
                    return false;
                }
                self.lease = Some(Lease::Finished { screen_settled: false });
                if !self.is_busy_or_waiting() {
                    return false;
                }
                self.last_turn_ms = self.turn_started.map(|start| at.saturating_sub(start));
                self.turn_started = None;
                self.set(AgentState::Done, at)
            }
        }
    }

    pub fn user_answered(&mut self) {
        if self.lease == Some(Lease::Waiting) {
            self.lease = None;
        }
    }

    fn observe_ai(&mut self, signals: Signals, now: u64) -> bool {
        self.background = signals.background;
        match self.lease {
            Some(Lease::Waiting) => {
                self.last_signal_at = now;
                return false;
            }
            Some(Lease::Finished { .. }) if signals.background => self.lease = None,
            Some(Lease::Finished { screen_settled }) => {
                if !signals.busy {
                    self.lease = Some(Lease::Finished { screen_settled: true });
                    return false;
                }
                if !screen_settled {
                    return false;
                }
                self.lease = None;
            }
            None => {}
        }
        if signals.waiting {
            self.last_signal_at = now;
            if !self.is_busy_or_waiting() {
                self.turn_started = Some(now);
            }
            return self.set(AgentState::Paused, now);
        }
        if signals.busy || signals.background {
            self.turn_began();
            self.last_signal_at = now;
            if !self.is_busy_or_waiting() {
                self.turn_started = Some(now);
            }
            return self.set(AgentState::Working, now);
        }
        if self.launch.is_some() {
            return self.hold_launch(now);
        }
        if self.is_busy_or_waiting() && now.saturating_sub(self.last_signal_at) >= DONE_GRACE_MS {
            self.last_turn_ms = self.turn_started.map(|start| self.last_signal_at.saturating_sub(start));
            self.turn_started = None;
            return self.set(AgentState::Done, self.last_signal_at);
        }
        false
    }

    fn hold_launch(&mut self, now: u64) -> bool {
        if now.saturating_sub(self.last_signal_at) >= LAUNCH_HOLD_MS {
            self.launch = None;
            self.turn_started = None;
            return self.set(AgentState::Idle, now);
        }
        self.set(AgentState::Working, now)
    }

    fn observe_terminal(&mut self, last_output_at: u64, now: u64) -> bool {
        if self.launch == Some(Launch::TaskPending) && now.saturating_sub(self.last_signal_at) < LAUNCH_HOLD_MS {
            return false;
        }
        self.launch = None;
        let active = last_output_at > 0 && now.saturating_sub(last_output_at) < TERMINAL_ACTIVE_MS;
        if active && self.state != AgentState::Working {
            self.turn_started = Some(now);
            return self.set(AgentState::Working, now);
        }
        if !active && self.state == AgentState::Working {
            self.last_turn_ms = self.turn_started.map(|start| last_output_at.saturating_sub(start));
            self.turn_started = None;
            return self.set(AgentState::Idle, last_output_at);
        }
        false
    }

    pub fn mark_seen(&mut self) -> bool {
        if self.state == AgentState::Done {
            self.state = AgentState::Idle;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE_WORKING: &str = "✻ Reticulating… (12s · ↑ 1.2k tokens · esc to interrupt)\n> \n";
    const CLAUDE_PERMISSION: &str = " Bash command\n   npm test\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n";
    const CLAUDE_TRUST: &str = " Do you trust the files in this folder?\n ❯ 1. Yes, proceed\n";
    const CLAUDE_IDLE: &str = "● Done. All tests pass.\n> \n  ? for shortcuts\n";
    const CLAUDE_QUESTION: &str = " ☐ Delete  ☐ Popup  ✔ Submit  →\n Which behavior?\n ❯ 1. Stop and remove\n   2. Same as ctrl+x\n   3. Type something.\n Enter to select · Tab/Arrow keys to navigate · Esc to cancel\n";
    const CLAUDE_BACKGROUND: &str = "● Started the dev server and a log monitor.\n  Ran 5 shell commands\n────────\n> \n────────\n  Opus 5.5 - high │ ⎇ main │\n  ⏵⏵ bypass permissions on · 1 shell, 1 monitor · ← 1 agent\n";
    const CODEX_QUESTION: &str =
        " Question 1/2\n  › 1. Keep the API\n    2. Replace it\n  enter to submit answer · esc to interrupt\n";

    #[test]
    fn detects_claude_working_from_screen() {
        let s = analyze(AgentKind::Claude, "✳ Fix tests", CLAUDE_WORKING);
        assert_eq!(s, Signals { busy: true, waiting: false, background: false });
    }

    #[test]
    fn detects_claude_working_from_title_spinner() {
        let s = analyze(AgentKind::Claude, "⠐ Fix tests", CLAUDE_IDLE);
        assert!(s.busy);
        assert!(analyze(AgentKind::Claude, "◐ Ok", "✻ Churned for 3s").busy);
        assert!(!analyze(AgentKind::Claude, "✳ Ok", "✻ Churned for 3s · done 7:03 PM").busy);
    }

    #[test]
    fn idle_title_and_screen_is_not_busy() {
        let s = analyze(AgentKind::Claude, "✳ Fix tests", CLAUDE_IDLE);
        assert_eq!(s, Signals::default());
    }

    #[test]
    fn permission_prompt_is_waiting_and_not_busy() {
        let s = analyze(AgentKind::Claude, "⠐ Fix tests", CLAUDE_PERMISSION);
        assert_eq!(s, Signals { busy: false, waiting: true, background: false });
        assert!(analyze(AgentKind::Claude, "", CLAUDE_TRUST).waiting);
    }

    #[test]
    fn the_folder_trust_check_waits_for_you_instead_of_looking_busy() {
        let trust = " Quick safety check: Is this a project you created or one you trust?\n ❯ No, exit\n   Yes, I trust this folder\n\n Enter to confirm · Esc to cancel\n";
        assert_eq!(analyze(AgentKind::Claude, "", trust), Signals { busy: false, waiting: true, background: false });
    }

    #[test]
    fn the_bypass_mode_warning_waits_for_you_until_it_is_accepted() {
        let warning = " WARNING: Claude Code running in Bypass Permissions mode\n\n In Bypass Permissions mode, Claude Code will not ask for your approval before running potentially dangerous commands.\n\n ❯ 1. No, exit\n   2. Yes, I accept\n";
        assert_eq!(analyze(AgentKind::Claude, "", warning), Signals { busy: false, waiting: true, background: false });
        let accepted = "> \n  ⏵⏵ bypass permissions on (shift+tab to cycle)\n";
        assert_eq!(analyze(AgentKind::Claude, "", accepted), Signals::default());
    }

    #[test]
    fn codex_markers_are_detected() {
        assert!(analyze(AgentKind::Codex, "", "• Working (3s • Esc to interrupt)").busy);
        assert!(analyze(AgentKind::Codex, "", "Would you like to run the following command?").waiting);
    }

    #[test]
    fn codex_distinguishes_a_live_prompt_from_text_in_the_transcript() {
        let history =
            "• Would you like to continue?\n  Press Enter to confirm the change.\n\n› Ask Codex to do anything";
        assert_eq!(analyze(AgentKind::Codex, "octo", history), Signals::default());
        assert!(analyze(AgentKind::Codex, "⠙ Fix login | octo", history).busy);
        assert!(analyze(AgentKind::Codex, "", "◦ Working (1s •  esc  to interrupt) · Running hook\n› Ask Codex").busy);
        for title in ["[ ! ] Action Required | octo", "[ . ] Action Required | octo"] {
            assert!(analyze(AgentKind::Codex, title, history).waiting);
        }
        assert!(analyze(AgentKind::Codex, "", "Continue anyway? [y/N]:").waiting);
        assert!(
            analyze(AgentKind::Codex, "", "Implement this plan?\n› 1. Yes\n  2. No\nenter select · esc back").waiting
        );
    }

    #[test]
    fn questions_waiting_for_a_choice_are_not_reported_as_working() {
        assert_eq!(
            analyze(AgentKind::Claude, "⠐ Plan", CLAUDE_QUESTION),
            Signals { busy: false, waiting: true, background: false }
        );
        assert_eq!(
            analyze(AgentKind::Codex, "", CODEX_QUESTION),
            Signals { busy: false, waiting: true, background: false }
        );
        assert!(analyze(AgentKind::Codex, "", "Press enter to confirm or esc to cancel").waiting);
    }

    #[test]
    fn opencode_and_kilo_screens_show_work_permissions_and_questions() {
        for kind in [AgentKind::Opencode, AgentKind::Kilo] {
            let working = "  ■■⬝⬝⬝⬝⬝⬝  esc interrupt\n";
            assert_eq!(analyze(kind, "OpenCode", working), Signals { busy: true, waiting: false, background: false });
            assert!(analyze(kind, "", "esc again to interrupt").busy);
            let permission =
                " △ Permission required\n   $ npm test\n  Allow once   Allow always   Reject\n  esc interrupt";
            assert_eq!(analyze(kind, "", permission), Signals { busy: false, waiting: true, background: false });
            assert!(analyze(kind, "", " 1. Keep it\n 2. Type your own answer\n").waiting);
            let finished = "▣  Build · anthropic/claude-sonnet · 12.3s\n  tab agents  ctrl+p commands";
            assert_eq!(analyze(kind, "OC | Fix login", finished), Signals::default());
        }
        assert!(!analyze(AgentKind::Claude, "", " △ Permission required").waiting, "markers are per agent");
    }

    #[test]
    fn antigravity_approval_screens_wait_for_you() {
        assert!(analyze(AgentKind::Antigravity, "", " Run this command?\n Yes, run command\n").waiting);
        assert!(analyze(AgentKind::Antigravity, "", " Allow calling this tool?\n").waiting);
        assert!(!analyze(AgentKind::Antigravity, "", " The user has a question about it.\n").waiting);
        assert!(analyze(AgentKind::Antigravity, "", "Working… (esc to cancel)").busy);
        assert_eq!(analyze(AgentKind::Antigravity, "", "> "), Signals::default());
    }

    #[test]
    fn grok_title_and_screen_show_work_and_approvals() {
        assert!(analyze(AgentKind::Grok, "⠋ - Thinking - fix login - grok", "").busy);
        assert!(analyze(AgentKind::Grok, "fix login - grok", "⠧ Running… 12s   1m02s ⇣12k [stop]").busy);
        let approval = "⚠ Action Required - ⠋ - Waiting - fix login - grok";
        assert_eq!(analyze(AgentKind::Grok, approval, ""), Signals { busy: false, waiting: true, background: false });
        let prompt = " Allow `npm`?\n 1. Yes, proceed\n 2. No, and tell Grok what to do differently\n";
        assert_eq!(
            analyze(AgentKind::Grok, "fix login - grok", prompt),
            Signals { busy: false, waiting: true, background: false }
        );
        assert_eq!(analyze(AgentKind::Grok, "fix login - grok", "Worked for 2m5s\n> "), Signals::default());
        assert!(!analyze(AgentKind::Claude, "⚠ Action Required - grok", "").waiting);
    }

    #[test]
    fn qwen_title_glyphs_tell_working_from_waiting() {
        let busy = format!("{QWEN_BUSY_GLYPH}\u{FE0E} Fix login{}", " ".repeat(40));
        assert_eq!(analyze(AgentKind::Qwen, &busy, ""), Signals { busy: true, waiting: false, background: false });
        let waiting = format!("{QWEN_WAITING_GLYPH}\u{FE0E} Fix login");
        assert_eq!(analyze(AgentKind::Qwen, &waiting, ""), Signals { busy: false, waiting: true, background: false });
        assert!(analyze(AgentKind::Qwen, "Qwen - app", "(5s · ↓ 1.2k tokens · esc to cancel)").busy);
        assert!(analyze(AgentKind::Qwen, "", "Allow execution of: 'rm -rf build'?\n ● 1. Yes, allow once").waiting);
        assert_eq!(analyze(AgentKind::Qwen, "Qwen - app", "> "), Signals::default());
        assert!(!analyze(AgentKind::Claude, &waiting, "").waiting, "the idle claude title starts with the same glyph");
    }

    #[test]
    fn kimi_spinners_and_approval_panel_are_detected() {
        assert!(analyze(AgentKind::Kimi, "Kimi Code", "⠋ Working… · Tip: use /usage").busy);
        assert!(analyze(AgentKind::Kimi, "Kimi Code", "🌓").busy);
        let approval = "───\n ▶ Run this command?\n ▶ 1. Approve once\n   2. Approve for this session\n   3. Reject";
        assert_eq!(analyze(AgentKind::Kimi, "", approval), Signals { busy: false, waiting: true, background: false });
        assert!(analyze(AgentKind::Kimi, "", " Trust this folder?\n Trust and continue").waiting);
        assert_eq!(analyze(AgentKind::Kimi, "Kimi Code", "Interrupted by user\n> "), Signals::default());
    }

    #[test]
    fn pi_titles_name_its_session_and_its_trust_question_waits() {
        assert_eq!(activity_from_title(AgentKind::Pi, "π - work"), None, "the folder alone says nothing");
        assert_eq!(activity_from_title(AgentKind::Pi, "π - Fix login - work"), Some("Fix login".into()));
        assert_eq!(activity_from_title(AgentKind::Pi, "π"), None);
        assert_eq!(
            activity_from_title(AgentKind::Pi, "Deploying"),
            Some("Deploying".into()),
            "a title an extension set"
        );
        assert!(
            analyze(AgentKind::Pi, "π - app", "Trust project folder?\nC:\\work\\app\n\nThis allows pi to load").waiting
        );
        assert_eq!(analyze(AgentKind::Pi, "π - app", "> "), Signals::default());
    }

    #[test]
    fn cursor_is_read_from_its_screen_and_from_its_title_when_the_user_turned_that_on() {
        let working = "  Reading src/main.rs\n\n → Add a follow-up                    ctrl+c to stop\n";
        assert_eq!(analyze(AgentKind::Cursor, "", working), Signals { busy: true, ..Signals::default() });
        let idle = " → Plan, search, build anything\n\n / for commands · @ for files";
        assert_eq!(analyze(AgentKind::Cursor, "", idle), Signals::default());
        for question in [
            "Run this command?\n  Not in allowlist: git\n → Run (y) (enter)",
            "Run this command outside the sandbox?",
            "Run this MCP tool?",
            "Write to this file?\n in src/main.rs",
            "Proceed with this edit?",
            "Allow this web fetch?",
            "Workspace Trust Required\nDo you trust the contents of this directory?",
            "Cursor Agent\nv2026.11.11-b912975\nPress any key to log in...",
            "Signing in with the browser...\nIf your browser didn't open, click this link to log in:",
        ] {
            let asked = format!("{question}\n ctrl+c to stop");
            assert_eq!(
                analyze(AgentKind::Cursor, "", &asked),
                Signals { waiting: true, ..Signals::default() },
                "{question}"
            );
        }

        let titled = |title: &str| analyze(AgentKind::Cursor, title, "");
        assert!(titled("Cursor Agent - ⏳ Working .··").busy);
        assert!(titled("Fix login - ⌨️ Running shell command").busy);
        assert!(titled("Fix login - 🔐 Waiting for confirmation").waiting);
        assert!(titled("Fix login - Waiting for you").waiting, "without the emoji too");
        assert_eq!(titled("Fix login - ✅ Ready"), Signals::default());
        assert_eq!(titled("Fix login"), Signals::default());

        assert_eq!(activity_from_title(AgentKind::Cursor, "Fix login - ⏳ Working ..."), Some("Fix login".into()));
        assert_eq!(activity_from_title(AgentKind::Cursor, "Fix login"), Some("Fix login".into()));
        assert_eq!(activity_from_title(AgentKind::Cursor, "Docs - API - ✅ Ready"), Some("Docs - API".into()));
        assert_eq!(activity_from_title(AgentKind::Cursor, "Cursor Agent - ✅ Ready"), None, "no name of its own");
        assert_eq!(activity_from_title(AgentKind::Cursor, "Cursor Agent"), None);
    }

    #[test]
    fn kiro_waits_on_its_workspace_trust_screen_its_approval_menu_and_its_trust_all_tools_warning() {
        for question in [
            " Trusting lets Kiro use this workspace's configuration.\n ❯ Trust, continue\n   Don't trust, exit\n esc to exit · ↑↓ to navigate · ↵ to select",
            " Write File requires approval\n fs_write → hello.txt\n\n ❯ Allow once\n   Deny once\n   Create allow rule to approve future similar actions",
            " In this mode, Kiro will execute all tool calls\n   No, exit\n ❯ Yes, I accept\n   Yes, and don't ask again",
        ] {
            assert_eq!(
                analyze(AgentKind::Kiro, "kiro", question),
                Signals { waiting: true, ..Signals::default() },
                "{question}"
            );
        }
        assert!(analyze(AgentKind::Kiro, "kiro", "ᗣ Thinking... (esc to cancel)").busy);
        assert!(analyze(AgentKind::Kiro, "kiro", "› Kiro is working · 1s · Type to steer · Ctrl+S to queue").busy);
        assert_eq!(analyze(AgentKind::Kiro, "kiro", "›  ask a question or describe a task ↵"), Signals::default());
        assert_eq!(activity_from_title(AgentKind::Kiro, "Kiro CLI"), None);
        assert_eq!(activity_from_title(AgentKind::Kiro, "kiro"), None);
        assert_eq!(activity_from_title(AgentKind::Kiro, "Fix login"), Some("Fix login".into()));
    }

    #[test]
    fn kiro_is_ready_for_a_task_when_its_prompt_placeholder_is_drawn() {
        assert!(prompt_is_drawn(AgentKind::Kiro, "Default · auto\n›  ask a question or describe a task ↵"));
        assert!(!prompt_is_drawn(AgentKind::Kiro, "⠋ Launching..."));
        assert!(!prompt_is_drawn(AgentKind::Kiro, "• Initializing..."));
        assert!(prompt_is_drawn(AgentKind::Claude, "⠋ Launching..."));
    }

    #[test]
    fn titles_of_the_new_agents_give_their_session_names_only() {
        assert_eq!(activity_from_title(AgentKind::Opencode, "OpenCode"), None);
        assert_eq!(activity_from_title(AgentKind::Opencode, "OC | Fix login flow"), Some("Fix login flow".into()));
        assert_eq!(activity_from_title(AgentKind::Kilo, "Kilo CLI"), None);
        assert_eq!(activity_from_title(AgentKind::Kilo, "◔ Kilo CLI | Fix login"), Some("Fix login".into()));
        assert_eq!(activity_from_title(AgentKind::Antigravity, "Antigravity CLI"), None);
        assert_eq!(activity_from_title(AgentKind::Kimi, "Kimi Code"), None);
        assert_eq!(activity_from_title(AgentKind::Kimi, "Refactor the parser"), Some("Refactor the parser".into()));
        assert_eq!(activity_from_title(AgentKind::Qwen, "Qwen - orkai_cli          "), None);
        assert_eq!(activity_from_title(AgentKind::Qwen, "◐\u{FE0E} Fix login   "), Some("Fix login".into()));
        assert_eq!(activity_from_title(AgentKind::Grok, "grok"), None);
        assert_eq!(activity_from_title(AgentKind::Grok, "fix login - grok"), Some("fix login".into()));
        assert_eq!(activity_from_title(AgentKind::Grok, "⠋ - Thinking - fix login - grok"), Some("fix login".into()));
        assert_eq!(
            activity_from_title(AgentKind::Grok, "⚠ Action Required - ⠙ - Running: bash - a - b - grok"),
            Some("a - b".into())
        );
        assert_eq!(activity_from_title(AgentKind::Grok, "⠋ - Responding… - grok"), None);
    }

    #[test]
    fn terminals_never_report_ai_signals() {
        assert_eq!(analyze(AgentKind::Terminal, "⠐", CLAUDE_WORKING), Signals::default());
    }

    #[test]
    fn title_glyphs_are_stripped() {
        assert_eq!(strip_title_glyphs("✳ Running design update"), "Running design update");
        assert_eq!(strip_title_glyphs("⠂  Fix bug"), "Fix bug");
        assert_eq!(strip_title_glyphs("plain"), "plain");
        assert_eq!(activity_from_title(AgentKind::Claude, "✳ Claude Code"), None);
        assert_eq!(activity_from_title(AgentKind::Claude, "✳ Shepherd side panel"), Some("Shepherd side panel".into()));
    }

    #[test]
    fn program_path_titles_are_not_activities() {
        assert_eq!(activity_from_title(AgentKind::Claude, r"C:\Users\me\.local\bin\claude.exe"), None);
        assert_eq!(activity_from_title(AgentKind::Terminal, r"C:\WINDOWS\system32\cmd.exe"), None);
        assert_eq!(activity_from_title(AgentKind::Terminal, "/usr/bin/zsh"), None);
        assert_eq!(activity_from_title(AgentKind::Claude, "claude"), None);
        assert_eq!(
            activity_from_title(AgentKind::Terminal, "npm run dev in /srv/app"),
            Some("npm run dev in /srv/app".into())
        );
    }

    #[test]
    fn busy_title_detection_requires_braille_spinner() {
        assert!(title_is_busy("⠋ x"));
        assert!(title_is_busy("◐ Claude Code"));
        assert!(title_is_busy("◑ Ok"));
        assert!(!title_is_busy("✳ Ok"));
        assert!(!title_is_busy("claude"));
        assert!(!title_is_busy(r"C:\Users\me\.local\bin\claude.exe"));
        assert!(!title_is_busy("✳ x"));
        assert!(!title_is_busy(""));
        assert!(!title_is_busy("\u{2800} blank"));
    }

    #[test]
    fn ai_turn_lifecycle_working_done_seen() {
        let busy = Signals { busy: true, waiting: false, background: false };
        let mut d = Detector::new(0);
        assert!(d.observe(AgentKind::Claude, busy, 0, 1_000));
        assert_eq!(d.state(), AgentState::Working);
        assert_eq!(d.turn_started(), Some(1_000));
        assert!(!d.observe(AgentKind::Claude, busy, 0, 5_000));
        assert!(!d.observe(AgentKind::Claude, Signals::default(), 0, 6_000));
        assert_eq!(d.state(), AgentState::Working);
        assert!(d.observe(AgentKind::Claude, Signals::default(), 0, 5_000 + DONE_GRACE_MS));
        assert_eq!(d.state(), AgentState::Done);
        assert_eq!(d.since(), 5_000);
        assert_eq!(d.last_turn_ms(), Some(4_000));
        assert!(d.mark_seen());
        assert_eq!(d.state(), AgentState::Idle);
        assert!(!d.mark_seen());
    }

    #[test]
    fn paused_keeps_turn_running() {
        let mut d = Detector::new(0);
        d.observe(AgentKind::Claude, Signals { busy: true, waiting: false, background: false }, 0, 100);
        d.observe(AgentKind::Claude, Signals { busy: false, waiting: true, background: false }, 0, 200);
        assert_eq!(d.state(), AgentState::Paused);
        assert_eq!(d.turn_started(), Some(100));
        d.observe(AgentKind::Claude, Signals { busy: true, waiting: false, background: false }, 0, 300);
        assert_eq!(d.state(), AgentState::Working);
        assert_eq!(d.turn_started(), Some(100));
    }

    #[test]
    fn idle_without_signals_stays_idle() {
        let mut d = Detector::new(0);
        assert!(!d.observe(AgentKind::Claude, Signals::default(), 0, 60_000));
        assert_eq!(d.state(), AgentState::Idle);
    }

    #[test]
    fn terminal_activity_follows_output() {
        let mut d = Detector::new(0);
        assert!(d.observe(AgentKind::Terminal, Signals::default(), 1_000, 1_100));
        assert_eq!(d.state(), AgentState::Working);
        assert!(d.observe(AgentKind::Terminal, Signals::default(), 1_000, 1_000 + TERMINAL_ACTIVE_MS));
        assert_eq!(d.state(), AgentState::Idle);
        assert!(!d.mark_seen());
    }

    fn hook_turn() -> Detector {
        let mut d = Detector::new(0);
        assert!(d.hook(HookSignal::Busy, 1_000));
        assert_eq!(d.state(), AgentState::Working);
        assert_eq!(d.turn_started(), Some(1_000));
        d
    }

    #[test]
    fn a_finished_hook_ends_the_turn_at_once_and_question_text_cannot_reopen_it() {
        let mut d = hook_turn();
        let busy = Signals { busy: true, waiting: false, background: false };
        let question = Signals { busy: false, waiting: true, background: false };
        d.observe(AgentKind::Claude, busy, 0, 2_000);
        assert!(d.hook(HookSignal::Finished, 3_000));
        assert_eq!((d.state(), d.since(), d.last_turn_ms()), (AgentState::Done, 3_000, Some(2_000)));
        assert!(!d.observe(AgentKind::Claude, busy, 0, 3_050), "the spinner still on screen is not a new turn");
        assert!(!d.observe(AgentKind::Claude, question, 0, 3_200));
        assert!(!d.observe(AgentKind::Claude, Signals::default(), 0, 60_000));
        assert_eq!(d.state(), AgentState::Done);
        assert!(d.mark_seen());
        assert!(d.observe(AgentKind::Claude, busy, 0, 61_000), "a turn started without a prompt is still seen");
        assert_eq!((d.state(), d.turn_started()), (AgentState::Working, Some(61_000)));
    }

    #[test]
    fn a_waiting_hook_holds_until_the_user_answers() {
        let mut d = hook_turn();
        let busy = Signals { busy: true, waiting: false, background: false };
        assert!(d.hook(HookSignal::Waiting, 2_000));
        assert_eq!((d.state(), d.turn_started()), (AgentState::Paused, Some(1_000)));
        assert!(!d.observe(AgentKind::Claude, busy, 0, 2_100), "a dialog footer like esc to cancel is not work");
        assert!(!d.observe(AgentKind::Claude, Signals::default(), 0, 2_000 + 10 * DONE_GRACE_MS));
        assert_eq!(d.state(), AgentState::Paused);
        d.user_answered();
        assert!(d.observe(AgentKind::Claude, busy, 0, 40_000));
        assert_eq!((d.state(), d.turn_started()), (AgentState::Working, Some(1_000)));
    }

    #[test]
    fn after_an_answer_without_work_the_screen_decides_again() {
        let mut d = hook_turn();
        d.hook(HookSignal::Waiting, 2_000);
        d.observe(AgentKind::Claude, Signals::default(), 0, 9_000);
        d.user_answered();
        assert!(!d.observe(AgentKind::Claude, Signals::default(), 0, 9_000 + DONE_GRACE_MS - 1));
        assert!(d.observe(AgentKind::Claude, Signals::default(), 0, 9_000 + DONE_GRACE_MS));
        assert_eq!(d.state(), AgentState::Done);
    }

    #[test]
    fn busy_hooks_clear_any_hold_and_leave_the_screen_in_charge() {
        let mut d = hook_turn();
        d.hook(HookSignal::Waiting, 2_000);
        assert!(d.hook(HookSignal::Busy, 3_000));
        assert_eq!((d.state(), d.turn_started()), (AgentState::Working, Some(1_000)));
        assert!(d.observe(AgentKind::Claude, Signals { busy: false, waiting: true, background: false }, 0, 3_100));
        assert_eq!(d.state(), AgentState::Paused);
        d.hook(HookSignal::Finished, 4_000);
        assert!(d.hook(HookSignal::Busy, 5_000));
        assert_eq!((d.state(), d.turn_started()), (AgentState::Working, Some(5_000)));
    }

    #[test]
    fn a_late_finished_hook_does_not_bring_back_a_turn_already_seen() {
        let mut d = hook_turn();
        d.observe(AgentKind::Claude, Signals::default(), 0, 1_000 + DONE_GRACE_MS);
        assert_eq!(d.state(), AgentState::Done);
        assert!(d.mark_seen());
        assert!(!d.hook(HookSignal::Finished, 5_000));
        assert_eq!(d.state(), AgentState::Idle);
    }

    #[test]
    fn answering_outside_a_waiting_hold_changes_nothing() {
        let mut d = Detector::new(0);
        d.user_answered();
        assert_eq!(d, Detector::new(0));
    }

    #[test]
    fn claude_shells_and_monitors_in_the_footer_run_in_the_background() {
        assert_eq!(analyze(AgentKind::Claude, "Claude Code", CLAUDE_BACKGROUND), background());
        let shells = "> \n────────\n  2 shells · ? for shortcuts\n";
        assert!(analyze(AgentKind::Claude, "", shells).background);
        let monitors = "────────\n  ⏵⏵ accept edits on · 3 monitors\n";
        assert!(analyze(AgentKind::Claude, "", monitors).background);
        assert!(!analyze(AgentKind::Claude, "", CLAUDE_IDLE).background);
        let above_the_input = "  1 shell, 1 monitor\n────────\n> \n────────\n  ⏵⏵ bypass permissions on · ← 1 agent\n";
        assert!(!analyze(AgentKind::Claude, "", above_the_input).background, "only the footer counts");
        let no_input_box = "  1 shell, 1 monitor\n";
        assert!(!analyze(AgentKind::Claude, "", no_input_box).background);
        let no_task = "────────\n  0 shells · 1 shell command\n";
        assert!(!analyze(AgentKind::Claude, "", no_task).background);
        assert!(!analyze(AgentKind::Codex, "", CLAUDE_BACKGROUND).background);
    }

    fn background() -> Signals {
        Signals { busy: false, waiting: false, background: true }
    }

    #[test]
    fn a_finished_turn_with_a_shell_still_running_keeps_working_until_it_ends() {
        let mut d = hook_turn();
        assert!(!d.observe(AgentKind::Claude, background(), 0, 2_000));
        assert!(!d.hook(HookSignal::Finished, 3_000), "the turn ended but the shell is still running");
        assert_eq!((d.state(), d.turn_started()), (AgentState::Working, Some(1_000)));
        assert!(!d.observe(AgentKind::Claude, background(), 0, 3_000 + 10 * DONE_GRACE_MS));
        assert_eq!(d.state(), AgentState::Working);
        let ended = 3_000 + 10 * DONE_GRACE_MS;
        assert!(!d.observe(AgentKind::Claude, Signals::default(), 0, ended + DONE_GRACE_MS - 1));
        assert!(d.observe(AgentKind::Claude, Signals::default(), 0, ended + DONE_GRACE_MS));
        assert_eq!((d.state(), d.since(), d.last_turn_ms()), (AgentState::Done, ended, Some(ended - 1_000)));
    }

    #[test]
    fn a_shell_shown_after_the_turn_ended_brings_the_agent_back_to_work() {
        let mut d = hook_turn();
        assert!(d.hook(HookSignal::Finished, 2_000));
        assert!(d.mark_seen());
        assert!(d.observe(AgentKind::Claude, background(), 0, 5_000));
        assert_eq!((d.state(), d.turn_started()), (AgentState::Working, Some(5_000)));
    }

    #[test]
    fn a_question_still_waits_for_you_while_a_shell_runs() {
        let mut d = hook_turn();
        let question = Signals { busy: false, waiting: true, background: true };
        assert!(d.observe(AgentKind::Claude, question, 0, 2_000));
        assert_eq!(d.state(), AgentState::Paused);
        assert!(!d.hook(HookSignal::Waiting, 2_100));
        assert!(!d.observe(AgentKind::Claude, background(), 0, 3_000), "the hold waits for the answer");
        assert_eq!(d.state(), AgentState::Paused);
    }
}
