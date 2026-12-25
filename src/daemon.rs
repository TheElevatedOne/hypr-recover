//! The service. It watches Hyprland and the apps on it, brings Hyprland back from safe mode after a crash and starts
//! again what went down with it or on its own.

use std::{
    collections::{HashMap, HashSet},
    io::{ErrorKind, Read},
    os::{
        fd::OwnedFd,
        unix::{net::UnixStream, process::ExitStatusExt},
    },
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Result, ensure};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    process::Signal,
};

use crate::{
    apps::{App, Window},
    config::Config,
    hyprland::{Instance, unix},
    notify, process, recover,
    state::{self, State, Strikes},
};

const RETRY: Duration = Duration::from_secs(5);

/// The autostart of the config goes first. After this long its apps are running, and what is missing gets started.
const AUTOSTART: Duration = Duration::from_secs(5);

/// An app whose window has been closed for this long is no longer watched: what it does then is up to it. When an app
/// crashes, its window and its process go at the same time.
const CLOSED: Duration = Duration::from_millis(100);

/// An app that was started and has neither a window nor a process after this long did not come up.
const COME_UP: Duration = Duration::from_secs(10);

/// How long to wait before looking into the end of an app. If Hyprland is going down too, that shows by then.
const VERDICT: Duration = Duration::from_secs(2);

/// How a program ends that crashed. Closing it, `kill` and the out-of-memory killer use other signals.
const CRASHES: [Signal; 7] =
    [Signal::ILL, Signal::TRAP, Signal::ABORT, Signal::BUS, Signal::FPE, Signal::SEGV, Signal::SYS];

pub fn run(config: Config) -> Result<()> {
    let lock = state::service_lock()?;
    ensure!(lock.is_some(), "the service is already running");
    if config.restart_apps && !process::exit_status_works() {
        eprintln!("apps that crash on their own are not started again: that needs Linux 6.15");
    }
    let mut daemon = Daemon { config, strikes: HashMap::new(), starting: HashMap::new() };
    let mut open = Vec::new();
    loop {
        let hypr = wait_for_hyprland();
        open = daemon.attend(&hypr, open);
    }
}

/// The oldest running Hyprland. Any other is nested in it.
fn wait_for_hyprland() -> Instance {
    let start = Instant::now();
    loop {
        if let Some(hypr) = Instance::all().into_iter().next() {
            return hypr;
        }
        // one that crashed is back within seconds
        sleep(Duration::from_millis(if start.elapsed().as_secs() < 60 { 250 } else { 2000 }));
    }
}

fn now() -> u64 {
    unix(SystemTime::now())
}

struct Daemon {
    config: Config,
    /// By desktop entry.
    strikes: HashMap<String, Strikes>,
    /// Apps that were started and have not opened a window yet, by desktop entry, and until when to wait for it.
    starting: HashMap<String, (App, Instant)>,
}

/// An app with an open window.
struct Watched {
    app: App,
    handle: OwnedFd,
    started: Instant,
}

/// One whose process has ended.
struct Ended {
    app: App,
    handle: OwnedFd,
    ran: Duration,
    at: Instant,
}

impl Daemon {
    /// Stay with one Hyprland until it ends. `open` is what ran on the one before; returns what ran on this one.
    fn attend(&mut self, hypr: &Instance, open: Vec<App>) -> Vec<App> {
        let relapse = state::update(|state| state.meet(hypr, self.config.stable_secs)).unwrap_or_else(|problem| {
            eprintln!("{problem:#}");
            false
        });
        let mut bring_back = Vec::new();
        // one that crashes so soon that it never answers still has to be recovered, and that failed
        if !hypr.in_safe_mode().unwrap_or(hypr.after_crash()) {
            eprintln!("watching Hyprland, which runs the normal config");
        } else if self.recover(hypr) && self.config.restart_apps {
            if relapse {
                eprintln!("not starting the apps again: one of them may be what crashes Hyprland");
            } else {
                bring_back = open;
            }
        }
        self.watch(hypr, bring_back)
    }

    /// Get it out of safe mode, or give up. True once the normal config runs.
    fn recover(&self, hypr: &Instance) -> bool {
        let limit = self.config.attempts.get();
        loop {
            let done = state::update(|state| {
                if !hypr.in_safe_mode().unwrap_or(true) {
                    return Some(true);
                }
                let failures = state.strikes.failures(now(), self.config.stable_secs);
                if failures >= limit {
                    if !state.gave_up {
                        state.gave_up = true;
                        let title = "Hyprland recovery failed";
                        let body = format!(
                            "It failed {failures} times in a row, so Hyprland stays in safe mode. Run hypr-recover to \
                             try again.\n{}",
                            state.problem
                        );
                        notify::critical(hypr, title, &body);
                    }
                    return Some(false);
                }
                eprintln!("Hyprland is in safe mode, attempt {} of {limit} to recover it", failures + 1);
                match recover::attempt(hypr) {
                    Ok(errors) => {
                        eprintln!("normal config loaded");
                        if !errors.is_empty() {
                            eprintln!("the config has errors:\n{errors}");
                        }
                        state.strikes.brought_back(now());
                        Some(true)
                    }
                    Err(problem) => {
                        state.problem = format!("{problem:#}");
                        eprintln!("failed: {}", state.problem);
                        state.strikes.failed();
                        None
                    }
                }
            });
            match done {
                Ok(Some(done)) => return done,
                Ok(None) => {}
                Err(problem) => {
                    eprintln!("{problem:#}");
                    return false;
                }
            }
            if hypr.in_safe_mode().is_err() {
                return false;
            }
            if State::load().strikes.failures(now(), self.config.stable_secs) < limit {
                sleep(RETRY);
            }
        }
    }

    /// After giving up, look whether the user got Hyprland out of safe mode with the button in its dialog.
    fn notice_help(&self, hypr: &Instance) {
        let result = state::update(|state| {
            if state.gave_up && !hypr.in_safe_mode().unwrap_or(true) {
                eprintln!("somebody else recovered Hyprland");
                state.recovered_by_hand(hypr, now());
            }
        });
        if let Err(problem) = result {
            eprintln!("{problem:#}");
        }
    }

    fn start(&mut self, hypr: &Instance, app: &App) {
        match app.start(hypr) {
            Ok(()) => {
                eprintln!("started {} on workspace {}", app.entry.id, app.workspace);
                self.strikes.entry(app.entry.id.clone()).or_default().brought_back(now());
                self.starting.insert(app.entry.id.clone(), (app.clone(), Instant::now() + COME_UP));
            }
            Err(problem) => eprintln!("cannot start {}: {problem:#}", app.entry.id),
        }
    }

    /// Follow the apps until Hyprland ends, and start those again that crash. `bring_back` is what ran before the last
    /// crash. Returns the apps that were open at the end.
    fn watch(&mut self, hypr: &Instance, mut bring_back: Vec<App>) -> Vec<App> {
        let mut events = match hypr.events() {
            Ok(events) => Events { socket: events, rest: Vec::new() },
            Err(problem) => {
                eprintln!("Hyprland tells no events: {problem}");
                sleep(Duration::from_secs(1));
                return Vec::new();
            }
        };
        // what happened before the first event
        self.notice_help(hypr);
        let mut watched: HashMap<i32, Option<Watched>> = HashMap::new();
        let mut ended: Vec<Ended> = Vec::new();
        let mut clear = None;
        let mut autostart = (!bring_back.is_empty()).then(|| Instant::now() + AUTOSTART);
        let apps = self.config.restart_apps;
        if apps {
            self.look(hypr, &mut watched);
        }
        loop {
            let verdicts = ended.iter().map(|app| app.at + VERDICT);
            let starts = self.starting.values().map(|(_, until)| *until);
            let wake = verdicts.chain(starts).chain(clear).chain(autostart).min();
            let (event, finished) = wait(&events.socket, &watched, wake);
            for pid in finished {
                if let Some(Some(Watched { app, handle, started })) = watched.remove(&pid) {
                    ended.push(Ended { app, handle, ran: started.elapsed(), at: Instant::now() });
                }
            }
            if event {
                let Some(news) = events.read() else { break };
                if apps && news.opened {
                    self.look(hypr, &mut watched);
                }
                if apps && news.changed {
                    clear.get_or_insert_with(|| Instant::now() + CLOSED);
                }
                if news.reloaded {
                    self.notice_help(hypr);
                }
            }
            if clear.is_some_and(|at| at <= Instant::now()) {
                clear = None;
                let open = self.look(hypr, &mut watched);
                watched.retain(|pid, _| open.contains(pid));
            }
            if autostart.is_some_and(|at| at <= Instant::now()) {
                autostart = None;
                let mut seen = HashSet::new();
                for app in bring_back.drain(..) {
                    if seen.insert(app.entry.id.clone()) && !app.is_running() {
                        self.start(hypr, &app);
                    }
                }
            }
            for app in ended.extract_if(.., |app| app.at.elapsed() >= VERDICT).collect::<Vec<_>>() {
                self.judge(hypr, app);
            }
            for (id, (app, _)) in self.starting.extract_if(|_, (_, until)| *until <= Instant::now()).collect::<Vec<_>>()
            {
                // it may take longer, or do without a window this time
                if !app.is_running() {
                    eprintln!("{id} did not come up");
                    self.strikes.entry(id).or_default().failed();
                    self.start_again(hypr, &app);
                }
            }
        }
        eprintln!("Hyprland has ended");
        let open = watched.into_values().flatten().map(|watched| watched.app);
        let open = open.chain(ended.into_iter().map(|ended| ended.app));
        open.chain(self.starting.drain().map(|(_, (app, _))| app)).collect()
    }

    /// Take in new windows and where they are now. Windows that are none of ours are noted as None, so as not to ask
    /// again. Returns the processes that have a window.
    fn look(&mut self, hypr: &Instance, watched: &mut HashMap<i32, Option<Watched>>) -> HashSet<i32> {
        let mut open = HashSet::new();
        let Ok(windows) = Window::all(hypr) else { return watched.keys().copied().collect() };
        for window in &windows {
            if !open.insert(window.pid) {
                continue;
            }
            let known = watched.entry(window.pid).or_insert_with(|| {
                let app = App::of(window, &self.config)?;
                self.starting.remove(&app.entry.id);
                let started = Instant::now().checked_sub(process::uptime(window.pid)?)?;
                Some(Watched { app, handle: process::handle(window.pid)?, started })
            });
            if let Some(known) = known {
                known.app.workspace = window.workspace().to_owned();
            }
        }
        open
    }

    /// Start an app again if it crashed after it had been fine for a while, or on trial after an earlier start of ours.
    fn judge(&mut self, hypr: &Instance, Ended { app, handle, ran, at }: Ended) {
        let signal = process::exit_status(&handle).and_then(|status| status.signal());
        if !CRASHES.iter().any(|crash| Some(crash.as_raw()) == signal) {
            return;
        }
        let (id, stable, now) = (&app.entry.id, self.config.stable_secs, now() - at.elapsed().as_secs());
        let strikes = self.strikes.entry(id.clone()).or_default();
        if ran.as_secs() >= stable {
            *strikes = Strikes::default();
        } else if !strikes.crashed(now, stable) {
            eprintln!("{id} crashed after only {} s and is left alone", ran.as_secs());
            return;
        }
        if app.started_within(at.elapsed()) {
            eprintln!("{id} crashed, but it is already running again");
            return;
        }
        eprintln!("{id} crashed");
        self.start_again(hypr, &app);
    }

    /// Start an app after its last failure has been counted, or give up on it.
    fn start_again(&mut self, hypr: &Instance, app: &App) {
        let failures = self.strikes.entry(app.entry.id.clone()).or_default().failures(now(), self.config.stable_secs);
        if failures < self.config.attempts.get() {
            return self.start(hypr, app);
        }
        let title = format!("{} keeps crashing", app.entry.name);
        let body = format!("It crashed {failures} times in a row after it was started again, so now it stays closed.");
        notify::critical(hypr, &title, &body);
    }
}

/// Sleep until Hyprland says something, an app ends or it is time for `wake`. Returns whether Hyprland did, and who ended.
fn wait(events: &UnixStream, watched: &HashMap<i32, Option<Watched>>, wake: Option<Instant>) -> (bool, Vec<i32>) {
    let apps: Vec<(i32, &OwnedFd)> =
        watched.iter().filter_map(|(pid, app)| Some((*pid, &app.as_ref()?.handle))).collect();
    let mut fds = vec![PollFd::new(events, PollFlags::IN)];
    fds.extend(apps.iter().map(|(_, handle)| PollFd::new(*handle, PollFlags::IN)));
    let timeout = wake.map(|at| at.saturating_duration_since(Instant::now()));
    let timeout = timeout.map(|left| Timespec { tv_sec: left.as_secs() as i64, tv_nsec: left.subsec_nanos().into() });
    if poll(&mut fds, timeout.as_ref()).is_err() {
        return (false, Vec::new());
    }
    let ready = |fd: &PollFd| !fd.revents().is_empty();
    let finished = apps.iter().zip(&fds[1..]).filter(|(_, fd)| ready(fd)).map(|((pid, _), _)| *pid).collect();
    (ready(&fds[0]), finished)
}

struct Events {
    socket: UnixStream,
    /// The start of a line whose end has not arrived yet.
    rest: Vec<u8>,
}

/// What the events were about.
#[derive(Debug, Default, PartialEq)]
struct News {
    /// A window.
    opened: bool,
    /// A window was closed or went to another workspace.
    changed: bool,
    reloaded: bool,
}

impl Events {
    /// Read what has arrived. None once Hyprland has ended.
    fn read(&mut self) -> Option<News> {
        let mut buffer = [0; 16384];
        let length = match self.socket.read(&mut buffer) {
            Ok(0) => return None,
            Ok(length) => length,
            Err(problem) if problem.kind() == ErrorKind::Interrupted => return Some(News::default()),
            Err(_) => return None,
        };
        self.rest.extend_from_slice(&buffer[..length]);
        let end = self.rest.iter().rposition(|byte| *byte == b'\n').map_or(0, |last| last + 1);
        let lines: Vec<u8> = self.rest.drain(..end).collect();
        let any = |name: &[u8]| lines.split(|byte| *byte == b'\n').any(|line| line.starts_with(name));
        Some(News {
            opened: any(b"openwindow>>"),
            changed: any(b"closewindow>>") || any(b"movewindow>>"),
            reloaded: any(b"configreloaded>>"),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn events_are_read_line_by_line() {
        let (mut hyprland, socket) = UnixStream::pair().unwrap();
        let mut events = Events { socket, rest: Vec::new() };
        hyprland.write_all(b"windowtitle>>5\nactivewindow>>a,openwindow>>b\nopenwin").unwrap();
        assert_eq!(events.read(), Some(News::default()));
        hyprland.write_all(b"dow>>5,1,kitty,~\n").unwrap();
        assert_eq!(events.read(), Some(News { opened: true, ..News::default() }));
        hyprland.write_all(b"closewindow>>5\nconfigreloaded>>\n").unwrap();
        assert_eq!(events.read(), Some(News { opened: false, changed: true, reloaded: true }));
        drop(hyprland);
        assert_eq!(events.read(), None);
    }
}
