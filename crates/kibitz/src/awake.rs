//! Keeps the computer awake while it records on mains power, also with its lid closed, and the screen on while a picture plays.

use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Keeps the computer awake until it is dropped.
pub struct Awake(Child);

impl Awake {
    /// Asks the system to stay awake. Nothing happens where the system has no such tool.
    ///
    /// Linux handles the lid apart from other reasons to sleep. A Mac sleeps with its lid closed, unless it has a screen.
    /// It also sleeps on battery power.
    pub fn stay() -> Option<Self> {
        Self::ask(&["-s"], "sleep:idle:handle-lid-switch", "A recording runs")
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
    has_mains_among(Path::new("/sys/class/power_supply"))
}

fn has_mains_among(supplies: &Path) -> bool {
    let Ok(supplies) = std::fs::read_dir(supplies) else { return true };
    let says = |supply: &Path, name: &str| std::fs::read_to_string(supply.join(name)).ok();
    let supplies = supplies.flatten().map(|supply| supply.path());
    // The battery of a mouse is online too.
    let chargers = supplies.filter(|supply| says(supply, "type").is_none_or(|kind| kind.trim() != "Battery"));
    let states: Vec<String> = chargers.filter_map(|supply| says(&supply, "online")).collect();
    states.is_empty() || states.iter().any(|state| state.trim() == "1")
}

#[cfg(test)]
mod tests {
    use std::{env, fs, process};

    use super::*;

    #[test]
    fn a_mouse_with_a_battery_is_no_mains_power() {
        let folder = env::temp_dir().join(format!("supplies-{}", process::id()));
        assert!(has_mains_among(&folder), "a computer without a battery");
        let supply = |name: &str, kind: &str, online: Option<&str>| {
            let supply = folder.join(name);
            fs::create_dir_all(&supply).expect("a folder");
            fs::write(supply.join("type"), kind).expect("a file");
            online.map_or(Ok(()), |online| fs::write(supply.join("online"), online)).expect("a file");
        };
        supply("BAT0", "Battery\n", None);
        supply("hidpp_battery_1", "Battery\n", Some("1\n"));
        supply("AC", "Mains\n", Some("0\n"));
        assert!(!has_mains_among(&folder));
        supply("ucsi-source-psy-USBC000:001", "USB\n", Some("1\n"));
        assert!(has_mains_among(&folder));
        fs::remove_dir_all(folder).expect("cleaned up");
    }
}
