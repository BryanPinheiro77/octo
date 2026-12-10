use std::collections::BTreeMap;

use crate::model::{AgentId, AgentKind, AgentRecord, AgentState};
use crate::usage::{self, Problem, Usage};
use crate::worktree::FileChange;

pub const FULL_PERCENT: f64 = 100.0;
pub const SCREEN_LINES: u16 = 30;
const MAX_FILES: usize = 20;
const MAX_LINE_CHARS: usize = 200;
const MAX_TASK_CHARS: usize = 8_000;
const MAX_STEM_CHARS: usize = 30;
const CONTINUATION_SUFFIX: &str = "-cont";
const REDACTED: &str = "[redacted]";
const REDACTED_KEY: &str = "[redacted private key]";
const MIN_SECRET_BODY: usize = 16;
const MIN_SLACK_BODY: usize = 10;
const AWS_KEY_BODY: usize = 16;
const TOKEN_PREFIXES: [&str; 4] = ["github_pat_", "ghp_", "gho_", "sk-"];
const SECRET_NAME_ENDINGS: [&str; 5] = ["TOKEN", "KEY", "SECRET", "PASSWORD", "PASS"];
const KEY_BEGIN: &str = "-----BEGIN ";
const KEY_END: &str = "-----END ";
const KEY_MARK: &str = "PRIVATE KEY-----";
const NO_TASK: &str = "(no task was given to it)";
const BRIEF_START: &str = "You are taking over the work of ";
const TASK_HEADER: &str = "\n\nOriginal task:\n";
const STAND_HEADER: &str = "\n\nWhere it stands:\n";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    pub kind: AgentKind,
    pub used: Option<f64>,
}

pub fn peak(usage: &Usage, now: u64) -> Option<f64> {
    let limits = usage.limits?;
    [limits.session, limits.weekly, limits.monthly]
        .into_iter()
        .flatten()
        .filter(|window| window.resets_at_ms.is_none_or(|at| at > now))
        .map(|window| window.used_percent)
        .reduce(f64::max)
}

pub fn choices(
    from: AgentKind,
    installed: &[AgentKind],
    limits: &BTreeMap<AgentKind, Usage>,
    threshold: u8,
    now: u64,
) -> Vec<Choice> {
    let mut measured: Vec<Choice> = Vec::new();
    let mut unmeasured: Vec<Choice> = Vec::new();
    for kind in AgentKind::ALL.into_iter().filter(|kind| kind.is_ai() && *kind != from && installed.contains(kind)) {
        let usage = limits.get(&kind);
        if usage::PROVIDERS.contains(&kind) && usage.is_some_and(|usage| !can_be_used(usage)) {
            continue;
        }
        match usage.and_then(|usage| peak(usage, now)) {
            Some(used) if used >= f64::from(threshold) => {}
            Some(used) => measured.push(Choice { kind, used: Some(used) }),
            None => unmeasured.push(Choice { kind, used: None }),
        }
    }
    measured.sort_by(|a, b| a.used.partial_cmp(&b.used).unwrap_or(std::cmp::Ordering::Equal));
    measured.extend(unmeasured);
    measured
}

fn can_be_used(usage: &Usage) -> bool {
    usage.is_signed_in() && !(usage.problem == Some(Problem::Expired) && usage.limits.is_none())
}

pub fn exhausted(record: &AgentRecord, state: AgentState, since_ms: u64, usage: Option<&Usage>, now: u64) -> bool {
    record.kind.is_ai()
        && record.continued_in.is_none()
        && usage.is_some_and(|usage| {
            peak(usage, now).is_some_and(|used| used >= FULL_PERCENT) && hit_the_limit(state, since_ms, usage)
        })
}

fn hit_the_limit(state: AgentState, since_ms: u64, usage: &Usage) -> bool {
    match state {
        AgentState::Working => true,
        AgentState::Done | AgentState::Paused => {
            let poll_ms = u64::try_from(usage::REFRESH_EVERY.as_millis()).unwrap_or(u64::MAX);
            usage.updated_at_ms.is_some_and(|seen| since_ms.saturating_add(poll_ms) >= seen)
        }
        _ => false,
    }
}

pub fn live_continuation(record: &AgentRecord, state_of: impl Fn(AgentId) -> Option<AgentState>) -> Option<AgentId> {
    let next = record.continued_in?;
    state_of(next).filter(|state| !matches!(state, AgentState::Exited | AgentState::Lost)).map(|_| next)
}

pub fn continuation_name(from: &str, taken: impl Fn(&str) -> bool) -> String {
    let stem: String = from.chars().take(MAX_STEM_CHARS).collect();
    let base = format!("{stem}{CONTINUATION_SUFFIX}");
    if !taken(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(|candidate| !taken(candidate)).unwrap_or(base)
}

pub struct Handoff<'a> {
    pub from_id: AgentId,
    pub from_name: &'a str,
    pub from_kind: AgentKind,
    pub task: &'a str,
    pub branch: Option<&'a str>,
    pub files: &'a [FileChange],
    pub screen: &'a str,
}

fn clipped(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

fn file_line(file: &FileChange) -> String {
    let moved = file.renamed_from.as_ref().map(|from| format!(" (from {from})")).unwrap_or_default();
    format!("- {}{moved} +{} -{}", file.path, file.insertions, file.deletions)
}

fn token_len(text: &str) -> usize {
    text.bytes().take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'-').count()
}

fn secret_len(text: &str) -> Option<usize> {
    for prefix in TOKEN_PREFIXES {
        if let Some(body) = text.strip_prefix(prefix) {
            let len = token_len(body);
            return (len >= MIN_SECRET_BODY).then_some(prefix.len() + len);
        }
    }
    let bytes = text.as_bytes();
    if text.starts_with("xox")
        && bytes.get(3).is_some_and(|kind| b"baprs".contains(kind))
        && bytes.get(4) == Some(&b'-')
    {
        let len = token_len(&text[5..]);
        return (len >= MIN_SLACK_BODY).then_some(5 + len);
    }
    if let Some(body) = text.strip_prefix("AKIA") {
        let key = body.as_bytes().get(..AWS_KEY_BODY)?;
        return key.iter().all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase()).then_some(4 + AWS_KEY_BODY);
    }
    None
}

fn mask_tokens(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut skip_to = 0;
    let mut previous: Option<char> = None;
    for (at, ch) in line.char_indices() {
        if at < skip_to {
            continue;
        }
        let boundary = previous.is_none_or(|before| !before.is_alphanumeric());
        match secret_len(&line[at..]).filter(|_| boundary) {
            Some(len) => {
                out.push_str(REDACTED);
                skip_to = at + len;
                previous = Some(']');
            }
            None => {
                out.push(ch);
                previous = Some(ch);
            }
        }
    }
    out
}

fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    SECRET_NAME_ENDINGS.iter().any(|ending| name.ends_with(ending))
}

fn mask_assignments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(equals) = rest.find('=') {
        let (before, after) = (&rest[..equals], &rest[equals + 1..]);
        let name_len = before.bytes().rev().take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_').count();
        let value_len = after.find(char::is_whitespace).unwrap_or(after.len());
        out.push_str(before);
        out.push('=');
        if is_secret_name(&before[before.len() - name_len..]) && value_len > 0 {
            out.push_str(REDACTED);
        } else {
            out.push_str(&after[..value_len]);
        }
        rest = &after[value_len..];
    }
    out.push_str(rest);
    out
}

fn mask_line(line: &str) -> String {
    mask_assignments(&mask_tokens(line))
}

fn is_key_begin(line: &str) -> bool {
    line.contains(KEY_BEGIN) && line.contains(KEY_MARK)
}

fn is_key_end(line: &str) -> bool {
    line.contains(KEY_END) && line.contains(KEY_MARK)
}

pub(crate) fn mask_secrets(lines: &[&str]) -> Vec<String> {
    let mut masked: Vec<String> = Vec::with_capacity(lines.len());
    let mut inside = false;
    for line in lines {
        if inside {
            inside = !is_key_end(line);
        } else if is_key_end(line) {
            masked.iter_mut().for_each(|earlier| *earlier = REDACTED_KEY.to_string());
            masked.push(REDACTED_KEY.to_string());
        } else if is_key_begin(line) {
            inside = true;
            masked.push(REDACTED_KEY.to_string());
        } else {
            masked.push(mask_line(line));
        }
    }
    masked
}

fn screen_tail(screen: &str) -> Vec<String> {
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|line| !line.is_empty()).unwrap_or(lines.len());
    let last = lines.iter().rposition(|line| !line.is_empty()).map_or(first, |at| at + 1);
    mask_secrets(&lines[first..last]).iter().map(|line| clipped(line, MAX_LINE_CHARS)).collect()
}

pub fn original_task(task: &str) -> &str {
    let task = task.trim();
    if !task.starts_with(BRIEF_START) {
        return task;
    }
    let Some((_, rest)) = task.split_once(TASK_HEADER) else { return task };
    let Some(end) = rest.rfind(STAND_HEADER) else { return task };
    match rest[..end].trim() {
        NO_TASK => "",
        original => original_task(original),
    }
}

pub fn brief(handoff: &Handoff) -> String {
    let task = handoff.task.trim();
    let task = if task.is_empty() { NO_TASK.to_string() } else { clipped(task, MAX_TASK_CHARS) };
    let mut text = format!(
        "You are taking over the work of {} {} (#{}), which is running out of its plan. Continue in this same folder, from where it stopped.\n\nOriginal task:\n{task}\n\nWhere it stands:\n",
        handoff.from_kind.label(),
        handoff.from_name,
        handoff.from_id,
    );
    if let Some(branch) = handoff.branch {
        text.push_str(&format!("- Branch: {branch}\n"));
    }
    if handoff.files.is_empty() {
        text.push_str("- No file has changed yet.\n");
    } else {
        text.push_str(&format!("- Changed files ({}):\n", handoff.files.len()));
        for file in handoff.files.iter().take(MAX_FILES) {
            text.push_str(&format!("  {}\n", file_line(file)));
        }
        if handoff.files.len() > MAX_FILES {
            text.push_str(&format!("  and {} more\n", handoff.files.len() - MAX_FILES));
        }
    }
    let tail = screen_tail(handoff.screen);
    if !tail.is_empty() {
        text.push_str("\nLast lines of its terminal:\n");
        for line in tail {
            text.push_str(&format!("  {line}\n"));
        }
    }
    text.push_str(
        "\nLook at the changes with git before building on them, finish what is left of the task and do not redo what is already done.",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Limits, Window};

    const NOW: u64 = 1_000_000;

    fn window(used: f64) -> Window {
        Window { used_percent: used, resets_at_ms: Some(NOW + 3_600_000) }
    }

    fn measured(session: f64) -> Usage {
        let mut usage = Usage::default();
        usage.apply(Ok(Limits { session: Some(window(session)), ..Limits::default() }), NOW);
        usage
    }

    fn kinds(found: &[Choice]) -> Vec<AgentKind> {
        found.iter().map(|choice| choice.kind).collect()
    }

    const INSTALLED: [AgentKind; 5] =
        [AgentKind::Claude, AgentKind::Codex, AgentKind::Kimi, AgentKind::Qwen, AgentKind::Terminal];

    #[test]
    fn the_peak_is_the_fullest_window_that_has_not_reset() {
        let mut usage = Usage::default();
        let limits = Limits {
            session: Some(window(40.0)),
            weekly: Some(window(86.0)),
            monthly: Some(Window { used_percent: 99.0, resets_at_ms: Some(NOW - 1) }),
            credits: None,
        };
        usage.apply(Ok(limits), NOW);
        assert_eq!(peak(&usage, NOW), Some(86.0), "a window that already reset is stale");
        assert_eq!(peak(&Usage::default(), NOW), None);
    }

    #[test]
    fn agents_with_room_come_first_the_emptiest_first_and_those_without_usage_after() {
        let limits = BTreeMap::from([(AgentKind::Claude, measured(10.0)), (AgentKind::Codex, measured(30.0))]);
        let found = choices(AgentKind::Kimi, &INSTALLED, &limits, 80, NOW);
        assert_eq!(kinds(&found), [AgentKind::Claude, AgentKind::Codex, AgentKind::Qwen]);
        assert_eq!(found[0].used, Some(10.0));
        assert_eq!(found[2].used, None, "Qwen has no usage to check, so it comes last");
        let busier = BTreeMap::from([(AgentKind::Claude, measured(60.0)), (AgentKind::Codex, measured(30.0))]);
        assert_eq!(
            kinds(&choices(AgentKind::Kimi, &INSTALLED, &busier, 80, NOW)),
            [AgentKind::Codex, AgentKind::Claude, AgentKind::Qwen]
        );
    }

    #[test]
    fn an_agent_over_the_threshold_signed_out_or_expired_is_not_offered() {
        let mut expired = Usage::default();
        expired.apply(Err(Problem::Expired), NOW);
        let mut signed_out = Usage::default();
        signed_out.apply(Err(Problem::SignedOut), NOW);
        let limits = BTreeMap::from([
            (AgentKind::Claude, measured(80.0)),
            (AgentKind::Codex, expired),
            (AgentKind::Kimi, signed_out),
        ]);
        let found = choices(AgentKind::Qwen, &INSTALLED, &limits, 80, NOW);
        assert!(found.is_empty(), "{found:?}");
        let api_key = BTreeMap::from([(AgentKind::Codex, {
            let mut usage = Usage::default();
            usage.apply(Err(Problem::ApiKey), NOW);
            usage
        })]);
        assert_eq!(
            kinds(&choices(AgentKind::Qwen, &INSTALLED, &api_key, 80, NOW)),
            [AgentKind::Claude, AgentKind::Codex, AgentKind::Kimi]
        );
    }

    #[test]
    fn the_original_task_is_read_back_from_a_brief_even_after_two_handoffs() {
        let first = brief(&Handoff {
            from_id: 1,
            from_name: "a",
            from_kind: AgentKind::Claude,
            task: "Fix the login\nand its tests",
            branch: Some("octo/a"),
            files: &[],
            screen: "line one\n\nWhere it stands:",
        });
        assert_eq!(original_task(&first), "Fix the login\nand its tests");
        let second = brief(&Handoff {
            from_id: 2,
            from_name: "a-cont",
            from_kind: AgentKind::Codex,
            task: &first,
            branch: None,
            files: &[],
            screen: "",
        });
        assert_eq!(original_task(&second), "Fix the login\nand its tests");
        assert_eq!(original_task("  plain task  "), "plain task");
        let empty = brief(&Handoff {
            from_id: 3,
            from_name: "b",
            from_kind: AgentKind::Claude,
            task: " ",
            branch: None,
            files: &[],
            screen: "",
        });
        assert_eq!(original_task(&empty), "");
    }

    #[test]
    fn the_agent_itself_terminals_and_what_is_not_installed_are_never_offered() {
        let found = choices(AgentKind::Claude, &INSTALLED, &BTreeMap::new(), 80, NOW);
        assert!(!kinds(&found).contains(&AgentKind::Claude));
        assert!(!kinds(&found).contains(&AgentKind::Terminal));
        assert!(!kinds(&found).contains(&AgentKind::Grok));
    }

    fn record(kind: AgentKind) -> AgentRecord {
        AgentRecord {
            id: 4,
            session: "default".into(),
            name: "fix-login".into(),
            kind,
            cwd: "/work".into(),
            task: "fix the login".into(),
            created_at_ms: 1,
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
        }
    }

    #[test]
    fn only_a_working_agent_whose_plan_is_full_and_that_was_not_continued_is_exhausted() {
        let full = measured(100.0);
        assert!(exhausted(&record(AgentKind::Claude), AgentState::Working, 0, Some(&full), NOW));
        assert!(!exhausted(&record(AgentKind::Claude), AgentState::Working, 0, Some(&measured(99.0)), NOW));
        assert!(!exhausted(&record(AgentKind::Claude), AgentState::Idle, 0, Some(&full), NOW));
        assert!(!exhausted(&record(AgentKind::Claude), AgentState::Working, 0, None, NOW));
        assert!(!exhausted(&record(AgentKind::Terminal), AgentState::Working, 0, Some(&full), NOW));
        let continued = AgentRecord { continued_in: Some(9), ..record(AgentKind::Claude) };
        assert!(!exhausted(&continued, AgentState::Working, 0, Some(&full), NOW), "one handoff per agent");
    }

    #[test]
    fn an_agent_that_ended_its_turn_when_the_plan_filled_up_is_exhausted_but_one_idle_for_long_is_not() {
        let full = measured(100.0);
        let poll = u64::try_from(usage::REFRESH_EVERY.as_millis()).unwrap();
        let claude = record(AgentKind::Claude);
        for state in [AgentState::Done, AgentState::Paused] {
            assert!(exhausted(&claude, state, NOW - 5_000, Some(&full), NOW), "ended just before the poll saw 100%");
            assert!(exhausted(&claude, state, NOW + 5_000, Some(&full), NOW), "ended after the poll");
            assert!(exhausted(&claude, state, NOW - poll, Some(&full), NOW), "within one poll interval");
            assert!(
                !exhausted(&claude, state, NOW - poll - 1, Some(&full), NOW),
                "finished long before the plan filled"
            );
        }
        assert!(!exhausted(&claude, AgentState::Exited, NOW, Some(&full), NOW));
        assert!(!exhausted(&claude, AgentState::Lost, NOW, Some(&full), NOW));
        assert!(!exhausted(&claude, AgentState::Done, NOW, Some(&measured(99.0)), NOW));
        assert!(!exhausted(&claude, AgentState::Done, NOW, Some(&Usage::default()), NOW));
    }

    #[test]
    fn a_continuation_is_live_until_it_stops_or_goes_away() {
        let old = AgentRecord { continued_in: Some(9), ..record(AgentKind::Claude) };
        assert_eq!(live_continuation(&old, |_| Some(AgentState::Working)), Some(9));
        assert_eq!(live_continuation(&old, |_| Some(AgentState::Done)), Some(9));
        assert_eq!(live_continuation(&old, |_| Some(AgentState::Exited)), None);
        assert_eq!(live_continuation(&old, |_| Some(AgentState::Lost)), None);
        assert_eq!(live_continuation(&old, |_| None), None, "the continuation was removed");
        assert_eq!(live_continuation(&record(AgentKind::Claude), |_| Some(AgentState::Working)), None);
    }

    #[test]
    fn the_continuation_is_named_after_the_agent_it_continues() {
        assert_eq!(continuation_name("fix-login", |_| false), "fix-login-cont");
        assert_eq!(continuation_name("fix-login", |name| name == "fix-login-cont"), "fix-login-cont-2");
        let taken = ["fix-login-cont", "fix-login-cont-2"];
        assert_eq!(continuation_name("fix-login", |name| taken.contains(&name)), "fix-login-cont-3");
        let long = "x".repeat(60);
        assert!(continuation_name(&long, |_| false).chars().count() <= crate::model::MAX_AGENT_NAME_LEN);
        assert!(crate::model::validate_agent_name(&continuation_name(&long, |_| false)).is_ok());
    }

    fn tail(screen: &str) -> String {
        screen_tail(screen).join("\n")
    }

    #[test]
    fn known_secrets_in_the_terminal_never_reach_the_handoff() {
        let github = "ghp_QAFAKESECRET0123456789";
        let aws = "AKIAABCDEFGHIJKLMNOP";
        let cases = [
            format!("token {github} done"),
            "oauth gho_QAFAKESECRET0123456789 x".to_string(),
            "pat github_pat_11ABCDEFG0123456789_abcdefghij ok".to_string(),
            "key sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUV end".to_string(),
            "key sk-proj1234567890abcdefgh end".to_string(),
            format!("aws {aws} end"),
            "slack xoxb-123456789012-abcdef end".to_string(),
        ];
        for case in cases {
            let masked = tail(&case);
            assert!(masked.contains(REDACTED), "{case} -> {masked}");
            for secret in [github, aws, "ghp_", "gho_", "github_pat_11", "sk-ant-api03", "sk-proj1", "xoxb-1234"] {
                assert!(!masked.contains(secret), "{secret} survived in {masked}");
            }
        }
        assert_eq!(tail("a ghp_QAFAKESECRET0123456789 b"), "a [redacted] b");
    }

    #[test]
    fn the_value_of_a_secret_looking_name_is_hidden_and_the_name_stays() {
        assert_eq!(tail("GITHUB_TOKEN=abc123"), "GITHUB_TOKEN=[redacted]");
        assert_eq!(tail("export db_password=hunter2 next"), "export db_password=[redacted] next");
        assert_eq!(tail("API_KEY=x SECRET=y PASS=z"), "API_KEY=[redacted] SECRET=[redacted] PASS=[redacted]");
        assert_eq!(tail("GITHUB_TOKEN=ghp_QAFAKESECRET0123456789"), "GITHUB_TOKEN=[redacted]");
        assert_eq!(tail("NAME=value PATH=/usr/bin"), "NAME=value PATH=/usr/bin");
        assert_eq!(tail("KEY="), "KEY=");
    }

    #[test]
    fn ordinary_text_with_look_alike_words_is_left_alone() {
        let text = "task-list disk-usage-report-for-the-day risk-management-plan-v2 AKIA short";
        assert_eq!(tail(text), text);
        assert_eq!(tail("sk-short"), "sk-short");
    }

    #[test]
    fn a_private_key_block_is_replaced_whole() {
        let screen = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEabc\ndefGHI\n-----END RSA PRIVATE KEY-----\nafter";
        assert_eq!(tail(screen), "before\n[redacted private key]\nafter");
        let cut_at_the_start = "MIIEabc\ndefGHI\n-----END OPENSSH PRIVATE KEY-----\nafter";
        assert_eq!(
            tail(cut_at_the_start),
            "[redacted private key]\n[redacted private key]\n[redacted private key]\nafter"
        );
        let cut_at_the_end = "before\n-----BEGIN PRIVATE KEY-----\nMIIEabc";
        assert_eq!(tail(cut_at_the_end), "before\n[redacted private key]");
    }

    #[test]
    fn the_brief_built_from_a_screen_with_a_secret_does_not_carry_it() {
        let text = brief(&Handoff {
            from_id: 1,
            from_name: "old",
            from_kind: AgentKind::Claude,
            task: "fix",
            branch: None,
            files: &[],
            screen: "GITHUB_TOKEN=ghp_QAFAKESECRET0123456789\nAWS_SECRET_ACCESS_KEY=abc",
        });
        assert!(!text.contains("QAFAKESECRET") && !text.contains("=abc"), "{text}");
        assert!(text.contains("GITHUB_TOKEN=[redacted]"));
    }

    fn file(path: &str, insertions: usize, deletions: usize) -> FileChange {
        FileChange { path: path.into(), renamed_from: None, insertions, deletions }
    }

    #[test]
    fn the_handoff_carries_the_task_the_branch_the_changes_and_the_end_of_the_terminal() {
        let files =
            [file("src/login.rs", 12, 3), FileChange { renamed_from: Some("old.rs".into()), ..file("new.rs", 0, 0) }];
        let text = brief(&Handoff {
            from_id: 4,
            from_name: "fix-login",
            from_kind: AgentKind::Claude,
            task: "  fix the login  ",
            branch: Some("orkai/fix-login"),
            files: &files,
            screen: "\n\n> running tests   \nFAILED login_test\n\n\n",
        });
        assert!(text.starts_with("You are taking over the work of claude fix-login (#4)"), "{text}");
        assert!(text.contains("Original task:\nfix the login\n"));
        assert!(text.contains("- Branch: orkai/fix-login\n"));
        assert!(text.contains("- Changed files (2):\n  - src/login.rs +12 -3\n  - new.rs (from old.rs) +0 -0\n"));
        assert!(text.contains("Last lines of its terminal:\n  > running tests\n  FAILED login_test\n"));
        assert!(text.ends_with("do not redo what is already done."));
    }

    #[test]
    fn a_handoff_without_changes_branch_or_screen_says_so_and_a_long_one_is_bounded() {
        let bare = brief(&Handoff {
            from_id: 1,
            from_name: "a",
            from_kind: AgentKind::Codex,
            task: " ",
            branch: None,
            files: &[],
            screen: "",
        });
        assert!(bare.contains("(no task was given to it)"));
        assert!(bare.contains("- No file has changed yet."));
        assert!(!bare.contains("Branch:") && !bare.contains("Last lines"));
        let many: Vec<FileChange> = (0..50).map(|n| file(&format!("f{n}.rs"), 1, 1)).collect();
        let long = "x".repeat(20_000);
        let screen = format!("{long}\n");
        let big = brief(&Handoff {
            from_id: 1,
            from_name: "a",
            from_kind: AgentKind::Codex,
            task: &long,
            branch: None,
            files: &many,
            screen: &screen,
        });
        assert!(big.contains("  and 30 more\n"));
        assert!(big.chars().count() < MAX_TASK_CHARS + 3_000, "{}", big.chars().count());
    }
}
