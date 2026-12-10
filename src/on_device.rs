use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{self, EnterAlternateScreen};

use crate::call::{CALL_TIMEOUT, Reported};
use crate::cli::{DEFAULT_SIZE, RawGuard, SUBMIT_DELAY, print_sent};
use crate::devices::{DeviceInfo, Devices};
use crate::model::AgentId;
use crate::paths::Home;
use crate::profiles::Profile;
use crate::pwa::protocol::{AgentView, BotView, BridgeMsg, Overview, PhoneMsg, Screen, Tone, UsageEntry};
use crate::pwa::screen::{BOLD, DEFAULT_COLOR, DIM, INVERSE, ITALIC, TRUECOLOR, UNDERLINE};
use crate::pwa::server::{Outbox, UNKNOWN_ACTION};
use crate::remote::Phase;
use crate::routines::Routine;
use crate::tui::keys;
use crate::util::lock;
use crate::views::SavedView;

const LINK_WAIT: Duration = Duration::from_secs(30);
pub const OFFLINE_WAIT: u64 = 5;
const HEARD_WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(20);
const WATCH: Duration = Duration::from_millis(250);
const SEND_SLACK: Duration = Duration::from_millis(300);
const RGB_MASK: i32 = 0xff;

fn refused(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[derive(Default)]
struct Heard {
    overview: Option<Overview>,
    usage: Option<Vec<UsageEntry>>,
}

struct Collector {
    replies: Sender<BridgeMsg>,
    heard: Arc<Mutex<Heard>>,
}

impl Outbox for Collector {
    fn deliver(&mut self, plain: &[u8]) -> io::Result<()> {
        let Ok(message) = serde_json::from_slice::<BridgeMsg>(plain) else { return Ok(()) };
        match message {
            BridgeMsg::State(overview) => lock(&self.heard).overview = Some(overview),
            BridgeMsg::Usage { entries } => lock(&self.heard).usage = Some(entries),
            BridgeMsg::Welcome { .. } => {}
            reply => self.replies.send(reply).map_err(io::Error::other)?,
        }
        Ok(())
    }
}

pub struct Device {
    devices: Devices,
    id: String,
    name: String,
    replies: Receiver<BridgeMsg>,
    heard: Arc<Mutex<Heard>>,
    calls: AtomicU64,
}

fn pick(listed: &[DeviceInfo], wanted: &str) -> io::Result<DeviceInfo> {
    let found: Vec<&DeviceInfo> = match listed.iter().find(|info| info.id == wanted) {
        Some(info) => vec![info],
        None => listed.iter().filter(|info| info.name.eq_ignore_ascii_case(wanted)).collect(),
    };
    match found.as_slice() {
        [info] => Ok((*info).clone()),
        [] if listed.is_empty() => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no device is called {wanted}; there are no devices yet, add one with: octo device add <link>"),
        )),
        [] => {
            let known: Vec<String> = listed.iter().map(|info| format!("{} ({})", info.name, info.id)).collect();
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no device is called {wanted}; known devices: {}", known.join(", ")),
            ))
        }
        _ => Err(refused(format!("more than one device is called {wanted}; use its id (see octo device list)"))),
    }
}

fn unreachable_phase(info: &DeviceInfo, phase: Phase, note: Option<&str>) -> io::Error {
    let name = &info.name;
    let reason = match phase {
        Phase::Password => {
            format!("{name} asks for its ssh password; give it with: octo device unlock {}", info.id)
        }
        Phase::Unpaired => format!("this computer is no longer paired with {name}; add its link again"),
        Phase::Outdated => format!("{name} runs an Octo that speaks another protocol; update it"),
        _ => format!("{name} cannot be used now: {}", note.unwrap_or("the link was closed")),
    };
    io::Error::other(reason)
}

fn wait_live(devices: &Devices, info: &DeviceInfo, offline_wait: Duration) -> io::Result<()> {
    let until = Instant::now() + LINK_WAIT;
    let mut offline_since: Option<Instant> = None;
    loop {
        let status = devices.status(&info.id).unwrap_or_default();
        offline_since = (status.phase == Phase::Offline).then(|| offline_since.unwrap_or_else(Instant::now));
        match status.phase {
            Phase::Live => return Ok(()),
            phase if phase.stopped() => return Err(unreachable_phase(info, phase, status.note.as_deref())),
            _ if offline_since.is_some_and(|since| since.elapsed() >= offline_wait) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "{} is offline: it did not answer within {} s (raise it with --wait SECONDS)",
                        info.name,
                        offline_wait.as_secs()
                    ),
                ));
            }
            _ if Instant::now() >= until => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{} did not answer within {} s", info.name, LINK_WAIT.as_secs()),
                ));
            }
            _ => thread::sleep(POLL),
        }
    }
}

impl Device {
    pub fn open(home: &Home, wanted: &str, offline_wait: u64) -> io::Result<Self> {
        let devices = Devices::stored(home);
        let info = pick(&devices.list(), wanted)?;
        devices.connect(&info.id).map_err(io::Error::other)?;
        wait_live(&devices, &info, Duration::from_secs(offline_wait))?;
        let (replies, inbox) = mpsc::channel();
        let heard = Arc::new(Mutex::new(Heard::default()));
        devices
            .watch(&info.id, Box::new(Collector { replies, heard: Arc::clone(&heard) }))
            .map_err(io::Error::other)?;
        Ok(Self { devices, id: info.id, name: info.name, replies: inbox, heard, calls: AtomicU64::new(0) })
    }

    fn hear<T>(&self, what: &str, read: impl Fn(&Heard) -> Option<T>) -> io::Result<T> {
        let until = Instant::now() + HEARD_WAIT;
        loop {
            if let Some(found) = read(&lock(&self.heard)) {
                return Ok(found);
            }
            if Instant::now() >= until {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{} has not reported {what} within {} s", self.name, HEARD_WAIT.as_secs()),
                ));
            }
            thread::sleep(POLL);
        }
    }

    pub fn overview(&self) -> io::Result<Overview> {
        self.hear("its state", |heard| heard.overview.clone())
    }

    pub fn usage(&self) -> io::Result<Vec<UsageEntry>> {
        self.hear("its usage", |heard| heard.usage.clone())
    }

    pub fn agent(&self, id: AgentId) -> io::Result<AgentView> {
        self.overview()?
            .agents
            .into_iter()
            .find(|agent| agent.id == id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("agent {id} not found on {}", self.name)))
    }

    pub fn routine(&self, id: u64) -> Option<Routine> {
        let replies = self.call(PhoneMsg::Routine { id }, CALL_TIMEOUT).ok()?;
        replies.into_iter().find_map(|reply| match reply {
            BridgeMsg::Routine(routine) => Some(routine),
            _ => None,
        })
    }

    pub fn bot(&self, id: u64) -> Option<BotView> {
        let replies = self.call(PhoneMsg::Bot { id }, CALL_TIMEOUT).ok()?;
        replies.into_iter().find_map(|reply| match reply {
            BridgeMsg::Bot(bot) => Some(*bot),
            _ => None,
        })
    }

    pub fn profile(&self, id: u64) -> Option<Profile> {
        let replies = self.call(PhoneMsg::Profile { id }, CALL_TIMEOUT).ok()?;
        replies.into_iter().find_map(|reply| match reply {
            BridgeMsg::Profile(profile) => Some(profile),
            _ => None,
        })
    }

    pub fn view(&self, id: u64) -> Option<SavedView> {
        self.overview().ok()?.views.into_iter().find(|view| view.id == id)
    }

    fn lost(&self) -> Option<io::Error> {
        let status = self.devices.status(&self.id).unwrap_or_default();
        (status.phase != Phase::Live).then(|| io::Error::other(format!("the link to {} was lost", self.name)))
    }

    fn post(&self, message: &PhoneMsg) -> io::Result<()> {
        if let Some(lost) = self.lost() {
            return Err(lost);
        }
        self.devices.send(&self.id, message).map_err(io::Error::other)
    }

    pub fn call(&self, message: PhoneMsg, timeout: Duration) -> io::Result<Vec<BridgeMsg>> {
        self.exchange(message, timeout).map(|(replies, _)| replies)
    }

    fn exchange(&self, message: PhoneMsg, timeout: Duration) -> io::Result<(Vec<BridgeMsg>, Vec<BridgeMsg>)> {
        let id = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.post(&PhoneMsg::Call { id, message: Box::new(message) })?;
        let deadline = Instant::now() + timeout;
        let mut tagged = Vec::new();
        let mut loose = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.replies.recv_timeout(left.min(WATCH)) {
                Ok(BridgeMsg::Done { id: done, tagged: true }) if done == id => return Ok((tagged, loose)),
                Ok(BridgeMsg::Done { id: done, tagged: false }) if done == id => return Ok((loose, Vec::new())),
                Ok(BridgeMsg::Done { .. }) => {}
                Ok(BridgeMsg::Reply { id: of, message }) => {
                    if of == id {
                        tagged.push(*message);
                    }
                }
                Ok(BridgeMsg::Notice { text, tone: Tone::Warn }) if text == UNKNOWN_ACTION => {
                    return Err(io::Error::other(format!(
                        "{} runs an older Octo that cannot be driven from here; update it",
                        self.name
                    )));
                }
                Ok(reply) => loose.push(reply),
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(lost) = self.lost() {
                        return Err(lost);
                    }
                    if Instant::now() >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            format!("no answer from {} within {timeout:?}", self.name),
                        ));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other(format!("the link to {} was closed", self.name)));
                }
            }
        }
    }

    pub fn send(&self, agent: AgentId, text: &str, submit: bool, json: bool) -> io::Result<()> {
        self.agent(agent)?;
        if text.is_empty() && !submit {
            return if json { print_sent(agent, submit) } else { Ok(()) };
        }
        self.post(&PhoneMsg::Open { agent, rows: DEFAULT_SIZE.rows, cols: DEFAULT_SIZE.cols })?;
        let typed =
            if submit { PhoneMsg::Send { text: text.to_string() } } else { PhoneMsg::Paste { text: text.to_string() } };
        self.post(&typed)?;
        let (mut replies, loose) = self.exchange(PhoneMsg::Sync, CALL_TIMEOUT)?;
        replies.extend(loose.into_iter().filter(|reply| matches!(reply, BridgeMsg::Notice { .. })));
        if submit && !replies.iter().any(is_problem) {
            thread::sleep(SUBMIT_DELAY + SEND_SLACK);
        }
        self.post(&PhoneMsg::Close)?;
        for reply in &replies {
            if let BridgeMsg::Notice { text, .. } = reply {
                eprintln!("{text}");
            }
        }
        if replies.iter().any(is_problem) {
            return Err(io::Error::other(Reported));
        }
        if json { print_sent(agent, submit) } else { Ok(()) }
    }

    pub fn attach(&self, agent: AgentId) -> io::Result<()> {
        let view = self.agent(agent)?;
        let (cols, rows) = terminal::size()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        terminal::enable_raw_mode()?;
        let guard = RawGuard;
        self.post(&PhoneMsg::Open { agent, rows, cols })?;
        let mut notices = Vec::new();
        let ended = self.stream(agent, &mut notices);
        let _ = self.devices.send(&self.id, &PhoneMsg::Close);
        drop(guard);
        for text in notices {
            eprintln!("{text}");
        }
        ended?;
        println!("detached from #{} {} on {}", view.id, view.name, self.name);
        Ok(())
    }

    fn stream(&self, agent: AgentId, notices: &mut Vec<String>) -> io::Result<()> {
        loop {
            while let Ok(reply) = self.replies.try_recv() {
                match reply {
                    BridgeMsg::Screen(screen) if screen.agent == agent => {
                        let mut stdout = io::stdout().lock();
                        stdout.write_all(paint(&screen).as_bytes())?;
                        stdout.flush()?;
                    }
                    BridgeMsg::Notice { text, .. } => notices.push(text),
                    _ => {}
                }
            }
            if let Some(lost) = self.lost() {
                return Err(lost);
            }
            if !event::poll(POLL)? {
                continue;
            }
            match event::read()? {
                Event::Key(key) => {
                    if keys::is_detach_key(&key) {
                        return Ok(());
                    }
                    if let Some(message) = key_message(&key) {
                        self.post(&message)?;
                    }
                }
                Event::Paste(text) => self.post(&PhoneMsg::Paste { text })?,
                Event::Resize(cols, rows) => self.post(&PhoneMsg::Size { rows, cols })?,
                _ => {}
            }
        }
    }
}

fn is_problem(reply: &BridgeMsg) -> bool {
    matches!(reply, BridgeMsg::Notice { tone: Tone::Error | Tone::Warn, .. })
}

fn key_name(code: KeyCode) -> Option<String> {
    let name = match code {
        KeyCode::Char(c) => return Some(c.to_string()),
        KeyCode::F(number) => return Some(format!("F{number}")),
        KeyCode::Enter => "Enter",
        KeyCode::Backspace => "Backspace",
        KeyCode::Tab | KeyCode::BackTab => "Tab",
        KeyCode::Esc => "Escape",
        KeyCode::Up => "ArrowUp",
        KeyCode::Down => "ArrowDown",
        KeyCode::Left => "ArrowLeft",
        KeyCode::Right => "ArrowRight",
        KeyCode::Home => "Home",
        KeyCode::End => "End",
        KeyCode::Insert => "Insert",
        KeyCode::Delete => "Delete",
        KeyCode::PageUp => "PageUp",
        KeyCode::PageDown => "PageDown",
        _ => return None,
    };
    Some(name.to_string())
}

pub fn key_message(key: &KeyEvent) -> Option<PhoneMsg> {
    if !keys::is_press(key) {
        return None;
    }
    let (ctrl, alt) = (key.modifiers.contains(KeyModifiers::CONTROL), key.modifiers.contains(KeyModifiers::ALT));
    let shift = key.modifiers.contains(KeyModifiers::SHIFT) || key.code == KeyCode::BackTab;
    Some(PhoneMsg::Key { key: key_name(key.code)?, ctrl, alt, shift })
}

fn color_codes(color: i32, base: u8) -> Option<String> {
    match color {
        DEFAULT_COLOR => None,
        palette if palette < TRUECOLOR => Some(format!("{};5;{palette}", base + 8)),
        rgb => {
            let rgb = rgb - TRUECOLOR;
            Some(format!("{};2;{};{};{}", base + 8, (rgb >> 16) & RGB_MASK, (rgb >> 8) & RGB_MASK, rgb & RGB_MASK))
        }
    }
}

fn style(fg: i32, bg: i32, flags: u8) -> String {
    let mut codes = vec!["0".to_string()];
    for (flag, code) in [(BOLD, "1"), (DIM, "2"), (ITALIC, "3"), (UNDERLINE, "4"), (INVERSE, "7")] {
        if flags & flag != 0 {
            codes.push(code.to_string());
        }
    }
    codes.extend(color_codes(fg, 30));
    codes.extend(color_codes(bg, 40));
    format!("\x1b[{}m", codes.join(";"))
}

pub fn paint(screen: &Screen) -> String {
    let mut out = String::from("\x1b[?25l");
    if screen.full {
        out.push_str("\x1b[2J");
    }
    for (row, runs) in &screen.lines {
        out.push_str(&format!("\x1b[{};1H", row + 1));
        for (text, fg, bg, flags) in runs {
            out.push_str(&style(*fg, *bg, *flags));
            out.push_str(text);
        }
        out.push_str("\x1b[0m\x1b[K");
    }
    if let Some((row, col)) = screen.cursor {
        out.push_str(&format!("\x1b[{};{}H\x1b[?25h", row + 1, col + 1));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::Kind;
    use crate::pwa::protocol::Run;
    use crate::remote::Status;

    fn screen(full: bool, lines: Vec<(u16, Vec<Run>)>, cursor: Option<(u16, u16)>) -> Screen {
        Screen { agent: 1, rows: 4, cols: 20, full, cursor, scroll: 0, lines }
    }

    fn info(id: &str, name: &str) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: name.into(),
            address: "octo.example".into(),
            kind: Kind::Link,
            status: Status::default(),
        }
    }

    #[test]
    fn a_device_is_found_by_id_or_by_name_and_an_unknown_one_lists_the_known() {
        let listed = vec![info("aa", "Studio Mac"), info("bb", "deploy@build")];
        assert_eq!(pick(&listed, "bb").unwrap().name, "deploy@build");
        assert_eq!(pick(&listed, "studio mac").unwrap().id, "aa");
        let err = pick(&listed, "laptop").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(err.to_string().contains("Studio Mac (aa), deploy@build (bb)"), "{err}");
        let err = pick(&[], "laptop").unwrap_err();
        assert!(err.to_string().contains("octo device add"), "{err}");
    }

    #[test]
    fn two_devices_with_one_name_are_never_guessed() {
        let listed = vec![info("aa", "Mac"), info("bb", "mac")];
        let err = pick(&listed, "Mac").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(pick(&listed, "bb").unwrap().id, "bb");
    }

    #[test]
    fn a_locked_server_points_to_unlock() {
        let locked = unreachable_phase(&info("cc", "deploy@build"), Phase::Password, None);
        assert!(locked.to_string().contains("octo device unlock cc"), "{locked}");
    }

    #[test]
    fn keys_become_the_names_the_bridge_reads() {
        let key = |code, modifiers| key_message(&KeyEvent::new(code, modifiers));
        assert_eq!(
            key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(PhoneMsg::Key { key: "c".into(), ctrl: true, alt: false, shift: false })
        );
        assert_eq!(
            key(KeyCode::BackTab, KeyModifiers::SHIFT),
            Some(PhoneMsg::Key { key: "Tab".into(), ctrl: false, alt: false, shift: true })
        );
        assert_eq!(
            key(KeyCode::Up, KeyModifiers::ALT),
            Some(PhoneMsg::Key { key: "ArrowUp".into(), ctrl: false, alt: true, shift: false })
        );
        assert_eq!(
            key(KeyCode::F(5), KeyModifiers::NONE),
            Some(PhoneMsg::Key { key: "F5".into(), ctrl: false, alt: false, shift: false })
        );
        assert_eq!(key(KeyCode::CapsLock, KeyModifiers::NONE), None);
    }

    #[test]
    fn a_screen_is_painted_row_by_row_with_its_colors_and_cursor() {
        let rows = vec![
            (
                0,
                vec![
                    ("plain ".to_string(), DEFAULT_COLOR, DEFAULT_COLOR, 0),
                    ("bold".to_string(), 2, 4, BOLD | INVERSE),
                ],
            ),
            (2, vec![("rgb".to_string(), TRUECOLOR + 0x0a141e, DEFAULT_COLOR, UNDERLINE)]),
        ];
        let painted = paint(&screen(true, rows, Some((2, 3))));
        assert!(painted.starts_with("\x1b[?25l\x1b[2J"));
        assert!(painted.contains("\x1b[1;1H\x1b[0mplain \x1b[0;1;7;38;5;2;48;5;4mbold\x1b[0m\x1b[K"), "{painted:?}");
        assert!(painted.contains("\x1b[3;1H\x1b[0;4;38;2;10;20;30mrgb"), "{painted:?}");
        assert!(painted.ends_with("\x1b[3;4H\x1b[?25h"));
        let partial = paint(&screen(false, Vec::new(), None));
        assert_eq!(partial, "\x1b[?25l", "nothing changed and no cursor: only hide it");
    }
}
