use std::path::PathBuf;
use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

use orkai::call;
use orkai::cli::{Internal, PwaAction, tunnel_kind};
use orkai::commands::Remote;
use orkai::config::Config;
use orkai::launch::Launcher;
use orkai::model::{AgentId, AgentKind, DEFAULT_SESSION};
use orkai::paths::Home;
use orkai::pwa::tunnel::TunnelKind;
use orkai::store::Store;
use orkai::{cli, mcp, tui, update};

#[derive(Parser)]
#[command(
    name = "orkai",
    version = update::VERSION.as_str(),
    about = "Octo CLI: run and manage many AI coding agents across many projects, with or without a window"
)]
struct Cli {
    #[arg(long, global = true, help = "Print the result as one JSON document")]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "List agents with their live state")]
    Ls {
        #[arg(short, long, help = "Only agents of this session")]
        session: Option<String>,
    },
    #[command(about = "List sessions")]
    Sessions,
    #[command(about = "Start a new agent")]
    New {
        #[arg(
            short,
            long,
            default_value = "claude",
            help = "claude, codex, kilo, opencode, agy, grok, qwen, kimi, pi, cursor, kiro or terminal"
        )]
        kind: String,
        #[arg(short, long, default_value = DEFAULT_SESSION)]
        session: String,
        #[arg(short = 'C', long, help = "Working directory (defaults to the current one)")]
        cwd: Option<PathBuf>,
        #[arg(short, long)]
        name: Option<String>,
        #[arg(short, long, help = "Run the agent in its own git worktree and branch (orkai/<name>)")]
        worktree: bool,
        #[arg(trailing_var_arg = true, help = "Task for the agent (or command for terminals)")]
        task: Vec<String>,
    },
    #[command(about = "Attach this terminal to a running agent (ctrl+] detaches)")]
    Attach { id: AgentId },
    #[command(about = "Type text into an agent and press enter (orchestrate from scripts)")]
    Send {
        id: AgentId,
        #[arg(long, help = "Type the text without pressing enter")]
        no_enter: bool,
        #[arg(trailing_var_arg = true)]
        text: Vec<String>,
    },
    #[command(about = "Wait until an agent finishes its turn, needs you or ends")]
    Wait {
        id: AgentId,
        #[arg(long, help = "Give up after this many seconds")]
        timeout: Option<u64>,
    },
    #[command(about = "Stop a running agent")]
    Kill { id: AgentId },
    #[command(about = "Remove a stopped agent and its recorded output")]
    Rm { id: AgentId },
    #[command(about = "Relaunch interrupted agents in their folders, resuming their conversations")]
    Recover {
        #[arg(short, long, help = "Only this session (default: every session)")]
        session: Option<String>,
    },
    #[command(about = "Print an agent's recorded transcript")]
    Logs {
        id: AgentId,
        #[arg(short = 'n', long, help = "Only the last N lines")]
        lines: Option<usize>,
    },
    #[command(about = "Print the data directory")]
    Home,
    #[command(about = "Let agents in this repository's worktrees run the test command of its .orkai.json")]
    Trust {
        #[arg(short = 'C', long, help = "A folder inside the repository (defaults to the current one)")]
        cwd: Option<PathBuf>,
    },
    #[command(about = "Open your orkai on the phone, from anywhere: prints the QR code to pair it")]
    Pwa {
        #[arg(long, value_parser = tunnel_kind, help = "cloudflare (default, no account) or tailscale (your tailnet)")]
        tunnel: Option<TunnelKind>,
        #[arg(long, conflicts_with = "new_code", help = "Turn the orkai PWA off")]
        stop: bool,
        #[arg(long, help = "Forget the paired phones and show a new code")]
        new_code: bool,
    },
    #[command(about = "Download and install the latest orkai build now")]
    Update,
    #[command(about = "Serve orkai to an agent over MCP (stdio), so it can start and follow other agents")]
    Mcp,
    #[command(flatten)]
    Remote(Remote),
    #[command(flatten)]
    Internal(Internal),
}

fn launcher(store: Store) -> std::io::Result<Launcher> {
    let config = Config::load_or_init(store.home())?;
    let exe = std::env::current_exe()?;
    Launcher::new(store, config, &exe)
}

fn run(command: Option<Command>, json: bool) -> std::io::Result<()> {
    let command = match command {
        Some(Command::Internal(internal)) => return internal.run(),
        other => other,
    };
    let store = Store::open(Home::resolve()?)?;
    match command {
        None if json => Err(cli::json_unsupported("the interactive terminal")),
        Some(Command::Attach { .. }) if json => Err(cli::json_unsupported("attach")),
        Some(Command::Mcp) if json => Err(cli::json_unsupported("mcp")),
        None => tui::run(launcher(store)?),
        Some(Command::Ls { session }) if json => cli::list_json(&store, session.as_deref()),
        Some(Command::Ls { session }) => cli::list(&store, session.as_deref()),
        Some(Command::Sessions) if json => cli::sessions_json(&store),
        Some(Command::Sessions) => cli::sessions(&store),
        Some(Command::New { kind, session, cwd, name, worktree, task }) => {
            let kind = AgentKind::parse(&kind).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("kind must be one of {}", AgentKind::names()),
                )
            })?;
            let launcher = launcher(store)?;
            let task = task.join(" ");
            if json {
                cli::new_agent_json(&launcher, kind, session, cwd, name, task, worktree)
            } else {
                cli::new_agent(&launcher, kind, session, cwd, name, task, worktree)
            }
        }
        Some(Command::Attach { id }) => cli::attach(&store, id),
        Some(Command::Send { id, no_enter, text }) if json => cli::send_json(&store, id, &text.join(" "), !no_enter),
        Some(Command::Send { id, no_enter, text }) => cli::send(&store, id, &text.join(" "), !no_enter),
        Some(Command::Wait { id, timeout }) if json => cli::wait_json(&store, id, timeout),
        Some(Command::Wait { id, timeout }) => cli::wait(&store, id, timeout),
        Some(Command::Kill { id }) if json => cli::kill_json(&store, id),
        Some(Command::Kill { id }) => cli::kill(&store, id),
        Some(Command::Rm { id }) if json => cli::remove_json(&store, id),
        Some(Command::Rm { id }) => cli::remove(&store, id),
        Some(Command::Recover { session }) if json => cli::recover_json(&launcher(store)?, session.as_deref()),
        Some(Command::Recover { session }) => cli::recover(&launcher(store)?, session.as_deref()),
        Some(Command::Logs { id, lines }) if json => cli::logs_json(&store, id, lines),
        Some(Command::Logs { id, lines }) => cli::logs(&store, id, lines),
        Some(Command::Home) if json => cli::home_json(&store),
        Some(Command::Home) => {
            println!("{}", store.home().root().display());
            Ok(())
        }
        Some(Command::Trust { cwd }) if json => cli::trust_json(&store, cwd),
        Some(Command::Trust { cwd }) => cli::trust(&store, cwd),
        Some(Command::Update) => update::update_now(json),
        Some(Command::Mcp) => mcp::run(launcher(store)?),
        Some(Command::Pwa { tunnel, stop, new_code }) => {
            let action = match (stop, new_code) {
                (true, _) => PwaAction::Stop,
                (false, true) => PwaAction::NewCode,
                (false, false) => PwaAction::Show,
            };
            cli::pwa(&launcher(store)?, tunnel, action, json)
        }
        Some(Command::Remote(remote)) => remote.run(store.home(), json),
        Some(Command::Internal(_)) => Ok(()),
    }
}

fn parse_cli() -> Cli {
    let exe = std::env::current_exe().unwrap_or_default();
    let name = cli::program_name(&exe);
    let mut matches = Cli::command().name(name).bin_name(name).get_matches();
    Cli::from_arg_matches_mut(&mut matches).unwrap_or_else(|err| err.exit())
}

fn main() -> ExitCode {
    if let Some(answered) = orkai::ssh::askpass() {
        return answered;
    }
    let cli = parse_cli();
    if cli.command.is_none() && !cli.json {
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        if let Some(code) = update::on_launch(&args) {
            return code;
        }
    }
    match run(cli.command, cli.json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if call::is_reported(&err) => ExitCode::FAILURE,
        Err(err) if cli.json => {
            cli::print_json_error(&err.to_string());
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("orkai: {err}");
            ExitCode::FAILURE
        }
    }
}
