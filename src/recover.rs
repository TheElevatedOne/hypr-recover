//! One attempt to get Hyprland out of safe mode.
//!
//! There are two ways. The Safe Mode dialog answers Hyprland by printing the name of the pressed button, so printing
//! "Load config" in its place ends safe mode. Once that dialog is closed, Hyprland only ever reads `recoverycfg.lua` in
//! its instance directory, so that file then has to load the normal config.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use rustix::process::{Pid, Signal, kill_process};

use crate::{
    hyprland::{Instance, lua_string},
    process,
};

/// Hyprland opens the dialog with its first frame, right after `hyprland.start`. Waiting for it also keeps that event
/// from reaching the normal config, whose autostart would then run twice.
const DIALOG_WAIT: Duration = Duration::from_secs(10);
const LOAD_WAIT: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(100);

/// The dialog's title in every language Hyprland has it in (`src/i18n/Engine.cpp`).
const TITLES: [&str; 15] = [
    "Safe Mode",
    "Chế độ An toàn (Safe Mode)",
    "Modalità sicura",
    "Mode Aman",
    "Modo seguro",
    "Modul de Siguranță",
    "Tryb Bezpieczny",
    "Ασφαλής λειτουργία",
    "Безопасный режим",
    "Куркынычсыз режим",
    "الوضع الآمن",
    "নিরাপদ মোড",
    "ਸੁਰੱਖਿਅਤ ਮੋਡ (Safe Mode)",
    "セーフモード",
    "安全模式",
];

/// Load the normal config. Returns what Hyprland finds wrong with it, which is empty for a config without errors.
pub fn attempt(hypr: &Instance) -> Result<String> {
    let config = check_config(hypr)?;
    let answered = match wait_for_dialog(hypr) {
        Some(dialog) => dialog.load_config().inspect_err(|problem| eprintln!("{problem:#}")).is_ok(),
        None => false,
    };
    if !answered {
        fs::write(hypr.dir.join("recoverycfg.lua"), loader(&config)).context("cannot write recoverycfg.lua")?;
        hypr.request("reload")?;
    }
    let start = Instant::now();
    while hypr.in_safe_mode().context("Hyprland went down while it loaded the config")? {
        ensure!(start.elapsed() < LOAD_WAIT, "Hyprland did not load the normal config");
        sleep(STEP);
    }
    hypr.config_errors()
}

/// The path of the normal config, if its syntax is right. A broken one would leave no key bindings at all, and safe mode
/// at least has those.
fn check_config(hypr: &Instance) -> Result<String> {
    let explicit = hypr.explicit_config().map_or("nil".into(), lua_string);
    let answer = hypr.lua(&format!("local explicit = {explicit}\n{}", include_str!("probe.lua")))?;
    match answer.trim_end().split_once(' ') {
        Some(("ok", path)) => Ok(path.to_owned()),
        Some(("broken", problem)) => bail!("safe mode stays on, the config has to be fixed first: {problem}"),
        _ => bail!("unexpected answer from Hyprland: {answer}"),
    }
}

/// A `recoverycfg.lua` that runs the normal config the way Hyprland would.
fn loader(config: &str) -> String {
    let dir = lua_string(Path::new(config).parent().and_then(Path::to_str).unwrap_or("."));
    format!(
        "-- written by hypr-recover: Hyprland reads only this file until it is restarted\n\
         package.path = {dir} .. \"/?.lua;\" .. {dir} .. \"/?/init.lua;\" .. package.path\n\
         dofile({})\n",
        lua_string(config)
    )
}

/// The open Safe Mode dialog of one Hyprland.
struct Dialog {
    pid: i32,
    button: String,
}

fn wait_for_dialog(hypr: &Instance) -> Option<Dialog> {
    loop {
        if let Some(dialog) = Dialog::find(hypr) {
            return Some(dialog);
        }
        if hypr.started.elapsed().unwrap_or(DIALOG_WAIT) >= DIALOG_WAIT {
            return None;
        }
        sleep(STEP);
    }
}

impl Dialog {
    fn find(hypr: &Instance) -> Option<Self> {
        process::all().find_map(|pid| {
            let button = load_button(&process::args(pid))?.to_owned();
            process::has_env(pid, "HYPRLAND_INSTANCE_SIGNATURE", hypr.signature()).then_some(Self { pid, button })
        })
    }

    /// Answer in the dialog's place and close it.
    fn load_config(&self) -> Result<()> {
        let path = format!("/proc/{}/fd/1", self.pid);
        let is_pipe = fs::metadata(&path).is_ok_and(|meta| std::os::unix::fs::FileTypeExt::is_fifo(&meta.file_type()));
        ensure!(is_pipe, "the Safe Mode dialog is closed");
        let mut answer = OpenOptions::new().write(true).open(path).context("cannot answer the Safe Mode dialog")?;
        answer.write_all(self.button.as_bytes()).context("cannot answer the Safe Mode dialog")?;
        drop(answer);
        if let Some(pid) = Pid::from_raw(self.pid) {
            kill_process(pid, Signal::TERM).context("cannot close the Safe Mode dialog")?;
        }
        Ok(())
    }
}

/// The name of the "Load config" button if this is the command line of the Safe Mode dialog. Hyprland asks for
/// permissions with the same program, and there the first button allows them: only a known title will do.
fn load_button(args: &[String]) -> Option<&str> {
    let value = |name: &str| args.get(args.iter().position(|arg| arg == name)? + 1).map(String::as_str);
    let program = Path::new(args.first()?).file_name()?.to_str()?;
    if !program.contains("hyprland-dialog") || !TITLES.contains(&value("--title")?) {
        return None;
    }
    value("--buttons")?.split(';').next().filter(|button| !button.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(program: &str, title: &str, buttons: &str) -> Vec<String> {
        [program, "--title", title, "--text", "…", "--buttons", buttons].map(str::to_owned).to_vec()
    }

    #[test]
    fn safe_mode_dialog() {
        let english = dialog("hyprland-dialog", "Safe Mode", "Load config;Open crash report directory;Ok, close this");
        assert_eq!(load_button(&english), Some("Load config"));
        let polish = dialog("/usr/bin/hyprland-dialog", "Tryb Bezpieczny", "Załaduj konfigurację;…;…");
        assert_eq!(load_button(&polish), Some("Załaduj konfigurację"));
    }

    #[test]
    fn other_dialogs_are_never_answered() {
        let permission = dialog("hyprland-dialog", "Permission request", "Allow;Allow and remember;Deny");
        assert_eq!(load_button(&permission), None);
        let hung = dialog("hyprland-dialog", "Application Not Responding", "Terminate;Wait");
        assert_eq!(load_button(&hung), None);
        assert_eq!(load_button(&dialog("bash", "Safe Mode", "Load config")), None);
        assert_eq!(load_button(&dialog("hyprland-dialog", "Safe Mode", "")), None);
        assert_eq!(load_button(&["hyprland-dialog".into(), "--title".into()]), None);
        assert_eq!(load_button(&[]), None);
    }

    #[test]
    fn loader_quotes_the_path() {
        let text = loader("/home/a \"b\"/hypr/hyprland.lua");
        assert!(text.contains(r#"dofile("/home/a \"b\"/hypr/hyprland.lua")"#), "{text}");
        assert!(text.contains(r#"package.path = "/home/a \"b\"/hypr" .. "/?.lua;""#), "{text}");
    }
}
