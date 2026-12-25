//! Apps with a window: which desktop entry each belongs to, and starting it again.

use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Result;
use serde::Deserialize;

use crate::{
    config::Config,
    hyprland::{Instance, lua_string},
    process::{self, Program},
};

/// A window as `hyprctl clients -j` tells it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub pid: i32,
    class: String,
    #[serde(default)]
    initial_class: String,
    workspace: Workspace,
}

#[derive(Deserialize)]
struct Workspace {
    /// The name rules take: `2`, `special:notes`, `name:mail`.
    address: Option<String>,
    name: String,
}

impl Window {
    pub fn all(hypr: &Instance) -> Result<Vec<Self>> {
        Ok(serde_json::from_str(&hypr.request("j/clients")?)?)
    }

    pub fn workspace(&self) -> &str {
        self.workspace.address.as_deref().unwrap_or(&self.workspace.name)
    }
}

/// An app that can be started again.
#[derive(Clone, Debug)]
pub struct App {
    pub workspace: String,
    pub entry: Entry,
    program: Program,
}

impl App {
    /// None for a window whose app is not to be started again: one without a desktop entry, such as a game or a crash
    /// reporter, a command in a terminal, an excluded one, or a build of an app that is installed somewhere else.
    pub fn of(window: &Window, config: &Config) -> Option<Self> {
        let program = Program::of(window.pid)?;
        let entry = [&window.class, &window.initial_class].into_iter().find_map(|class| Entry::find(class))?;
        if entry.terminal || config.excludes(&entry.id) || is_own_build(&program.exe, &entry.command) {
            return None;
        }
        Some(Self { workspace: window.workspace().to_owned(), entry, program })
    }

    pub fn is_running(&self) -> bool {
        self.program.processes().next().is_some()
    }

    /// Whether it was started within the last `time`. Another copy of it may have been running for longer.
    pub fn started_within(&self, time: Duration) -> bool {
        self.program.processes().any(|pid| process::uptime(pid).is_some_and(|up| up < time))
    }

    /// Start it on the workspace it was on, without going there.
    pub fn start(&self, hypr: &Instance) -> Result<()> {
        // uwsm gives every app a systemd unit of its own
        let uwsm = hypr.lua(r#"return os.getenv("UWSM_FINALIZE_VARNAMES") ~= nil"#)? == "true";
        let command =
            if uwsm { format!("uwsm-app -- '{}.desktop'", self.entry.id) } else { self.entry.command.clone() };
        let workspace = lua_string(&format!("{} silent", self.workspace));
        hypr.lua(&format!("hl.exec_cmd({}, {{ workspace = {workspace} }})", lua_string(&command)))?;
        Ok(())
    }
}

/// What a `.desktop` file says about an app.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// The name of the file, without `.desktop`.
    pub id: String,
    pub name: String,
    /// A shell command.
    command: String,
    window_class: String,
    terminal: bool,
}

impl Entry {
    /// The entry whose name or `StartupWMClass` is this window class.
    fn find(class: &str) -> Option<Self> {
        if class.is_empty() {
            return None;
        }
        let mut seen = HashSet::new();
        let mut best: Option<(usize, Self)> = None;
        for file in application_dirs().iter().filter_map(|dir| fs::read_dir(dir).ok()).flatten().flatten() {
            let file_name = file.file_name();
            let Some(id) = file_name.to_str().and_then(|name| name.strip_suffix(".desktop")) else { continue };
            // the same name in an earlier directory replaces this one, even if it only hides it
            if !seen.insert(id.to_owned()) {
                continue;
            }
            let Some(entry) = fs::read_to_string(file.path()).ok().and_then(|text| Self::parse(id, &text)) else {
                continue;
            };
            let Some(rank) = entry.rank(class) else { continue };
            if best.as_ref().is_none_or(|(least, _)| rank < *least) {
                best = Some((rank, entry));
            }
        }
        best.map(|(_, entry)| entry)
    }

    /// How well it fits the class, 0 being best.
    fn rank(&self, class: &str) -> Option<usize> {
        [
            self.id == class,
            self.window_class == class,
            self.id.eq_ignore_ascii_case(class),
            self.window_class.eq_ignore_ascii_case(class),
        ]
        .iter()
        .position(|fits| *fits)
    }

    fn parse(id: &str, text: &str) -> Option<Self> {
        let mut entry = Self { id: id.to_owned(), name: id.to_owned(), ..Self::default() };
        let lines = text.lines().map(str::trim).skip_while(|line| *line != "[Desktop Entry]").skip(1);
        for line in lines.take_while(|line| !line.starts_with('[')) {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim_start();
            match key.trim_end() {
                "Name" => entry.name = value.to_owned(),
                "Exec" => entry.command = command(value),
                "StartupWMClass" => entry.window_class = value.to_owned(),
                "Terminal" => entry.terminal = value == "true",
                "Hidden" if value == "true" => return None,
                _ => {}
            }
        }
        (!entry.command.is_empty()).then_some(entry)
    }
}

/// An `Exec` line as a shell command: escapes undone, and without the codes that stand for files to open.
fn command(exec: &str) -> String {
    let mut command = String::new();
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match (c, if matches!(c, '\\' | '%') { chars.next() } else { None }) {
            ('\\', Some('s')) => command.push(' '),
            ('\\', Some('t')) => command.push('\t'),
            ('\\', Some('\\')) => command.push('\\'),
            ('\\', Some(other)) => command.extend(['\\', other]),
            ('%', Some('%')) => command.push('%'),
            ('\\' | '%', _) => {}
            _ => command.push(c),
        }
    }
    command.trim().to_owned()
}

/// Where desktop entries lie, the ones that win first.
fn application_dirs() -> Vec<PathBuf> {
    let system = env::var_os("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
    let system = system.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs::data_dir().into_iter().chain(env::split_paths(&system)).map(|dir| dir.join("applications")).collect()
}

/// Whether this is a build in the home directory of an app that is installed elsewhere. Whoever runs one is working on
/// it, and starting the installed one in its place would only be confusing.
fn is_own_build(exe: &Path, command: &str) -> bool {
    let Some(home) = dirs::home_dir() else { return false };
    let mut words = command.split_whitespace().map(|word| word.trim_matches('"'));
    let Some(program) = words.find(|word| *word != "env" && !word.contains('=')) else { return false };
    let installed = if program.starts_with('/') {
        Some(PathBuf::from(program))
    } else {
        let path = env::var_os("PATH").unwrap_or_default();
        env::split_paths(&path).map(|dir| dir.join(program)).find(|file| file.is_file())
    };
    exe.starts_with(&home) && installed.is_some_and(|installed| !installed.starts_with(&home))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIREFOX: &str = "# comment\n[Desktop Entry]\nVersion=1.0\nName=Firefox\nName[sk]=Líška\n\
        Exec=/usr/lib/firefox/firefox %u\nTerminal=false\nStartupWMClass=firefox\n\n\
        [Desktop Action new-window]\nName=New Window\nExec=/usr/lib/firefox/firefox --new-window %u\n";

    #[test]
    fn reads_only_the_main_group() {
        let entry = Entry::parse("firefox", FIREFOX).unwrap();
        assert_eq!((entry.name.as_str(), entry.command.as_str()), ("Firefox", "/usr/lib/firefox/firefox"));
        assert!(!entry.terminal);
    }

    #[test]
    fn hidden_and_empty_entries_do_not_count() {
        assert_eq!(Entry::parse("a", "[Desktop Entry]\nExec=a\nHidden=true\n"), None);
        assert_eq!(Entry::parse("a", "[Desktop Entry]\nName=a\n"), None);
        assert_eq!(Entry::parse("a", ""), None);
        assert!(Entry::parse("btop", "[Desktop Entry]\nExec=btop\nTerminal=true\n").unwrap().terminal);
    }

    #[test]
    fn exact_matches_come_first() {
        let entry = |id: &str, class: &str| {
            Entry { id: id.into(), window_class: class.into(), ..Entry::default() }.rank("md.obsidian.Obsidian")
        };
        assert_eq!(entry("md.obsidian.Obsidian", ""), Some(0));
        assert_eq!(entry("obsidian", "md.obsidian.Obsidian"), Some(1));
        assert_eq!(entry("MD.obsidian.obsidian", ""), Some(2));
        assert_eq!(entry("obsidian", "obsidian"), None);
    }

    #[test]
    fn exec_lines_become_commands() {
        assert_eq!(command("gimp-3.0 %U"), "gimp-3.0");
        assert_eq!(command(r#"sh -c "echo \\$HOME 100%%" --icon %i -- %f"#), r#"sh -c "echo \$HOME 100%" --icon  --"#);
        assert_eq!(command(r#"a "b \"c\"""#), r#"a "b \"c\"""#);
    }

    #[test]
    fn own_builds_are_left_alone() {
        let home = dirs::home_dir().unwrap();
        assert!(is_own_build(&home.join("src/app/build/app"), "/usr/bin/app"));
        assert!(is_own_build(&home.join("src/sh"), "env A=b sh -c x"));
        assert!(!is_own_build(&home.join(".local/bin/app"), home.join(".local/bin/app").to_str().unwrap()));
        assert!(!is_own_build(Path::new("/usr/lib/app/app"), "/usr/bin/app"));
    }

    #[test]
    fn reads_what_hyprland_says() {
        let text = r#"[{"address": "0x1", "pid": 7, "class": "kitty", "initialClass": "kitty", "title": "x",
            "workspace": {"address": "special:S1", "id": -98, "type": "special", "name": "special:S1"}},
            {"pid": 8, "class": "a", "initialClass": "", "workspace": {"id": 2, "name": "2"}}]"#;
        let windows: Vec<Window> = serde_json::from_str(text).unwrap();
        assert_eq!((windows[0].pid, windows[0].workspace()), (7, "special:S1"));
        assert_eq!(windows[1].workspace(), "2");
    }
}
