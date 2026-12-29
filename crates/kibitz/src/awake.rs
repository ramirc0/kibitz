//! Keeps the computer awake while it records on mains power, also with its lid closed, and the screen on while a picture plays.

use std::process::{Child, Command, Stdio};

/// Keeps the computer awake until it is dropped.
pub struct Awake(Child);

impl Awake {
    /// Asks the system to stay awake. Nothing happens where the system has no such tool.
    ///
    /// Linux handles the lid apart from other reasons to sleep. A Mac sleeps with its lid closed, unless it has a screen.
    pub fn stay() -> Option<Self> {
        Self::ask(&["-i", "-s"], "sleep:idle:handle-lid-switch", "A recording runs")
    }

    /// Asks the system to leave the screen on. Nothing happens where the system has no such tool.
    pub fn show() -> Option<Self> {
        Self::ask(&["-d"], "idle", "A picture plays")
    }

    /// Runs the tool of the system. macOS wants `flags`, and Linux wants to know `what` must not happen.
    fn ask(flags: &[&str], what: &str, why: &str) -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let mut command = if cfg!(target_os = "macos") {
            let mut command = Command::new("caffeinate");
            command.args(flags).args(["-w", &std::process::id().to_string()]);
            command
        } else {
            let mut command = Command::new("systemd-inhibit");
            // It ends with this process, because its input does.
            command.args([&format!("--what={what}"), "--mode=block", &format!("--why={why}"), "cat"]);
            command
        };
        let child = command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        child.inspect_err(|error| log::info!("the computer may go to sleep: {error}")).ok().map(Self)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Whether the computer runs on mains power. Without a battery it does.
pub fn has_mains() -> bool {
    let Ok(supplies) = std::fs::read_dir("/sys/class/power_supply") else { return true };
    let states = supplies.flatten().filter_map(|supply| std::fs::read_to_string(supply.path().join("online")).ok());
    let states: Vec<String> = states.collect();
    states.is_empty() || states.iter().any(|state| state.trim() == "1")
}
