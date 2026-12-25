//! What `/proc` tells about a process, and how it ended.

use std::{
    fs,
    os::{
        fd::{AsFd, OwnedFd},
        unix::process::ExitStatusExt,
    },
    path::PathBuf,
    process::{Command, ExitStatus},
    time::Duration,
};

use rustix::{
    ioctl::{Updater, ioctl, opcode},
    process::{Pid, PidfdFlags, pidfd_open},
};

/// Every process, in no order.
pub fn all() -> impl Iterator<Item = i32> {
    fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok())
}

/// Its command line. Empty for one that has ended or cannot be read.
pub fn args(pid: i32) -> Vec<String> {
    let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let line = line.strip_suffix(b"\0").unwrap_or(&line);
    if line.is_empty() {
        return Vec::new();
    }
    line.split(|byte| *byte == 0).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect()
}

/// Whether it was started with `name=value` in its environment.
pub fn has_env(pid: i32, name: &str, value: &str) -> bool {
    let wanted = format!("{name}={value}");
    fs::read(format!("/proc/{pid}/environ"))
        .is_ok_and(|all| all.split(|byte| *byte == 0).any(|line| line == wanted.as_bytes()))
}

/// How long it has been running.
pub fn uptime(pid: i32) -> Option<Duration> {
    // the name in the second field can hold spaces and brackets; the start is field 22, in hundredths of a second
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let started: f64 = stat.rsplit_once(") ")?.1.split(' ').nth(19)?.parse().ok()?;
    let now: f64 = fs::read_to_string("/proc/uptime").ok()?.split(' ').next()?.parse().ok()?;
    Duration::try_from_secs_f64(now - started / 100.0).ok()
}

/// A process as the app it is: its executable, and the program it runs if it is something like Electron or Python.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub exe: PathBuf,
    script: Option<String>,
}

const RUNTIMES: [&str; 14] = [
    "electron",
    "python",
    "java",
    "node",
    "gjs",
    "gjs-console",
    "perl",
    "ruby",
    "mono",
    "dotnet",
    "bash",
    "sh",
    "bwrap",
    "qemu",
];

impl Program {
    pub fn of(pid: i32) -> Option<Self> {
        let args = args(pid);
        // a process that keeps its memory private hides the link too
        let exe = fs::read_link(format!("/proc/{pid}/exe")).ok().or_else(|| args.first().map(PathBuf::from))?;
        Some(Self::new(exe, &args))
    }

    fn new(exe: PathBuf, args: &[String]) -> Self {
        // an update replaces the file under a running program
        let exe = exe.to_str().and_then(|path| path.strip_suffix(" (deleted)")).map(PathBuf::from).unwrap_or(exe);
        let name = exe.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let runtime = RUNTIMES.contains(&name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'));
        // Electron writes its whole command line into the first argument
        let mut words = args.iter().flat_map(|arg| arg.split(' ')).skip(1);
        let script = if runtime { words.find(|word| !word.is_empty() && !word.starts_with('-')) } else { None };
        let script = script.map(str::to_owned);
        Self { exe, script }
    }

    /// The processes that run it.
    pub fn processes(&self) -> impl Iterator<Item = i32> {
        all().filter(|pid| Self::of(*pid).is_some_and(|other| other == *self))
    }
}

/// A handle that becomes readable when the process ends and then knows how.
pub fn handle(pid: i32) -> Option<OwnedFd> {
    pidfd_open(Pid::from_raw(pid)?, PidfdFlags::empty()).ok()
}

/// The start of the kernel's `struct pidfd_info`, up to the exit status.
#[repr(C)]
#[derive(Default)]
struct PidfdInfo {
    mask: u64,
    cgroup: u64,
    ids: [u32; 11],
    exit_code: i32,
}

const PIDFD_INFO_EXIT: u64 = 1 << 3;

/// How the process ended. None while it runs, until its parent has taken the status, and before Linux 6.15.
pub fn exit_status(handle: impl AsFd) -> Option<ExitStatus> {
    let mut info = PidfdInfo { mask: PIDFD_INFO_EXIT, ..Default::default() };
    // SAFETY: PIDFD_GET_INFO is _IOWR(0xFF, 11, struct pidfd_info). The kernel takes the size from the request and
    // writes no more than that; `PidfdInfo` has the layout of the first 64 bytes, a size every version accepts.
    let get = unsafe { Updater::<{ opcode::read_write::<PidfdInfo>(0xFF, 11) }, _>::new(&mut info) };
    // SAFETY: as above.
    unsafe { ioctl(handle, get) }.ok()?;
    (info.mask & PIDFD_INFO_EXIT != 0).then(|| ExitStatus::from_raw(info.exit_code))
}

/// Whether this kernel tells how a process ended that is not a child.
pub fn exit_status_works() -> bool {
    let Ok(mut child) = Command::new("true").spawn() else { return false };
    let handle = handle(child.id() as i32);
    child.wait().is_ok() && handle.and_then(exit_status).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(exe: &str, args: &[&str]) -> Program {
        Program::new(exe.into(), &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn same_program() {
        let kitty = program("/usr/bin/kitty", &["/bin/kitty", "--detach", "--hold", "fastfetch"]);
        assert_eq!(kitty, program("/usr/bin/kitty (deleted)", &["kitty"]));
        assert_eq!(program("/usr/lib/firefox/firefox", &["firefox", "https://example.org"]).script, None);
    }

    #[test]
    fn runtimes_are_told_apart_by_their_program() {
        let obsidian =
            program("/usr/lib/electron43/electron", &["/usr/lib/electron43/electron /usr/lib/obsidian/app.asar", ""]);
        assert_eq!(obsidian.script.as_deref(), Some("/usr/lib/obsidian/app.asar"));
        let python = program("/usr/bin/python3.14", &["python3", "-I", "/usr/bin/tool", "--flag"]);
        assert_eq!(python.script.as_deref(), Some("/usr/bin/tool"));
        assert_ne!(python, program("/usr/bin/python3.14", &["python3", "/usr/bin/other"]));
    }

    #[test]
    fn this_process() {
        let me = std::process::id() as i32;
        assert!(!args(me).is_empty());
        assert!(uptime(me).unwrap() < Duration::from_secs(3600));
        assert!(Program::of(me).unwrap().processes().any(|pid| pid == me));
        assert_eq!(exit_status(handle(me).unwrap()), None);
    }

    #[test]
    fn a_crash_is_seen_from_outside() {
        if !exit_status_works() {
            return;
        }
        let mut child = Command::new("sh").args(["-c", "kill -SEGV $$"]).spawn().unwrap();
        let handle = handle(child.id() as i32).unwrap();
        child.wait().unwrap();
        assert_eq!(exit_status(&handle).unwrap().signal(), Some(11));
    }
}
