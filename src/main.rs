mod apps;
mod config;
mod daemon;
mod hyprland;
mod notify;
mod process;
mod recover;
mod state;

use std::{
    io,
    process::{Command as Process, ExitCode},
    time::SystemTime,
};

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

use crate::{
    apps::{App, Window},
    config::Config,
    hyprland::{Instance, unix},
    state::State,
};

/// Bring Hyprland back from safe mode after a crash.
///
/// Without a command it loads the normal config into the Hyprland that came back in safe mode. The service does that by
/// itself and also starts crashed apps again: systemctl --user enable --now hypr-recover
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Watch Hyprland and recover it and the apps on it; this is what the service runs
    Daemon,
    /// Show how Hyprland runs, the failures in a row and the apps that would be started again
    Status,
    /// Print a shell completion script
    Completions { shell: Shell },
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        None => recover(),
        Some(Command::Daemon) => Config::load().and_then(daemon::run),
        Some(Command::Status) => status(),
        Some(Command::Completions { shell }) => {
            clap_complete::generate(shell, &mut Cli::command(), "hypr-recover", &mut io::stdout());
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("hypr-recover: {problem:#}");
            ExitCode::FAILURE
        }
    }
}

fn recover() -> Result<()> {
    let hypr = Instance::all().into_iter().rfind(Instance::after_crash);
    let hypr = hypr.context("no Hyprland is running in safe mode")?;
    let errors = state::update(|state| -> Result<_> {
        if !hypr.in_safe_mode()? {
            return Ok(None);
        }
        let errors = recover::attempt(&hypr)?;
        state.recovered_by_hand(&hypr, unix(SystemTime::now()));
        Ok(Some(errors))
    })??;
    match errors {
        None => println!("Hyprland already runs the normal config."),
        Some(errors) if errors.is_empty() => println!("Normal config loaded."),
        Some(errors) => bail!("config loaded with errors: {errors}"),
    }
    Ok(())
}

fn status() -> Result<()> {
    let config = Config::load()?;
    let state = State::load();
    let Some(hypr) = Instance::all().into_iter().next() else {
        println!("Hyprland  not running");
        return Ok(());
    };
    let mode = match (hypr.after_crash(), hypr.in_safe_mode()?) {
        (_, true) if state.gave_up => "safe mode, given up on",
        (_, true) => "safe mode",
        (true, false) => "normal config, back from a crash",
        (false, false) => "normal config",
    };
    println!("Hyprland  {mode}");
    let failures = state.strikes.failures(unix(SystemTime::now()), config.stable_secs);
    println!("Failures  {failures} of {} in a row", config.attempts);
    let service = Process::new("systemctl").args(["--user", "is-active", "hypr-recover.service"]).output();
    let service = service.map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned()).unwrap_or_default();
    println!("Service   {}", if service.is_empty() { "unknown" } else { &service });
    let mut apps = Vec::new();
    if config.restart_apps {
        apps.extend(Window::all(&hypr)?.iter().filter_map(|window| Some(App::of(window, &config)?.entry.id)));
        apps.sort();
        apps.dedup();
    }
    println!("Apps      {}", if apps.is_empty() { "none".into() } else { apps.join(", ") });
    Ok(())
}
