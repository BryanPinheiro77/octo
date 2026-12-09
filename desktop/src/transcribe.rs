use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use orkai::config::Config;
use orkai::paths::Home;
use orkai::transcribe::Engine;
use orkai::util::lock;
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::link::Link;
use crate::settings::{self, Settings};

pub const AVAILABLE: bool = true;

const EVENT: &str = "transcribe";
const METER_EVENT: &str = "transcribe-meter";
const METER_LEASE: Duration = Duration::from_secs(4);
const METER_WATCH: Duration = Duration::from_millis(500);
const SIDECAR: &str = include_str!("transcribe_sidecar.py");
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
const MAX_HISTORY: usize = 200;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranscribeStatus {
    pub available: bool,
    pub installed: bool,
    pub running: bool,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    note: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Mic {
    index: u32,
    name: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    at: u64,
    text: String,
}

#[derive(Default)]
pub struct Transcribe {
    running: Mutex<Option<Running>>,
    meter: Mutex<Option<Meter>>,
}

struct Meter {
    child: Child,
    _stdin: ChildStdin,
    device: String,
    lease: Instant,
}

impl Drop for Meter {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Running {
    child: Child,
    stdin: ChildStdin,
    args: Vec<String>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"quit\n");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn dir(home: &Home) -> PathBuf {
    home.root().join("transcribe")
}

fn python_exe(home: &Home) -> PathBuf {
    let python = dir(home).join("python");
    if cfg!(windows) { python.join("python.exe") } else { python.join("bin").join("python3") }
}

fn sidecar_file(home: &Home) -> PathBuf {
    dir(home).join("sidecar.py")
}

fn models_dir(home: &Home) -> PathBuf {
    dir(home).join("models")
}

fn history_file(home: &Home) -> PathBuf {
    dir(home).join("history.jsonl")
}

fn log_file(home: &Home) -> PathBuf {
    dir(home).join("sidecar.log")
}

fn marker(home: &Home, engine: Engine) -> PathBuf {
    dir(home).join(format!("installed-{}.txt", engine.label()))
}

fn installed(home: &Home, engine: Engine) -> bool {
    python_exe(home).exists() && marker(home, engine).exists()
}

fn standalone_python() -> Result<(&'static str, &'static str), String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok((
            "https://github.com/astral-sh/python-build-standalone/releases/download/20261201/cpython-3.12.16%2B20261201-x86_64-pc-windows-msvc-install_only.tar.gz",
            "67d952ecde2c1e0b8d1ccc2912944e44399a7b6d67e5d23184d63c8ae6e8f4fa",
        )),
        ("macos", "aarch64") => Ok((
            "https://github.com/astral-sh/python-build-standalone/releases/download/20261201/cpython-3.12.16%2B20261201-aarch64-apple-darwin-install_only.tar.gz",
            "0e261d16dc690890b864c7e4895dd353b2b90d53177822ad3c16c5949e1417c2",
        )),
        ("macos", "x86_64") => Ok((
            "https://github.com/astral-sh/python-build-standalone/releases/download/20261201/cpython-3.12.16%2B20261201-x86_64-apple-darwin-install_only.tar.gz",
            "5f511089f588c511ed3c26bbbc1de5047dcbead229d2a715160f4dd159c0180e",
        )),
        ("linux", "x86_64") => Ok((
            "https://github.com/astral-sh/python-build-standalone/releases/download/20261201/cpython-3.12.16%2B20261201-x86_64-unknown-linux-gnu-install_only.tar.gz",
            "ed82eead6b80ced86c75b6c7ecaa204e2dc4cb5b780eea0475f68414595afe55",
        )),
        (os, arch) => Err(format!("Octo does not bundle a Python for {os} {arch} yet.")),
    }
}

fn pip_packages(engine: Engine) -> Vec<&'static str> {
    let mut packages = vec!["sounddevice", "numpy", "pynput"];
    match engine {
        Engine::FasterWhisper => packages.push("faster-whisper"),
        Engine::WhisperCpp => packages.push("pywhispercpp"),
    }
    packages
}

#[cfg(windows)]
fn hide(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide(_command: &mut Command) {}

fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    hide(&mut command);
    command
}

fn report(channel: &Channel<Progress>, note: impl Into<String>) {
    let _ = channel.send(Progress { note: note.into() });
}

fn download_python(home: &Home, channel: &Channel<Progress>) -> Result<(), String> {
    if python_exe(home).exists() {
        return Ok(());
    }
    let (url, sha256) = standalone_python()?;
    report(channel, "Downloading Python…");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(600)))
        .https_only(true)
        .user_agent(format!("orkai/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|err| format!("{url}: {err}"))?;
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD_BYTES)
        .read_to_vec()
        .map_err(|err| format!("{url}: {err}"))?;
    if !orkai::update::sha256_hex(&bytes).eq_ignore_ascii_case(sha256) {
        return Err("the downloaded Python did not match its checksum".to_string());
    }
    let base = dir(home);
    std::fs::create_dir_all(&base).map_err(|err| err.to_string())?;
    let tarball = base.join("python.tar.gz");
    std::fs::write(&tarball, &bytes).map_err(|err| err.to_string())?;
    report(channel, "Unpacking Python…");
    let status = hidden("tar")
        .arg("-xzf")
        .arg(&tarball)
        .arg("-C")
        .arg(&base)
        .status()
        .map_err(|err| format!("could not run tar: {err}"))?;
    let _ = std::fs::remove_file(&tarball);
    if !status.success() {
        return Err("could not unpack Python".to_string());
    }
    if !python_exe(home).exists() {
        return Err("the Python package did not contain the expected files".to_string());
    }
    Ok(())
}

fn pip_install(home: &Home, engine: Engine, channel: &Channel<Progress>) -> Result<(), String> {
    report(channel, "Installing the transcription engine…");
    let mut command = hidden(python_exe(home));
    command
        .arg("-m")
        .arg("pip")
        .arg("install")
        .arg("--disable-pip-version-check")
        .arg("--no-input")
        .args(pip_packages(engine))
        .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
        .env("HF_HOME", models_dir(home));
    let status = command.status().map_err(|err| format!("could not run pip: {err}"))?;
    if !status.success() {
        return Err("could not install the transcription engine".to_string());
    }
    Ok(())
}

fn install(home: &Home, engine: Engine, channel: &Channel<Progress>) -> Result<(), String> {
    std::fs::create_dir_all(dir(home)).map_err(|err| err.to_string())?;
    download_python(home, channel)?;
    pip_install(home, engine, channel)?;
    std::fs::write(sidecar_file(home), SIDECAR).map_err(|err| err.to_string())?;
    std::fs::write(marker(home, engine), engine.label()).map_err(|err| err.to_string())?;
    report(channel, "Ready.");
    Ok(())
}

fn args_of(config: &Config) -> Vec<String> {
    vec![
        "--engine".into(),
        config.transcribe_engine.label().into(),
        "--model".into(),
        config.transcribe_model.clone(),
        "--compute".into(),
        config.transcribe_compute.label().into(),
        "--language".into(),
        config.transcribe_language.clone(),
        "--device".into(),
        config.transcribe_mic.clone().unwrap_or_default(),
        "--shortcut".into(),
        config.transcribe_shortcut.clone(),
    ]
}

fn append_history(home: &Home, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let entry = Entry { at: orkai::util::now_ms(), text: text.to_string() };
    if let Ok(line) = serde_json::to_string(&entry)
        && let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(history_file(home))
    {
        let _ = writeln!(file, "{line}");
    }
}

fn read_history(home: &Home) -> Vec<Entry> {
    let Ok(text) = std::fs::read_to_string(history_file(home)) else { return Vec::new() };
    let mut entries: Vec<Entry> = text.lines().filter_map(|line| serde_json::from_str::<Entry>(line).ok()).collect();
    entries.reverse();
    entries.truncate(MAX_HISTORY);
    entries
}

fn spawn(app: &AppHandle, home: &Home, config: &Config) -> Result<Running, String> {
    let args = args_of(config);
    std::fs::write(sidecar_file(home), SIDECAR)
        .map_err(|err| format!("could not write the transcription script: {err}"))?;
    let mut command = hidden(python_exe(home));
    let errors = std::fs::File::create(log_file(home)).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
    command
        .arg(sidecar_file(home))
        .args(&args)
        .env("HF_HOME", models_dir(home))
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(errors);
    let mut child = command.spawn().map_err(|err| format!("could not start transcription: {err}"))?;
    let stdin = child.stdin.take().ok_or_else(|| "transcription has no input".to_string())?;
    let stdout = child.stdout.take().ok_or_else(|| "transcription has no output".to_string())?;
    let app = app.clone();
    let home = home.clone();
    thread::Builder::new()
        .name("orkai-desktop-transcribe".into())
        .spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
                if let Some(text) = message.get("text").and_then(|value| value.as_str()) {
                    append_history(&home, text);
                }
                let _ = app.emit(EVENT, &message);
            }
            let _ = app.emit(EVENT, serde_json::json!({ "status": "stopped" }));
        })
        .map_err(|err| err.to_string())?;
    Ok(Running { child, stdin, args })
}

fn spawn_meter(app: &AppHandle, home: &Home, device: &str) -> Result<Meter, String> {
    let mut child = hidden(python_exe(home))
        .arg(sidecar_file(home))
        .arg("--meter")
        .arg("--device")
        .arg(device)
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("could not listen to the microphone: {err}"))?;
    let stdin = child.stdin.take().ok_or_else(|| "the microphone meter has no input".to_string())?;
    let stdout = child.stdout.take().ok_or_else(|| "the microphone meter has no output".to_string())?;
    let app = app.clone();
    thread::Builder::new()
        .name("orkai-desktop-transcribe-meter".into())
        .spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
                let _ = app.emit(METER_EVENT, &message);
            }
        })
        .map_err(|err| err.to_string())?;
    Ok(Meter { child, _stdin: stdin, device: device.to_string(), lease: Instant::now() })
}

fn watch_meter(app: AppHandle) {
    let state = app.state::<Transcribe>();
    loop {
        thread::sleep(METER_WATCH);
        let mut meter = lock(&state.meter);
        if meter.as_ref().is_none_or(|meter| meter.lease.elapsed() >= METER_LEASE) {
            *meter = None;
            return;
        }
    }
}

// Never run on the thread that handles a command: a synchronous command runs
// on the main thread, and building the pill window or spawning the process
// there blocks the whole UI. Do the work on a thread of our own, the way the
// island does, so turning transcription on or off never freezes Octo.
pub fn apply(app: &AppHandle) {
    let app = app.clone();
    let _ = thread::Builder::new().name("orkai-desktop-transcribe-apply".into()).spawn(move || apply_now(&app));
}

fn apply_now(app: &AppHandle) {
    let link = app.state::<Link>();
    let hub = link.hub();
    let config = hub.launcher().config().clone();
    let home = hub.store().home().clone();
    let wanted = config.transcribe_enabled && installed(&home, config.transcribe_engine);
    crate::dictate::show(app, wanted && config.transcribe_pill);
    let state = app.state::<Transcribe>();
    let mut running = lock(&state.running);
    if !wanted {
        *running = None;
        return;
    }
    if running.as_ref().is_some_and(|session| session.args == args_of(&config)) {
        return;
    }
    *running = None;
    match spawn(app, &home, &config) {
        Ok(session) => *running = Some(session),
        Err(err) => {
            let _ = app.emit(EVENT, serde_json::json!({ "error": err }));
        }
    }
}

pub fn on_launch(app: &AppHandle) {
    apply(app);
}

fn send_command(app: &AppHandle, command: &str) -> Result<(), String> {
    let state = app.state::<Transcribe>();
    let mut running = lock(&state.running);
    let session = running.as_mut().ok_or_else(|| "transcription is not running".to_string())?;
    session.stdin.write_all(format!("{command}\n").as_bytes()).map_err(|err| err.to_string())
}

#[tauri::command]
pub fn transcribe_status(app: AppHandle, link: State<'_, Link>) -> TranscribeStatus {
    let home = link.hub().store().home().clone();
    let engine = link.hub().launcher().config().transcribe_engine;
    let running = lock(&app.state::<Transcribe>().running).is_some();
    TranscribeStatus { available: AVAILABLE, installed: installed(&home, engine), running }
}

#[tauri::command(async)]
pub fn transcribe_install(link: State<'_, Link>, channel: Channel<Progress>) -> Result<(), String> {
    let home = link.hub().store().home().clone();
    let engine = link.hub().launcher().config().transcribe_engine;
    install(&home, engine, &channel)
}

#[tauri::command(async)]
pub fn transcribe_mics(link: State<'_, Link>) -> Result<Vec<Mic>, String> {
    let home = link.hub().store().home().clone();
    if !python_exe(&home).exists() {
        return Ok(Vec::new());
    }
    std::fs::write(sidecar_file(&home), SIDECAR).map_err(|err| err.to_string())?;
    let output = hidden(python_exe(&home))
        .arg(sidecar_file(&home))
        .arg("--list-mics")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err("could not read the microphones".to_string());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line)
            && let Some(mics) = value.get("mics")
            && let Ok(list) = serde_json::from_value::<Vec<Mic>>(mics.clone())
        {
            return Ok(list);
        }
    }
    Ok(Vec::new())
}

#[tauri::command]
pub fn transcribe_set_enabled(app: AppHandle, link: State<'_, Link>, on: bool) -> Result<Settings, String> {
    let config = Config { transcribe_enabled: on, ..link.hub().launcher().config().clone() };
    let settings = settings::save(link.hub(), config)?;
    apply(&app);
    Ok(settings)
}

#[tauri::command]
pub fn transcribe_command(app: AppHandle, action: String) -> Result<(), String> {
    match action.as_str() {
        "start" | "stop" | "pause" | "resume" => send_command(&app, &action),
        _ => Err("unknown transcription command".to_string()),
    }
}

// Settings calls this every second or two while the microphone row is on
// screen. The meter is its own short-lived process, and it stops on its own
// once the calls stop, so leaving Settings never leaves a microphone open.
#[tauri::command(async)]
pub fn transcribe_meter(app: AppHandle, link: State<'_, Link>, device: Option<String>) -> Result<(), String> {
    let home = link.hub().store().home().clone();
    if !python_exe(&home).exists() {
        return Ok(());
    }
    let device = device.unwrap_or_default();
    let state = app.state::<Transcribe>();
    let mut meter = lock(&state.meter);
    if let Some(current) = meter.as_mut()
        && current.device == device
    {
        current.lease = Instant::now();
        return Ok(());
    }
    let watch = meter.is_none();
    *meter = None;
    std::fs::write(sidecar_file(&home), SIDECAR).map_err(|err| err.to_string())?;
    *meter = Some(spawn_meter(&app, &home, &device)?);
    drop(meter);
    if watch {
        let app = app.clone();
        thread::Builder::new()
            .name("orkai-desktop-transcribe-meter-watch".into())
            .spawn(move || watch_meter(app))
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn transcribe_history(link: State<'_, Link>) -> Vec<Entry> {
    read_history(&link.hub().store().home().clone())
}

#[tauri::command]
pub fn transcribe_clear_history(link: State<'_, Link>) -> Result<(), String> {
    let path = history_file(&link.hub().store().home().clone());
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use orkai::transcribe::{Compute, DEFAULT_MODEL, DEFAULT_SHORTCUT};

    use super::*;

    #[test]
    fn the_pip_packages_follow_the_engine_and_always_bring_audio_and_typing() {
        let faster = pip_packages(Engine::FasterWhisper);
        assert!(faster.contains(&"faster-whisper"));
        assert!(faster.contains(&"sounddevice") && faster.contains(&"pynput") && faster.contains(&"numpy"));
        assert!(!faster.contains(&"pywhispercpp"));
        let cpp = pip_packages(Engine::WhisperCpp);
        assert!(cpp.contains(&"pywhispercpp"));
        assert!(!cpp.contains(&"faster-whisper"));
    }

    #[test]
    fn the_sidecar_arguments_carry_every_choice_from_the_config() {
        let config = Config {
            transcribe_engine: Engine::WhisperCpp,
            transcribe_model: "small".into(),
            transcribe_compute: Compute::Cpu,
            transcribe_language: "pt".into(),
            transcribe_mic: Some("USB Mic".into()),
            transcribe_shortcut: DEFAULT_SHORTCUT.into(),
            ..Config::default()
        };
        let args = args_of(&config);
        let value_of = |flag: &str| args.windows(2).find(|pair| pair[0] == flag).map(|pair| pair[1].clone());
        assert_eq!(value_of("--engine").as_deref(), Some("whisper-cpp"));
        assert_eq!(value_of("--model").as_deref(), Some("small"));
        assert_eq!(value_of("--compute").as_deref(), Some("cpu"));
        assert_eq!(value_of("--language").as_deref(), Some("pt"));
        assert_eq!(value_of("--device").as_deref(), Some("USB Mic"));
        assert_eq!(value_of("--shortcut").as_deref(), Some(DEFAULT_SHORTCUT));
    }

    #[test]
    fn a_missing_microphone_becomes_an_empty_device_so_the_sidecar_uses_the_default() {
        let config = Config { transcribe_mic: None, transcribe_model: DEFAULT_MODEL.into(), ..Config::default() };
        let args = args_of(&config);
        let device = args.windows(2).find(|pair| pair[0] == "--device").map(|pair| pair[1].clone());
        assert_eq!(device, Some(String::new()));
    }

    #[test]
    fn the_history_round_trips_newest_first_and_skips_blank_text() {
        let base =
            std::env::temp_dir().join(format!("octo-transcribe-{}-{}", std::process::id(), orkai::util::now_ms()));
        let home = Home::at(&base);
        std::fs::create_dir_all(dir(&home)).unwrap();
        append_history(&home, "first");
        append_history(&home, "   ");
        append_history(&home, "second");
        let entries = read_history(&home);
        let texts: Vec<&str> = entries.iter().map(|entry| entry.text.as_str()).collect();
        assert_eq!(texts, vec!["second", "first"], "newest first, blank skipped");
        std::fs::remove_dir_all(&base).ok();
    }

    const GESTURE_CHECK: &str = r#"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("sidecar", sys.argv[1])
sidecar = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sidecar)

class Clock:
    now = 0.0
    def __call__(self):
        return self.now

class Timer:
    made = []
    def __init__(self, delay, fire):
        self.delay = delay
        self.fire = fire
        Timer.made.append(self)
    def start(self):
        pass
    def cancel(self):
        pass

def timer_of(delay):
    return [made for made in Timer.made if made.delay == delay][-1]

def run(steps, delayed=False):
    sent, clock = [], Clock()
    Timer.made = []
    gesture = sidecar.Gesture(sent.append, clock=clock, timer=Timer, delayed=delayed)
    for step in steps:
        if step == "lapse":
            timer_of(sidecar.Gesture.DOUBLE).fire()
        elif step == "arm":
            timer_of(sidecar.Gesture.ARM).fire()
        elif isinstance(step, float):
            clock.now += step
        else:
            getattr(gesture, step)()
    return sent

assert run(["press", 1.0, "release"]) == ["start", "stop"], "a hold dictates only while held"
assert run(["press", 0.1, "release", 0.1, "press", 0.1, "release", 9.0]) == ["start"], "a double tap latches"
latched_then_tap = ["press", 0.1, "release", 0.1, "press", 0.1, "release", 9.0, "press", 0.1, "release"]
assert run(latched_then_tap) == ["start", "stop"], "the next tap ends a latch"
assert run(["press", 0.1, "release", "lapse"]) == ["start", "stop"], "a lone tap ends like a short hold"
assert run(["press", 0.2, "cancel", 0.2, "release"]) == ["start", "cancel"], "another key during a one-key shortcut drops the recording"
assert run(["press", "cancel", "release", 1.0, "press", 1.0, "release"]) == ["start", "cancel", "start", "stop"], "the shortcut works again after a cancel"
assert run(["press", 0.1, "release", 0.1, "press", "cancel", "release", 1.0]) == ["start", "cancel"], "a cancel also ends a latch"
assert run(["press", 0.1, "release", "lapse"]) == ["start", "stop"], "an immediate gesture is not delayed"
assert run(["press", "cancel", "arm", "release"], delayed=True) == [], "another key first: the mic never starts"
assert run(["press", "cancel", "release", 1.0, "press", "arm", 1.0, "release"], delayed=True) == ["start", "stop"], "and the key works again"
assert run(["press", 0.05, "release", "lapse"], delayed=True) == [], "a lone tap never starts the mic"
assert run(["press", "arm", 1.0, "release"], delayed=True) == ["start", "stop"], "a hold starts after the delay and stops on release"
assert run(["press", "arm", 0.1, "release", "lapse"], delayed=True) == ["start", "stop"], "a short hold ends like a tap"
assert run(["press", "arm", "cancel", 0.2, "release"], delayed=True) == ["start", "cancel"], "another key after the start drops the recording"
assert run(["press", 0.05, "release", 0.1, "press", 0.05, "release", 9.0], delayed=True) == ["start"], "a double tap latches and starts then"
assert run(["press", 0.05, "release", 0.1, "press", "arm", 0.1, "release", 9.0], delayed=True) == ["start"], "a start already sent is not sent again"
latched = ["press", 0.05, "release", 0.1, "press", 0.05, "release", 9.0]
assert run(latched + ["press", 0.05, "release"], delayed=True) == ["start", "stop"], "the next tap ends a latch"
assert run(["press", 0.05, "release", 0.1, "press", "cancel", "release", 1.0], delayed=True) == ["start", "cancel"], "a cancel also ends a latch"
assert sidecar.is_single_modifier("<shift>") and sidecar.is_single_modifier("ctrl_l") and sidecar.is_single_modifier("<cmd>")
assert not sidecar.is_single_modifier("<f9>") and not sidecar.is_single_modifier("<ctrl>+<shift>")
assert not sidecar.is_single_modifier("<ctrl>+d") and not sidecar.is_single_modifier("d") and not sidecar.is_single_modifier("")
assert sidecar.normalize_shortcut("<f9>") == "<f9>", "one function key is a whole shortcut"
assert sidecar.normalize_shortcut("<ctrl>") == "<ctrl>", "one modifier is a whole shortcut"
assert sidecar.languages_of("pt, en") == ["pt", "en"]
assert sidecar.languages_of("") == []
assert sidecar.normalize_shortcut("<ctrl>+<shift>+space") == "<ctrl>+<shift>+<space>", "an old saved shortcut still parses"
assert sidecar.normalize_shortcut("<ctrl>+<space>") == "<ctrl>+<space>"
assert sidecar.normalize_shortcut("<ctrl>+d") == "<ctrl>+d"
assert not sidecar.heard(None), "no recording is never transcribed"
assert sidecar.loudness(0.0) == 0.0 and sidecar.loudness(10.0) == 1.0
print("ok")
"#;

    fn system_python() -> Option<&'static str> {
        let candidates: &[&'static str] = if cfg!(windows) { &["python", "py"] } else { &["python3", "python"] };
        candidates
            .iter()
            .copied()
            .find(|program| Command::new(program).arg("--version").output().is_ok_and(|output| output.status.success()))
    }

    #[test]
    fn the_shortcut_holds_to_dictate_and_a_double_tap_latches_until_the_next_tap() {
        let Some(python) = system_python() else {
            eprintln!("no Python on this machine; the shortcut gestures are not checked here");
            return;
        };
        let base = std::env::temp_dir().join(format!("octo-gesture-{}-{}", std::process::id(), orkai::util::now_ms()));
        std::fs::create_dir_all(&base).unwrap();
        let sidecar = base.join("sidecar.py");
        let check = base.join("check.py");
        std::fs::write(&sidecar, SIDECAR).unwrap();
        std::fs::write(&check, GESTURE_CHECK).unwrap();
        let output = Command::new(python).arg(&check).arg(&sidecar).output().unwrap();
        std::fs::remove_dir_all(&base).ok();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
    }

    #[test]
    fn a_platform_without_a_bundled_python_is_reported_rather_than_guessed() {
        if standalone_python().is_err() {
            assert!(standalone_python().unwrap_err().contains("does not bundle"));
        }
    }
}
