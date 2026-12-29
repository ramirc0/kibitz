//! Starting with the computer, without a window, so that nothing on the list goes unrecorded.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

/// The file that makes the system start the app.
fn file() -> PathBuf {
    let home = env::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        return home.join("Library/LaunchAgents/kibitz.plist");
    }
    let set = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
    set.unwrap_or_else(|| home.join(".config")).join("autostart/kibitz.desktop")
}

fn content(program: &Path) -> String {
    let program = program.display().to_string();
    if cfg!(target_os = "macos") {
        let program = program.replace('&', "&amp;").replace('<', "&lt;");
        return format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>kibitz</string>
  <key>ProgramArguments</key><array><string>{program}</string><string>--background</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#
        );
    }
    format!("[Desktop Entry]\nType=Application\nName=Kibitz\nExec=\"{program}\" --background\n")
}

/// Lets the app start with the computer, or no longer.
///
/// # Errors
///
/// Fails if the file for that cannot be written or deleted.
pub fn start_with_computer(is_wanted: bool) -> io::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    put(&file(), is_wanted.then(|| env::current_exe().map(|program| content(&program))).transpose()?)
}

fn put(file: &Path, content: Option<String>) -> io::Result<()> {
    let old = fs::read_to_string(file).ok();
    match content {
        _ if old == content => Ok(()),
        Some(content) => {
            file.parent().map_or(Ok(()), fs::create_dir_all)?;
            fs::write(file, content)
        }
        None => fs::remove_file(file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_comes_and_goes() {
        let folder = env::temp_dir().join(format!("autostart-{}", std::process::id()));
        let file = folder.join("autostart/app");
        put(&file, None).expect("nothing to delete");
        let text = content(Path::new("/opt/an app"));
        put(&file, Some(text.clone())).expect("written");
        assert_eq!(fs::read_to_string(&file).expect("a file"), text);
        assert!(text.contains("/opt/an app") && text.contains("--background"));
        put(&file, None).expect("deleted");
        assert!(!file.exists());
        fs::remove_dir_all(folder).expect("cleaned up");
    }
}
