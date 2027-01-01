//! Starting the app again, so that the viewer goes on where they were.

use std::ffi::OsString;

use gpui::Context;

use super::App;

impl App {
    /// Ends the app and starts it again with the same channels, these ones and the same sound.
    ///
    /// Returns why that is not possible now.
    pub(super) fn restart(&mut self, channels: &[String], cx: &mut Context<Self>) -> Result<(), String> {
        if self.desk.is_busy() {
            return Err("Still recording".to_owned());
        }
        self.note_tabs();
        self.memory.save().map_err(|error| format!("The open channels are not written down: {error}"))?;
        cx.set_restart_path(self.program.to_open());
        cx.set_restart_arguments(self.arguments_to_go_on(channels));
        cx.restart();
        Ok(())
    }

    /// What lets the next start go on like this one. It can be another version, so all of them have to understand it.
    fn arguments_to_go_on(&self, channels: &[String]) -> Vec<OsString> {
        let mut arguments = vec!["--resume".to_owned(), format!("--volume={:.0}", self.volume * 100.0)];
        arguments.extend(self.is_muted.then(|| "--mute".to_owned()));
        arguments.extend(self.layout.iter().map(|name| format!("--layout={name}")));
        arguments.extend(self.theme.iter().map(|name| format!("--theme={name}")));
        // A channel can have the name of a command.
        arguments.push("--".to_owned());
        arguments.extend_from_slice(channels);
        arguments.into_iter().map(OsString::from).collect()
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use gpui::TestAppContext;

    use crate::Arguments;
    use crate::app::trial::{Trial, start_in};
    use crate::setup::Setup;

    #[gpui::test]
    fn a_restart_brings_back_channels_and_sound(cx: &mut TestAppContext) {
        let mut trial = Trial::start("layout.restore-tabs #false", &["ferry", "harbor"], cx);
        trial.app(|app, window, cx| {
            app.turn_to(0.35, cx);
            (app.is_muted, app.theme) = (true, Some("paper".into()));
            app.watch(1, window, cx);
        });
        let mut restart = trial.cx.expect_restart();
        trial.press(": r e s t a r t Enter");
        let (path, arguments) = restart.try_recv().expect("an app").expect("a restart");
        assert_eq!(path, Some(trial.app(|app, _, _| app.program.to_open())));

        let arguments = Arguments::parse_from(["kibitz".into()].into_iter().chain(arguments));
        assert!(arguments.resume && arguments.mute && arguments.channels.is_empty());
        assert_eq!((arguments.volume, arguments.layout, arguments.theme), (Some(35), None, Some("paper".into())));

        let saved = std::fs::read_to_string(trial.folder.join("remembered.kdl")).expect("a file");
        assert_eq!(saved, "tab ferry\ntab harbor\ncurrent harbor\n");
        let mut opened = |channels: &[&str], resumes: bool| {
            trial.app(|app, _, cx| {
                app.tabs.clear();
                let channels: Vec<String> = channels.iter().map(|name| (*name).to_owned()).collect();
                app.open_first_channels(&channels, resumes, cx);
                (app.tabs.iter().map(|tab| tab.name.to_string()).collect::<Vec<_>>().join(" "), app.current)
            })
        };
        assert_eq!(opened(&[], true), ("ferry harbor".to_owned(), 1));
        assert_eq!(opened(&["tide", "ferry"], true), ("ferry harbor tide".to_owned(), 0));
        assert_eq!(opened(&["tide"], true), ("ferry harbor tide".to_owned(), 2));
        assert_eq!(opened(&[], false), (String::new(), 0), "the settings count for any other start");
        assert_eq!(opened(&["tide", "ferry"], false), ("tide ferry".to_owned(), 0));
    }

    #[test]
    fn a_restart_goes_on_without_a_theme_that_is_gone() {
        let nowhere = std::env::temp_dir().join("no-such-folder");
        let setup = Setup::open(&nowhere, gpui::FontFallbacks::from_fonts(Vec::new())).expect("a setup");
        let mut start = start_in(&nowhere, &[]);
        start.theme = Some("gone".into());
        assert!(start.check(&setup).is_err(), "whoever types a name wants to hear that");
        start.resumes = true;
        start.check(&setup).expect("a start");
    }

    #[gpui::test]
    fn a_restart_cuts_no_recording(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        let mut restart = trial.cx.expect_restart();
        trial.app(|app, window, cx| {
            app.record("ferry", cx).expect("a recording");
            app.obey("restart", window, cx);
            assert_eq!(app.refusal.take().as_deref(), Some("Still recording"));
        });
        assert!(matches!(restart.try_recv(), Ok(None)), "the app goes on");
    }
}
