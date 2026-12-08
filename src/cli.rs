use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};

use crate::client;
use crate::holder::{self, oplog};
use crate::hooks;
use serde::Serialize;

use crate::launch::{AGENT_ID_ENV, LaunchMode, Launcher};
use crate::model::{AgentId, AgentKind, AgentRecord, AgentState, ExitInfo, NewAgent, StatusReport, TestState};
use crate::paths::{Home, user_home};
use crate::project;
use crate::protocol::{ClientMsg, HolderMsg, TermSize};
use crate::pwa;
use crate::pwa::bridge::Phase;
use crate::pwa::tunnel::TunnelKind;
use crate::spend;
use crate::store::Store;
use crate::termfmt;
use crate::tui::format::{display_path, duration_short, pad, slugify, truncate};
use crate::tui::keys;
use crate::util::now_ms;
use crate::worktree;

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const KILL_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_SIZE: TermSize = TermSize { rows: 40, cols: 120 };
pub const SUBMIT_DELAY: Duration = Duration::from_millis(600);
const PWA_READY_WAIT: Duration = Duration::from_secs(360);
const PWA_STOP_WAIT: Duration = Duration::from_secs(10);
const RECONNECT_DELAY: Duration = Duration::from_millis(200);

const PROGRAM_NAME: &str = "octo";
const LEGACY_PROGRAM_NAME: &str = "orkai";

pub enum Probe {
    Live(StatusReport),
    Exited(ExitInfo),
    Lost,
}

impl Probe {
    pub fn state(&self) -> AgentState {
        match self {
            Probe::Live(status) => status.state,
            Probe::Exited(_) => AgentState::Exited,
            Probe::Lost => AgentState::Lost,
        }
    }
}

fn not_found(id: AgentId) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("agent {id} not found"))
}

pub fn probe(store: &Store, id: AgentId) -> Probe {
    if let Ok(Some(exit)) = store.read_exit(id) {
        return Probe::Exited(exit);
    }
    let Ok(Some(runtime)) = store.read_runtime(id) else {
        return Probe::Lost;
    };
    let Ok((_conn, mut reader, _)) = client::connect(&runtime) else {
        return Probe::Lost;
    };
    let _ = reader.set_read_timeout(Some(PROBE_TIMEOUT));
    let deadline = Instant::now() + PROBE_TIMEOUT;
    while Instant::now() < deadline {
        match HolderMsg::read(&mut reader) {
            Ok(HolderMsg::Status(status)) => return Probe::Live(status),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Probe::Lost
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct AgentListing {
    pub id: AgentId,
    pub session: String,
    pub name: String,
    pub kind: AgentKind,
    pub state: AgentState,
    pub cwd: PathBuf,
    pub project: PathBuf,
    pub branch: Option<String>,
    pub parent: Option<AgentId>,
    pub task: String,
    pub activity: String,
    pub test: Option<TestState>,
    pub created_at_ms: u64,
}

pub fn listing(store: &Store, session: Option<&str>) -> io::Result<Vec<AgentListing>> {
    let records = store.list_agents()?.into_iter().filter(|r| session.is_none_or(|s| r.session == s));
    Ok(records
        .map(|record| {
            let probe = probe(store, record.id);
            let (kind, activity, test) = match &probe {
                Probe::Live(status) => (
                    status.running_kind(record.kind),
                    status.activity.clone(),
                    status.test.as_ref().map(|test| test.state),
                ),
                Probe::Exited(exit) => (record.kind, exit.describe(), None),
                Probe::Lost => (record.kind, String::new(), None),
            };
            AgentListing {
                id: record.id,
                state: probe.state(),
                kind,
                project: record.project_dir().to_path_buf(),
                branch: record.worktree.as_ref().map(|worktree| worktree.branch.clone()),
                parent: record.parent,
                activity,
                test,
                created_at_ms: record.created_at_ms,
                session: record.session,
                name: record.name,
                cwd: record.cwd,
                task: record.task,
            }
        })
        .collect())
}

pub fn program_name(exe: &Path) -> &'static str {
    match exe.file_stem() {
        Some(stem) if stem.eq_ignore_ascii_case(PROGRAM_NAME) => PROGRAM_NAME,
        _ => LEGACY_PROGRAM_NAME,
    }
}

pub fn print_json<T: Serialize>(value: &T) -> io::Result<()> {
    println!("{}", serde_json::to_string_pretty(value).map_err(io::Error::other)?);
    Ok(())
}

#[derive(Serialize)]
struct JsonError<'a> {
    error: &'a str,
}

pub fn print_json_error(message: &str) {
    let _ = print_json(&JsonError { error: message });
}

pub fn json_unsupported(command: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("--json is not supported by {command}"))
}

pub fn list_json(store: &Store, session: Option<&str>) -> io::Result<()> {
    print_json(&listing(store, session)?)
}

pub fn list(store: &Store, session: Option<&str>) -> io::Result<()> {
    let home = user_home();
    let records: Vec<AgentRecord> =
        store.list_agents()?.into_iter().filter(|r| session.is_none_or(|s| r.session == s)).collect();
    if records.is_empty() {
        println!("no agents");
        return Ok(());
    }
    let now = now_ms();
    println!(
        "{:>4}  {}  {}  {}  {}  {:>7}  {}  ACTIVITY",
        "ID",
        pad("SESSION", 12),
        pad("STATE", 8),
        pad("KIND", 8),
        pad("NAME", 24),
        "UPTIME",
        pad("WHERE", 28)
    );
    for record in records {
        let probe = probe(store, record.id);
        let (uptime, activity, kind) = match &probe {
            Probe::Live(status) => (
                duration_short(now.saturating_sub(status.started_at_ms)),
                status.activity.clone(),
                status.running_kind(record.kind),
            ),
            Probe::Exited(exit) => (String::new(), exit.describe(), record.kind),
            Probe::Lost => (String::new(), "interrupted — run `orkai recover`".to_string(), record.kind),
        };
        println!(
            "{:>4}  {}  {}  {}  {}  {:>7}  {}  {}",
            record.id,
            pad(&record.session, 12),
            pad(probe.state().label(), 8),
            pad(kind.label(), 8),
            pad(&record.name, 24),
            uptime,
            pad(&display_path(&record.cwd, home.as_deref()), 28),
            truncate(&activity, 60)
        );
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionListing {
    name: String,
    agents: usize,
}

fn session_listing(store: &Store) -> io::Result<Vec<SessionListing>> {
    let records = store.list_agents()?;
    Ok(store
        .load_sessions_with(&records)?
        .into_iter()
        .map(|session| SessionListing {
            agents: records.iter().filter(|r| r.session == session.name).count(),
            name: session.name,
        })
        .collect())
}

pub fn sessions(store: &Store) -> io::Result<()> {
    for session in session_listing(store)? {
        println!("{}  {}", pad(&session.name, 24), session.agents);
    }
    Ok(())
}

pub fn sessions_json(store: &Store) -> io::Result<()> {
    print_json(&session_listing(store)?)
}

fn create_agent(
    launcher: &Launcher,
    kind: AgentKind,
    session: String,
    cwd: Option<PathBuf>,
    name: Option<String>,
    task: String,
    isolate: bool,
) -> io::Result<AgentRecord> {
    let cwd = match cwd {
        Some(dir) => dir.canonicalize()?,
        None => std::env::current_dir()?,
    };
    let name = name.unwrap_or_else(|| {
        let slug = slugify(&task, 3, 28);
        if slug.is_empty() {
            format!("{}-{}", if kind == AgentKind::Terminal { "term" } else { kind.label() }, now_ms() % 10_000)
        } else {
            slug
        }
    });
    let parent = std::env::var(AGENT_ID_ENV)
        .ok()
        .and_then(|id| id.parse::<AgentId>().ok())
        .filter(|id| launcher.store().load_agent(*id).is_ok());
    launcher.create_with_parent(
        NewAgent { session, name, kind, cwd: strip_verbatim(cwd), task },
        DEFAULT_SIZE,
        isolate,
        false,
        false,
        parent,
    )
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartedAgent {
    id: AgentId,
    session: String,
    name: String,
    kind: AgentKind,
    cwd: PathBuf,
    branch: Option<String>,
}

pub fn new_agent(
    launcher: &Launcher,
    kind: AgentKind,
    session: String,
    cwd: Option<PathBuf>,
    name: Option<String>,
    task: String,
    isolate: bool,
) -> io::Result<()> {
    let record = create_agent(launcher, kind, session, cwd, name, task, isolate)?;
    println!("started {} {} (#{}) in session {}", record.kind.label(), record.name, record.id, record.session);
    if let Some(worktree) = &record.worktree {
        println!("worktree {} on branch {}", record.cwd.display(), worktree.branch);
    }
    Ok(())
}

pub fn new_agent_json(
    launcher: &Launcher,
    kind: AgentKind,
    session: String,
    cwd: Option<PathBuf>,
    name: Option<String>,
    task: String,
    isolate: bool,
) -> io::Result<()> {
    let record = create_agent(launcher, kind, session, cwd, name, task, isolate)?;
    print_json(&StartedAgent {
        id: record.id,
        session: record.session,
        name: record.name,
        kind: record.kind,
        cwd: record.cwd,
        branch: record.worktree.map(|worktree| worktree.branch),
    })
}

pub fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path,
    }
}

pub fn stop(store: &Store, id: AgentId) -> io::Result<()> {
    store.load_agent(id).map_err(|_| not_found(id))?;
    let runtime = store.read_runtime(id)?.ok_or_else(|| io::Error::other(format!("agent {id} is not running")))?;
    let (conn, _reader, _) = client::connect(&runtime)?;
    conn.send(&ClientMsg::Kill)?;
    let deadline = Instant::now() + KILL_TIMEOUT;
    while Instant::now() < deadline {
        if store.read_exit(id)?.is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "agent did not stop in time"))
}

pub fn kill(store: &Store, id: AgentId) -> io::Result<()> {
    stop(store, id)?;
    println!("agent {id} stopped");
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Stopped {
    id: AgentId,
    stopped: bool,
}

pub fn kill_json(store: &Store, id: AgentId) -> io::Result<()> {
    stop(store, id)?;
    print_json(&Stopped { id, stopped: true })
}

pub enum Waited {
    Settled(StatusReport),
    Exited(ExitInfo),
    Lost,
    TimedOut(Option<StatusReport>),
}

pub fn settled(status: &StatusReport, since: u64, saw_working: bool) -> bool {
    match status.state {
        AgentState::Working => false,
        AgentState::Paused | AgentState::Done => status.state_since_ms >= since,
        AgentState::Idle => (status.last_turn_ms.is_some() || saw_working) && status.state_since_ms >= since,
        AgentState::Exited | AgentState::Lost => true,
    }
}

pub fn wait_turn(store: &Store, id: AgentId, since: u64, timeout: Option<Duration>) -> io::Result<Waited> {
    store.load_agent(id).map_err(|_| not_found(id))?;
    let deadline = timeout.map(|limit| Instant::now() + limit);
    let mut last = None;
    let mut saw_working = false;
    loop {
        if let Some(exit) = store.read_exit(id)? {
            return Ok(Waited::Exited(exit));
        }
        let Some(runtime) = store.read_runtime(id)? else { return Ok(Waited::Lost) };
        if let Ok((conn, reader, _)) = client::connect(&runtime) {
            let (tx, rx) = mpsc::channel();
            client::spawn_reader(reader, move |msg| tx.send(msg).is_ok())?;
            loop {
                let received = match deadline.map(|d| d.saturating_duration_since(Instant::now())) {
                    Some(remaining) if remaining.is_zero() => {
                        conn.close();
                        return Ok(Waited::TimedOut(last));
                    }
                    Some(remaining) => match rx.recv_timeout(remaining) {
                        Ok(msg) => msg,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => None,
                    },
                    None => rx.recv().ok().flatten(),
                };
                match received {
                    Some(HolderMsg::Status(status)) => {
                        saw_working |= status.state == AgentState::Working;
                        if settled(&status, since, saw_working) {
                            return Ok(Waited::Settled(status));
                        }
                        last = Some(status);
                    }
                    Some(HolderMsg::Exited(exit)) => return Ok(Waited::Exited(exit)),
                    Some(_) => {}
                    None => break,
                }
            }
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(Waited::TimedOut(last));
        }
        thread::sleep(RECONNECT_DELAY);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WaitReport {
    id: AgentId,
    state: AgentState,
    activity: String,
}

fn wait_report(store: &Store, id: AgentId, timeout: Option<u64>) -> io::Result<WaitReport> {
    match wait_turn(store, id, 0, timeout.map(Duration::from_secs))? {
        Waited::Settled(status) => Ok(WaitReport { id, state: status.state, activity: status.activity }),
        Waited::Exited(exit) => Ok(WaitReport { id, state: AgentState::Exited, activity: exit.describe() }),
        Waited::Lost => Err(io::Error::other(format!("agent {id} is interrupted, run orkai recover"))),
        Waited::TimedOut(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("agent {id} is still working after {}s", timeout.unwrap_or_default()),
        )),
    }
}

pub fn wait(store: &Store, id: AgentId, timeout: Option<u64>) -> io::Result<()> {
    let report = wait_report(store, id, timeout)?;
    if report.state == AgentState::Exited {
        println!("agent {id} {}", report.activity);
    } else {
        println!("agent {id} {}: {}", report.state.label(), report.activity);
    }
    Ok(())
}

pub fn wait_json(store: &Store, id: AgentId, timeout: Option<u64>) -> io::Result<()> {
    print_json(&wait_report(store, id, timeout)?)
}

pub fn send(store: &Store, id: AgentId, text: &str, submit: bool) -> io::Result<()> {
    store.load_agent(id).map_err(|_| not_found(id))?;
    let runtime = store.read_runtime(id)?.ok_or_else(|| io::Error::other(format!("agent {id} is not running")))?;
    let (conn, reader, _) = client::connect(&runtime)?;
    if !text.is_empty() {
        conn.send(&ClientMsg::Input(text.as_bytes().to_vec()))?;
    }
    if submit {
        std::thread::sleep(SUBMIT_DELAY);
        conn.send(&ClientMsg::Input(b"\r".to_vec()))?;
    }
    conn.finish(reader)
}

pub fn send_json(store: &Store, id: AgentId, text: &str, submit: bool) -> io::Result<()> {
    send(store, id, text, submit)?;
    print_sent(id, submit)
}

pub fn print_sent(id: AgentId, submitted: bool) -> io::Result<()> {
    print_json(&Sent { id, submitted })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    id: AgentId,
    submitted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemovedWorktree {
    path: PathBuf,
    branch: String,
    kept_by: Option<AgentId>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Removal {
    id: AgentId,
    worktree: Option<RemovedWorktree>,
}

fn remove_agent(store: &Store, id: AgentId) -> io::Result<Removal> {
    store.load_agent(id).map_err(|_| not_found(id))?;
    if let Probe::Live(_) = probe(store, id) {
        return Err(io::Error::other(format!("agent {id} is running; stop it first with `orkai kill {id}`")));
    }
    let worktree = store.load_agent(id)?.worktree;
    spend::settle_local(store, id);
    store.remove_agent(id)?;
    let Some(worktree) = worktree else { return Ok(Removal { id, worktree: None }) };
    let kept_by = worktree::used_by(&store.list_agents()?, &worktree);
    if kept_by.is_none() {
        worktree::discard(store.home(), &worktree)?;
    }
    Ok(Removal { id, worktree: Some(RemovedWorktree { path: worktree.path, branch: worktree.branch, kept_by }) })
}

pub fn remove(store: &Store, id: AgentId) -> io::Result<()> {
    let removal = remove_agent(store, id)?;
    println!("agent {id} removed");
    match removal.worktree {
        Some(RemovedWorktree { path, kept_by: Some(user), .. }) => {
            println!("worktree {} kept, agent {user} still uses it", path.display())
        }
        Some(RemovedWorktree { path, branch, kept_by: None }) => {
            println!("worktree {} and branch {branch} deleted", path.display())
        }
        None => {}
    }
    Ok(())
}

pub fn remove_json(store: &Store, id: AgentId) -> io::Result<()> {
    print_json(&remove_agent(store, id)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveredAgent {
    id: AgentId,
    name: String,
    kind: AgentKind,
    cwd: PathBuf,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryFailure {
    id: AgentId,
    name: String,
    error: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Recovery {
    recovered: Vec<RecoveredAgent>,
    failed: Vec<RecoveryFailure>,
}

fn recover_agents(launcher: &Launcher, session: Option<&str>) -> io::Result<Recovery> {
    let store = launcher.store();
    let mut recovery = Recovery { recovered: Vec::new(), failed: Vec::new() };
    for mut record in store.list_agents()? {
        if session.is_some_and(|s| record.session != s) {
            continue;
        }
        if !matches!(probe(store, record.id), Probe::Lost) {
            continue;
        }
        match launcher.start(&mut record, LaunchMode::Resume, DEFAULT_SIZE) {
            Ok(()) => recovery.recovered.push(RecoveredAgent {
                id: record.id,
                name: record.name,
                kind: record.kind,
                cwd: record.cwd,
            }),
            Err(err) => {
                recovery.failed.push(RecoveryFailure { id: record.id, name: record.name, error: err.to_string() })
            }
        }
    }
    Ok(recovery)
}

pub fn recover(launcher: &Launcher, session: Option<&str>) -> io::Result<()> {
    let recovery = recover_agents(launcher, session)?;
    for agent in &recovery.recovered {
        println!("recovered #{} {} ({}) in {}", agent.id, agent.name, agent.kind.label(), agent.cwd.display());
    }
    for failure in &recovery.failed {
        eprintln!("could not recover #{} {}: {}", failure.id, failure.name, failure.error);
    }
    if recovery.recovered.is_empty() {
        println!("nothing to recover");
    }
    Ok(())
}

pub fn recover_json(launcher: &Launcher, session: Option<&str>) -> io::Result<()> {
    print_json(&recover_agents(launcher, session)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Trusted {
    path: PathBuf,
    test_command: String,
}

fn trust_repository(store: &Store, cwd: Option<PathBuf>) -> io::Result<Trusted> {
    let dir = match cwd {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };
    let repo = worktree::toplevel(&dir)?;
    let loaded = project::load(&repo)?.ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, format!("{} has no {}", repo.display(), project::FILE))
    })?;
    let command = loaded.config.test_command().map(str::to_string).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, format!("{} has no test command", loaded.path.display()))
    })?;
    project::trust(store.home(), &loaded)?;
    Ok(Trusted { path: loaded.path, test_command: command })
}

pub fn trust(store: &Store, cwd: Option<PathBuf>) -> io::Result<()> {
    let trusted = trust_repository(store, cwd)?;
    println!(
        "trusted {}: agents in worktrees of this repository run {} after each turn",
        trusted.path.display(),
        trusted.test_command
    );
    Ok(())
}

pub fn trust_json(store: &Store, cwd: Option<PathBuf>) -> io::Result<()> {
    print_json(&trust_repository(store, cwd)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeInfo<'a> {
    path: &'a Path,
}

pub fn home_json(store: &Store) -> io::Result<()> {
    print_json(&HomeInfo { path: store.home().root() })
}

pub fn transcript(store: &Store, id: AgentId) -> io::Result<Option<Vec<String>>> {
    store.load_agent(id).map_err(|_| not_found(id))?;
    Ok(oplog::replay(&store.home().output_log(id))?.map(|mut parser| termfmt::transcript(parser.screen_mut())))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Transcript {
    id: AgentId,
    lines: Vec<String>,
}

pub fn logs_json(store: &Store, id: AgentId, lines: Option<usize>) -> io::Result<()> {
    let mut transcript = transcript(store, id)?.unwrap_or_default();
    let start = lines.map_or(0, |n| transcript.len().saturating_sub(n));
    transcript.drain(..start);
    print_json(&Transcript { id, lines: transcript })
}

pub fn logs(store: &Store, id: AgentId, lines: Option<usize>) -> io::Result<()> {
    let Some(transcript) = transcript(store, id)? else {
        println!("(no output recorded)");
        return Ok(());
    };
    let start = lines.map_or(0, |n| transcript.len().saturating_sub(n));
    let mut out = io::stdout().lock();
    for line in &transcript[start..] {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

pub(crate) struct RawGuard;

impl Drop for RawGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, ratatui::crossterm::cursor::Show);
    }
}

pub fn attach(store: &Store, id: AgentId) -> io::Result<()> {
    let record = store.load_agent(id).map_err(|_| not_found(id))?;
    let runtime = store
        .read_runtime(id)?
        .ok_or_else(|| io::Error::other(format!("agent {id} is not running; try `orkai recover`")))?;
    let (conn, reader, _) = client::connect(&runtime)?;
    let (cols, rows) = terminal::size()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    terminal::enable_raw_mode()?;
    let guard = RawGuard;
    conn.send(&ClientMsg::Attach(TermSize::new(rows, cols)))?;

    let app_cursor = Arc::new(AtomicBool::new(false));
    let bracketed = Arc::new(AtomicBool::new(false));
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let mut parser = vt100::Parser::new(rows.max(2), cols.max(10), 0);
    let (cursor_flag, paste_flag) = (Arc::clone(&app_cursor), Arc::clone(&bracketed));
    client::spawn_reader(reader, move |msg| {
        let mut stdout = io::stdout().lock();
        let bytes = match msg {
            Some(HolderMsg::Snapshot(snapshot)) => {
                parser = vt100::Parser::new(snapshot.size.rows, snapshot.size.cols, 0);
                let mut data = b"\x1b[H\x1b[2J".to_vec();
                data.extend_from_slice(&snapshot.data);
                data
            }
            Some(HolderMsg::Output(bytes)) => bytes,
            Some(HolderMsg::Exited(_)) | None => {
                let _ = done_tx.send(());
                return false;
            }
            Some(_) => return true,
        };
        parser.process(&bytes);
        cursor_flag.store(parser.screen().application_cursor(), Ordering::Relaxed);
        paste_flag.store(parser.screen().bracketed_paste(), Ordering::Relaxed);
        stdout.write_all(&bytes).and_then(|()| stdout.flush()).is_ok()
    })?;

    loop {
        if done_rx.try_recv().is_ok() {
            break;
        }
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        match event::read()? {
            Event::Key(key) => {
                if keys::is_detach_key(&key) {
                    break;
                }
                if let Some(bytes) = keys::encode_key(&key, app_cursor.load(Ordering::Relaxed)) {
                    conn.send(&ClientMsg::Input(bytes))?;
                }
            }
            Event::Paste(text) => {
                conn.send(&ClientMsg::Input(keys::encode_paste(&text, bracketed.load(Ordering::Relaxed))))?;
            }
            Event::Resize(cols, rows) => conn.send(&ClientMsg::Resize(TermSize::new(rows, cols)))?,
            _ => {}
        }
    }
    let _ = conn.send(&ClientMsg::Detach);
    drop(guard);
    println!("detached from #{} {}", record.id, record.name);
    Ok(())
}

pub enum PwaAction {
    Show,
    Stop,
    NewCode,
}

#[derive(clap::Subcommand)]
pub enum Internal {
    #[command(name = "__holder", hide = true)]
    Holder { id: AgentId },
    #[command(name = "__agents", hide = true)]
    AgentsHost,
    #[command(name = "__hook", hide = true)]
    Hook { source: String, id: AgentId, payload: Option<String> },
    #[command(name = "__pwa", hide = true)]
    PwaBridge {
        #[arg(long, value_parser = tunnel_kind)]
        tunnel: TunnelKind,
        #[arg(long)]
        port: u16,
    },
    #[command(name = "__serve", hide = true)]
    Serve {
        #[arg(long)]
        port: u16,
    },
}

impl Internal {
    pub fn run(self) -> io::Result<()> {
        let home = Home::resolve()?;
        match self {
            Internal::Holder { id } => holder::run(&home, id),
            Internal::AgentsHost => holder::host::run(&home),
            Internal::Hook { source, id, payload } => {
                let _ = hooks::record(&home, id, &source, payload.as_deref());
                Ok(())
            }
            Internal::PwaBridge { tunnel, port } => pwa::bridge::run(&home, tunnel, port),
            Internal::Serve { port } => pwa::serve::run(&home, port),
        }
    }
}

pub fn tunnel_kind(text: &str) -> Result<TunnelKind, String> {
    TunnelKind::parse(text).ok_or_else(|| "use cloudflare or tailscale".to_string())
}

fn set_pwa_enabled(store: &Store, enabled: bool) -> io::Result<()> {
    let mut ui = store.load_ui();
    if ui.pwa != enabled {
        ui.pwa = enabled;
        store.save_ui(&ui)?;
    }
    Ok(())
}

fn stop_pwa(home: &Home) -> io::Result<()> {
    pwa::bridge::stop(home)?;
    if !pwa::bridge::wait_until(home, PWA_STOP_WAIT, |info| info.is_none()) {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "the orkai pwa did not stop in time"));
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum PwaState {
    Off,
    Ready,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PwaStatus {
    state: PwaState,
    tunnel: Option<TunnelKind>,
    link: Option<String>,
}

pub fn pwa(launcher: &Launcher, tunnel: Option<TunnelKind>, action: PwaAction, json: bool) -> io::Result<()> {
    let store = launcher.store();
    let home = store.home();
    match action {
        PwaAction::Stop => {
            set_pwa_enabled(store, false)?;
            stop_pwa(home)?;
            if json {
                return print_json(&PwaStatus { state: PwaState::Off, tunnel: None, link: None });
            }
            println!("orkai pwa is off");
            return Ok(());
        }
        PwaAction::NewCode => {
            stop_pwa(home)?;
            pwa::bridge::forget_phones(home)?;
            if !json {
                println!("the paired phones were forgotten; scan the new code");
            }
        }
        PwaAction::Show => {}
    }
    let config = launcher.config();
    let tunnel = tunnel.unwrap_or(config.pwa_tunnel);
    set_pwa_enabled(store, true)?;
    pwa::bridge::start(home, launcher.holder_exe(), tunnel, config.pwa_port)?;
    let mut shown = None;
    let ready = pwa::bridge::wait_until(home, PWA_READY_WAIT, |info| {
        let Some(info) = info else { return false };
        if !json && shown != Some(info.phase) {
            shown = Some(info.phase);
            match info.phase {
                Phase::Installing => {
                    println!("downloading cloudflared (the official build from github.com/cloudflare)…")
                }
                Phase::Connecting => println!("opening the {} tunnel…", info.tunnel.label()),
                Phase::Ready | Phase::Failed => {}
            }
        }
        matches!(info.phase, Phase::Ready | Phase::Failed)
    });
    let info = pwa::bridge::status(home).filter(|_| ready);
    let Some(url) = info.as_ref().and_then(|info| info.ready_url()) else {
        let error = info.and_then(|info| info.error).unwrap_or_else(|| "the tunnel did not open in time".into());
        return Err(io::Error::other(format!("orkai pwa: {error}")));
    };
    let link = pwa::bridge::pairing_link(url, &pwa::bridge::load_secret(home)?);
    if json {
        return print_json(&PwaStatus { state: PwaState::Ready, tunnel: Some(tunnel), link: Some(link) });
    }
    println!();
    for line in pwa::qr::Qr::encode(&link).map(|qr| qr.ansi_lines()).unwrap_or_default() {
        println!("  {line}");
    }
    println!();
    println!("scan it with the phone camera, or open: {link}");
    println!("end-to-end encrypted over {} · `orkai pwa --stop` turns it off", tunnel.label());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: AgentState, since: u64, last_turn: Option<u64>) -> StatusReport {
        StatusReport {
            state,
            state_since_ms: since,
            turn_started_ms: None,
            last_turn_ms: last_turn,
            started_at_ms: 1,
            title: String::new(),
            activity: String::new(),
            rows: 24,
            cols: 80,
            exit: None,
            nested: None,
            viewers: None,
            test: None,
            input_at_ms: 0,
        }
    }

    #[derive(clap::Parser)]
    struct Probe {
        #[command(subcommand)]
        internal: Internal,
    }

    fn internal(args: &[&str]) -> Option<Internal> {
        use clap::Parser;
        Probe::try_parse_from(args).ok().map(|probe| probe.internal)
    }

    #[test]
    fn every_binary_that_spawns_holders_understands_the_internal_commands() {
        assert!(matches!(internal(&["orkai", "__holder", "7"]), Some(Internal::Holder { id: 7 })));
        assert!(matches!(internal(&["orkai", "__agents"]), Some(Internal::AgentsHost)));
        assert!(matches!(
            internal(&["orkai", "__hook", "plugin", "3", "busy"]),
            Some(Internal::Hook { id: 3, payload: Some(payload), .. }) if payload == "busy"
        ));
        assert!(matches!(
            internal(&["orkai", "__pwa", "--tunnel", "tailscale", "--port", "7470"]),
            Some(Internal::PwaBridge { tunnel: TunnelKind::Tailscale, port: 7470 })
        ));
        assert!(internal(&["orkai", "__pwa", "--tunnel", "ngrok", "--port", "7470"]).is_none());
        assert!(internal(&["orkai", "__holder", "not-a-number"]).is_none());
    }

    #[test]
    fn the_program_is_called_octo_only_when_the_executable_is() {
        assert_eq!(program_name(Path::new("/usr/local/bin/octo")), "octo");
        assert_eq!(program_name(Path::new("Octo.EXE")), "octo");
        assert_eq!(program_name(Path::new("/usr/local/bin/orkai")), "orkai");
        assert_eq!(program_name(Path::new("octo-server")), "orkai");
        assert_eq!(program_name(Path::new("")), "orkai");
    }

    #[test]
    fn json_output_uses_camel_case_and_the_error_has_one_field() {
        let removal = Removal {
            id: 3,
            worktree: Some(RemovedWorktree { path: PathBuf::from("w"), branch: "b".into(), kept_by: Some(4) }),
        };
        let value = serde_json::to_value(&removal).unwrap();
        assert_eq!(value["worktree"]["keptBy"], 4);
        let error = serde_json::to_value(JsonError { error: "boom" }).unwrap();
        assert_eq!(error, serde_json::json!({ "error": "boom" }));
    }

    #[test]
    fn a_turn_counts_as_settled_once_it_ends_after_the_wait_began() {
        assert!(!settled(&status(AgentState::Working, 500, None), 0, true));
        assert!(settled(&status(AgentState::Done, 500, Some(10)), 0, false));
        assert!(settled(&status(AgentState::Paused, 500, None), 0, false), "waiting for an answer ends the wait");
        assert!(settled(&status(AgentState::Idle, 500, Some(10)), 0, false), "a finished turn already seen");
        assert!(!settled(&status(AgentState::Idle, 500, None), 0, false), "a fresh agent has not worked yet");
        assert!(settled(&status(AgentState::Idle, 500, None), 0, true), "it worked while we waited");

        assert!(!settled(&status(AgentState::Done, 500, Some(10)), 900, false), "an older turn than the message");
        assert!(!settled(&status(AgentState::Paused, 500, None), 900, false));
        assert!(settled(&status(AgentState::Done, 950, Some(10)), 900, true));
    }
}
