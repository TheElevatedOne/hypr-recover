//! Telling the user that something was given up on.

use std::{
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use crate::hyprland::Instance;

/// Longer than a notification daemon needs that D-Bus has to start first.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A desktop notification that stays until it is dismissed. Safe mode may have nothing that shows those, so Hyprland
/// draws the text itself if nobody else takes it.
pub fn critical(hypr: &Instance, title: &str, body: &str) {
    eprintln!("{title}: {body}");
    if desktop(title, body) {
        return;
    }
    match hypr.request(&format!("notify 3 60000 rgb(ff5555) {title}: {body}")) {
        Ok(reply) if reply == "ok" => {}
        Ok(reply) => eprintln!("Hyprland does not show the notification: {reply}"),
        Err(problem) => eprintln!("the notification was not shown: {problem:#}"),
    }
}

fn desktop(title: &str, body: &str) -> bool {
    // the body is markup, and Lua says things like "near <eof>"
    let body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let command = Command::new("notify-send")
        .args(["-a", "hypr-recover", "-i", "dialog-error", "-u", "critical", "--", title, &body])
        .stdin(Stdio::null())
        .spawn();
    let Ok(mut command) = command else { return false };
    let start = Instant::now();
    while start.elapsed() < TIMEOUT {
        match command.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => sleep(Duration::from_millis(50)),
            Err(_) => return false,
        }
    }
    let _ = command.kill();
    let _ = command.wait();
    false
}
