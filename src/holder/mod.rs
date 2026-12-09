pub mod detect;
pub mod gate;
pub mod host;
pub mod input;
pub mod nested;
pub mod oplog;
pub mod term;

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::connectors::deliver;
use crate::fsutil;
use crate::hooks::HookInbox;
use crate::launch;
use crate::model::{AgentId, AgentKind, ExitInfo, LaunchSpec, RuntimeInfo, StatusReport};
use crate::paths::Home;
use crate::protocol::{ClientMsg, HolderMsg, PROTOCOL_VERSION, Snapshot, TermSize, Welcome};
use crate::util::{constant_time_eq, lock, now_ms, random_token};

use gate::Gate;
use nested::{Keeper, Kept};
use oplog::OutputLog;
use term::TermState;

const TICK: Duration = Duration::from_millis(200);
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const CLIENT_QUEUE: usize = 4_096;
const EXIT_LINGER: Duration = Duration::from_millis(400);
const LOG_FLUSH_EVERY_TICKS: u32 = 5;

type Frame = Arc<Vec<u8>>;

struct Watch {
    root: u32,
    claude_home: Option<PathBuf>,
    qwen_home: Option<PathBuf>,
    keeper: Keeper,
}

struct ClientSlot {
    id: u64,
    tx: SyncSender<Frame>,
    attached: Option<TermSize>,
    used_at: u64,
}

#[derive(Default)]
struct Clients {
    slots: Vec<ClientSlot>,
    sized_by: Option<u64>,
    uses: u64,
}

impl Clients {
    fn broadcast(&mut self, frame: &Frame, attached_only: bool) {
        self.slots.retain(|slot| {
            if attached_only && slot.attached.is_none() {
                return true;
            }
            match slot.tx.try_send(Arc::clone(frame)) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
            }
        });
    }

    fn send_to(&mut self, id: u64, frame: Frame) {
        if let Some(index) = self.slots.iter().position(|s| s.id == id)
            && self.slots[index].tx.try_send(frame).is_err()
        {
            self.slots.remove(index);
        }
    }

    fn attach(&mut self, id: u64, size: TermSize) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) {
            slot.attached = Some(size);
        }
        self.claim(id);
    }

    fn claim(&mut self, id: u64) -> Option<TermSize> {
        let slot = self.slots.iter_mut().find(|s| s.id == id)?;
        let size = slot.attached?;
        self.uses += 1;
        slot.used_at = self.uses;
        self.sized_by = Some(id);
        Some(size)
    }

    fn resize(&mut self, id: u64, size: TermSize) -> Option<TermSize> {
        let slot = self.slots.iter_mut().find(|s| s.id == id && s.attached.is_some())?;
        slot.attached = Some(size);
        (self.sized_by == Some(id)).then_some(size)
    }

    fn detach(&mut self, id: u64) -> Option<TermSize> {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == id) {
            slot.attached = None;
        }
        self.hand_over(id)
    }

    fn remove(&mut self, id: u64) -> Option<TermSize> {
        self.slots.retain(|s| s.id != id);
        self.hand_over(id)
    }

    fn hand_over(&mut self, gone: u64) -> Option<TermSize> {
        if self.sized_by != Some(gone) {
            return None;
        }
        let next = self.slots.iter().filter(|s| s.attached.is_some()).max_by_key(|s| s.used_at);
        self.sized_by = next.map(|s| s.id);
        next.and_then(|s| s.attached)
    }

    fn viewers(&self) -> u16 {
        u16::try_from(self.slots.iter().filter(|s| s.attached.is_some()).count()).unwrap_or(u16::MAX)
    }
}

struct Shared {
    home: Home,
    agent_id: AgentId,
    token: String,
    term: Mutex<TermState>,
    pty_writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    clients: Mutex<Clients>,
    log: Mutex<Option<OutputLog>>,
    exit: Mutex<Option<ExitInfo>>,
    next_client: AtomicU64,
    finished: AtomicBool,
    gate: Option<Arc<Gate>>,
}

impl Shared {
    fn diag(&self, message: &str) {
        diag(&self.home, self.agent_id, message);
    }

    fn status(&self) -> StatusReport {
        let exit = lock(&self.exit).clone();
        let viewers = lock(&self.clients).viewers();
        let test = self.gate.as_ref().and_then(|gate| gate.report()).map(Box::new);
        StatusReport { viewers: Some(viewers), test, ..lock(&self.term).report(exit) }
    }

    fn write_pty(&self, bytes: &[u8]) {
        let mut writer = lock(&self.pty_writer);
        if let Err(err) = writer.write_all(bytes).and_then(|()| writer.flush()) {
            drop(writer);
            self.diag(&format!("pty write failed: {err}"));
        }
    }

    fn resize(&self, term: &mut TermState, size: TermSize) -> bool {
        if term.size() == size {
            return false;
        }
        term.resize(size);
        let pty_size = PtySize { rows: size.rows, cols: size.cols, pixel_width: 0, pixel_height: 0 };
        if let Err(err) = lock(&self.master).resize(pty_size) {
            self.diag(&format!("pty resize failed: {err}"));
        }
        if let Some(log) = lock(&self.log).as_mut() {
            let _ = log.resize(size);
        }
        true
    }

    fn fit(&self, pick: impl FnOnce(&mut Clients) -> Option<TermSize>) {
        let mut term = lock(&self.term);
        let Some(size) = pick(&mut lock(&self.clients)) else { return };
        if self.resize(&mut term, size) {
            let frame = Arc::new(HolderMsg::Snapshot(Snapshot { size: term.size(), data: term.snapshot() }).to_frame());
            lock(&self.clients).broadcast(&frame, true);
        }
    }

    fn on_output(&self, chunk: &[u8]) {
        let now = now_ms();
        let replies = {
            let mut term = lock(&self.term);
            let replies = term.process(chunk, now);
            let frame = Arc::new(HolderMsg::Output(chunk.to_vec()).to_frame());
            lock(&self.clients).broadcast(&frame, true);
            replies
        };
        if !replies.is_empty() {
            self.write_pty(&replies);
        }
        if let Some(log) = lock(&self.log).as_mut()
            && let Err(err) = log.output(chunk)
        {
            self.diag(&format!("log write failed: {err}"));
        }
    }

    fn attach(&self, client: u64, size: TermSize) {
        let mut term = lock(&self.term);
        let resized = self.resize(&mut term, size);
        let data = term.snapshot();
        let seen_changed = term.mark_seen();
        let frame = Arc::new(HolderMsg::Snapshot(Snapshot { size: term.size(), data }).to_frame());
        let mut clients = lock(&self.clients);
        clients.attach(client, size);
        if resized {
            clients.broadcast(&frame, true);
        } else {
            clients.send_to(client, frame);
        }
        drop(clients);
        drop(term);
        if seen_changed {
            self.broadcast_status();
        }
    }

    fn broadcast_status(&self) {
        let frame = Arc::new(HolderMsg::Status(self.status()).to_frame());
        lock(&self.clients).broadcast(&frame, false);
    }

    fn handle(&self, client: u64, msg: ClientMsg) {
        match msg {
            ClientMsg::Hello(_) => {}
            ClientMsg::Attach(size) => self.attach(client, TermSize::new(size.rows, size.cols)),
            ClientMsg::Detach => self.fit(|clients| clients.detach(client)),
            ClientMsg::Input(bytes) => {
                self.fit(|clients| clients.claim(client));
                lock(&self.term).note_input(&bytes, now_ms());
                self.write_pty(&bytes);
            }
            ClientMsg::Resize(size) => self.fit(|clients| clients.resize(client, TermSize::new(size.rows, size.cols))),
            ClientMsg::Kill => {
                if let Err(err) = lock(&self.killer).kill() {
                    self.diag(&format!("kill failed: {err}"));
                }
            }
            ClientMsg::Seen => {
                if lock(&self.term).mark_seen() {
                    self.broadcast_status();
                }
            }
            ClientMsg::Peek => {
                let frame = {
                    let mut term = lock(&self.term);
                    Arc::new(HolderMsg::Snapshot(Snapshot { size: term.size(), data: term.snapshot() }).to_frame())
                };
                lock(&self.clients).send_to(client, frame);
            }
        }
    }
}

pub fn diag(home: &Home, id: AgentId, message: &str) {
    let line = format!("{} {}\n", now_ms(), message);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(home.holder_log(id)) {
        let _ = file.write_all(line.as_bytes());
    }
}

fn record_failure(home: &Home, id: AgentId, error: String) -> io::Result<()> {
    diag(home, id, &error);
    deliver::cleanup(home, id);
    fsutil::write_json_atomic(&home.exit_file(id), &ExitInfo { code: None, error: Some(error), at_ms: now_ms() })
}

fn build_command(spec: &LaunchSpec) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(&spec.program);
    cmd.args(&spec.args);
    cmd.cwd(&spec.cwd);
    for key in &spec.env_remove {
        cmd.env_remove(key);
    }
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    cmd
}

pub fn run(home: &Home, id: AgentId) -> io::Result<()> {
    let mut spec: LaunchSpec = fsutil::read_json(&home.launch_file(id))?;
    spec.env.extend(deliver::take_secret_env(home, id));
    deliver::drop_unused(home, id, &spec.args);
    fsutil::remove_file_if_exists(&home.exit_file(id))?;
    let started_at = now_ms();
    let size = TermSize::new(spec.rows, spec.cols);
    let pty = match native_pty_system().openpty(PtySize {
        rows: size.rows,
        cols: size.cols,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(pair) => pair,
        Err(err) => return record_failure(home, id, format!("could not open a pseudo terminal: {err}")),
    };
    let child = match pty.slave.spawn_command(build_command(&spec)) {
        Ok(child) => child,
        Err(err) => {
            return record_failure(home, id, format!("could not start {}: {err}", spec.program.display()));
        }
    };
    drop(pty.slave);
    let mut child = child;
    let reader = pty.master.try_clone_reader().map_err(io::Error::other)?;
    let writer = pty.master.take_writer().map_err(io::Error::other)?;
    let killer = child.clone_killer();
    let child_pid = child.process_id();

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let token = random_token()?;

    let log = match OutputLog::open(home.output_log(id), size) {
        Ok(log) => Some(log),
        Err(err) => {
            diag(home, id, &format!("output log unavailable: {err}"));
            None
        }
    };

    let mut term = TermState::new(spec.kind, size, started_at, task_of(&spec), spec.initial_input.clone());
    if launch::has_task_in_args(&spec) {
        term.expect_turn();
    }
    let shared = Arc::new(Shared {
        home: home.clone(),
        agent_id: id,
        token: token.clone(),
        term: Mutex::new(term),
        pty_writer: Mutex::new(writer),
        master: Mutex::new(pty.master),
        killer: Mutex::new(killer),
        clients: Mutex::new(Clients::default()),
        log: Mutex::new(log),
        exit: Mutex::new(None),
        next_client: AtomicU64::new(1),
        finished: AtomicBool::new(false),
        gate: spec.test.clone().map(|target| Arc::new(Gate::new(home.clone(), id, target))),
    });

    fsutil::write_json_atomic(
        &home.runtime_file(id),
        &RuntimeInfo {
            holder_pid: std::process::id(),
            child_pid,
            port,
            token,
            started_at_ms: started_at,
            protocol: PROTOCOL_VERSION,
            version: env!("CARGO_PKG_VERSION").to_string(),
            exe: std::env::current_exe().ok(),
        },
    )?;

    spawn_named("orkai-pty-reader", {
        let shared = Arc::clone(&shared);
        move || pump_output(&shared, reader)
    })?;
    spawn_named("orkai-acceptor", {
        let shared = Arc::clone(&shared);
        move || accept_clients(&shared, listener)
    })?;
    let watch = child_pid.filter(|_| spec.kind == AgentKind::Terminal).map(|root| Watch {
        root,
        claude_home: launch::claude_home(),
        qwen_home: launch::qwen_home(),
        keeper: Keeper::new(fsutil::read_json_opt(&home.nested_file(id)).ok().flatten()),
    });
    let inbox = spec.kind.is_ai().then(|| HookInbox::open(home.hooks_dir(id)));
    spawn_named("orkai-ticker", {
        let shared = Arc::clone(&shared);
        move || tick(&shared, watch, inbox)
    })?;

    let status = child.wait();
    thread::sleep(Duration::from_millis(150));
    let info = ExitInfo {
        code: status.as_ref().ok().map(|s| s.exit_code()),
        error: status.err().map(|e| e.to_string()),
        at_ms: now_ms(),
    };
    finish(&shared, info);
    Ok(())
}

fn task_of(spec: &LaunchSpec) -> String {
    match spec.kind {
        AgentKind::Terminal => String::new(),
        _ => spec.initial_input.clone().unwrap_or_default(),
    }
}

fn finish(shared: &Arc<Shared>, info: ExitInfo) {
    shared.finished.store(true, Ordering::SeqCst);
    if let Some(gate) = &shared.gate {
        gate.stop();
    }
    *lock(&shared.exit) = Some(info.clone());
    if let Some(log) = lock(&shared.log).as_mut() {
        let _ = log.flush();
    }
    deliver::cleanup(&shared.home, shared.agent_id);
    if let Err(err) = fsutil::write_json_atomic(&shared.home.exit_file(shared.agent_id), &info) {
        shared.diag(&format!("could not record exit: {err}"));
    }
    shared.broadcast_status();
    let frame = Arc::new(HolderMsg::Exited(info).to_frame());
    lock(&shared.clients).broadcast(&frame, false);
    thread::sleep(EXIT_LINGER);
    let _ = remove_own_runtime(&shared.home.runtime_file(shared.agent_id), std::process::id());
}

fn remove_own_runtime(file: &Path, holder_pid: u32) -> io::Result<()> {
    let runtime: Option<RuntimeInfo> = fsutil::read_json_opt(file)?;
    if runtime.is_some_and(|runtime| runtime.holder_pid == holder_pid) {
        fsutil::remove_file_if_exists(file)?;
    }
    Ok(())
}

fn spawn_named<F>(name: &str, f: F) -> io::Result<()>
where
    F: FnOnce() + Send + 'static,
{
    thread::Builder::new().name(name.to_string()).spawn(f).map(|_| ())
}

fn pump_output(shared: &Arc<Shared>, mut reader: Box<dyn Read + Send>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => shared.on_output(&buf[..n]),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn keep_nested(shared: &Shared, change: Kept) {
    let file = shared.home.nested_file(shared.agent_id);
    let kept = match change {
        Kept::Save(saved) => fsutil::write_json_atomic(&file, &saved),
        Kept::Forget => fsutil::remove_file_if_exists(&file),
    };
    if let Err(err) = kept {
        shared.diag(&format!("could not keep the agent running in this terminal: {err}"));
    }
}

fn tick(shared: &Arc<Shared>, mut watch: Option<Watch>, mut inbox: Option<HookInbox>) {
    let mut last: Option<StatusReport> = None;
    let mut ticks: u32 = 0;
    while !shared.finished.load(Ordering::SeqCst) {
        thread::sleep(TICK);
        ticks = ticks.wrapping_add(1);
        let now = now_ms();
        if let Some(watch) = watch.as_mut()
            && ticks.is_multiple_of(nested::CHECK_EVERY_TICKS)
        {
            let processes = nested::descendants(watch.root);
            let found = nested::detect(&processes, watch.claude_home.as_deref(), watch.qwen_home.as_deref(), now);
            let (found, change) = watch.keeper.observe(found, now, nested::command_line);
            if let Some(change) = change {
                keep_nested(shared, change);
            }
            lock(&shared.term).set_nested(found, now);
        }
        let events = inbox.as_mut().map(HookInbox::take).unwrap_or_default();
        let (typed, submit) = {
            let mut term = lock(&shared.term);
            for event in events {
                term.apply_hook(event.signal, event.at_ms);
            }
            term.evaluate(now);
            let typed = term.take_ready_input(now);
            let submit = term.take_submit(now).then(|| {
                if term.running_kind() == AgentKind::Codex {
                    term::codex_submit_keys(term.screen().application_cursor())
                } else {
                    b"\r"
                }
            });
            (typed, submit)
        };
        if let Some(bytes) = typed {
            shared.write_pty(&bytes);
        }
        if let Some(keys) = submit {
            shared.write_pty(keys);
        }
        let report = shared.status();
        if let Some(gate) = &shared.gate
            && gate::turn_ended(last.as_ref().map(|last| last.state), report.state)
        {
            gate.start();
        }
        if last.as_ref() != Some(&report) {
            let frame = Arc::new(HolderMsg::Status(report.clone()).to_frame());
            lock(&shared.clients).broadcast(&frame, false);
            last = Some(report);
        }
        if ticks.is_multiple_of(LOG_FLUSH_EVERY_TICKS)
            && let Some(log) = lock(&shared.log).as_mut()
        {
            let _ = log.flush();
        }
    }
}

fn accept_clients(shared: &Arc<Shared>, listener: TcpListener) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let shared = Arc::clone(shared);
        let _ = spawn_named("orkai-client", move || {
            if let Err(err) = serve_client(&shared, stream)
                && err.kind() != io::ErrorKind::UnexpectedEof
            {
                shared.diag(&format!("client error: {err}"));
            }
        });
    }
}

fn serve_client(shared: &Arc<Shared>, mut stream: TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HELLO_TIMEOUT))?;
    let hello = match ClientMsg::read(&mut stream)? {
        ClientMsg::Hello(hello) => hello,
        _ => return Err(io::Error::new(io::ErrorKind::PermissionDenied, "expected hello")),
    };
    if !constant_time_eq(hello.token.as_bytes(), shared.token.as_bytes()) {
        let _ = stream.shutdown(Shutdown::Both);
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "invalid token"));
    }
    stream.set_read_timeout(None)?;

    let id = shared.next_client.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::sync_channel::<Frame>(CLIENT_QUEUE);
    let mut write_stream = stream.try_clone()?;
    spawn_named("orkai-client-writer", move || {
        for frame in rx {
            if write_stream.write_all(&frame).is_err() {
                break;
            }
        }
        let _ = write_stream.shutdown(Shutdown::Both);
    })?;

    let welcome = HolderMsg::Welcome(Welcome {
        agent_id: shared.agent_id,
        protocol: PROTOCOL_VERSION,
        version: env!("CARGO_PKG_VERSION").to_string(),
        holder_pid: std::process::id(),
    });
    let _ = tx.try_send(Arc::new(welcome.to_frame()));
    let _ = tx.try_send(Arc::new(HolderMsg::Status(shared.status()).to_frame()));
    lock(&shared.clients).slots.push(ClientSlot { id, tx, attached: None, used_at: 0 });

    let result = loop {
        match ClientMsg::read(&mut stream) {
            Ok(msg) => shared.handle(id, msg),
            Err(err) => break err,
        }
    };
    shared.fit(|clients| clients.remove(id));
    let _ = stream.shutdown(Shutdown::Both);
    if result.kind() == io::ErrorKind::UnexpectedEof || result.kind() == io::ErrorKind::ConnectionReset {
        Ok(())
    } else {
        Err(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESK: TermSize = TermSize { rows: 40, cols: 120 };
    const PHONE: TermSize = TermSize { rows: 30, cols: 50 };

    fn clients(ids: &[u64]) -> (Clients, Vec<mpsc::Receiver<Frame>>) {
        let mut clients = Clients::default();
        let mut receivers = Vec::new();
        for id in ids {
            let (tx, rx) = mpsc::sync_channel(CLIENT_QUEUE);
            clients.slots.push(ClientSlot { id: *id, tx, attached: None, used_at: 0 });
            receivers.push(rx);
        }
        (clients, receivers)
    }

    #[test]
    fn the_client_that_attached_or_typed_last_sizes_the_agent() {
        let (mut clients, _receivers) = clients(&[1, 2]);
        clients.attach(1, DESK);
        clients.attach(2, PHONE);
        assert_eq!(clients.sized_by, Some(2));
        assert_eq!(clients.claim(1), Some(DESK));
        assert_eq!(clients.claim(2), Some(PHONE));
        assert_eq!(clients.viewers(), 2);
    }

    #[test]
    fn only_the_client_that_sizes_the_agent_resizes_it() {
        let (mut clients, _receivers) = clients(&[1, 2]);
        clients.attach(1, DESK);
        clients.attach(2, PHONE);
        let wider = TermSize { rows: 40, cols: 140 };
        assert_eq!(clients.resize(1, wider), None, "the desk keeps its new size for later");
        assert_eq!(clients.resize(2, TermSize { rows: 50, cols: 30 }), Some(TermSize { rows: 50, cols: 30 }));
        assert_eq!(clients.claim(1), Some(wider));
    }

    #[test]
    fn when_the_client_that_sizes_the_agent_leaves_the_one_used_last_takes_over() {
        let (mut clients, _receivers) = clients(&[1, 2, 3]);
        clients.attach(1, DESK);
        clients.attach(2, PHONE);
        clients.attach(3, TermSize { rows: 20, cols: 40 });
        clients.claim(2);
        assert_eq!(clients.detach(1), None, "the desk did not size the agent");
        assert_eq!(clients.remove(2), Some(TermSize { rows: 20, cols: 40 }));
        assert_eq!(clients.sized_by, Some(3));
        assert_eq!(clients.detach(3), None);
        assert_eq!(clients.sized_by, None);
        assert_eq!(clients.viewers(), 0);
    }

    #[test]
    fn clients_that_only_watch_the_status_never_size_the_agent() {
        let (mut clients, _receivers) = clients(&[1, 2]);
        clients.attach(1, DESK);
        assert_eq!(clients.claim(2), None);
        assert_eq!(clients.resize(2, PHONE), None);
        assert_eq!(clients.remove(2), None);
        assert_eq!(clients.sized_by, Some(1));
    }

    fn runtime_of(holder_pid: u32) -> RuntimeInfo {
        RuntimeInfo {
            holder_pid,
            child_pid: None,
            port: 1,
            token: "token".into(),
            started_at_ms: 1,
            protocol: PROTOCOL_VERSION,
            version: "test".into(),
            exe: None,
        }
    }

    #[test]
    fn a_holder_that_leaves_removes_only_its_own_runtime() {
        let dir = std::env::temp_dir().join(format!("orkai-holder-runtime-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("runtime.json");

        fsutil::write_json_atomic(&file, &runtime_of(2)).unwrap();
        remove_own_runtime(&file, 1).unwrap();
        assert_eq!(fsutil::read_json_opt(&file).unwrap(), Some(runtime_of(2)), "the next run keeps its runtime");

        remove_own_runtime(&file, 2).unwrap();
        assert!(!file.exists(), "the run that wrote it removes it");

        remove_own_runtime(&file, 2).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
