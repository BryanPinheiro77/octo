#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_updates;
mod alerts;
mod defender;
mod devices;
mod dictate;
mod install;
mod island;
mod link;
mod login_path;
mod pair;
#[cfg(test)]
mod parity;
mod paste;
mod recover;
#[cfg(target_os = "macos")]
mod relocate;
mod remote;
mod settings;
#[cfg(any(windows, target_os = "macos"))]
mod shell_icon;
mod ssh;
mod system_usage;
mod term;
#[cfg(windows)]
mod toast_app;
mod transcribe;
mod updates;
#[cfg(target_os = "macos")]
mod window;

use std::process::ExitCode;

use clap::Parser;
use clap::error::ErrorKind;
use orkai::cli::Internal;

#[derive(Parser)]
#[command(name = "octo", version, about = "Octo, by OctoAI: every agent of every project in one window")]
struct Args {
    #[command(subcommand)]
    internal: Option<Internal>,
}

fn main() -> ExitCode {
    if let Some(answered) = ssh::askpass() {
        return answered;
    }
    let internal = match Args::try_parse() {
        Ok(args) => args.internal,
        Err(err) if matches!(err.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => err.exit(),
        Err(_) => None,
    };
    let result = match internal {
        Some(internal) => internal.run(),
        None => {
            #[cfg(target_os = "macos")]
            if relocate::leave_read_only_copy() {
                return ExitCode::SUCCESS;
            }
            login_path::adopt();
            link::run()
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("octo: {err}");
            ExitCode::FAILURE
        }
    }
}
