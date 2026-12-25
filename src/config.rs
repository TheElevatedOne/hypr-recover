//! `~/.config/hypr-recover/config.toml`. Everything in it is optional.

use std::{fs, io::ErrorKind, num::NonZeroU32};

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Failures in a row before giving up, on Hyprland or on an app.
    pub attempts: NonZeroU32,
    /// How long something has to stay up to count as recovered.
    pub stable_secs: u64,
    pub restart_apps: bool,
    /// Desktop entries never to start.
    pub exclude: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { attempts: NonZeroU32::new(5).unwrap(), stable_secs: 300, restart_apps: true, exclude: Vec::new() }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let Some(path) = dirs::config_dir().map(|dir| dir.join("hypr-recover/config.toml")) else {
            return Ok(Self::default());
        };
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("mistake in {}", path.display())),
            Err(problem) if problem.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(problem) => Err(problem).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    pub fn excludes(&self, id: &str) -> bool {
        self.exclude.iter().any(|name| name.trim_end_matches(".desktop").eq_ignore_ascii_case(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_shows_the_defaults() {
        let example: Config = toml::from_str(include_str!("../data/config.example.toml")).unwrap();
        assert_eq!(format!("{example:?}"), format!("{:?}", Config::default()));
    }

    #[test]
    fn mistakes_are_refused() {
        assert!(toml::from_str::<Config>("attempts = 0").is_err());
        assert!(toml::from_str::<Config>("atempts = 3").is_err());
    }

    #[test]
    fn exclude_takes_names_with_and_without_suffix() {
        let config: Config = toml::from_str(r#"exclude = ["steam.desktop", "Kitty"]"#).unwrap();
        assert!(config.excludes("steam") && config.excludes("kitty") && !config.excludes("firefox"));
    }
}
