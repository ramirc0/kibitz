//! Keeps the computer awake while it records on mains power.

use std::process::{Child, Command, Stdio};

/// Keeps the computer awake until it is dropped.
pub struct Awake(Child);

impl Awake {
    /// Asks the system to stay awake. Nothing happens on battery power, or where the system has no such tool.
    pub fn stay() -> Option<Self> {
        if !has_mains() {
            return None;
        }
        let mut command = if cfg!(target_os = "macos") {
            let mut command = Command::new("caffeinate");
            command.args(["-i", "-s", "-w", &std::process::id().to_string()]);
            command
        } else {
            let mut command = Command::new("systemd-inhibit");
            // It ends with this process, because its input does.
            command.args(["--what=sleep:idle", "--mode=block", "--why=A recording runs", "cat"]);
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
fn has_mains() -> bool {
    let Ok(supplies) = std::fs::read_dir("/sys/class/power_supply") else { return true };
    let states = supplies.flatten().filter_map(|supply| std::fs::read_to_string(supply.path().join("online")).ok());
    let states: Vec<String> = states.collect();
    states.is_empty() || states.iter().any(|state| state.trim() == "1")
}
