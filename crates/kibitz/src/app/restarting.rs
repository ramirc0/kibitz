//! Starting the app again, so that the viewer goes on where they were.

use std::ffi::OsString;

use gpui::Context;

use super::App;

impl App {
    /// Ends the app and starts it again, with the same channels and the same sound.
    pub(super) fn restart(&mut self, cx: &mut Context<Self>) {
        if self.desk.is_busy() {
            return self.refuse("Still recording", cx);
        }
        self.note_tabs();
        if let Err(error) = self.memory.save() {
            return self.refuse(format!("The open channels are not written down: {error}"), cx);
        }
        cx.set_restart_path(self.program.to_open());
        cx.set_restart_arguments(self.arguments_to_go_on());
        cx.restart();
    }

    /// What lets the next start go on like this one.
    fn arguments_to_go_on(&self) -> Vec<OsString> {
        let mut arguments = vec!["--resume".to_owned(), format!("--volume={:.0}", self.volume * 100.0)];
        arguments.extend(self.is_muted.then(|| "--mute".to_owned()));
        arguments.extend(self.layout.iter().map(|name| format!("--layout={name}")));
        arguments.extend(self.theme.iter().map(|name| format!("--theme={name}")));
        arguments.into_iter().map(OsString::from).collect()
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use gpui::TestAppContext;

    use crate::Arguments;
    use crate::app::trial::Trial;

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
        let after = |resumes: bool, trial: &mut Trial| {
            trial.app(|app, _, cx| {
                app.tabs.clear();
                app.open_first_channels(&[], resumes, cx);
                (app.tabs.len(), app.current)
            })
        };
        assert_eq!(after(true, &mut trial), (2, 1));
        assert_eq!(after(false, &mut trial), (0, 0), "the settings count for any other start");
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
