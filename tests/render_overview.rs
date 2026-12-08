use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use orkai::config::Config;
use orkai::launch::Launcher;
use orkai::model::{
    AgentId, AgentKind, AgentRecord, AgentState, ExitInfo, NestedAgent, NewAgent, StatusReport, TestReport, TestState,
    UiState, Worktree,
};
use orkai::paths::Home;
use orkai::protocol::HolderMsg;
use orkai::pwa::bridge::{Info, Phase};
use orkai::pwa::qr::Qr;
use orkai::pwa::tunnel::TunnelKind;
use orkai::store::Store;
use orkai::subagents::Subagent;
use orkai::tui::app::{App, AppEvent, Confirm, Hit, Link, PairingCode, Prompt, View};
use orkai::tui::view::TermView;
use orkai::tui::{render, theme};
use orkai::usage::{self, Limits, Problem, Usage, Window};
use orkai::util::now_ms;
use orkai::worktree::Changes;

const WIDTH: u16 = 150;
const HEIGHT: u16 = 40;
static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Scenario {
    app: App,
    events: mpsc::Receiver<AppEvent>,
    dir: PathBuf,
}

impl Drop for Scenario {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn scenario() -> Scenario {
    let dir = std::env::temp_dir().join(format!(
        "orkai-render-{}-{}-{}",
        std::process::id(),
        now_ms(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let store = Store::open(Home::at(dir.join("home"))).unwrap();
    store.create_session("session-2").unwrap();
    store.create_session("session-3").unwrap();
    let agents = [
        (
            "acme/web",
            "checkout-redesign",
            AgentKind::Claude,
            AgentState::Done,
            "Running design update and committing changes",
        ),
        (
            "acme/mobile",
            "simulator-builds",
            AgentKind::Claude,
            AgentState::Done,
            "Building and launching both apps in simulators",
        ),
        ("studio/game", "physics-merge", AgentKind::Claude, AgentState::Working, "Merging the new physics engine"),
        ("studio/game", "localhost-server", AgentKind::Terminal, AgentState::Idle, "npm run dev"),
        ("studio/assets", "term-3", AgentKind::Terminal, AgentState::Working, "node server.js"),
        (
            "studio/assets",
            "npm-start-error",
            AgentKind::Codex,
            AgentState::Idle,
            "Killing stale server process and restarting npm start",
        ),
        ("studio/assets", "sidebar-sessions", AgentKind::Claude, AgentState::Paused, "Session side panel"),
        (
            "lab/infra",
            "container-ssh-access",
            AgentKind::Claude,
            AgentState::Idle,
            "Retrieving container SSH credentials",
        ),
        ("orkai/cli", "folder-icon-update", AgentKind::Claude, AgentState::Done, "Folder icon update"),
        (
            "orkai/cli",
            "docker-install",
            AgentKind::Claude,
            AgentState::Working,
            "Installing Docker inside the container",
        ),
    ];
    let offset = |index: usize| (index as u64 + 1) * 97_000;
    let mut ids = Vec::new();
    for (index, (project, name, kind, _, _)) in agents.iter().enumerate() {
        let cwd = dir.join(project);
        std::fs::create_dir_all(&cwd).unwrap();
        let mut record = store
            .create_agent(NewAgent {
                session: "default".into(),
                name: (*name).into(),
                kind: *kind,
                cwd,
                task: String::new(),
            })
            .unwrap();
        record.created_at_ms -= offset(index) * 9;
        store.save_agent(&record).unwrap();
        ids.push(record.id);
    }
    let launcher = Launcher::new(store, Config::default(), &std::env::current_exe().unwrap()).unwrap();
    let (tx, events) = mpsc::channel();
    let mut app = App::new(launcher, tx, Rect::new(0, 0, WIDTH, HEIGHT)).unwrap();
    let now = now_ms();
    for (index, (id, (_, _, _, state, activity))) in ids.iter().zip(agents.iter()).enumerate() {
        let entry = app.agents.get_mut(id).unwrap();
        let offset = offset(index);
        entry.link = Link::Connecting(0);
        entry.status = Some(StatusReport {
            state: *state,
            state_since_ms: now - offset / 3,
            turn_started_ms: (*state == AgentState::Working).then_some(now - offset / 2),
            last_turn_ms: matches!(state, AgentState::Done | AgentState::Idle).then_some(60_000),
            started_at_ms: now - offset * 9,
            title: String::new(),
            activity: (*activity).into(),
            rows: 24,
            cols: 80,
            exit: None,
            nested: None,
            viewers: None,
            test: None,
            input_at_ms: now - index as u64 * 1_000,
        });
    }
    app.where_dir = dir.join("studio/game");
    app.hostname = "workstation".into();
    app.selected = Some(ids[4]);
    Scenario { app, events, dir }
}

fn render(app: &mut App) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
    terminal.draw(|frame| render::draw(frame, app)).unwrap();
    terminal.backend().buffer().clone()
}

fn text(buffer: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn color_json(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("\"#{r:02x}{g:02x}{b:02x}\""),
        Color::Reset => "null".into(),
        other => format!("\"{other:?}\""),
    }
}

fn dump(buffer: &Buffer, path: &str) {
    let mut cells = Vec::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            cells.push(format!(
                "[{},{},{},{}]",
                serde_json::to_string(cell.symbol()).unwrap(),
                color_json(cell.fg),
                color_json(cell.bg),
                cell.modifier.contains(Modifier::BOLD)
            ));
        }
    }
    let json = format!(
        "{{\"width\":{},\"height\":{},\"cells\":[{}]}}",
        buffer.area.width,
        buffer.area.height,
        cells.join(",")
    );
    std::fs::write(path, json).unwrap();
}

#[test]
fn overview_shows_sessions_stats_projects_and_composer() {
    let mut scenario = scenario();
    let now = now_ms();
    let window =
        |used_percent, minutes: u64| Some(Window { used_percent, resets_at_ms: Some(now + minutes * 60_000 + 30_000) });
    let usage = |session, weekly| Usage {
        limits: Some(Limits { session, weekly, ..Limits::default() }),
        problem: None,
        updated_at_ms: Some(now - 34_000),
    };
    scenario.app.usage.insert(AgentKind::Claude, usage(window(62.0, 134), window(23.0, 6_060)));
    scenario.app.usage.insert(AgentKind::Codex, usage(window(12.0, 221), window(76.0, 3_480)));
    let buffer = render(&mut scenario.app);
    if let Ok(path) = std::env::var("ORKAI_RENDER_DUMP") {
        dump(&buffer, &path);
    }
    let screen = text(&buffer);
    for expected in [
        "› default",
        "session-2",
        "+ new session",
        "agents",
        "working",
        "paused",
        "done",
        "acme/web",
        "studio/assets",
        "checkout-redesign",
        "localhost-server",
        "Running design update",
        "write a task",
        "who claude",
        "where",
        "usage · updated 34s ago",
        "62%  resets 2h14m",
        "23%  resets 4d05h",
        "12%  resets 3h41m",
        "76%  resets 58h00m",
    ] {
        assert!(screen.contains(expected), "missing {expected:?} in:\n{screen}");
    }
    assert!(screen.contains("  8 agents") || screen.contains("   8 "), "{screen}");
    assert!(screen.contains("▸"), "selection marker missing");
}

#[test]
fn stats_count_only_live_ai_agents() {
    let scenario = scenario();
    let stats = scenario.app.stats();
    assert_eq!(stats.agents, 8);
    assert_eq!(stats.working, 2);
    assert_eq!(stats.paused, 1);
    assert_eq!(stats.done, 3);
}

#[test]
fn agents_are_grouped_by_project_most_recently_used_first() {
    let scenario = scenario();
    let labels: Vec<String> = scenario.app.groups().into_iter().map(|g| g.label).collect();
    assert_eq!(labels, vec!["acme/web", "acme/mobile", "studio/game", "studio/assets", "lab/infra", "orkai/cli"]);
}

fn group_names(app: &App) -> Vec<(String, Vec<String>)> {
    app.groups()
        .into_iter()
        .map(|group| (group.label, group.ids.iter().map(|id| app.agents[id].record.name.clone()).collect()))
        .collect()
}

fn status_of<'a>(app: &'a mut App, name: &str) -> &'a mut StatusReport {
    let id = agent_named(app, name);
    app.agents.get_mut(&id).unwrap().status.as_mut().unwrap()
}

#[test]
fn using_an_agent_brings_it_and_its_project_to_the_top() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    let newest = app.agents.values().map(|e| e.record.last_used_ms(e.status.as_ref())).max().unwrap();

    status_of(app, "docker-install").input_at_ms = newest + 1_000;
    let groups = group_names(app);
    let labels: Vec<&str> = groups.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, ["orkai/cli", "acme/web", "acme/mobile", "studio/game", "studio/assets", "lab/infra"]);
    assert_eq!(groups[0].1, ["docker-install", "folder-icon-update"]);
    assert_eq!(app.ordered_ids()[0], agent_named(app, "docker-install"), "keyboard order follows the screen");
    let screen = text(&render(app));
    assert!(line_with(&screen, "orkai/cli ›").0 < line_with(&screen, "acme/web ›").0, "{screen}");
    assert_eq!(line_with(&screen, "docker-install").0, line_with(&screen, "orkai/cli ›").0 + 1, "{screen}");

    let status = status_of(app, "sidebar-sessions");
    status.state = AgentState::Working;
    status.turn_started_ms = Some(newest + 2_000);
    let groups = group_names(app);
    assert_eq!(
        groups[0],
        ("studio/assets".into(), vec!["sidebar-sessions".into(), "term-3".into(), "npm-start-error".into()])
    );
    assert_eq!(groups[1].0, "orkai/cli", "an agent that starts working on its own is in use too");

    let status = status_of(app, "term-3");
    status.turn_started_ms = Some(newest + 3_000);
    status.state_since_ms = newest + 3_000;
    assert_eq!(group_names(app)[0].1, ["sidebar-sessions", "term-3", "npm-start-error"], "a terminal printing logs");
}

#[test]
fn an_agent_started_by_another_stays_under_it_when_used_more_recently() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    let newest = app.agents.values().map(|e| e.record.last_used_ms(e.status.as_ref())).max().unwrap();
    let parent = agent_named(app, "sidebar-sessions");
    let child = agent_named(app, "npm-start-error");
    app.agents.get_mut(&child).unwrap().record.parent = Some(parent);
    status_of(app, "npm-start-error").input_at_ms = newest + 1_000;
    let groups = group_names(app);
    assert_eq!(
        groups[0],
        ("studio/assets".into(), vec!["term-3".into(), "sidebar-sessions".into(), "npm-start-error".into()])
    );
}

fn wheel(app: &mut App, kind: MouseEventKind) {
    let event = MouseEvent { kind, column: 40, row: 20, modifiers: KeyModifiers::NONE };
    app.handle(AppEvent::Input(Event::Mouse(event)));
}

#[test]
fn scrolling_back_to_the_top_shows_the_first_project_above_its_agents() {
    for together in 1..=3 {
        for height in 15..=24 {
            let mut scenario = scenario();
            let first = scenario.app.groups()[0].cwd.clone();
            for name in ["simulator-builds", "physics-merge"].into_iter().take(together - 1) {
                let id = agent_named(&scenario.app, name);
                scenario.app.agents.get_mut(&id).unwrap().record.cwd = first.clone();
            }
            let count = scenario.app.ordered_ids().len();
            for _ in 0..count {
                wheel(&mut scenario.app, MouseEventKind::ScrollDown);
                render_at(&mut scenario.app, WIDTH, height);
            }
            let mut screen = String::new();
            for _ in 0..count {
                wheel(&mut scenario.app, MouseEventKind::ScrollUp);
                screen = render_at(&mut scenario.app, WIDTH, height);
            }
            let (row, _) = line_with(&screen, "checkout-redesign");
            let above = screen.lines().nth(row - 1).unwrap();
            assert!(above.contains("acme/web ›"), "{together} agents, height {height}:\n{screen}");
        }
    }
}

#[test]
fn a_one_line_list_keeps_the_selected_agent_in_view_while_scrolling_up() {
    let mut scenario = scenario();
    let count = scenario.app.ordered_ids().len();
    for _ in 0..count {
        wheel(&mut scenario.app, MouseEventKind::ScrollDown);
        render_at(&mut scenario.app, WIDTH, 14);
    }
    for _ in 0..count {
        wheel(&mut scenario.app, MouseEventKind::ScrollUp);
        let screen = render_at(&mut scenario.app, WIDTH, 14);
        assert!(screen.contains('▸'), "{screen}");
    }
}

#[test]
fn help_overlay_and_small_screens_render() {
    let mut scenario = scenario();
    scenario.app.show_help = true;
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains("orkai · keys"));
    scenario.app.screen = Rect::new(0, 0, 30, 8);
    let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
    terminal.draw(|frame| render::draw(frame, &mut scenario.app)).unwrap();
}

#[test]
fn failed_recovery_returns_agent_to_interrupted() {
    let mut scenario = scenario();
    let id = *scenario.app.agents.keys().next().unwrap();
    scenario.app.handle(orkai::tui::app::AppEvent::Restarted { id, result: Err("directory missing".into()) });
    assert_eq!(scenario.app.agents[&id].state(), AgentState::Lost);
    let notice = scenario.app.notice.as_ref().unwrap();
    assert!(notice.text.contains("could not recover"), "{}", notice.text);
}

#[test]
fn agent_view_keeps_navigation_hint_with_long_paths() {
    let mut scenario = scenario();
    let id = *scenario.app.agents.keys().next().unwrap();
    let long =
        std::path::PathBuf::from("/private/var/folders/36/tjdph2t965j8snz9_vkdnw0r0000gn/T/a/very/long/project/path");
    scenario.app.agents.get_mut(&id).unwrap().record.cwd = long;
    scenario.app.view = orkai::tui::app::View::Agent(id);
    let screen = text(&render(&mut scenario.app));
    let status = screen.lines().last().unwrap();
    assert!(status.contains("ctrl+] overview"), "{status}");
    assert!(status.contains('…'), "{status}");
}

fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    app.handle(AppEvent::Input(Event::Key(KeyEvent::new(code, modifiers))));
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

#[test]
fn ctrl_arrows_move_the_cursor_by_word_in_the_task() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    type_text(app, "fix the login bug");
    assert_eq!(app.task.text(), "fix the login bug");

    press(app, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(app.task.before_cursor(), "fix the login ");
    press(app, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(app.task.before_cursor(), "fix the ");
    press(app, KeyCode::Right, KeyModifiers::CONTROL);
    assert_eq!(app.task.before_cursor(), "fix the login");
    press(app, KeyCode::Right, KeyModifiers::CONTROL);
    assert_eq!(app.task.before_cursor(), "fix the login bug");

    press(app, KeyCode::Left, KeyModifiers::NONE);
    assert_eq!(app.task.before_cursor(), "fix the login bu");
}

#[test]
fn clicking_in_the_task_puts_the_cursor_where_the_user_clicked() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    type_text(app, "fix the login bug");
    render(app);

    fn click(app: &mut App, column: u16) {
        let event = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row: HEIGHT - 3,
            modifiers: KeyModifiers::NONE,
        };
        app.handle(AppEvent::Input(Event::Mouse(event)));
    }

    click(app, 1);
    assert_eq!(app.task.before_cursor(), "");
    click(app, 1 + 4);
    assert_eq!(app.task.before_cursor(), "fix ");
    click(app, 1 + 10);
    assert_eq!(app.task.before_cursor(), "fix the lo");
    click(app, 1 + 40);
    assert_eq!(app.task.before_cursor(), "fix the login bug");
}

#[test]
fn where_command_suggests_completes_and_cycles_folders() {
    let mut scenario = scenario();
    let root = scenario.dir.clone();
    scenario.app.where_dir = root.clone();
    let app = &mut scenario.app;

    type_text(app, "/wh");
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.task.text(), "/wh");
    type_text(app, "e");
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.task.text(), "/where ");
    assert!(app.paths.is_active());
    assert_eq!(app.paths.listing(), Some(root.as_path()));
    assert!(app.paths.suggestions().contains(&"studio".to_string()));
    assert!(app.paths.suggestions().contains(&"acme".to_string()));

    type_text(app, "st");
    assert_eq!(app.paths.suggestions(), ["studio"]);
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.task.text(), "/where studio/");
    assert_eq!(app.paths.suggestions(), ["assets", "game"]);

    let buffer = render(app);
    if let Ok(path) = std::env::var("ORKAI_RENDER_DUMP_WHERE") {
        dump(&buffer, &path);
    }
    let screen = text(&buffer);
    let hints = screen.lines().last().unwrap();
    assert!(hints.contains("assets/") && hints.contains("game/"), "{hints}");

    press(app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.task.text(), "/where studio/assets/");
    assert_eq!(app.paths.selected(), Some(0));
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.task.text(), "/where studio/game/");
    press(app, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(app.task.text(), "/where studio/assets/");
    press(app, KeyCode::Tab, KeyModifiers::NONE);

    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.where_dir.ends_with("studio/game"), "{}", app.where_dir.display());
    assert!(app.task.is_empty());
    assert!(!app.paths.is_active());
    assert!(app.notice.as_ref().unwrap().text.contains("new tasks in default"));
}

#[test]
fn where_is_remembered_per_session() {
    let mut scenario = scenario();
    let root = scenario.dir.clone();
    scenario.app.where_dir = root.clone();
    let app = &mut scenario.app;
    app.run_command("/where studio/game");
    app.run_command("/session session-2");
    assert!(app.where_dir.ends_with("studio/game"));
    app.run_command(&format!("/where {}", root.join("acme").join("web").display()));
    assert!(app.where_dir.ends_with("acme/web"));
    app.run_command("/session default");
    assert!(app.where_dir.ends_with("studio/game"), "{}", app.where_dir.display());
    app.run_command("/session session-2");
    assert!(app.where_dir.ends_with("acme/web"));
}

#[test]
fn where_prompt_lists_and_completes_folders() {
    let mut scenario = scenario();
    let root = scenario.dir.clone();
    scenario.app.where_dir = root.join("studio");
    let app = &mut scenario.app;
    press(app, KeyCode::Char('l'), KeyModifiers::CONTROL);
    assert!(matches!(app.prompt, Some(Prompt::Where(_))));
    assert_eq!(app.paths.suggestions(), ["assets", "game"]);
    type_text(app, "g");
    assert_eq!(app.paths.suggestions(), ["game"]);
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.prompt.is_none());
    assert!(app.where_dir.ends_with("studio/game"), "{}", app.where_dir.display());
}

#[test]
fn unknown_folder_reports_error_and_keeps_where() {
    let mut scenario = scenario();
    let before = scenario.app.where_dir.clone();
    scenario.app.run_command("/where does-not-exist");
    assert_eq!(scenario.app.where_dir, before);
    assert!(scenario.app.notice.as_ref().unwrap().text.contains("is not a directory"));
}

fn with_agent_programs(app: &mut App, present: &[AgentKind]) {
    let command = |kind: AgentKind| {
        if present.contains(&kind) {
            std::env::current_exe().unwrap().to_string_lossy().into_owned()
        } else {
            format!("orkai-missing-{}", kind.label())
        }
    };
    let config = Config {
        claude_command: command(AgentKind::Claude),
        codex_command: command(AgentKind::Codex),
        kilo_command: command(AgentKind::Kilo),
        opencode_command: command(AgentKind::Opencode),
        agy_command: command(AgentKind::Antigravity),
        grok_command: command(AgentKind::Grok),
        qwen_command: command(AgentKind::Qwen),
        kimi_command: command(AgentKind::Kimi),
        pi_command: command(AgentKind::Pi),
        cursor_command: command(AgentKind::Cursor),
        kiro_command: command(AgentKind::Kiro),
        ..Config::default()
    };
    let store = app.launcher.store().clone();
    app.launcher = Launcher::new(store, config, &std::env::current_exe().unwrap()).unwrap();
}

fn without_agent_programs(app: &mut App) {
    with_agent_programs(app, &[]);
}

fn write_skill(dir: &std::path::Path, name: &str) {
    let file = dir.join(name).join("SKILL.md");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, format!("---\nname: {name}\ndescription: test skill\n---\n")).unwrap();
}

fn launched(scenario: &Scenario) -> Result<AgentRecord, String> {
    loop {
        if let AppEvent::Launched { result } = scenario.events.recv_timeout(Duration::from_secs(20)).unwrap() {
            return result;
        }
    }
}

#[test]
fn slash_suggests_completes_and_launches_agent_skills() {
    let mut scenario = scenario();
    write_skill(&scenario.app.where_dir.join(".claude").join("skills"), "orkai-render-skill");
    without_agent_programs(&mut scenario.app);
    let app = &mut scenario.app;

    type_text(app, "/orkai-ren");
    let screen = text(&render(app));
    let hints = screen.lines().last().unwrap();
    assert!(hints.contains("/orkai-render-skill"), "{hints}");
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.task.text(), "/orkai-render-skill ");
    type_text(app, "now");
    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.task.is_empty());
    assert_eq!(app.launching, 1);
    assert!(app.notice.as_ref().unwrap().text.contains("starting claude orkai-render-skill"));
    let error = launched(&scenario).unwrap_err();
    assert!(error.contains("orkai-missing-claude"), "{error}");
}

fn skill_hint_color(app: &mut App, skill: &str) -> Color {
    let buffer = render(app);
    let screen = text(&buffer);
    let lines: Vec<&str> = screen.lines().collect();
    let hints = lines[lines.len() - 1];
    assert!(hints.contains(skill), "{hints}");
    buffer[(column_of(hints, skill), u16::try_from(lines.len() - 1).unwrap())].fg
}

#[test]
fn skills_of_other_agents_are_suggested_in_their_color_and_started_in_who() {
    let mut scenario = scenario();
    write_skill(&scenario.app.where_dir.join(".agents").join("skills"), "orkai-codex-skill");
    without_agent_programs(&mut scenario.app);
    let app = &mut scenario.app;
    assert_eq!(app.who, AgentKind::Claude);

    type_text(app, "/orkai-codex");
    assert_eq!(skill_hint_color(app, "/orkai-codex-skill"), theme::kind_color(AgentKind::Codex));
    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.notice.as_ref().unwrap().text.contains("unknown command /orkai-codex"));

    type_text(app, "/orkai-codex");
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.task.text(), "/orkai-codex-skill ");
    type_text(app, "now");
    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.launching, 1);
    assert!(app.notice.as_ref().unwrap().text.contains("starting claude orkai-codex-skill"));
    assert!(launched(&scenario).unwrap_err().contains("orkai-missing-claude"));

    let app = &mut scenario.app;
    app.who = AgentKind::Codex;
    type_text(app, "/orkai-codex");
    assert_eq!(skill_hint_color(app, "/orkai-codex-skill"), theme::kind_color(AgentKind::Codex));
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.launching, 2);
    assert!(app.notice.as_ref().unwrap().text.contains("starting codex"));
    assert!(launched(&scenario).unwrap_err().contains("orkai-missing-codex"));

    let app = &mut scenario.app;
    app.who = AgentKind::Kimi;
    type_text(app, "/orkai-codex");
    assert_eq!(skill_hint_color(app, "/orkai-codex-skill"), theme::kind_color(AgentKind::Kimi));
}

#[test]
fn delete_key_confirms_in_a_popup_then_removes_the_agent() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    let id = app.selected.unwrap();
    let name = app.agents[&id].record.name.clone();

    press(app, KeyCode::Delete, KeyModifiers::NONE);
    assert!(matches!(app.prompt, Some(Prompt::Confirm(Confirm::Delete(target))) if target == id));
    let screen = text(&render(app));
    assert!(screen.contains("delete agent"), "{screen}");
    assert!(screen.contains(&format!("delete {name}?")), "{screen}");
    assert!(screen.contains("y / enter confirm"), "{screen}");

    press(app, KeyCode::Char('n'), KeyModifiers::NONE);
    assert!(app.prompt.is_none());
    assert!(app.agents.contains_key(&id));

    press(app, KeyCode::Delete, KeyModifiers::NONE);
    press(app, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(!app.agents.contains_key(&id));
    assert!(!app.launcher.store().home().agent_dir(id).exists());
    assert!(app.notice.as_ref().unwrap().text.contains(&format!("{name} removed")));
}

#[test]
fn delete_key_removes_stopped_agents_and_edits_text_while_typing() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    let id = app.selected.unwrap();
    app.agents.get_mut(&id).unwrap().link = Link::Exited(ExitInfo { code: Some(0), error: None, at_ms: now_ms() });

    type_text(app, "ab");
    press(app, KeyCode::Left, KeyModifiers::NONE);
    press(app, KeyCode::Delete, KeyModifiers::NONE);
    assert_eq!(app.task.text(), "a");
    assert!(app.prompt.is_none());

    press(app, KeyCode::Char('u'), KeyModifiers::CONTROL);
    press(app, KeyCode::Delete, KeyModifiers::NONE);
    assert!(matches!(app.prompt, Some(Prompt::Confirm(Confirm::Remove(target))) if target == id));
    assert!(text(&render(app)).contains("remove agent"));
    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.agents.contains_key(&id));
}

#[test]
fn ctrl_x_uses_the_popup_and_a_click_outside_cancels_it() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    let id = app.selected.unwrap();
    press(app, KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert!(matches!(app.prompt, Some(Prompt::Confirm(Confirm::Kill(target))) if target == id));
    let screen = text(&render(app));
    assert!(screen.contains("stop agent"), "{screen}");
    assert!(!screen.contains("[y/N]"), "{screen}");

    let click =
        MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 1, row: 1, modifiers: KeyModifiers::NONE };
    app.handle(AppEvent::Input(Event::Mouse(click)));
    assert!(app.prompt.is_none());
    assert!(app.agents.contains_key(&id));
    assert_eq!(app.notice.as_ref().unwrap().text, "cancelled");
}

#[test]
fn shift_enter_and_pasted_line_breaks_stay_in_the_task() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    type_text(app, "first line");
    press(app, KeyCode::Enter, KeyModifiers::SHIFT);
    type_text(app, "second line");
    app.handle(AppEvent::Input(Event::Paste("\r\nthird line".into())));
    assert_eq!(app.task.text(), "first line\nsecond line\nthird line");
    assert_eq!(app.launching, 0);

    let screen = text(&render(app));
    let lines: Vec<&str> = screen.lines().collect();
    let n = lines.len();
    assert!(lines[n - 5].contains("first line"), "{screen}");
    assert!(lines[n - 4].contains("second line"), "{screen}");
    assert!(lines[n - 3].contains("third line"), "{screen}");
    assert!(lines[n - 2].contains("who claude"), "{screen}");

    press(app, KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(app.task.line_count(), 4);
    assert_eq!(app.launching, 0);
}

#[test]
fn running_subagents_are_listed_under_their_agent_until_they_finish() {
    let mut scenario = scenario();
    let parent = scenario.app.agents.values().find(|e| e.record.name == "physics-merge").unwrap().record.id;
    let stopped = scenario.app.agents.values().find(|e| e.record.name == "docker-install").unwrap().record.id;
    scenario.app.agents.get_mut(&stopped).unwrap().link =
        Link::Exited(ExitInfo { code: Some(0), error: None, at_ms: now_ms() });
    let subagent = Subagent {
        id: "a1".into(),
        role: "Explore".into(),
        description: "Map the auth flow".into(),
        activity: "Read · src/auth.rs".into(),
        started_at_ms: now_ms() - 42_000,
    };
    let found = BTreeMap::from([(parent, vec![subagent.clone()]), (stopped, vec![subagent])]);
    scenario.app.handle(AppEvent::Subagents(found));
    assert!(scenario.app.agents[&stopped].subagents.is_empty());

    let screen = text(&render(&mut scenario.app));
    let lines: Vec<&str> = screen.lines().collect();
    let row = lines.iter().position(|l| l.contains("physics-merge")).unwrap();
    let sub = lines[row + 1];
    for expected in ["↳", "Explore", "42s", "subagent", "Map the auth flow · Read · src/auth.rs"] {
        assert!(sub.contains(expected), "missing {expected:?} in {sub:?}");
    }
    assert_eq!(screen.matches("Explore").count(), 1, "{screen}");

    scenario.app.handle(AppEvent::Subagents(BTreeMap::new()));
    let screen = text(&render(&mut scenario.app));
    assert!(!screen.contains("Explore"), "{screen}");
}

#[test]
fn agents_waiting_for_a_decision_are_highlighted_in_yellow() {
    let mut scenario = scenario();
    let buffer = render(&mut scenario.app);
    let screen = text(&buffer);
    let (row, line) = screen.lines().enumerate().find(|(_, l)| l.contains("sidebar-sessions")).unwrap();
    assert!(line.contains("waiting for you · Session side panel"), "{line}");
    assert!(line.contains('‖'), "{line}");
    let byte = line.find("sidebar-sessions").unwrap();
    let column = u16::try_from(line[..byte].chars().count()).unwrap();
    assert_eq!(buffer[(column, u16::try_from(row).unwrap())].fg, theme::YELLOW);
}

fn line_with<'a>(screen: &'a str, needle: &str) -> (usize, &'a str) {
    screen.lines().enumerate().find(|(_, l)| l.contains(needle)).unwrap_or_else(|| {
        panic!(
            "{needle:?} in:
{screen}"
        )
    })
}

fn column_of(line: &str, needle: &str) -> u16 {
    u16::try_from(line[..line.find(needle).unwrap()].chars().count()).unwrap()
}

#[test]
fn usage_panel_sits_right_of_the_stats_and_counts_down_to_the_reset() {
    let mut scenario = scenario();
    let now = now_ms();
    let claude = Limits {
        session: Some(Window { used_percent: 55.0, resets_at_ms: Some(now + 3 * 3_600_000 + 30_000) }),
        weekly: Some(Window { used_percent: 92.0, resets_at_ms: Some(now + 33 * 3_600_000 + 30_000) }),
        ..Limits::default()
    };
    let codex = Limits { weekly: Some(Window { used_percent: 75.0, resets_at_ms: None }), ..Limits::default() };
    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Claude, result: Ok(claude) });
    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Codex, result: Ok(codex) });
    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Codex, result: Err(Problem::Unavailable) });
    let buffer = render(&mut scenario.app);
    let screen = text(&buffer);

    let (row, agents) = line_with(&screen, " agents ");
    for expected in ["claude", "5h", "55%", "resets 3h00m"] {
        assert!(agents.contains(expected), "missing {expected:?} in {agents:?}");
    }
    assert!(column_of(agents, "claude") > column_of(agents, "agents"), "{agents}");
    let working = screen.lines().nth(row + 1).unwrap();
    for expected in ["week", "92%", "resets 33h00m"] {
        assert!(working.contains(expected), "missing {expected:?} in {working:?}");
    }
    let paused = screen.lines().nth(row + 2).unwrap();
    assert!(paused.contains("paused") && paused.contains("codex"), "{paused}");
    assert!(paused.contains("n/a · unavailable"), "{paused}");
    let done = screen.lines().nth(row + 3).unwrap();
    assert!(done.contains("week") && done.contains("75%") && !done.contains("resets"), "{done}");
    let header = screen.lines().nth(row - 1).unwrap();
    assert!(header.contains("usage · updated 0s ago"), "{header}");

    let y = u16::try_from(row).unwrap();
    let percent = column_of(agents, "55%");
    assert_eq!(buffer[(percent, y)].fg, theme::GREEN);
    assert_eq!(buffer[(column_of(working, "92%"), y + 1)].fg, theme::RED);
    assert_eq!(buffer[(column_of(done, "75%"), y + 3)].fg, theme::YELLOW);
    let bar = column_of(agents, "━");
    assert_eq!(agents.matches('━').count(), 7, "{agents}");
    assert_eq!(buffer[(bar, y)].fg, theme::GREEN);
}

fn header(screen: &str) -> String {
    screen.lines().take(usize::from(orkai::tui::sprite::HEIGHT)).collect::<Vec<_>>().join("\n")
}

fn render_at(app: &mut App, width: u16, height: u16) -> String {
    app.screen = Rect::new(0, 0, width, height);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| render::draw(frame, app)).unwrap();
    text(terminal.backend().buffer())
}

#[test]
fn usage_panel_shows_only_the_agents_you_are_signed_in_to() {
    let mut scenario = scenario();
    let screen = text(&render(&mut scenario.app));
    let (row, agents) = line_with(&screen, " agents ");
    assert!(
        !agents.contains("claude") && !agents.contains("checking"),
        "nothing is listed before a login is found: {agents}"
    );
    assert!(screen.lines().nth(row - 1).unwrap().contains("usage · checking…"), "{screen}");

    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Claude, result: Err(Problem::Expired) });
    for kind in usage::PROVIDERS.into_iter().filter(|kind| *kind != AgentKind::Claude) {
        scenario.app.handle(AppEvent::Usage { kind, result: Err(Problem::SignedOut) });
    }
    let screen = text(&render(&mut scenario.app));
    assert!(screen.lines().nth(row).unwrap().contains("claude  login expired"), "{screen}");
    let top = header(&screen);
    for kind in usage::PROVIDERS.into_iter().filter(|kind| *kind != AgentKind::Claude) {
        assert!(!top.contains(kind.label()), "{} is not signed in:\n{top}", kind.label());
    }
    assert!(!top.contains("not signed in"), "{top}");

    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Opencode, result: Err(Problem::ApiKey) });
    let screen = text(&render(&mut scenario.app));
    assert!(screen.lines().nth(row + 2).unwrap().contains("opencode  api key · no plan limits"), "{screen}");

    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Claude, result: Err(Problem::SignedOut) });
    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Opencode, result: Err(Problem::SignedOut) });
    let screen = text(&render(&mut scenario.app));
    assert!(!screen.contains("usage ·"), "without any login there is no usage panel:\n{screen}");

    render_at(&mut scenario.app, 60, 12);
}

#[test]
fn many_signed_in_agents_fit_in_columns_without_moving_the_list() {
    let mut scenario = scenario();
    let list_row = line_with(&text(&render(&mut scenario.app)), "acme/web").0;
    let narrow_row = line_with(&render_at(&mut scenario.app, 100, 40), "acme/web").0;
    let now = now_ms();
    let window =
        |used_percent, hours: u64| Some(Window { used_percent, resets_at_ms: Some(now + hours * 3_600_000 + 30_000) });
    let both = Limits { session: window(10.0, 2), weekly: window(20.0, 50), ..Limits::default() };
    for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Opencode] {
        scenario.app.handle(AppEvent::Usage { kind, result: Ok(both) });
    }
    let kilo = Limits { monthly: window(25.0, 300), credits: Some(12.5), ..Limits::default() };
    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Kilo, result: Ok(kilo) });
    let grok = Limits { weekly: window(60.0, 90), ..Limits::default() };
    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Grok, result: Ok(grok) });
    let kimi = Limits { session: window(30.0, 3), monthly: window(40.0, 200), ..Limits::default() };
    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Kimi, result: Ok(kimi) });
    scenario.app.handle(AppEvent::Usage { kind: AgentKind::Antigravity, result: Err(Problem::SignedOut) });

    let screen = text(&render(&mut scenario.app));
    assert_eq!(line_with(&screen, "acme/web").0, list_row, "the list stays put:\n{screen}");
    let top = header(&screen);
    let (row, first) = line_with(&top, "claude");
    assert!(first.contains("opencode") && column_of(first, "opencode") > column_of(first, "claude"), "{top}");
    assert!(first.contains("10%") && first.contains("resets 2h00m"), "{first}");
    let lines: Vec<&str> = top.lines().collect();
    assert!(lines[row + 2].contains("codex") && lines[row + 2].contains("grok"), "{top}");
    assert!(lines[row + 3].contains("week") && lines[row + 3].contains("60%"), "{top}");
    assert!(lines[row + 4].contains("kilo") && lines[row + 4].contains("kimi"), "{top}");
    assert!(
        lines[row + 4].contains("month") && lines[row + 4].contains("25%") && lines[row + 4].contains("30%"),
        "{top}"
    );
    assert!(lines[row + 5].contains("funds $12.50") && lines[row + 5].contains("40%"), "{top}");
    assert!(lines[row - 1].contains("usage · updated 0s ago"), "{top}");
    assert!(!top.contains("agy"), "{top}");

    let narrow = render_at(&mut scenario.app, 100, 40);
    let grown = line_with(&narrow, "acme/web").0;
    assert!(grown > narrow_row, "a narrow screen stacks the agents and pushes the list down:\n{narrow}");
    for label in ["claude", "codex", "kilo", "opencode", "grok", "kimi"] {
        assert!(narrow.lines().take(grown).any(|line| line.contains(label)), "{label} missing:\n{narrow}");
    }
}

#[test]
fn tab_cycles_who_through_the_installed_agents_only() {
    let mut scenario = scenario();
    with_agent_programs(&mut scenario.app, &[AgentKind::Claude, AgentKind::Opencode, AgentKind::Kimi]);
    let app = &mut scenario.app;
    assert_eq!(app.who, AgentKind::Claude);
    let mut seen = Vec::new();
    for _ in 0..4 {
        press(app, KeyCode::Tab, KeyModifiers::NONE);
        seen.push(app.who);
    }
    assert_eq!(seen, [AgentKind::Opencode, AgentKind::Kimi, AgentKind::Terminal, AgentKind::Claude]);
    press(app, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(app.who, AgentKind::Terminal);
    press(app, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(app.who, AgentKind::Kimi);
    assert!(text(&render(app)).contains("who kimi"));
    assert_eq!(app.launcher.store().load_ui().who, AgentKind::Kimi);

    app.run_command("/who grok");
    assert_eq!(app.who, AgentKind::Grok, "any agent can be picked by name");
    press(app, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.who, AgentKind::Kimi);
    app.run_command("/who gemini");
    assert_eq!(app.who, AgentKind::Antigravity);
    assert!(text(&render(app)).contains("who agy"));
    app.run_command("/who vim");
    assert_eq!(
        app.notice.as_ref().unwrap().text,
        "usage: /who claude|codex|kilo|opencode|agy|grok|qwen|kimi|pi|cursor|kiro|terminal"
    );
}

#[test]
fn every_new_agent_launches_its_own_program() {
    let mut scenario = scenario();
    without_agent_programs(&mut scenario.app);
    for kind in [
        AgentKind::Kilo,
        AgentKind::Opencode,
        AgentKind::Antigravity,
        AgentKind::Grok,
        AgentKind::Qwen,
        AgentKind::Kimi,
        AgentKind::Pi,
        AgentKind::Cursor,
        AgentKind::Kiro,
    ] {
        scenario.app.who = kind;
        type_text(&mut scenario.app, &format!("check {} wiring", kind.label()));
        press(&mut scenario.app, KeyCode::Enter, KeyModifiers::NONE);
        let notice = scenario.app.notice.as_ref().unwrap().text.clone();
        assert_eq!(notice, format!("starting {0} check-{0}-wiring…", kind.label()));
        let error = launched(&scenario).unwrap_err();
        assert!(error.contains(&format!("orkai-missing-{}", kind.label())), "{error}");
    }
    assert!(scenario.app.launcher.store().list_agents().unwrap().iter().all(|r| !r.name.starts_with("check-")));
}

#[test]
fn bang_runs_the_command_in_a_new_terminal_without_changing_who() {
    let mut scenario = scenario();
    let store = scenario.app.launcher.store().clone();
    let config = Config { shell: Some("orkai-missing-shell".into()), ..Config::default() };
    scenario.app.launcher = Launcher::new(store, config, &std::env::current_exe().unwrap()).unwrap();
    let app = &mut scenario.app;
    assert_eq!(app.who, AgentKind::Claude);

    type_text(app, "!");
    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.launching, 0);
    assert!(app.notice.as_ref().unwrap().text.contains("type a command after !"));

    type_text(app, "npm run dev");
    let buffer = render(app);
    let screen = text(&buffer);
    let lines: Vec<&str> = screen.lines().collect();
    let n = lines.len();
    assert!(lines[n - 3].contains("!npm run dev"), "{screen}");
    assert!(lines[n - 1].contains("enter runs it in a new terminal · who stays claude"), "{screen}");
    let row = u16::try_from(n - 3).unwrap();
    assert_eq!(buffer[(column_of(lines[n - 3], "!"), row)].fg, theme::TERMINAL);

    press(app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.task.is_empty());
    assert_eq!(app.launching, 1);
    assert_eq!(app.who, AgentKind::Claude);
    assert!(
        app.notice.as_ref().unwrap().text.contains("starting terminal npm-run-dev"),
        "{:?}",
        app.notice.as_ref().unwrap().text
    );
    let error = launched(&scenario).unwrap_err();
    assert!(error.contains("orkai-missing-shell"), "{error}");
}

#[test]
fn terminals_running_an_agent_are_shown_counted_and_watched_as_that_agent() {
    let mut scenario = scenario();
    let now = now_ms();
    let id = scenario.app.agents.values().find(|e| e.record.name == "localhost-server").unwrap().record.id;
    let elsewhere = scenario.dir.join("elsewhere");
    let session = "5bd0ccb0-0d09-47ca-9524-6eb740341fa9";
    {
        let status = scenario.app.agents.get_mut(&id).unwrap().status.as_mut().unwrap();
        status.state = AgentState::Working;
        status.turn_started_ms = Some(now - 42_000);
        status.activity = "Fix login bug".into();
        status.nested = Some(NestedAgent {
            kind: AgentKind::Claude,
            pid: 4242,
            conversation_id: Some(session.into()),
            cwd: Some(elsewhere.clone()),
            since_ms: now - 50_000,
        });
    }
    let stats = scenario.app.stats();
    assert_eq!((stats.agents, stats.working), (9, 3));
    let entry = &scenario.app.agents[&id];
    assert_eq!(entry.kind(), AgentKind::Claude);
    let parent = entry.subagent_parent().unwrap();
    assert_eq!(parent.kind, AgentKind::Claude);
    assert_eq!(parent.conversation_id.as_deref(), Some(session));
    assert_eq!(parent.cwd, elsewhere);
    assert_eq!(parent.created_at_ms, now - 50_000);
    assert!(parent.busy);

    let subagent = Subagent {
        id: "a1".into(),
        role: "Explore".into(),
        description: "Map the login flow".into(),
        activity: "Read · src/login.rs".into(),
        started_at_ms: now - 7_000,
    };
    scenario.app.handle(AppEvent::Subagents(BTreeMap::from([(id, vec![subagent])])));
    let screen = text(&render(&mut scenario.app));
    let (row, line) = line_with(&screen, "localhost-server");
    assert!(line.contains("42s") && line.contains("claude   Fix login bug"), "{line}");
    assert!(!line.contains("terminal"), "{line}");
    let sub = screen.lines().nth(row + 1).unwrap();
    assert!(sub.contains("↳") && sub.contains("Explore") && sub.contains("Map the login flow"), "{sub}");

    scenario.app.agents.get_mut(&id).unwrap().status.as_mut().unwrap().nested = None;
    assert_eq!(scenario.app.agents[&id].kind(), AgentKind::Terminal);
    assert!(scenario.app.agents[&id].subagent_parent().is_none());
    assert_eq!(scenario.app.stats().agents, 8);
    let screen = text(&render(&mut scenario.app));
    assert!(line_with(&screen, "localhost-server").1.contains("terminal"), "{screen}");
}

fn agent_named(app: &App, name: &str) -> AgentId {
    app.agents.values().find(|e| e.record.name == name).unwrap().record.id
}

fn push_state(app: &mut App, id: AgentId, state: AgentState) {
    let mut status = app.agents[&id].status.clone().unwrap();
    status.state = state;
    status.state_since_ms = now_ms();
    app.handle(AppEvent::Holder { id, generation: 0, msg: Some(HolderMsg::Status(status)) });
}

#[test]
fn agents_that_need_you_raise_one_alert_and_show_in_the_window_title() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    assert_eq!(app.window_title(), "‖1 ✔3 · Orkai");
    assert!(app.take_alerts().is_empty());

    let working = agent_named(app, "physics-merge");
    push_state(app, working, AgentState::Paused);
    let alerts = app.take_alerts();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].id, working);
    assert_eq!(alerts[0].state, AgentState::Paused);
    assert_eq!(alerts[0].kind, AgentKind::Claude);
    assert_eq!(alerts[0].activity, "Merging the new physics engine");
    assert_eq!(alerts[0].message(), "physics-merge is waiting for you");
    assert_eq!(app.notice.as_ref().unwrap().text, "physics-merge is waiting for you · alt+n opens it");
    assert_eq!(app.window_title(), "‖2 ✔3 · Orkai");

    push_state(app, working, AgentState::Working);
    push_state(app, working, AgentState::Paused);
    assert!(app.take_alerts().is_empty(), "a flicker back into the same state must not ring again");

    push_state(app, working, AgentState::Done);
    let alerts = app.take_alerts();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].message(), "physics-merge finished");
    assert_eq!(app.notice.as_ref().unwrap().text, "physics-merge finished · alt+n opens it");

    let viewed = agent_named(app, "docker-install");
    app.view = orkai::tui::app::View::Agent(viewed);
    push_state(app, viewed, AgentState::Done);
    assert!(app.take_alerts().is_empty(), "the agent on screen must not ring");

    let fresh = agent_named(app, "container-ssh-access");
    let mut status = app.agents.get_mut(&fresh).unwrap().status.take().unwrap();
    status.state = AgentState::Paused;
    app.handle(AppEvent::Holder { id: fresh, generation: 0, msg: Some(HolderMsg::Status(status)) });
    assert!(app.take_alerts().is_empty(), "the first status after connecting is not a change");

    let terminal = agent_named(app, "term-3");
    push_state(app, terminal, AgentState::Idle);
    assert!(app.take_alerts().is_empty());

    for entry in app.agents.values_mut() {
        if let Some(status) = entry.status.as_mut() {
            status.state = AgentState::Idle;
        }
    }
    assert_eq!(app.window_title(), "Orkai");
}

#[test]
fn alt_n_opens_the_longest_waiting_agent_first_then_the_next_from_anywhere() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    let paused = agent_named(app, "sidebar-sessions");
    let oldest_done = agent_named(app, "folder-icon-update");
    let help = text(&{
        app.show_help = true;
        let buffer = render(app);
        app.show_help = false;
        buffer
    });
    assert!(help.contains("alt+n") && help.contains("next agent waiting for you"), "{help}");

    press(app, KeyCode::Char('n'), KeyModifiers::ALT);
    assert_eq!(app.view, orkai::tui::app::View::Agent(paused));
    assert!(app.task.is_empty());
    let status = text(&render(app)).lines().last().unwrap().to_string();
    assert!(status.contains("‖ 3 need you · alt+n · ctrl+] overview"), "{status}");

    press(app, KeyCode::Char('n'), KeyModifiers::ALT);
    assert_eq!(app.view, orkai::tui::app::View::Agent(oldest_done));
    assert_eq!(app.tabs, vec![paused, oldest_done]);

    press(app, KeyCode::Char(']'), KeyModifiers::CONTROL);
    for entry in app.agents.values_mut() {
        if let Some(status) = entry.status.as_mut() {
            status.state = AgentState::Idle;
        }
    }
    press(app, KeyCode::Char('n'), KeyModifiers::ALT);
    assert_eq!(app.view, orkai::tui::app::View::Overview);
    assert_eq!(app.notice.as_ref().unwrap().text, "no agent is waiting for you");
    let status = {
        app.view = orkai::tui::app::View::Agent(paused);
        let line = text(&render(app)).lines().last().unwrap().to_string();
        app.view = orkai::tui::app::View::Overview;
        line
    };
    assert!(!status.contains("need you"), "{status}");

    let elsewhere = agent_named(app, "localhost-server");
    {
        let entry = app.agents.get_mut(&paused).unwrap();
        entry.record.session = "session-2".into();
        entry.status.as_mut().unwrap().state = AgentState::Paused;
    }
    assert_ne!(elsewhere, paused);
    press(app, KeyCode::Char('n'), KeyModifiers::ALT);
    assert_eq!(app.session, "session-2");
    assert_eq!(app.view, orkai::tui::app::View::Agent(paused));
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn git_repo(dir: &std::path::Path) -> PathBuf {
    let repo = dir.join("repo");
    if repo.join(".git").exists() {
        return repo;
    }
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "orkai@example.com"]);
    git(&repo, &["config", "user.name", "orkai"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    std::fs::write(repo.join("readme.txt"), "hello\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    repo
}

fn next_event(scenario: &Scenario, matches: impl Fn(&AppEvent) -> bool) -> AppEvent {
    loop {
        let event = scenario.events.recv_timeout(Duration::from_secs(30)).unwrap();
        if matches(&event) {
            return event;
        }
    }
}

fn put_in_worktree(scenario: &mut Scenario, name: &str) -> (AgentId, Worktree) {
    let repo = git_repo(&scenario.dir);
    let id = agent_named(&scenario.app, name);
    let home = scenario.app.launcher.store().home().clone();
    let (worktree, cwd) = orkai::worktree::create(&home, id, name, &repo).unwrap();
    let entry = scenario.app.agents.get_mut(&id).unwrap();
    entry.record.cwd = cwd;
    entry.record.worktree = Some(worktree.clone());
    scenario.app.launcher.store().save_agent(&entry.record).unwrap();
    (id, worktree)
}

#[test]
fn the_worktree_switch_is_shown_clickable_and_remembered() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    let footer = |app: &mut App| text(&render(app)).lines().nth(HEIGHT as usize - 2).unwrap().to_string();
    assert!(footer(app).contains("who claude   worktree off   bypass off   where"), "{}", footer(app));

    press(app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert!(app.worktree);
    assert!(footer(app).contains("worktree on"));
    assert!(app.notice.as_ref().unwrap().text.contains("own git worktree"));
    assert!(app.launcher.store().load_ui().worktree);

    let line = footer(app);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: column_of(&line, "worktree"),
        row: HEIGHT - 2,
        modifiers: KeyModifiers::NONE,
    };
    app.handle(AppEvent::Input(Event::Mouse(click)));
    assert!(!app.worktree);
    app.run_command("/worktree on");
    assert!(app.worktree);
    app.run_command("/worktree off");
    assert!(!app.worktree);
    app.run_command("/worktree maybe");
    assert_eq!(app.notice.as_ref().unwrap().text, "usage: /worktree [on|off]");
    app.run_command("/wt");
    assert!(app.worktree);
}

#[test]
fn the_bypass_switch_sits_right_of_worktree_and_is_clickable_and_remembered() {
    let mut scenario = scenario();
    let app = &mut scenario.app;
    let footer = |app: &mut App| text(&render(app)).lines().nth(HEIGHT as usize - 2).unwrap().to_string();
    let line = footer(app);
    assert!(line.contains("worktree off   bypass off   where"), "{line}");
    assert!(!app.bypass);

    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: column_of(&line, "bypass"),
        row: HEIGHT - 2,
        modifiers: KeyModifiers::NONE,
    };
    app.handle(AppEvent::Input(Event::Mouse(click)));
    assert!(app.bypass);
    assert!(!app.worktree, "the click toggles bypass only");
    let on = footer(app);
    assert!(on.contains("worktree off   bypass on   where"), "{on}");
    let buffer = render(app);
    let cell = &buffer[(column_of(&on, "bypass on") + "bypass ".len() as u16, HEIGHT - 2)];
    assert_eq!(cell.fg, theme::YELLOW);
    assert!(cell.modifier.contains(Modifier::BOLD));
    assert_eq!(app.notice.as_ref().unwrap().text, "new ai agents start with every permission check bypassed");
    assert!(app.launcher.store().load_ui().bypass);

    app.run_command("/bypass off");
    assert!(!app.bypass);
    assert!(!app.launcher.store().load_ui().bypass);
    app.run_command("/bypass on");
    assert!(app.bypass);
    app.run_command("/bypass maybe");
    assert_eq!(app.notice.as_ref().unwrap().text, "usage: /bypass [on|off]");
    assert!(app.bypass);
    app.run_command("/bypass");
    assert!(!app.bypass);
    app.run_command("/bypass on");

    let launcher = app.launcher.clone();
    let (tx, _events) = mpsc::channel();
    let reopened = App::new(launcher, tx, Rect::new(0, 0, WIDTH, HEIGHT)).unwrap();
    assert!(reopened.bypass, "the switch survives closing and reopening orkai");
}

#[test]
fn a_task_sent_with_bypass_on_says_so_and_terminals_never_bypass() {
    let mut scenario = scenario();
    let store = scenario.app.launcher.store().clone();
    let config = Config {
        shell: Some("orkai-missing-shell".into()),
        claude_command: "orkai-missing-claude".into(),
        ..Config::default()
    };
    scenario.app.launcher = Launcher::new(store, config, &std::env::current_exe().unwrap()).unwrap();
    scenario.app.run_command("/bypass on");

    type_text(&mut scenario.app, "!npm run dev");
    press(&mut scenario.app, KeyCode::Enter, KeyModifiers::NONE);
    let notice = scenario.app.notice.as_ref().unwrap().text.clone();
    assert_eq!(notice, "starting terminal npm-run-dev…", "a shell has no permission prompts to bypass");
    let _ = launched(&scenario);

    type_text(&mut scenario.app, "refactor the engine");
    press(&mut scenario.app, KeyCode::Enter, KeyModifiers::NONE);
    let notice = scenario.app.notice.as_ref().unwrap().text.clone();
    assert_eq!(notice, "starting claude refactor-engine with permissions bypassed…");
    let error = launched(&scenario).unwrap_err();
    assert!(error.contains("orkai-missing-claude"), "{error}");
}

#[test]
fn agents_in_a_worktree_show_their_branch_and_changes_under_their_project() {
    let mut scenario = scenario();
    let (id, worktree) = put_in_worktree(&mut scenario, "physics-merge");
    let labels: Vec<String> = scenario.app.groups().into_iter().map(|g| g.label).collect();
    assert!(labels.iter().any(|l| l.ends_with("/repo")), "{labels:?}");
    assert!(!labels.iter().any(|l| l.contains("worktrees")), "{labels:?}");

    let screen = text(&render(&mut scenario.app));
    assert!(line_with(&screen, "physics-merge").1.contains("claude   ⎇ …  Merging"), "{screen}");

    let changes = Changes { files: 4, insertions: 12, deletions: 3, ..Changes::default() };
    scenario.app.handle(AppEvent::Changes(BTreeMap::from([(id, changes)])));
    let buffer = render(&mut scenario.app);
    let screen = text(&buffer);
    let (row, line) = line_with(&screen, "physics-merge");
    assert!(line.contains("⎇ 4 files +12 −3  Merging the new physics engine"), "{line}");
    let y = u16::try_from(row).unwrap();
    assert_eq!(buffer[(column_of(line, "+12"), y)].fg, theme::GREEN);
    assert_eq!(buffer[(column_of(line, "−3"), y)].fg, theme::RED);

    scenario.app.handle(AppEvent::Changes(BTreeMap::from([(id, Changes::default())])));
    assert!(line_with(&text(&render(&mut scenario.app)), "physics-merge").1.contains("⎇ clean"));

    scenario.app.view = orkai::tui::app::View::Agent(id);
    let status = text(&render(&mut scenario.app)).lines().last().unwrap().to_string();
    assert!(status.contains(&format!("⎇ {}", worktree.branch)), "{status}");
}

fn touched(paths: &[&str]) -> Changes {
    Changes {
        files: paths.len(),
        insertions: 1,
        paths: paths.iter().map(|p| p.to_string()).collect(),
        ..Changes::default()
    }
}

#[test]
fn agents_that_change_the_same_files_point_at_each_other_and_warn_once() {
    let mut scenario = scenario();
    let (physics, _) = put_in_worktree(&mut scenario, "physics-merge");
    let (docker, _) = put_in_worktree(&mut scenario, "docker-install");
    let (icons, _) = put_in_worktree(&mut scenario, "folder-icon-update");
    scenario.app.handle(AppEvent::Changes(BTreeMap::from([
        (physics, touched(&["engine.rs", "readme.txt"])),
        (docker, touched(&["engine.rs"])),
        (icons, touched(&["icon.png"])),
    ])));
    assert_eq!(scenario.app.notice.as_ref().unwrap().text, "physics-merge and docker-install both change engine.rs");
    let buffer = render(&mut scenario.app);
    let screen = text(&buffer);
    let (row, line) = line_with(&screen, "physics-merge");
    assert!(line.contains(&format!("⎇ 2 files +1 −0 ⚠ #{docker}  Merging")), "{line}");
    assert_eq!(buffer[(column_of(line, "⚠"), u16::try_from(row).unwrap())].fg, theme::YELLOW);
    assert!(line_with(&screen, "docker-install").1.contains(&format!("⚠ #{physics}  Installing")), "{screen}");
    assert!(!line_with(&screen, "folder-icon-update").1.contains('⚠'), "{screen}");

    scenario.app.notice = None;
    scenario.app.handle(AppEvent::Changes(BTreeMap::from([(docker, touched(&["engine.rs", "readme.txt"]))])));
    assert!(scenario.app.notice.is_none(), "the same pair warns only once");
    assert_eq!(scenario.app.agents[&physics].overlaps[0].paths, ["engine.rs", "readme.txt"]);
    scenario.app.handle(AppEvent::Changes(BTreeMap::from([(icons, touched(&["readme.txt", "icon.png"]))])));
    assert_eq!(
        scenario.app.notice.as_ref().unwrap().text,
        "physics-merge and folder-icon-update both change readme.txt"
    );

    scenario.app.selected = Some(physics);
    scenario.app.handle(AppEvent::Diff { id: physics, result: Ok(b"diff --git a/engine.rs b/engine.rs\n".to_vec()) });
    let screen = text(&render(&mut scenario.app));
    let expected = format!("⚠ also changed by #{icons}: readme.txt · #{docker}: engine.rs");
    assert!(screen.lines().any(|l| l.contains("diff physics-merge") && l.contains(&expected)), "{screen}");
    scenario.app.diff = None;

    scenario.app.handle(AppEvent::Changes(BTreeMap::from([(docker, Changes::default()), (icons, Changes::default())])));
    let screen = text(&render(&mut scenario.app));
    assert!(!screen.contains('⚠'), "{screen}");
    assert!(scenario.app.agents.values().all(|e| e.overlaps.is_empty()));
}

#[test]
fn diff_shows_the_worktree_changes_and_closes_with_esc() {
    let mut scenario = scenario();
    scenario.app.run_command("/diff");
    assert_eq!(scenario.app.notice.as_ref().unwrap().text, "the selected agent does not run in its own worktree");

    let (id, worktree) = put_in_worktree(&mut scenario, "physics-merge");
    std::fs::write(worktree.path.join("readme.txt"), "hello\nworld\n").unwrap();
    std::fs::write(worktree.path.join("engine.rs"), "fn step() {}\n").unwrap();
    scenario.app.selected = Some(id);
    scenario.app.run_command("/diff");
    let event = next_event(&scenario, |e| matches!(e, AppEvent::Diff { .. }));
    scenario.app.handle(event);
    assert!(scenario.app.diff.is_some());
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains(&format!("diff physics-merge  ⎇ {} since", worktree.branch)), "{screen}");
    for expected in ["readme.txt", "+world", "engine.rs", "+fn step() {}", "esc close"] {
        assert!(screen.contains(expected), "missing {expected:?} in:\n{screen}");
    }
    assert!(!screen.contains("Running design update"), "the list is hidden behind the diff:\n{screen}");

    press(&mut scenario.app, KeyCode::PageDown, KeyModifiers::NONE);
    press(&mut scenario.app, KeyCode::Up, KeyModifiers::NONE);
    press(&mut scenario.app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(scenario.app.diff.is_none());
    assert!(text(&render(&mut scenario.app)).contains("Running design update"));

    scenario.app.handle(AppEvent::Diff { id, result: Ok(Vec::new()) });
    assert!(text(&render(&mut scenario.app)).contains("physics-merge has not changed anything yet"));
    press(&mut scenario.app, KeyCode::Char('q'), KeyModifiers::NONE);
    assert!(scenario.app.diff.is_none());
    scenario.app.handle(AppEvent::Diff { id, result: Err("boom".into()) });
    assert_eq!(scenario.app.notice.as_ref().unwrap().text, "could not read the changes: boom");
}

#[test]
fn merge_asks_first_waits_for_the_agent_and_brings_the_work_home() {
    let mut scenario = scenario();
    let (id, worktree) = put_in_worktree(&mut scenario, "physics-merge");
    scenario.app.selected = Some(id);
    scenario.app.run_command("/merge");
    assert!(scenario.app.prompt.is_none());
    assert!(scenario.app.notice.as_ref().unwrap().text.contains("wait for physics-merge to finish"));

    push_state(&mut scenario.app, id, AgentState::Done);
    std::fs::write(worktree.path.join("engine.rs"), "fn step() {}\n").unwrap();
    let pending = Changes { files: 1, insertions: 1, deletions: 0, ..Changes::default() };
    scenario.app.handle(AppEvent::Changes(BTreeMap::from([(id, pending)])));
    scenario.app.run_command("/merge");
    assert!(matches!(scenario.app.prompt, Some(Prompt::Confirm(Confirm::Merge(target))) if target == id));
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains("merge worktree"), "{screen}");
    assert!(screen.contains(&format!("merge {} (1 files +1 −0)", worktree.branch)), "{screen}");
    press(&mut scenario.app, KeyCode::Char('n'), KeyModifiers::NONE);
    assert!(scenario.app.prompt.is_none());

    scenario.app.run_command("/merge");
    press(&mut scenario.app, KeyCode::Char('y'), KeyModifiers::NONE);
    let event = next_event(&scenario, |e| matches!(e, AppEvent::Merged { .. }));
    scenario.app.handle(event);
    assert_eq!(scenario.app.notice.as_ref().unwrap().text, format!("{} merged into main", worktree.branch));
    assert_eq!(std::fs::read_to_string(worktree.repo.join("engine.rs")).unwrap(), "fn step() {}\n");
    let saved = scenario.app.launcher.store().load_agent(id).unwrap().worktree.unwrap();
    assert_eq!(saved.base, git(&worktree.path, &["rev-parse", "HEAD"]));
    assert_eq!(scenario.app.agents[&id].changes, Some(Changes::default()));

    scenario.app.handle(AppEvent::Merged { id, result: Err("1 file(s) conflict with main".into()) });
    assert_eq!(scenario.app.notice.as_ref().unwrap().text, "merge failed: 1 file(s) conflict with main");
}

#[test]
fn cross_review_starts_another_agent_inside_the_selected_worktree() {
    let mut scenario = scenario();
    without_agent_programs(&mut scenario.app);
    let notice = |scenario: &Scenario| scenario.app.notice.as_ref().unwrap().text.clone();
    scenario.app.run_command("/cross-review");
    assert_eq!(notice(&scenario), "the selected agent does not run in its own worktree");

    let (id, _) = put_in_worktree(&mut scenario, "physics-merge");
    scenario.app.selected = Some(id);
    scenario.app.run_command("/cross-review");
    assert_eq!(notice(&scenario), "install an AI agent to review the work");
    scenario.app.run_command("/cross-review terminal");
    assert_eq!(
        notice(&scenario),
        "usage: /cross-review [claude|codex|kilo|opencode|agy|grok|qwen|kimi|pi|cursor|kiro]"
    );
    assert_eq!(scenario.app.launching, 0);

    type_text(&mut scenario.app, "/cross-review codex");
    press(&mut scenario.app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(notice(&scenario), "starting codex review-physics-merge…");
    assert!(scenario.app.task.is_empty());
    assert!(launched(&scenario).unwrap_err().contains("orkai-missing-codex"));

    let records = scenario.app.launcher.store().list_agents().unwrap();
    assert!(!records.iter().any(|r| r.name == "review-physics-merge"), "a failed launch leaves no agent behind");
    scenario.app.show_help = true;
    let help = text(&render(&mut scenario.app));
    assert!(help.contains("another agent reviews the selected one's worktree"), "{help}");
}

#[test]
fn agents_started_by_another_agent_show_right_under_it() {
    let mut scenario = scenario();
    let child = agent_named(&scenario.app, "term-3");
    let parent = agent_named(&scenario.app, "sidebar-sessions");
    scenario.app.agents.get_mut(&child).unwrap().record.parent = Some(parent);
    let screen = text(&render(&mut scenario.app));
    let (parent_row, _) = line_with(&screen, "sidebar-sessions");
    let (child_row, child_line) = line_with(&screen, "↳ term-3");
    assert_eq!(child_row, parent_row + 1, "{screen}");
    assert!(child_line.contains("terminal") && child_line.contains("node server.js"), "{child_line}");
    let ids = scenario.app.ordered_ids();
    let position = |id| ids.iter().position(|other| *other == id).unwrap();
    assert_eq!(position(child), position(parent) + 1, "keyboard order follows the screen");

    let elsewhere = agent_named(&scenario.app, "physics-merge");
    scenario.app.agents.get_mut(&child).unwrap().record.parent = Some(elsewhere);
    let screen = text(&render(&mut scenario.app));
    assert!(!screen.contains("↳ term-3") && screen.contains("term-3"), "a parent in another group is not pointed at");
}

#[test]
fn a_race_starts_each_agent_in_its_own_worktree() {
    let mut scenario = scenario();
    without_agent_programs(&mut scenario.app);
    let notice = |scenario: &Scenario| scenario.app.notice.as_ref().unwrap().text.clone();
    scenario.app.run_command("/race claude fix the engine");
    assert!(notice(&scenario).starts_with("usage: /race <agent,agent…> <task>, 2 to 4 of claude|codex"));
    scenario.app.run_command("/race claude,codex fix the engine");
    assert!(
        notice(&scenario).contains("is not inside a git repository; each agent of a race works in its own worktree")
    );
    assert_eq!(scenario.app.launching, 0);

    scenario.app.where_dir = git_repo(&scenario.dir);
    scenario.app.run_command("/race claude,codex,claude fix the engine");
    assert_eq!(
        notice(&scenario),
        "racing claude-fix-engine, codex-fix-engine, claude-fix-engine-2 in their own worktrees…"
    );
    assert_eq!(scenario.app.launching, 3);
    let mut errors: Vec<String> = (0..3).map(|_| launched(&scenario).unwrap_err()).collect();
    errors.sort();
    assert!(errors[0].contains("orkai-missing-claude") && errors[2].contains("orkai-missing-codex"), "{errors:?}");
}

fn racing(scenario: &mut Scenario, names: &[&str]) -> Vec<(AgentId, Worktree)> {
    names
        .iter()
        .map(|name| {
            let (id, worktree) = put_in_worktree(scenario, name);
            let entry = scenario.app.agents.get_mut(&id).unwrap();
            entry.record.race = Some(7);
            entry.record.task = "fix the engine\nand add tests".into();
            scenario.app.launcher.store().save_agent(&entry.record).unwrap();
            (id, worktree)
        })
        .collect()
}

#[test]
fn compare_shows_what_each_agent_of_the_race_changed() {
    let mut scenario = scenario();
    scenario.app.selected = Some(agent_named(&scenario.app, "term-3"));
    scenario.app.run_command("/compare");
    assert_eq!(scenario.app.notice.as_ref().unwrap().text, "the selected agent does not run in its own worktree");
    let solo = put_in_worktree(&mut scenario, "folder-icon-update").0;
    scenario.app.selected = Some(solo);
    scenario.app.run_command("/compare");
    assert_eq!(
        scenario.app.notice.as_ref().unwrap().text,
        "the selected agent is not racing others (start a race with /race)"
    );

    let racers = racing(&mut scenario, &["physics-merge", "docker-install"]);
    std::fs::write(racers[0].1.path.join("engine.rs"), "fn step() {}\n").unwrap();
    std::fs::write(racers[1].1.path.join("readme.txt"), "hello\nworld\n").unwrap();
    push_test(&mut scenario.app, racers[1].0, test_run(TestState::Failed, Some(2)));
    scenario.app.selected = Some(racers[0].0);
    scenario.app.run_command("/compare");
    let event = next_event(&scenario, |e| matches!(e, AppEvent::Compared { .. }));
    scenario.app.handle(event);
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains("compare fix the engine"), "{screen}");
    let (first, _) = line_with(&screen, &format!("#{} physics-merge  claude  working", racers[0].0));
    let (second, line) = line_with(&screen, &format!("#{} docker-install  claude  working", racers[1].0));
    assert!(line.contains("tests failed (exit 2)"), "{line}");
    assert!(first < second, "{screen}");
    assert!(screen.contains("engine.rs (new, 1 lines)") && screen.contains("readme.txt"), "{screen}");
    press(&mut scenario.app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(scenario.app.diff.is_none());
}

#[test]
fn pick_merges_the_winner_and_deletes_the_rest_of_the_race() {
    let mut scenario = scenario();
    let racers = racing(&mut scenario, &["physics-merge", "docker-install"]);
    let (winner, winner_tree) = racers[0].clone();
    let (loser, loser_tree) = racers[1].clone();
    std::fs::write(winner_tree.path.join("engine.rs"), "fn step() {}\n").unwrap();
    scenario.app.selected = Some(winner);
    scenario.app.run_command("/pick");
    assert!(scenario.app.notice.as_ref().unwrap().text.contains("wait for physics-merge to finish"));

    push_state(&mut scenario.app, winner, AgentState::Done);
    scenario.app.run_command("/pick");
    assert!(matches!(scenario.app.prompt, Some(Prompt::Confirm(Confirm::Pick(id))) if id == winner));
    let screen = text(&render(&mut scenario.app));
    let popup = popup_words(&screen, "╭ pick the winner");
    assert!(popup.contains("delete the other 1 agents of the race with their worktrees and branches?"), "{popup}");
    press(&mut scenario.app, KeyCode::Char('y'), KeyModifiers::NONE);
    let event = next_event(&scenario, |e| matches!(e, AppEvent::Merged { .. }));
    scenario.app.handle(event);
    assert_eq!(
        scenario.app.notice.as_ref().unwrap().text,
        format!("{} merged into main · deleting docker-install", winner_tree.branch)
    );
    assert_eq!(std::fs::read_to_string(winner_tree.repo.join("engine.rs")).unwrap(), "fn step() {}\n");
    assert!(!scenario.app.agents.contains_key(&loser));
    assert!(scenario.app.agents.contains_key(&winner));
    let event = next_event(&scenario, |e| matches!(e, AppEvent::Discarded { .. }));
    scenario.app.handle(event);
    assert!(!loser_tree.path.exists());
    assert!(git(&winner_tree.repo, &["branch", "--list", &loser_tree.branch]).is_empty());
}

fn test_run(state: TestState, code: Option<i32>) -> TestReport {
    TestReport { state, command: "cargo test".into(), started_at_ms: now_ms(), finished_at_ms: None, code }
}

fn push_test(app: &mut App, id: AgentId, test: TestReport) {
    let mut status = app.agents[&id].status.clone().unwrap();
    status.test = Some(Box::new(test));
    app.handle(AppEvent::Holder { id, generation: 0, msg: Some(HolderMsg::Status(status)) });
}

#[test]
fn test_runs_show_next_to_the_changes_warn_once_when_they_fail_and_before_a_merge() {
    let mut scenario = scenario();
    let (id, _) = put_in_worktree(&mut scenario, "physics-merge");
    scenario.app.handle(AppEvent::Changes(BTreeMap::from([(id, Changes::default())])));
    let row = |scenario: &mut Scenario| {
        let buffer = render(&mut scenario.app);
        let screen = text(&buffer);
        let (row, line) = line_with(&screen, "physics-merge");
        (buffer, u16::try_from(row).unwrap(), line.to_string())
    };

    push_test(&mut scenario.app, id, test_run(TestState::Running, None));
    let (_, _, line) = row(&mut scenario);
    assert!(line.contains("⎇ clean ") && line.contains(" test  Merging"), "{line}");

    push_test(&mut scenario.app, id, test_run(TestState::Passed, Some(0)));
    let (buffer, y, line) = row(&mut scenario);
    assert!(line.contains("⎇ clean ✓ test  Merging"), "{line}");
    assert_eq!(buffer[(column_of(&line, "✓"), y)].fg, theme::GREEN);
    assert!(scenario.app.notice.is_none(), "a passing run stays quiet");

    let failed = test_run(TestState::Failed, Some(101));
    push_test(&mut scenario.app, id, failed.clone());
    assert_eq!(
        scenario.app.notice.as_ref().unwrap().text,
        "physics-merge: cargo test failed (exit 101) · /tests shows why"
    );
    let (buffer, y, line) = row(&mut scenario);
    assert!(line.contains("⎇ clean ✗ test  Merging"), "{line}");
    assert_eq!(buffer[(column_of(&line, "✗"), y)].fg, theme::RED);
    scenario.app.notice = None;
    push_test(&mut scenario.app, id, failed);
    assert!(scenario.app.notice.is_none(), "the same failed run warns once");

    push_state(&mut scenario.app, id, AgentState::Done);
    scenario.app.selected = Some(id);
    scenario.app.run_command("/merge");
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains("its last test run failed"), "{screen}");
    press(&mut scenario.app, KeyCode::Char('n'), KeyModifiers::NONE);

    push_test(&mut scenario.app, id, test_run(TestState::Untrusted, None));
    assert!(row(&mut scenario).2.contains("⎇ clean ? test  Merging"));
}

#[test]
fn tests_shows_the_output_of_the_last_run() {
    let mut scenario = scenario();
    let (id, _) = put_in_worktree(&mut scenario, "physics-merge");
    scenario.app.selected = Some(id);
    scenario.app.run_command("/tests");
    assert_eq!(scenario.app.notice.as_ref().unwrap().text, "physics-merge has not run tests yet (see /trust)");

    let log = scenario.app.launcher.store().home().test_log(id);
    std::fs::write(&log, "running 3 tests\nassertion failed: left == right\n").unwrap();
    push_test(&mut scenario.app, id, test_run(TestState::Failed, Some(101)));
    scenario.app.run_command("/tests");
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains("tests physics-merge  cargo test  failed (exit 101)"), "{screen}");
    assert!(screen.contains("assertion failed: left == right"), "{screen}");
    press(&mut scenario.app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(scenario.app.diff.is_none());

    std::fs::remove_file(&log).unwrap();
    scenario.app.run_command("/tests");
    assert!(text(&render(&mut scenario.app)).contains("physics-merge has no test output yet"));
}

fn popup_words(screen: &str, title: &str) -> String {
    let lines: Vec<Vec<char>> = screen.lines().map(|line| line.chars().collect()).collect();
    let Some((top, left)) = screen
        .lines()
        .enumerate()
        .find_map(|(row, line)| line.find(title).map(|byte| (row, line[..byte].chars().count())))
    else {
        return String::new();
    };
    let right = lines[top].iter().skip(left + 1).position(|c| *c == '╮').map_or(0, |offset| left + 1 + offset);
    let mut words = Vec::new();
    for line in lines.iter().skip(top + 1).take_while(|line| line.get(left) != Some(&'╰')) {
        let inside: String = line.iter().skip(left + 1).take(right.saturating_sub(left + 1)).collect();
        words.extend(inside.split_whitespace().map(str::to_string));
    }
    words.join(" ")
}

#[test]
fn trust_shows_the_test_command_and_asks_before_orkai_runs_it() {
    let mut scenario = scenario();
    let repo = orkai::worktree::toplevel(&git_repo(&scenario.dir)).unwrap();
    scenario.app.where_dir = repo.clone();
    let shown = scenario.app.display(&repo);
    let notice = |scenario: &Scenario| scenario.app.notice.as_ref().unwrap().text.clone();
    let home = scenario.app.launcher.store().home().clone();
    let trusted = || orkai::project::is_trusted(&home, &orkai::project::load(&repo).unwrap().unwrap());

    scenario.app.run_command("/trust");
    assert_eq!(notice(&scenario), format!("{shown} has no .orkai.json"));
    std::fs::write(repo.join(".orkai.json"), r#"{"copy":[".env"]}"#).unwrap();
    scenario.app.run_command("/trust");
    assert_eq!(notice(&scenario), format!("the .orkai.json of {shown} has no test command"));

    std::fs::write(repo.join(".orkai.json"), r#"{"test":"cargo test"}"#).unwrap();
    scenario.app.run_command("/trust");
    assert!(matches!(scenario.app.prompt, Some(Prompt::Confirm(Confirm::Trust(_)))));
    let screen = text(&render(&mut scenario.app));
    let popup = popup_words(&screen, "╭ trust project");
    assert!(popup.contains("will run cargo test each time they finish a turn"), "{popup}\n{screen}");
    press(&mut scenario.app, KeyCode::Char('n'), KeyModifiers::NONE);
    assert!(!trusted());

    scenario.app.run_command("/trust");
    press(&mut scenario.app, KeyCode::Char('y'), KeyModifiers::NONE);
    assert_eq!(notice(&scenario), "agents in worktrees now run cargo test after each turn");
    assert!(trusted());
    scenario.app.run_command("/trust");
    assert_eq!(notice(&scenario), format!("orkai already runs cargo test for {shown}"));

    std::fs::write(repo.join(".orkai.json"), "{ broken").unwrap();
    scenario.app.run_command("/trust");
    assert!(notice(&scenario).contains("is not valid"), "{}", notice(&scenario));
}

#[test]
fn deleting_an_agent_in_a_worktree_deletes_its_worktree_and_branch() {
    let mut scenario = scenario();
    let (id, worktree) = put_in_worktree(&mut scenario, "folder-icon-update");
    scenario.app.agents.get_mut(&id).unwrap().link =
        Link::Exited(ExitInfo { code: Some(0), error: None, at_ms: now_ms() });
    scenario.app.selected = Some(id);
    press(&mut scenario.app, KeyCode::Delete, KeyModifiers::NONE);
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains(&format!("worktree and branch {} go too", worktree.branch)), "{screen}");
    press(&mut scenario.app, KeyCode::Char('y'), KeyModifiers::NONE);
    assert!(!scenario.app.agents.contains_key(&id));
    let event = next_event(&scenario, |e| matches!(e, AppEvent::Discarded { .. }));
    scenario.app.handle(event);
    assert_eq!(scenario.app.notice.as_ref().unwrap().text, "folder-icon-update removed with its worktree and branch");
    assert!(!worktree.path.exists());
    assert!(git(&worktree.repo, &["branch", "--list", &worktree.branch]).is_empty());
}

#[test]
fn a_failed_launch_in_a_new_worktree_leaves_nothing_behind() {
    let mut scenario = scenario();
    let repo = git_repo(&scenario.dir);
    scenario.app.where_dir = repo.clone();
    without_agent_programs(&mut scenario.app);
    let home = scenario.app.launcher.store().home().clone();
    scenario.app.run_command("/worktree on");

    type_text(&mut scenario.app, "!git status");
    press(&mut scenario.app, KeyCode::Enter, KeyModifiers::NONE);
    let notice = scenario.app.notice.as_ref().unwrap().text.clone();
    assert_eq!(notice, "starting terminal git-status…", "terminals never get a worktree");
    let _ = launched(&scenario);

    type_text(&mut scenario.app, "refactor the engine");
    press(&mut scenario.app, KeyCode::Enter, KeyModifiers::NONE);
    let notice = scenario.app.notice.as_ref().unwrap().text.clone();
    assert_eq!(notice, "starting claude refactor-engine in a new worktree…");
    let error = launched(&scenario).unwrap_err();
    assert!(error.contains("orkai-missing-claude"), "{error}");
    let left: Vec<_> = std::fs::read_dir(home.worktrees_dir()).map(|d| d.flatten().collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    assert!(git(&repo, &["branch", "--list", "octo/*"]).is_empty());
    assert!(!git(&repo, &["worktree", "list"]).contains("worktrees"));
}

fn ready_bridge(phones: usize) -> Info {
    Info {
        pid: 4242,
        port: 7470,
        tunnel: TunnelKind::Cloudflare,
        phase: Phase::Ready,
        url: Some("https://quiet-river-sound-lamp.trycloudflare.com".into()),
        error: None,
        phones,
        devices: Vec::new(),
        started_at_ms: now_ms(),
        alive_at_ms: now_ms(),
        exe: None,
        version: orkai::pwa::bridge::VERSION,
    }
}

fn show_pwa(app: &mut App, info: Info) {
    let link =
        format!("{}/#k=Qm9vdHN0cmFwcGluZyB0aGUgb3JrYWkgcGFpcmluZyBzZWNyZXQ", info.url.clone().unwrap_or_default());
    app.pwa.enabled = true;
    app.pwa.code =
        info.ready_url().map(|url| PairingCode { pid: info.pid, url: url.to_string(), qr: Qr::encode(&link), link });
    app.pwa.info = Some(info);
    app.view = View::Pwa;
}

fn shown_from(screen: &str, start: &str, rows: usize) -> String {
    let (row, line) = line_with(screen, start);
    let column = usize::from(column_of(line, start));
    screen
        .lines()
        .skip(row)
        .take(rows)
        .map(|line| line.chars().skip(column).collect::<String>().trim_end().to_string())
        .collect()
}

#[test]
fn the_orkai_pwa_sits_in_the_sidebar_and_a_click_turns_it_on() {
    let mut scenario = scenario();
    let screen = text(&render(&mut scenario.app));
    let (row, line) = line_with(&screen, "orkai pwa");
    assert!(line.contains("off"), "{line}");
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: column_of(line, "orkai pwa"),
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    };
    scenario.app.handle(AppEvent::Input(Event::Mouse(click)));
    assert_eq!(scenario.app.view, View::Pwa);
    assert!(scenario.app.pwa.enabled);
    assert!(scenario.app.pwa.starting, "the bridge starts in the background");
    assert!(scenario.app.launcher.store().load_ui().pwa, "turning it on is remembered");
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains("starting the orkai pwa"), "{screen}");
}

#[test]
fn a_ready_bridge_shows_the_pairing_code_the_link_and_the_phones() {
    let mut scenario = scenario();
    show_pwa(&mut scenario.app, ready_bridge(1));
    let buffer = render(&mut scenario.app);
    let screen = text(&buffer);
    assert!(screen.contains("end-to-end encrypted"), "{screen}");
    assert!(screen.contains("point the phone camera at the code"), "{screen}");
    let link = scenario.app.pwa.code.as_ref().unwrap().link.clone();
    let shown = shown_from(&screen, "https://quiet-river-sound-lamp.trycloudflare.com", 3);
    assert!(shown.starts_with(&link), "the link pairs only with the whole key after #k=: {shown}\n{screen}");
    assert!(screen.contains("1 connected"), "{screen}");
    assert!(line_with(&screen, "orkai pwa").1.contains("● 1"), "the sidebar counts the phones");
    let (dark, light) = (Color::Rgb(18, 18, 24), Color::Rgb(236, 236, 240));
    let modules: Vec<_> = buffer.content().iter().filter(|cell| cell.symbol() == "▀").collect();
    assert!(modules.len() > 400, "the code is drawn with half blocks: {}", modules.len());
    assert!(modules.iter().all(|cell| [dark, light].contains(&cell.fg) && [dark, light].contains(&cell.bg)));
    assert!(modules.iter().any(|cell| cell.fg == dark) && modules.iter().any(|cell| cell.bg == light));
}

#[test]
fn the_pwa_view_tells_what_the_bridge_is_doing() {
    let mut scenario = scenario();
    let mut installing = ready_bridge(0);
    installing.phase = Phase::Installing;
    show_pwa(&mut scenario.app, installing);
    assert!(text(&render(&mut scenario.app)).contains("downloading cloudflared"));
    let mut failed = ready_bridge(0);
    failed.phase = Phase::Failed;
    failed.error = Some("cloudflared stopped before the tunnel was up".into());
    show_pwa(&mut scenario.app, failed);
    let screen = text(&render(&mut scenario.app));
    assert!(screen.contains("cloudflared stopped before the tunnel was up · retrying"), "{screen}");
    assert!(line_with(&screen, "orkai pwa").1.contains("error"));
}

#[test]
fn a_small_terminal_shows_the_link_instead_of_a_clipped_code() {
    let mut scenario = scenario();
    show_pwa(&mut scenario.app, ready_bridge(0));
    let screen = render_at(&mut scenario.app, 100, 16);
    assert!(screen.contains("make the terminal bigger"), "{screen}");
    let link = scenario.app.pwa.code.as_ref().unwrap().link.clone();
    assert!(shown_from(&screen, "https://quiet-river", 3).starts_with(&link), "{screen}");
}

#[test]
fn the_link_beside_the_code_wraps_instead_of_losing_the_key() {
    let mut scenario = scenario();
    show_pwa(&mut scenario.app, ready_bridge(0));
    let screen = render_at(&mut scenario.app, 120, 30);
    let link = scenario.app.pwa.code.as_ref().unwrap().link.clone();
    let (_, line) = line_with(&screen, "https://quiet-river");
    assert!(line.contains("link") && !line.contains('…'), "{line}");
    assert!(column_of(line, "https://") > column_of(line, "▀"), "the link sits beside the code: {line}");
    assert!(shown_from(&screen, "https://quiet-river", 4).starts_with(&link), "{screen}");
}

fn click_on(app: &mut App, screen: &str, needle: &str) {
    let (row, line) = line_with(screen, needle);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: column_of(line, needle) + 1,
        row: u16::try_from(row).unwrap(),
        modifiers: KeyModifiers::NONE,
    };
    app.handle(AppEvent::Input(Event::Mouse(click)));
}

#[test]
fn the_copy_button_under_the_link_copies_the_whole_pairing_link() {
    for (width, height) in [(120, 30), (WIDTH, HEIGHT), (100, 16)] {
        let mut scenario = scenario();
        show_pwa(&mut scenario.app, ready_bridge(0));
        let link = scenario.app.pwa.code.as_ref().unwrap().link.clone();
        let screen = render_at(&mut scenario.app, width, height);
        let lines: Vec<&str> = screen.lines().collect();
        let (button_row, button_line) = line_with(&screen, " copy ");
        let link_end = lines[..button_row]
            .iter()
            .rposition(|line| line.contains("https://") || line.contains(&link[link.len() - 6..]));
        assert_eq!(
            link_end,
            Some(button_row - 1),
            "the button sits right under the link at {width}x{height}:\n{screen}"
        );
        let link_column = lines[..button_row]
            .iter()
            .find_map(|line| line.find("https://").map(|at| line[..at].chars().count()))
            .unwrap();
        assert_eq!(usize::from(column_of(button_line, " copy ")), link_column, "{screen}");
        assert_eq!(scenario.app.take_clipboard(), None, "drawing copies nothing");
        click_on(&mut scenario.app, &screen, " copy ");
        assert_eq!(scenario.app.take_clipboard().as_deref(), Some(link.as_str()), "{width}x{height}");
        let notice = scenario.app.notice.as_ref().unwrap().text.clone();
        assert!(notice.contains("copied the pairing link"), "{notice}");
        assert_eq!(scenario.app.take_clipboard(), None, "the link goes out once per click");
    }
}

#[test]
fn c_copies_the_pairing_link_and_does_nothing_before_the_code_is_ready() {
    let mut scenario = scenario();
    scenario.app.pwa.enabled = true;
    scenario.app.view = View::Pwa;
    press(&mut scenario.app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert_eq!(scenario.app.take_clipboard(), None);
    render(&mut scenario.app);
    assert!(!scenario.app.hits.iter().any(|(_, hit)| *hit == Hit::CopyPwaLink), "no button without a link");
    show_pwa(&mut scenario.app, ready_bridge(0));
    let screen = text(&render(&mut scenario.app));
    assert!(line_with(&screen, "esc back").1.contains("c copy link"), "{screen}");
    press(&mut scenario.app, KeyCode::Char('c'), KeyModifiers::NONE);
    let link = scenario.app.pwa.code.as_ref().unwrap().link.clone();
    assert_eq!(scenario.app.take_clipboard(), Some(link));
    assert_eq!(scenario.app.view, View::Pwa);
}

#[test]
fn the_pwa_turns_off_from_its_view_or_the_command_and_stays_off() {
    let mut scenario = scenario();
    show_pwa(&mut scenario.app, ready_bridge(0));
    press(&mut scenario.app, KeyCode::Char('d'), KeyModifiers::NONE);
    assert!(!scenario.app.pwa.enabled);
    assert!(scenario.app.pwa.info.is_none());
    assert!(!scenario.app.launcher.store().load_ui().pwa);
    press(&mut scenario.app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(scenario.app.view, View::Overview);
    show_pwa(&mut scenario.app, ready_bridge(0));
    scenario.app.run_command("/pwa off");
    assert!(!scenario.app.pwa.enabled);
    assert!(scenario.app.notice.as_ref().unwrap().text.contains("the orkai pwa is off"));
}

#[test]
fn turning_the_pwa_off_in_another_orkai_is_followed_and_never_undone() {
    let mut scenario = scenario();
    let store = scenario.app.launcher.store().clone();
    store.save_ui(&UiState { pwa: true, ..store.load_ui() }).unwrap();
    show_pwa(&mut scenario.app, ready_bridge(0));
    scenario.app.view = View::Overview;
    store.save_ui(&UiState { pwa: false, ..store.load_ui() }).unwrap();
    press(&mut scenario.app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    let saved = store.load_ui();
    assert!(saved.worktree, "this orkai still saves its own switches");
    assert!(!saved.pwa, "an orkai that has not noticed yet never turns the pwa back on");
    scenario.app.handle(AppEvent::Tick);
    assert!(!scenario.app.pwa.enabled, "the next tick follows the other orkai");
    assert!(!scenario.app.pwa.starting, "and does not start the bridge again");
    let screen = text(&render(&mut scenario.app));
    assert!(line_with(&screen, "orkai pwa").1.contains("off"), "{screen}");
    scenario.app.shutdown();
    assert!(!store.load_ui().pwa, "quitting keeps it off");
}

#[test]
fn ctrl_p_opens_the_orkai_pwa() {
    let mut scenario = scenario();
    press(&mut scenario.app, KeyCode::Char('p'), KeyModifiers::CONTROL);
    assert_eq!(scenario.app.view, View::Pwa);
    assert!(scenario.app.pwa.enabled);
}

fn showing(scenario: &mut Scenario, screen: &[u8]) -> (AgentId, Rect) {
    let id = agent_named(&scenario.app, "term-3");
    let size = scenario.app.agent_term_size();
    scenario.app.agents.get_mut(&id).unwrap().term = Some(TermView::from_snapshot(size, screen));
    scenario.app.view = View::Agent(id);
    render(&mut scenario.app);
    (id, render::areas(scenario.app.screen, true, true, 1).body)
}

fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16, modifiers: KeyModifiers) {
    app.handle(AppEvent::Input(Event::Mouse(MouseEvent { kind, column, row, modifiers })));
}

const LEFT_DOWN: MouseEventKind = MouseEventKind::Down(MouseButton::Left);
const LEFT_DRAG: MouseEventKind = MouseEventKind::Drag(MouseButton::Left);
const LEFT_UP: MouseEventKind = MouseEventKind::Up(MouseButton::Left);

#[test]
fn dragging_over_an_agent_that_ignores_the_mouse_highlights_and_copies_its_text() {
    let mut scenario = scenario();
    let (_, body) = showing(&mut scenario, b"first line\r\nsecond line\r\nthird");
    let app = &mut scenario.app;
    mouse(app, LEFT_DOWN, body.x + 6, body.y, KeyModifiers::NONE);
    mouse(app, LEFT_DRAG, body.x + 2, body.y + 1, KeyModifiers::NONE);
    mouse(app, LEFT_DRAG, body.x + 5, body.y + 1, KeyModifiers::NONE);
    assert_eq!(app.take_clipboard(), None, "nothing is copied before the button is released");
    let buffer = render(app);
    let reversed = |x: u16, y: u16| buffer[(body.x + x, body.y + y)].modifier.contains(Modifier::REVERSED);
    for (x, y, selected) in [(5, 0, false), (6, 0, true), (body.width - 1, 0, true), (0, 1, true), (5, 1, true)] {
        assert_eq!(reversed(x, y), selected, "cell {x},{y}");
    }
    assert!(!reversed(6, 1) && !reversed(0, 2));

    mouse(app, LEFT_UP, body.x + 5, body.y + 1, KeyModifiers::NONE);
    assert_eq!(app.take_clipboard().as_deref(), Some("line\nsecond"));
    let notice = app.notice.as_ref().unwrap().text.clone();
    assert!(notice.contains("copied 11 characters"), "{notice}");
    assert!(app.selection.is_some(), "the copied text stays highlighted");
    press(app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(app.take_clipboard().as_deref(), Some("line\nsecond"), "ctrl+c copies it again");
    assert_eq!(app.selection, None);
    press(app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(app.take_clipboard(), None, "without a selection ctrl+c goes to the agent");
}

#[test]
fn a_click_copies_nothing_and_a_drag_past_the_agent_stops_at_its_edge() {
    let mut scenario = scenario();
    let (_, body) = showing(&mut scenario, b"first line\r\nsecond line\r\nthird");
    let app = &mut scenario.app;
    mouse(app, LEFT_DOWN, body.x + 3, body.y + 2, KeyModifiers::NONE);
    mouse(app, LEFT_UP, body.x + 3, body.y + 2, KeyModifiers::NONE);
    assert_eq!(app.take_clipboard(), None);
    assert_eq!(app.selection, None);

    mouse(app, LEFT_DOWN, body.x + 1, body.y + 2, KeyModifiers::NONE);
    mouse(app, LEFT_DRAG, 0, body.y + 2, KeyModifiers::NONE);
    mouse(app, LEFT_UP, 0, body.y + 2, KeyModifiers::NONE);
    assert_eq!(app.take_clipboard().as_deref(), Some("th"), "the sidebar is never part of the text");

    mouse(app, LEFT_DOWN, body.x, body.y, KeyModifiers::NONE);
    wheel(app, MouseEventKind::ScrollUp);
    assert_eq!(app.selection, None, "scrolling drops the selection");
}

#[test]
fn ctrl_click_opens_the_link_under_the_pointer_even_when_only_its_title_is_shown() {
    let mut scenario = scenario();
    let screen = b"read \x1b]8;id=1;https://example.com/guide\x1b\\the guide\x1b]8;;\x1b\\ or https://example.com/raw.";
    let (_, body) = showing(&mut scenario, screen);
    let app = &mut scenario.app;
    mouse(app, LEFT_DOWN, body.x + 7, body.y, KeyModifiers::NONE);
    mouse(app, LEFT_UP, body.x + 7, body.y, KeyModifiers::NONE);
    assert_eq!(app.take_open_link(), None, "a plain click opens nothing");

    mouse(app, LEFT_DOWN, body.x + 7, body.y, KeyModifiers::CONTROL);
    assert_eq!(app.take_open_link().as_deref(), Some("https://example.com/guide"));
    let notice = app.notice.as_ref().unwrap().text.clone();
    assert!(notice.contains("opening https://example.com/guide"), "{notice}");
    assert_eq!(app.selection, None);
    mouse(app, LEFT_UP, body.x + 7, body.y, KeyModifiers::CONTROL);

    for (x, link) in [(20, Some("https://example.com/raw")), (1, None), (41, None)] {
        mouse(app, LEFT_DOWN, body.x + x, body.y, KeyModifiers::CONTROL);
        mouse(app, LEFT_UP, body.x + x, body.y, KeyModifiers::CONTROL);
        assert_eq!(app.take_open_link().as_deref(), link, "column {x}");
    }
}

#[test]
fn new_output_clears_a_copied_selection_but_not_one_still_being_dragged() {
    let mut scenario = scenario();
    let (id, body) = showing(&mut scenario, b"one two three");
    let app = &mut scenario.app;
    let output = |app: &mut App, bytes: &[u8]| {
        app.handle(AppEvent::Holder { id, generation: 0, msg: Some(HolderMsg::Output(bytes.to_vec())) });
    };
    mouse(app, LEFT_DOWN, body.x, body.y, KeyModifiers::NONE);
    mouse(app, LEFT_DRAG, body.x + 2, body.y, KeyModifiers::NONE);
    output(app, b"!");
    assert!(app.selection.is_some_and(|selection| selection.dragging));
    mouse(app, LEFT_UP, body.x + 2, body.y, KeyModifiers::NONE);
    assert_eq!(app.take_clipboard().as_deref(), Some("one"));
    output(app, b"?");
    assert_eq!(app.selection, None);
}
