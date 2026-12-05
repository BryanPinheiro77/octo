use std::collections::BTreeMap;

use crate::model::{AgentId, AgentKind, AgentRecord, AgentState};
use crate::usage::{self, Problem, Usage};
use crate::worktree::FileChange;

pub const FULL_PERCENT: f64 = 100.0;
pub const SCREEN_LINES: u16 = 30;
const MAX_FILES: usize = 20;
const MAX_LINE_CHARS: usize = 200;
const MAX_TASK_CHARS: usize = 8_000;
const NO_TASK: &str = "(no task was given to it)";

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

pub fn exhausted(record: &AgentRecord, state: AgentState, usage: Option<&Usage>, now: u64) -> bool {
    record.kind.is_ai()
        && record.continued_in.is_none()
        && state == AgentState::Working
        && usage.and_then(|usage| peak(usage, now)).is_some_and(|used| used >= FULL_PERCENT)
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

fn screen_tail(screen: &str) -> Vec<String> {
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|line| !line.is_empty()).unwrap_or(lines.len());
    let last = lines.iter().rposition(|line| !line.is_empty()).map_or(first, |at| at + 1);
    lines[first..last].iter().map(|line| clipped(line, MAX_LINE_CHARS)).collect()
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
        }
    }

    #[test]
    fn only_a_working_agent_whose_plan_is_full_and_that_was_not_continued_is_exhausted() {
        let full = measured(100.0);
        assert!(exhausted(&record(AgentKind::Claude), AgentState::Working, Some(&full), NOW));
        assert!(!exhausted(&record(AgentKind::Claude), AgentState::Working, Some(&measured(99.0)), NOW));
        assert!(!exhausted(&record(AgentKind::Claude), AgentState::Idle, Some(&full), NOW));
        assert!(!exhausted(&record(AgentKind::Claude), AgentState::Working, None, NOW));
        assert!(!exhausted(&record(AgentKind::Terminal), AgentState::Working, Some(&full), NOW));
        let continued = AgentRecord { continued_in: Some(9), ..record(AgentKind::Claude) };
        assert!(!exhausted(&continued, AgentState::Working, Some(&full), NOW), "one handoff per agent");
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
