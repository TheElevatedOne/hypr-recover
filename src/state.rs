//! Failures in a row, kept in `$XDG_RUNTIME_DIR/hypr-recover` so that they outlive a crash and a restart of the service.

use std::{
    fs::{self, File},
    path::PathBuf,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::hyprland::{Instance, runtime_dir, unix};

/// How often in a row something could not be kept up: Hyprland, or an app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Strikes {
    failures: u32,
    /// When it was last brought back, in seconds since 1970. It is on trial until it has been up for long enough.
    brought_back: Option<u64>,
}

impl Strikes {
    pub fn brought_back(&mut self, now: u64) {
        self.brought_back = Some(now);
    }

    /// Bringing it back did not work.
    pub fn failed(&mut self) {
        self.failures += 1;
        self.brought_back = None;
    }

    /// It crashed. On trial that is a failure, and the answer is true; otherwise the count starts again.
    pub fn crashed(&mut self, now: u64, stable: u64) -> bool {
        let on_trial = self.on_trial(now, stable);
        if on_trial {
            self.failed();
        } else if self.brought_back.take().is_some() {
            self.failures = 0;
        }
        on_trial
    }

    /// Whether it was brought back less than `stable` seconds ago.
    pub fn on_trial(&self, now: u64, stable: u64) -> bool {
        self.brought_back.is_some_and(|at| now.saturating_sub(at) < stable)
    }

    pub fn failures(&self, now: u64, stable: u64) -> u32 {
        if self.brought_back.is_some() && !self.on_trial(now, stable) { 0 } else { self.failures }
    }
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The Hyprland this was last brought up to date for.
    instance: String,
    pub strikes: Strikes,
    /// Why the last attempt failed.
    pub problem: String,
    /// The user has been told that recovery failed.
    pub gave_up: bool,
}

impl State {
    pub fn load() -> Self {
        fs::read(dir().join("state.json")).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
    }

    fn save(&self) -> Result<()> {
        let path = dir().join("state.json");
        let new = path.with_extension("new");
        fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        fs::rename(new, path)?;
        Ok(())
    }

    /// Take note of a running Hyprland. True if it is there because the last recovery did not last.
    pub fn meet(&mut self, hypr: &Instance, stable: u64) -> bool {
        self.meet_instance(hypr.signature(), hypr.after_crash(), unix(hypr.started), stable)
    }

    fn meet_instance(&mut self, signature: &str, after_crash: bool, started: u64, stable: u64) -> bool {
        if self.instance == signature {
            return false;
        }
        if !after_crash {
            *self = Self { instance: signature.to_owned(), ..Self::default() };
            return false;
        }
        self.instance = signature.to_owned();
        let relapse = self.strikes.crashed(started, stable);
        if relapse {
            self.problem = "Hyprland crashed again after it was recovered".to_owned();
        }
        self.gave_up &= self.strikes.failures > 0;
        relapse
    }

    /// The user got Hyprland out of safe mode by hand, so the count starts again.
    pub fn recovered_by_hand(&mut self, hypr: &Instance, now: u64) {
        *self = Self { instance: hypr.signature().to_owned(), ..Self::default() };
        self.strikes.brought_back(now);
    }
}

fn dir() -> PathBuf {
    runtime_dir().join("hypr-recover")
}

/// Read the state, change it and write it back. Nobody else gets at it in between, which also keeps the service and the
/// command line from recovering at the same time.
pub fn update<T>(change: impl FnOnce(&mut State) -> T) -> Result<T> {
    let update = || -> Result<T> {
        fs::create_dir_all(dir())?;
        let lock = File::create(dir().join("lock"))?;
        lock.lock()?;
        let mut state = State::load();
        let result = change(&mut state);
        state.save()?;
        Ok(result)
    };
    update().with_context(|| format!("cannot use {}", dir().display()))
}

/// Held for as long as the service runs. None if another one has it.
pub fn service_lock() -> Result<Option<File>> {
    fs::create_dir_all(dir())?;
    let lock = File::create(dir().join("service.lock"))?;
    Ok(lock.try_lock().is_ok().then_some(lock))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STABLE: u64 = 300;

    #[test]
    fn a_crash_loop_adds_up() {
        let mut state = State::default();
        let mut now = 1000;
        assert!(!state.meet_instance("0", true, now, STABLE), "the first crash is nobody's failure");
        for n in 1..=5 {
            state.strikes.brought_back(now);
            now += 20;
            assert!(state.meet_instance(&n.to_string(), true, now, STABLE));
            assert_eq!(state.strikes.failures(now, STABLE), n);
        }
    }

    #[test]
    fn failed_attempts_and_relapses_count_together() {
        let mut state = State::default();
        state.meet_instance("a", true, 1000, STABLE);
        state.strikes.failed();
        state.strikes.failed();
        state.strikes.brought_back(1020);
        assert!(state.meet_instance("b", true, 1030, STABLE));
        assert_eq!(state.strikes.failures(1030, STABLE), 3);
        // it went down again before anything was tried
        assert!(!state.meet_instance("c", true, 1040, STABLE));
        assert_eq!(state.strikes.failures(1040, STABLE), 3);
    }

    #[test]
    fn staying_up_clears_the_count() {
        let mut state = State { gave_up: true, ..State::default() };
        state.strikes.failed();
        state.strikes.brought_back(1000);
        assert_eq!(state.strikes.failures(1000 + STABLE - 1, STABLE), 1);
        assert_eq!(state.strikes.failures(1000 + STABLE, STABLE), 0);
        assert!(!state.meet_instance("later", true, 1000 + STABLE, STABLE));
        assert_eq!(state.strikes, Strikes::default());
        assert!(!state.gave_up);
    }

    #[test]
    fn giving_up_lasts_until_a_normal_start() {
        let mut state = State { gave_up: true, ..State::default() };
        (0..5).for_each(|_| state.strikes.failed());
        state.meet_instance("safe", true, 2000, STABLE);
        assert!(state.gave_up);
        assert_eq!(state.strikes.failures(9999, STABLE), 5);
        state.meet_instance("login", false, 3000, STABLE);
        assert_eq!(state, State { instance: "login".into(), ..State::default() });
    }

    #[test]
    fn a_restarted_service_does_not_count_twice() {
        let mut state = State::default();
        state.meet_instance("a", true, 1000, STABLE);
        state.strikes.brought_back(1005);
        assert!(!state.meet_instance("a", true, 1000, STABLE));
        assert_eq!(state.strikes.failures(1010, STABLE), 0);
    }
}
