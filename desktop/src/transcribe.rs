use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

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
    let mut command = hidden(python_exe(home));
    command
        .arg(sidecar_file(home))
        .args(&args)
        .env("HF_HOME", models_dir(home))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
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

pub fn apply(app: &AppHandle) {
    let link = app.state::<Link>();
    let hub = link.hub();
    let config = hub.launcher().config().clone();
    let home = hub.store().home().clone();
    let wanted = config.transcribe_enabled && installed(&home, config.transcribe_engine);
    set_pill(app, wanted && config.transcribe_pill);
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

const PILL_LABEL: &str = "dictate";
const PILL_WIDTH: f64 = 208.0;
const PILL_HEIGHT: f64 = 56.0;
const PILL_MARGIN: f64 = 48.0;

fn set_pill(app: &AppHandle, show: bool) {
    let exists = app.get_webview_window(PILL_LABEL).is_some();
    if show && !exists {
        if let Err(err) = open_pill(app) {
            let _ = app.emit(EVENT, serde_json::json!({ "error": err.to_string() }));
        }
    } else if !show
        && exists
        && let Some(window) = app.get_webview_window(PILL_LABEL)
    {
        let _ = window.destroy();
    }
}

fn open_pill(app: &AppHandle) -> tauri::Result<()> {
    let window = tauri::WebviewWindowBuilder::new(app, PILL_LABEL, tauri::WebviewUrl::App("dictate.html".into()))
        .title("Octo")
        .inner_size(PILL_WIDTH, PILL_HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .build()?;
    place_pill(&window);
    Ok(())
}

fn place_pill(window: &tauri::WebviewWindow) {
    let monitor = window.current_monitor().ok().flatten().or_else(|| window.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let area = monitor.size();
        let origin = monitor.position();
        let scale = monitor.scale_factor();
        let width = (PILL_WIDTH * scale).round() as i32;
        let height = (PILL_HEIGHT * scale).round() as i32;
        let margin = (PILL_MARGIN * scale).round() as i32;
        let x = origin.x + (area.width as i32 - width) / 2;
        let y = origin.y + area.height as i32 - height - margin;
        let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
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
        "start" | "stop" => send_command(&app, &action),
        _ => Err("unknown transcription command".to_string()),
    }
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

    #[test]
    fn a_platform_without_a_bundled_python_is_reported_rather_than_guessed() {
        if standalone_python().is_err() {
            assert!(standalone_python().unwrap_err().contains("does not bundle"));
        }
    }
}
