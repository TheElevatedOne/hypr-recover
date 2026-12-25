//! The running Hyprland instances and their sockets.

use std::{
    env, fs,
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};

use crate::process;

/// Hyprland answers from its main loop, so a longer silence means it hangs.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Where Hyprland and this program keep what lives as long as the login.
pub fn runtime_dir() -> PathBuf {
    match env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => dir.into(),
        _ => format!("/run/user/{}", rustix::process::getuid().as_raw()).into(),
    }
}

/// Seconds since 1970.
pub fn unix(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// `text` as a Lua string literal.
pub fn lua_string(text: &str) -> String {
    let mut quoted = String::from('"');
    for c in text.chars() {
        match c {
            '\\' | '"' => quoted.extend(['\\', c]),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\0' => quoted.push_str("\\0"),
            _ => quoted.push(c),
        }
    }
    quoted + "\""
}

/// A Hyprland that is running and answers.
pub struct Instance {
    pub dir: PathBuf,
    /// When it was ready.
    pub started: SystemTime,
    args: Vec<String>,
}

impl Instance {
    /// Every running instance, the oldest first. A nested one is always younger than the one it runs in.
    pub fn all() -> Vec<Self> {
        let Ok(dirs) = fs::read_dir(runtime_dir().join("hypr")) else { return Vec::new() };
        let mut found: Vec<Self> = dirs.flatten().filter_map(|entry| Self::open(entry.path())).collect();
        found.sort_by_key(|instance| instance.started);
        found
    }

    /// A crash leaves the lock file and the sockets behind, so both the process and the socket have to answer.
    fn open(dir: PathBuf) -> Option<Self> {
        let lock = dir.join("hyprland.lock");
        let pid = fs::read_to_string(&lock).ok()?.lines().next()?.trim().parse().ok()?;
        let args = process::args(pid);
        let started = fs::metadata(&lock).and_then(|meta| meta.modified()).ok()?;
        UnixStream::connect(dir.join(".socket.sock")).ok()?;
        (!args.is_empty()).then_some(Self { dir, started, args })
    }

    pub fn signature(&self) -> &str {
        self.dir.file_name().and_then(|name| name.to_str()).unwrap_or_default()
    }

    /// Whether `start-hyprland` started it after a crash. Stays true after a recovery.
    pub fn after_crash(&self) -> bool {
        self.args.iter().any(|arg| arg == "--safe-mode")
    }

    /// The config named on its command line.
    pub fn explicit_config(&self) -> Option<&str> {
        let flag = self.args.iter().position(|arg| arg == "-c" || arg == "--config")?;
        self.args.get(flag + 1).map(String::as_str)
    }

    /// Whether it runs the bare safe mode config. Hyprland puts the directory of the config it loaded first in
    /// `package.path`, and only the safe mode config lies in the instance directory.
    pub fn in_safe_mode(&self) -> Result<bool> {
        Ok(self.after_crash() && Path::new(&self.lua("return package.path")?).starts_with(&self.dir))
    }

    /// Run Lua in this Hyprland and return what it returns.
    pub fn lua(&self, code: &str) -> Result<String> {
        let reply = self.request(&format!("repl {code}"))?;
        if reply.starts_with("unknown request") {
            bail!("this Hyprland is too old: it cannot run Lua through its socket");
        }
        match reply.strip_prefix("error: ") {
            Some(problem) => bail!("{}", problem.trim()),
            None => Ok(reply),
        }
    }

    /// One request, as `hyprctl` sends it. The slash ends the flags, of which there are none unless `command` has some.
    pub fn request(&self, command: &str) -> Result<String> {
        let ask = || -> std::io::Result<String> {
            let mut socket = UnixStream::connect(self.dir.join(".socket.sock"))?;
            socket.set_read_timeout(Some(TIMEOUT))?;
            socket.set_write_timeout(Some(TIMEOUT))?;
            let flags = if command.starts_with("j/") { "" } else { "/" };
            socket.write_all(format!("{flags}{command}").as_bytes())?;
            let mut reply = Vec::new();
            socket.read_to_end(&mut reply)?;
            Ok(String::from_utf8_lossy(&reply).into_owned())
        };
        ask().context("Hyprland does not answer")
    }

    /// The stream of events. It ends when Hyprland does.
    pub fn events(&self) -> std::io::Result<UnixStream> {
        UnixStream::connect(self.dir.join(".socket2.sock"))
    }

    /// What Hyprland finds wrong with the config it runs.
    pub fn config_errors(&self) -> Result<String> {
        let reply = self.request("configerrors")?;
        Ok(reply.lines().filter(|line| !line.trim().is_empty()).collect::<Vec<_>>().join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(args: &[&str]) -> Instance {
        Instance {
            dir: "/run/user/1000/hypr/abc_1_2".into(),
            started: UNIX_EPOCH,
            args: args.iter().map(|arg| arg.to_string()).collect(),
        }
    }

    #[test]
    fn command_line() {
        let crashed = instance(&["Hyprland", "--watchdog-fd", "4", "--safe-mode", "--config", "/etc/my.lua"]);
        assert!(crashed.after_crash());
        assert_eq!(crashed.explicit_config(), Some("/etc/my.lua"));
        assert_eq!(crashed.signature(), "abc_1_2");
        let normal = instance(&["Hyprland", "--watchdog-fd", "4"]);
        assert!(!normal.after_crash());
        assert_eq!(normal.explicit_config(), None);
        assert_eq!(instance(&["Hyprland", "-c"]).explicit_config(), None);
    }

    #[test]
    fn lua_strings_cannot_end_early() {
        assert_eq!(lua_string(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(lua_string("a\nb\0"), r#""a\nb\0""#);
    }
}
