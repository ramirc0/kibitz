//! What the app answers to commands from a shell.

use std::collections::HashMap;

use gpui::{Context, Task, Window};

use super::App;
use crate::instance::Answer;
use crate::shell::{OpenTab, RunningRecording, Status, recordings_in};

impl App {
    /// Records a channel, unless that goes on already. Answers whether this recording is new.
    pub fn answer_record(&mut self, name: &str, cx: &gpui::App) -> Answer {
        let is_new = !self.desk.records(name);
        if is_new {
            self.record(name, cx).map_err(|error| format!("{error:#}"))?;
        }
        Ok(is_new.into())
    }

    /// Ends the recording of a channel, or all recordings. Answers with their channels.
    pub fn answer_stop(&mut self, name: Option<String>, cx: &mut Context<Self>) -> Answer {
        let names = match name {
            Some(name) if !self.desk.records(&name) => return Err(format!("{name} is not recorded")),
            Some(name) => vec![name],
            None => self.desk.running().map(|(name, _)| name.to_owned()).collect(),
        };
        names.iter().for_each(|name| self.stop_recording(name, cx));
        Ok(names.into())
    }

    /// Lists the recordings.
    pub fn answer_recordings(&mut self, cx: &mut Context<Self>) -> Task<Answer> {
        let library = match self.library() {
            Ok(library) => library,
            Err(error) => return Task::ready(Err(format!("{error:#}"))),
        };
        let written = self.desk.running().map(|(name, so_far)| (name.to_owned(), so_far.bytes as u64));
        let written: HashMap<String, u64> = written.collect();
        cx.background_executor().spawn(async move {
            let mut recordings = recordings_in(&library).map_err(|error| error.to_string())?;
            for recording in recordings.iter_mut().filter(|recording| recording.running) {
                // The library counts the room that a running one has booked.
                recording.bytes = written.get(&recording.channel).copied().unwrap_or(recording.bytes);
            }
            serde_json::to_value(recordings).map_err(|error| error.to_string())
        })
    }

    /// Says what goes on.
    pub fn answer_status(&self) -> Answer {
        let tabs = self.tabs.iter().map(|tab| {
            let info = tab.info.as_ref();
            OpenTab {
                channel: tab.channel_name().to_string(),
                is_recording: tab.replay.is_some(),
                live: info.is_some_and(|info| info.since.is_some()),
                title: info.map(|info| info.title.to_string()).unwrap_or_default(),
                category: info.map(|info| info.category.to_string()).unwrap_or_default(),
                viewers: info.map_or(0, |info| info.viewers),
            }
        });
        let recording = self.desk.running().map(|(name, progress)| RunningRecording {
            channel: name.to_owned(),
            state: progress.state,
            seconds: progress.seconds,
            bytes: progress.bytes as u64,
            bytes_per_second: progress.rate as u64,
        });
        let watched = self.tabs.get(self.watched()).filter(|_| self.has_window);
        let status = Status {
            running: true,
            window: self.has_window,
            watching: watched.map(|tab| tab.channel_name().to_string()),
            tabs: tabs.collect(),
            recording: recording.collect(),
            room: self.desk.room.map(Into::into),
        };
        serde_json::to_value(status).map_err(|error| error.to_string())
    }

    /// Does what a command does after a `:`. Answers with what the app says about it, if it says anything.
    pub fn answer_run(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) -> Answer {
        (self.note, self.refusal) = (None, None);
        self.follow_line(line, window, cx);
        cx.notify();
        match self.refusal.take() {
            Some(problem) => Err(problem.to_string()),
            None => Ok(self.note.as_ref().map(|(note, _)| note.to_string()).into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use crate::app::trial::Trial;

    /// A shell ends only what it began.
    #[gpui::test]
    fn a_shell_learns_whether_its_recording_is_new(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        let answers = [(); 2].map(|()| trial.app(|app, _, cx| app.answer_record("ferry", cx)));
        assert_eq!(answers, [Ok(true.into()), Ok(false.into())]);
    }
}
