use std::fmt;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::launch;
use crate::model::{AgentRecord, PullRequest, Worktree};
use crate::worktree::FileChange;

pub const CHECKS_EVERY: Duration = Duration::from_secs(60);
pub const MAX_POLLED: usize = 20;
pub const MAX_FAILING_NAMES: usize = 10;
pub const MAX_TITLE_CHARS: usize = 100;
pub const MAX_BODY_FILES: usize = 30;
pub const MAX_TASK_CHARS: usize = 4_000;
const QUICK: Duration = Duration::from_secs(30);
const SLOW: Duration = Duration::from_secs(120);
const MAX_OUTPUT_BYTES: u64 = 1024 * 1024;
const WAIT_STEP: Duration = Duration::from_millis(25);
const PREFERRED_REMOTE: &str = "origin";
const NO_PULL_REQUEST: &str = "no pull requests found";
const ALREADY_EXISTS: &str = "already exists";
const NOT_LOGGED_IN: [&str; 2] = ["not logged", "gh auth login"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Git,
    Gh,
}

impl Tool {
    fn program(self) -> &'static str {
        match self {
            Tool::Git => "git",
            Tool::Gh => "gh",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    fn text(&self) -> String {
        format!("{}\n{}", self.stdout, self.stderr)
    }

    fn problem(&self) -> String {
        let text = self.text();
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        lines
            .iter()
            .find(|line| line.starts_with("fatal:") || line.starts_with("error:") || line.starts_with("GraphQL:"))
            .or_else(|| lines.iter().find(|line| !line.starts_with("warning:") && !line.starts_with("hint:")))
            .map_or_else(|| "the command failed".to_string(), |line| line.to_string())
    }
}

pub trait Runner: Send + Sync {
    fn run(&self, tool: Tool, dir: &Path, args: &[&str], timeout: Duration) -> io::Result<Output>;
}

pub struct System;

fn drained(stream: Option<impl Read + Send + 'static>) -> mpsc::Receiver<String> {
    let (sender, received) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        if let Some(stream) = stream {
            let _ = Read::read_to_string(&mut stream.take(MAX_OUTPUT_BYTES), &mut text);
        }
        let _ = sender.send(text);
    });
    received
}

impl Runner for System {
    fn run(&self, tool: Tool, dir: &Path, args: &[&str], timeout: Duration) -> io::Result<Output> {
        let program = which::which(tool.program()).map_err(|_| {
            io::Error::new(io::ErrorKind::NotFound, format!("{} was not found in PATH", tool.program()))
        })?;
        let mut command = Command::new(program);
        launch::without_console(&mut command)
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let stdout = drained(child.stdout.take());
        let stderr = drained(child.stderr.take());
        let deadline = Instant::now() + timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                launch::kill_process_tree(child.id());
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{} did not finish in time", tool.program()),
                ));
            }
            thread::sleep(WAIT_STEP);
        };
        Ok(Output {
            success: status.success(),
            stdout: stdout.recv_timeout(QUICK).unwrap_or_default(),
            stderr: stderr.recv_timeout(QUICK).unwrap_or_default(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    Missing,
    SignedOut,
    Failed(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::Missing => out.write_str(
                "the GitHub CLI (gh) is not installed; install it from https://cli.github.com and run `gh auth login`",
            ),
            Problem::SignedOut => out.write_str("the GitHub CLI is not logged in; run `gh auth login` in a terminal"),
            Problem::Failed(text) => out.write_str(text),
        }
    }
}

fn started(result: io::Result<Output>, tool: Tool) -> Result<Output, Problem> {
    result.map_err(|err| match (tool, err.kind()) {
        (Tool::Gh, io::ErrorKind::NotFound) => Problem::Missing,
        _ => Problem::Failed(err.to_string()),
    })
}

fn gh(runner: &dyn Runner, dir: &Path, args: &[&str], timeout: Duration) -> Result<Output, Problem> {
    started(runner.run(Tool::Gh, dir, args, timeout), Tool::Gh)
}

fn git(runner: &dyn Runner, dir: &Path, args: &[&str], timeout: Duration) -> Result<Output, Problem> {
    let output = started(runner.run(Tool::Git, dir, args, timeout), Tool::Git)?;
    if output.success { Ok(output) } else { Err(Problem::Failed(output.problem())) }
}

pub fn ready(runner: &dyn Runner, dir: &Path) -> Result<(), Problem> {
    let output = gh(runner, dir, &["auth", "status"], QUICK)?;
    if output.success {
        return Ok(());
    }
    let text = output.text().to_lowercase();
    if NOT_LOGGED_IN.iter().any(|sign| text.contains(sign)) {
        Err(Problem::SignedOut)
    } else {
        Err(Problem::Failed(output.problem()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Pending,
    Passing,
    Failing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub number: u64,
    pub state: PrState,
    pub checks: Option<CheckState>,
    pub failing: Vec<String>,
}

#[derive(Deserialize)]
struct RawView {
    #[serde(default)]
    number: u64,
    #[serde(default)]
    url: String,
    #[serde(default)]
    state: String,
    #[serde(default, rename = "statusCheckRollup")]
    rollup: Option<Vec<RawCheck>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawCheck {
    name: Option<String>,
    context: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    state: Option<String>,
}

enum Verdict {
    Pass,
    Pending,
    Fail,
}

impl RawCheck {
    fn label(&self) -> String {
        self.name.clone().or_else(|| self.context.clone()).filter(|name| !name.is_empty()).unwrap_or_default()
    }

    fn verdict(&self) -> Verdict {
        let upper = |value: &Option<String>| value.as_deref().unwrap_or_default().to_uppercase();
        let (status, conclusion, state) = (upper(&self.status), upper(&self.conclusion), upper(&self.state));
        if !status.is_empty() {
            if status != "COMPLETED" {
                return Verdict::Pending;
            }
            return match conclusion.as_str() {
                "SUCCESS" | "NEUTRAL" | "SKIPPED" => Verdict::Pass,
                "" => Verdict::Pending,
                _ => Verdict::Fail,
            };
        }
        match state.as_str() {
            "FAILURE" | "ERROR" => Verdict::Fail,
            "PENDING" | "EXPECTED" | "" => Verdict::Pending,
            _ => Verdict::Pass,
        }
    }
}

fn pr_state(text: &str) -> PrState {
    match text.to_uppercase().as_str() {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ => PrState::Open,
    }
}

pub fn parse_view(json: &str) -> Option<(PullRequest, PrState)> {
    let raw: RawView = serde_json::from_str(json.trim()).ok()?;
    (raw.number > 0 && !raw.url.is_empty())
        .then(|| (PullRequest { number: raw.number, url: raw.url }, pr_state(&raw.state)))
}

pub fn parse_status(number: u64, json: &str) -> Option<Status> {
    let raw: RawView = serde_json::from_str(json.trim()).ok()?;
    let verdicts: Vec<(Verdict, String)> =
        raw.rollup.unwrap_or_default().iter().map(|check| (check.verdict(), check.label())).collect();
    let mut failing: Vec<String> = Vec::new();
    for (_, name) in verdicts.iter().filter(|(verdict, _)| matches!(verdict, Verdict::Fail)) {
        if !name.is_empty() && !failing.contains(name) && failing.len() < MAX_FAILING_NAMES {
            failing.push(name.clone());
        }
    }
    let any = |wanted: fn(&Verdict) -> bool| verdicts.iter().any(|(verdict, _)| wanted(verdict));
    let checks = if verdicts.is_empty() {
        None
    } else if any(|verdict| matches!(verdict, Verdict::Fail)) {
        Some(CheckState::Failing)
    } else if any(|verdict| matches!(verdict, Verdict::Pending)) {
        Some(CheckState::Pending)
    } else {
        Some(CheckState::Passing)
    };
    Some(Status { number, state: pr_state(&raw.state), checks, failing })
}

pub fn status(runner: &dyn Runner, dir: &Path, number: u64) -> Result<Status, Problem> {
    let number_text = number.to_string();
    let output = gh(runner, dir, &["pr", "view", &number_text, "--json", "state,statusCheckRollup"], QUICK)?;
    if !output.success {
        return Err(Problem::Failed(output.problem()));
    }
    parse_status(number, &output.stdout)
        .ok_or_else(|| Problem::Failed("could not read the checks of the pull request".into()))
}

pub fn has_pending(runner: &dyn Runner, dir: &Path) -> Result<bool, Problem> {
    Ok(!git(runner, dir, &["status", "--porcelain"], QUICK)?.stdout.trim().is_empty())
}

fn existing(runner: &dyn Runner, dir: &Path, branch: &str) -> Result<Option<PullRequest>, Problem> {
    let output = gh(runner, dir, &["pr", "view", branch, "--json", "number,url,state"], QUICK)?;
    if !output.success {
        if output.text().to_lowercase().contains(NO_PULL_REQUEST) {
            return Ok(None);
        }
        return Err(Problem::Failed(output.problem()));
    }
    Ok(parse_view(&output.stdout).filter(|(_, state)| *state == PrState::Open).map(|(pr, _)| pr))
}

pub fn needs_commit(runner: &dyn Runner, worktree: &Worktree) -> Result<bool, Problem> {
    let dir = worktree.path.as_path();
    ready(runner, dir)?;
    if existing(runner, dir, &worktree.branch)?.is_some() {
        return Ok(false);
    }
    has_pending(runner, dir)
}

fn remote_of(runner: &dyn Runner, dir: &Path) -> Result<String, Problem> {
    let listed = git(runner, dir, &["remote"], QUICK)?.stdout;
    let remotes: Vec<&str> = listed.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    remotes
        .iter()
        .find(|name| **name == PREFERRED_REMOTE)
        .or_else(|| remotes.first())
        .map(|name| name.to_string())
        .ok_or_else(|| Problem::Failed("this repository has no remote to push the branch to".into()))
}

fn base_of(runner: &dyn Runner, worktree: &Worktree) -> Option<String> {
    if let Some(base) = worktree.base_branch.clone() {
        return Some(base);
    }
    let output = runner.run(Tool::Git, &worktree.repo, &["symbolic-ref", "--short", "-q", "HEAD"], QUICK).ok()?;
    let branch = output.stdout.trim().to_string();
    (output.success && !branch.is_empty()).then_some(branch)
}

pub fn number_of(url: &str) -> Option<u64> {
    let (_, tail) = url.trim().rsplit_once("/pull/")?;
    tail.split(['/', '?', '#']).next()?.parse().ok()
}

fn created(output: &Output) -> Option<PullRequest> {
    let url = output.stdout.lines().map(str::trim).rev().find(|line| line.starts_with("http"))?;
    Some(PullRequest { number: number_of(url)?, url: url.to_string() })
}

#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub commit: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub pr: PullRequest,
    pub created: bool,
}

pub fn open(runner: &dyn Runner, worktree: &Worktree, request: &Request) -> Result<Opened, Problem> {
    let dir = worktree.path.as_path();
    let branch = worktree.branch.as_str();
    ready(runner, dir)?;
    if let Some(pr) = existing(runner, dir, branch)? {
        return Ok(Opened { pr, created: false });
    }
    if let Some(message) = request.commit
        && has_pending(runner, dir)?
    {
        git(runner, dir, &["add", "-A"], QUICK)?;
        git(runner, dir, &["commit", "-m", message], SLOW)?;
    }
    let remote = remote_of(runner, dir)?;
    git(runner, dir, &["push", "-u", &remote, branch], SLOW)?;
    let base = base_of(runner, worktree);
    let mut args = vec!["pr", "create", "--head", branch, "--title", request.title, "--body", request.body];
    if let Some(base) = base.as_deref() {
        args.extend(["--base", base]);
    }
    let output = gh(runner, dir, &args, SLOW)?;
    if output.success {
        return created(&output)
            .map(|pr| Opened { pr, created: true })
            .ok_or_else(|| Problem::Failed("gh did not say where the pull request is".into()));
    }
    if output.text().to_lowercase().contains(ALREADY_EXISTS)
        && let Some(pr) = existing(runner, dir, branch)?
    {
        return Ok(Opened { pr, created: false });
    }
    Err(Problem::Failed(output.problem()))
}

fn first_line(text: &str) -> &str {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default()
}

pub fn title(record: &AgentRecord) -> String {
    let line: String = first_line(&record.task).chars().take(MAX_TITLE_CHARS).collect();
    if line.is_empty() { record.name.clone() } else { line }
}

pub fn body(task: &str, files: &[FileChange]) -> String {
    let mut out = String::new();
    let task: String = task.trim().chars().take(MAX_TASK_CHARS).collect();
    if !task.is_empty() {
        out.push_str("## Task\n\n");
        out.push_str(&task);
        out.push_str("\n\n");
    }
    if files.is_empty() {
        return out.trim_end().to_string();
    }
    out.push_str("## Changed files\n\n");
    for file in files.iter().take(MAX_BODY_FILES) {
        out.push_str(&format!("- `{}` (+{} -{})\n", file.path, file.insertions, file.deletions));
    }
    if files.len() > MAX_BODY_FILES {
        out.push_str(&format!("- and {} more files\n", files.len() - MAX_BODY_FILES));
    }
    out.push_str("\nOpened from Octo.");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex;

    struct Fake {
        script: Mutex<VecDeque<io::Result<Output>>>,
        calls: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new(script: Vec<io::Result<Output>>) -> Self {
            Self { script: Mutex::new(script.into()), calls: Mutex::new(Vec::new()) }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Runner for Fake {
        fn run(&self, tool: Tool, _dir: &Path, args: &[&str], _timeout: Duration) -> io::Result<Output> {
            self.calls.lock().unwrap().push(format!("{} {}", tool.program(), args.join(" ")));
            self.script.lock().unwrap().pop_front().expect("an unexpected command")
        }
    }

    fn ok(stdout: &str) -> io::Result<Output> {
        Ok(Output { success: true, stdout: stdout.into(), stderr: String::new() })
    }

    fn fails(stderr: &str) -> io::Result<Output> {
        Ok(Output { success: false, stdout: String::new(), stderr: stderr.into() })
    }

    fn missing() -> io::Result<Output> {
        Err(io::Error::new(io::ErrorKind::NotFound, "gh was not found in PATH"))
    }

    fn tree() -> Worktree {
        Worktree {
            repo: PathBuf::from("/repo"),
            path: PathBuf::from("/wt/1"),
            branch: "octo/fix-login".into(),
            base: "abc".into(),
            source: PathBuf::from("/repo"),
            base_branch: Some("main".into()),
        }
    }

    const URL: &str = "https://github.com/acme/app/pull/42";

    fn request(commit: Option<&str>) -> Request<'_> {
        Request { title: "Fix login", body: "the body", commit }
    }

    #[test]
    fn a_pull_request_is_pushed_and_opened_against_the_branch_the_worktree_came_from() {
        let fake = Fake::new(vec![
            ok("Logged in"),
            fails("no pull requests found for branch \"octo/fix-login\""),
            ok("origin\nfork\n"),
            ok(""),
            ok(&format!("Creating pull request\n{URL}\n")),
        ]);
        let opened = open(&fake, &tree(), &request(None)).unwrap();
        assert_eq!(opened, Opened { pr: PullRequest { number: 42, url: URL.into() }, created: true });
        assert_eq!(
            fake.calls(),
            [
                "gh auth status",
                "gh pr view octo/fix-login --json number,url,state",
                "git remote",
                "git push -u origin octo/fix-login",
                "gh pr create --head octo/fix-login --title Fix login --body the body --base main",
            ]
        );
    }

    #[test]
    fn pending_changes_are_committed_first_only_when_a_message_is_given_and_something_is_pending() {
        let fake = Fake::new(vec![
            ok(""),
            fails("no pull requests found"),
            ok(" M src/a.rs\n"),
            ok(""),
            ok(""),
            ok("origin"),
            ok(""),
            ok(URL),
        ]);
        open(&fake, &tree(), &request(Some("Fix login"))).unwrap();
        let calls = fake.calls();
        assert_eq!(&calls[2..5], ["git status --porcelain", "git add -A", "git commit -m Fix login"]);

        let clean = Fake::new(vec![ok(""), fails("no pull requests found"), ok(""), ok("origin"), ok(""), ok(URL)]);
        open(&clean, &tree(), &request(Some("Fix login"))).unwrap();
        assert!(!clean.calls().iter().any(|call| call.starts_with("git commit")), "{:?}", clean.calls());

        let skipped = Fake::new(vec![ok(""), fails("no pull requests found"), ok("origin"), ok(""), ok(URL)]);
        open(&skipped, &tree(), &request(None)).unwrap();
        assert!(!skipped.calls().iter().any(|call| call.starts_with("git status")), "{:?}", skipped.calls());
    }

    #[test]
    fn a_branch_that_already_has_an_open_pull_request_is_only_linked() {
        let json = format!(r#"{{"number":7,"url":"{URL}","state":"OPEN"}}"#);
        let fake = Fake::new(vec![ok(""), ok(&json)]);
        let opened = open(&fake, &tree(), &request(Some("msg"))).unwrap();
        assert_eq!(opened, Opened { pr: PullRequest { number: 7, url: URL.into() }, created: false });
        assert_eq!(fake.calls().len(), 2, "nothing is committed, pushed or created");

        let closed = format!(r#"{{"number":7,"url":"{URL}","state":"CLOSED"}}"#);
        let fake = Fake::new(vec![ok(""), ok(&closed), ok("origin"), ok(""), ok(URL)]);
        assert!(open(&fake, &tree(), &request(None)).unwrap().created, "a closed one does not stop a new one");
    }

    #[test]
    fn a_race_with_another_creator_ends_up_linking_the_pull_request_that_won() {
        let json = format!(r#"{{"number":9,"url":"{URL}","state":"OPEN"}}"#);
        let fake = Fake::new(vec![
            ok(""),
            fails("no pull requests found"),
            ok("origin"),
            ok(""),
            fails("a pull request for branch \"octo/fix-login\" into branch \"main\" already exists"),
            ok(&json),
        ]);
        let opened = open(&fake, &tree(), &request(None)).unwrap();
        assert_eq!((opened.pr.number, opened.created), (9, false));
    }

    #[test]
    fn without_gh_or_a_login_the_user_is_told_how_to_fix_it_and_nothing_else_runs() {
        let fake = Fake::new(vec![missing()]);
        let problem = open(&fake, &tree(), &request(None)).unwrap_err();
        assert_eq!(problem, Problem::Missing);
        assert!(
            problem.to_string().contains("https://cli.github.com") && problem.to_string().contains("gh auth login")
        );
        assert_eq!(fake.calls(), ["gh auth status"]);

        let fake = Fake::new(vec![fails("You are not logged into any GitHub hosts. To log in, run: gh auth login")]);
        let problem = open(&fake, &tree(), &request(None)).unwrap_err();
        assert_eq!(problem, Problem::SignedOut);
        assert!(problem.to_string().contains("gh auth login"));
        assert_eq!(fake.calls(), ["gh auth status"], "no push without a login");

        let fake = Fake::new(vec![fails("error connecting to api.github.com")]);
        assert_eq!(
            open(&fake, &tree(), &request(None)).unwrap_err(),
            Problem::Failed("error connecting to api.github.com".into())
        );
    }

    #[test]
    fn a_failed_push_or_creation_reports_the_line_that_explains_it() {
        let fake =
            Fake::new(vec![ok(""), fails("no pull requests found"), ok("origin"), fails("hint: x\nfatal: no access")]);
        assert_eq!(open(&fake, &tree(), &request(None)).unwrap_err(), Problem::Failed("fatal: no access".into()));
        let fake = Fake::new(vec![ok(""), fails("no pull requests found"), ok(""), ok("")]);
        assert!(
            matches!(open(&fake, &tree(), &request(None)), Err(Problem::Failed(text)) if text.contains("no remote"))
        );
        let fake = Fake::new(vec![
            ok(""),
            fails("no pull requests found"),
            ok("origin"),
            ok(""),
            fails("GraphQL: No commits between main and x"),
        ]);
        assert_eq!(
            open(&fake, &tree(), &request(None)).unwrap_err(),
            Problem::Failed("GraphQL: No commits between main and x".into())
        );
    }

    #[test]
    fn a_worktree_from_before_the_base_branch_was_recorded_uses_the_branch_of_the_repository() {
        let old = Worktree { base_branch: None, ..tree() };
        let fake =
            Fake::new(vec![ok(""), fails("no pull requests found"), ok("origin"), ok(""), ok("develop\n"), ok(URL)]);
        open(&fake, &old, &request(None)).unwrap();
        assert!(fake.calls().last().unwrap().ends_with("--base develop"), "{:?}", fake.calls());

        let detached =
            Fake::new(vec![ok(""), fails("no pull requests found"), ok("origin"), ok(""), fails(""), ok(URL)]);
        open(&detached, &old, &request(None)).unwrap();
        assert!(!detached.calls().last().unwrap().contains("--base"), "{:?}", detached.calls());
    }

    #[test]
    fn the_user_is_only_asked_to_commit_when_a_pull_request_is_about_to_be_created_with_changes_pending() {
        let pending = Fake::new(vec![
            ok(""),
            fails("no pull requests found"),
            ok(" M a.rs
"),
        ]);
        assert_eq!(needs_commit(&pending, &tree()), Ok(true));
        let clean = Fake::new(vec![ok(""), fails("no pull requests found"), ok("")]);
        assert_eq!(needs_commit(&clean, &tree()), Ok(false));
        let json = format!(r#"{{"number":7,"url":"{URL}","state":"OPEN"}}"#);
        let linked = Fake::new(vec![ok(""), ok(&json)]);
        assert_eq!(needs_commit(&linked, &tree()), Ok(false), "an existing pull request is only linked");
        assert_eq!(needs_commit(&Fake::new(vec![missing()]), &tree()), Err(Problem::Missing));
    }

    #[test]
    fn the_number_comes_from_the_url() {
        assert_eq!(number_of(URL), Some(42));
        assert_eq!(number_of("https://github.com/acme/app/pull/42/files?x=1"), Some(42));
        assert_eq!(number_of("https://github.com/acme/app"), None);
    }

    #[test]
    fn checks_are_summarised_from_runs_and_status_contexts() {
        let json = r#"{"state":"OPEN","statusCheckRollup":[
            {"__typename":"CheckRun","name":"build","status":"COMPLETED","conclusion":"SUCCESS"},
            {"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"FAILURE"},
            {"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"TIMED_OUT"},
            {"__typename":"CheckRun","name":"e2e","status":"IN_PROGRESS","conclusion":""},
            {"__typename":"StatusContext","context":"ci/legacy","state":"ERROR"},
            {"__typename":"StatusContext","context":"ci/ok","state":"SUCCESS"}]}"#;
        let status = parse_status(5, json).unwrap();
        assert_eq!(status.checks, Some(CheckState::Failing));
        assert_eq!(status.failing, ["lint", "ci/legacy"], "each failing name once");
        assert_eq!((status.number, status.state), (5, PrState::Open));
    }

    #[test]
    fn pending_beats_passing_and_nothing_to_report_is_not_a_verdict() {
        let pending = r#"{"state":"OPEN","statusCheckRollup":[
            {"name":"a","status":"COMPLETED","conclusion":"SKIPPED"},
            {"name":"b","status":"QUEUED","conclusion":""}]}"#;
        assert_eq!(parse_status(1, pending).unwrap().checks, Some(CheckState::Pending));
        let passing = r#"{"state":"OPEN","statusCheckRollup":[
            {"name":"a","status":"COMPLETED","conclusion":"SUCCESS"},
            {"name":"b","status":"COMPLETED","conclusion":"NEUTRAL"},
            {"context":"c","state":"SUCCESS"}]}"#;
        let passed = parse_status(1, passing).unwrap();
        assert_eq!((passed.checks, passed.failing.is_empty()), (Some(CheckState::Passing), true));
        assert_eq!(parse_status(1, r#"{"state":"OPEN","statusCheckRollup":[]}"#).unwrap().checks, None);
        assert_eq!(parse_status(1, r#"{"state":"OPEN","statusCheckRollup":null}"#).unwrap().checks, None);
        assert_eq!(parse_status(1, r#"{"state":"MERGED"}"#).unwrap().state, PrState::Merged);
        assert_eq!(parse_status(1, r#"{"state":"CLOSED"}"#).unwrap().state, PrState::Closed);
        assert!(parse_status(1, "not json").is_none());
    }

    #[test]
    fn the_failing_names_are_bounded() {
        let checks: Vec<String> =
            (0..40).map(|n| format!(r#"{{"name":"job{n}","status":"COMPLETED","conclusion":"FAILURE"}}"#)).collect();
        let json = format!(r#"{{"state":"OPEN","statusCheckRollup":[{}]}}"#, checks.join(","));
        assert_eq!(parse_status(1, &json).unwrap().failing.len(), MAX_FAILING_NAMES);
    }

    #[test]
    fn the_status_of_a_pull_request_is_one_gh_call_and_a_failure_is_reported() {
        let fake = Fake::new(vec![ok(r#"{"state":"OPEN","statusCheckRollup":[]}"#)]);
        status(&fake, Path::new("/wt/1"), 42).unwrap();
        assert_eq!(fake.calls(), ["gh pr view 42 --json state,statusCheckRollup"]);
        assert_eq!(status(&Fake::new(vec![missing()]), Path::new("/wt/1"), 42), Err(Problem::Missing));
        assert_eq!(
            status(&Fake::new(vec![fails("error: HTTP 502")]), Path::new("/wt/1"), 42),
            Err(Problem::Failed("error: HTTP 502".into()))
        );
        assert!(matches!(status(&Fake::new(vec![ok("garbage")]), Path::new("/wt/1"), 42), Err(Problem::Failed(_))));
    }

    #[test]
    fn the_title_is_the_first_line_of_the_task_and_the_body_lists_the_changed_files() {
        let mut record: AgentRecord = serde_json::from_str(
            r#"{"id":1,"session":"s","name":"agent","kind":"claude","cwd":"/","created_at_ms":1}"#,
        )
        .unwrap();
        record.task = "\n  Fix the login redirect  \nmore detail".into();
        assert_eq!(title(&record), "Fix the login redirect");
        record.task = String::new();
        assert_eq!(title(&record), record.name);
        record.task = "x".repeat(300);
        assert_eq!(title(&record).chars().count(), MAX_TITLE_CHARS);

        let files = vec![
            FileChange { path: "src/a.rs".into(), renamed_from: None, insertions: 3, deletions: 1 },
            FileChange { path: "src/b.rs".into(), renamed_from: None, insertions: 0, deletions: 9 },
        ];
        let text = body("Fix the login redirect", &files);
        assert!(text.contains("## Task\n\nFix the login redirect"), "{text}");
        assert!(text.contains("- `src/a.rs` (+3 -1)\n- `src/b.rs` (+0 -9)"), "{text}");
        assert_eq!(body("", &[]), "");
        let many: Vec<FileChange> = (0..40)
            .map(|n| FileChange { path: format!("f{n}"), renamed_from: None, insertions: 1, deletions: 0 })
            .collect();
        let text = body("t", &many);
        assert_eq!(text.matches("\n- `f").count(), MAX_BODY_FILES);
        assert!(text.contains("and 10 more files"), "{text}");
    }
}
