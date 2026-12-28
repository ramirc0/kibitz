//! The page with all recordings, and playing one.

use std::collections::HashSet;
use std::path::PathBuf;

use chrono::{DateTime, Local};
use gpui::{
    ClipboardItem, Context, Div, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px, relative,
};
use recorder::{Library, Playing, Room, Saved};

use super::recording::CLIP;
use super::{App, Ask, Page, rules};
use crate::channel::Channel;
use crate::info::duration;
use crate::look::Look;
use crate::moment::Moment;
use crate::mp4;
use crate::room::kept_messages;
use crate::saved::{About, Next, SavedChat, mentions, read_about, read_chat};

/// The page with all recordings.
#[derive(Default)]
pub struct LibraryPage {
    all: Vec<(Saved, About)>,
    /// Those that would go if the limit counted at once.
    beyond: Vec<PathBuf>,
    /// The row with the cursor.
    row: usize,
    /// What was searched, and where it was found.
    found: Option<(String, HashSet<PathBuf>)>,
    /// The recordings that were deleted since the page opened, the last one at the end.
    deleted: Vec<PathBuf>,
    /// Whether the first `d` of two was typed.
    is_deleting: bool,
    scroll: gpui::ScrollHandle,
}

/// What belongs to a tab that plays a recording.
pub struct Replay {
    /// What the channel said about it.
    pub about: About,
    /// When it was recorded.
    pub started: SharedString,
    chat: SavedChat,
    _playing: Playing,
}

impl LibraryPage {
    fn shown(&self) -> Vec<&(Saved, About)> {
        let is_found = |folder: &PathBuf| self.found.as_ref().is_none_or(|(_, found)| found.contains(folder));
        self.all.iter().filter(|(saved, _)| !saved.is_discarded && is_found(&saved.folder)).collect()
    }

    fn picked(&self) -> Option<&(Saved, About)> {
        self.shown().get(self.row).copied()
    }
}

/// A day and time as people write it.
fn day(saved: &Saved) -> String {
    DateTime::<Local>::from(saved.started).format("%-d %b %H:%M").to_string()
}

/// A size in gigabytes, or in megabytes if it is small.
fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1e6;
    if megabytes < 1000.0 { format!("{megabytes:.0} MB") } else { format!("{:.1} GB", megabytes / 1e3) }
}

impl App {
    /// Shows the page with all recordings, or closes it.
    pub(super) fn show_library(&mut self, cx: &mut Context<Self>) {
        if matches!(self.page, Some(Page::Recordings(_))) {
            return self.close_page(cx);
        }
        if let Err(error) = self.library() {
            return self.say(format!("{error:#}"), cx);
        }
        self.page = Some(Page::Recordings(Box::default()));
        self.look_at_library(cx);
    }

    /// Closes the page that is open. What was deleted on it is gone then.
    pub(super) fn close_page(&mut self, cx: &mut Context<Self>) {
        if let Some(Page::Recordings(page)) = self.page.take()
            && !page.deleted.is_empty()
        {
            self.change_library(cx, |library| library.delete_discarded());
        }
        cx.notify();
    }

    /// Changes the library beside everything else, and then looks at it again.
    fn change_library(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&Library) -> std::io::Result<()> + Send + 'static,
    ) {
        let Ok(library) = self.library() else { return };
        cx.spawn(async move |app, cx| {
            let changed = cx.background_executor().spawn(async move { change(&library) }).await;
            let _ = app.update(cx, |app, cx| {
                if let Err(error) = changed {
                    app.say(format!("{error}"), cx);
                }
                app.look_at_library(cx);
            });
        })
        .detach();
    }

    /// Reads which recordings there are, if their page is open.
    pub(super) fn look_at_library(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.page, Some(Page::Recordings(_))) {
            return;
        }
        let Ok(library) = self.library() else { return };
        cx.spawn(async move |app, cx| {
            let look = async move {
                let all = library.saved()?.into_iter().map(|saved| {
                    let about = read_about(&saved.folder);
                    (saved, about)
                });
                std::io::Result::Ok((all.collect::<Vec<_>>(), library.beyond_limit()?, library.room_left()?))
            };
            let seen = cx.background_executor().spawn(look).await;
            let _ = app.update(cx, |app, cx| {
                match (seen, &mut app.page) {
                    (Ok((all, beyond, room)), Some(Page::Recordings(page))) => {
                        (page.all, page.beyond) = (all, beyond);
                        page.row = page.row.min(page.shown().len().saturating_sub(1));
                        app.desk.room = Some(room);
                    }
                    (Err(error), _) => app.say(format!("The recordings cannot be read: {error}"), cx),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads a key while the page with all recordings is open.
    pub(super) fn press_on_library(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Page::Recordings(page)) = &mut self.page else { return };
        let last = page.shown().len().saturating_sub(1);
        let picked = page.picked().map(|(saved, _)| saved.clone());
        let is_deleting = std::mem::take(&mut page.is_deleting);
        match key {
            "j" | "Down" => page.row = (page.row + 1).min(last),
            "k" | "Up" => page.row = page.row.saturating_sub(1),
            "Ctrl-d" => page.row = (page.row + 10).min(last),
            "Ctrl-u" => page.row = page.row.saturating_sub(10),
            "g" | "Home" => page.row = 0,
            "G" | "End" => page.row = last,
            "/" => return self.ask(Ask::Recordings, SharedString::default(), window, cx),
            "u" => match page.deleted.pop() {
                Some(folder) => self.change_library(cx, move |library| library.restore(&folder)),
                None => self.say("Nothing was deleted", cx),
            },
            "X" if !page.beyond.is_empty() => self.change_library(cx, Library::trim),
            _ => {
                let Some(saved) = picked else { return };
                return self.do_with_recording(key, is_deleting, saved, window, cx);
            }
        }
        if let Some(Page::Recordings(page)) = &self.page {
            page.scroll.scroll_to_item(page.row);
        }
    }

    fn do_with_recording(
        &mut self,
        key: &str,
        is_deleting: bool,
        saved: Saved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = saved.folder.clone();
        match key {
            "Enter" => self.play(&saved, window, cx),
            "m" if saved.is_kept => self.change_library(cx, move |library| library.release(&folder)),
            "m" => self.change_library(cx, move |library| library.keep(&folder)),
            "s" if saved.is_running => {
                let note = match self.record(&saved.name, cx) {
                    Ok(_) => format!("The recording of {} is saved", saved.name),
                    Err(error) => format!("{error:#}"),
                };
                self.say(note, cx);
            }
            "d" if saved.is_running => self.say("It still runs. s stops it", cx),
            "d" if !is_deleting => {
                if let Some(Page::Recordings(page)) = &mut self.page {
                    page.is_deleting = true;
                }
                self.say("d again deletes it", cx);
            }
            "d" => {
                if let Some(Page::Recordings(page)) = &mut self.page {
                    page.deleted.push(folder.clone());
                }
                self.say("Deleted. u brings it back while this page is open", cx);
                self.change_library(cx, move |library| library.discard(&folder));
            }
            "y" => {
                let path = mp4::saved_in(&folder).unwrap_or(folder);
                cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
                self.say("The path is copied", cx);
            }
            "o" => cx.reveal_path(&mp4::saved_in(&folder).unwrap_or(folder)),
            "e" if saved.is_running => self.say("It still runs. s stops it", cx),
            "e" => self.save_mp4(saved, cx),
            _ => {}
        }
    }

    /// Shows only the recordings with this text in their names, titles or chat.
    pub(super) fn search_library(&mut self, text: &str, cx: &mut Context<Self>) {
        let wanted = text.to_lowercase();
        let Some(Page::Recordings(page)) = &mut self.page else { return };
        if wanted.is_empty() {
            page.found = None;
            return;
        }
        let all: Vec<(PathBuf, String)> =
            page.all.iter().map(|(saved, _)| (saved.folder.clone(), saved.name.clone())).collect();
        cx.spawn(async move |app, cx| {
            let search = {
                let wanted = wanted.clone();
                async move {
                    let is_found =
                        |(folder, name): &(PathBuf, String)| name.contains(&wanted) || mentions(folder, &wanted);
                    all.into_iter().filter(is_found).map(|(folder, _)| folder).collect()
                }
            };
            let found = cx.background_executor().spawn(search).await;
            let _ = app.update(cx, |app, cx| {
                if let Some(Page::Recordings(page)) = &mut app.page {
                    page.found = Some((wanted, found));
                    page.row = 0;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Plays a recording in a tab of its own.
    fn play(&mut self, saved: &Saved, window: &mut Window, cx: &mut Context<Self>) {
        let library = match self.library() {
            Ok(library) => library,
            Err(error) => return self.say(format!("{error:#}"), cx),
        };
        let pieces = library.pieces::<Moment>(&saved.folder).unwrap_or_default();
        if pieces.is_empty() {
            return self.say("The app cannot play this one. o shows its files", cx);
        }
        let name: SharedString = format!("{}, {}", saved.name, day(saved)).into();
        self.close_page(cx);
        if let Some(place) = self.tabs.iter().position(|tab| tab.name == name) {
            return self.watch(place, window, cx);
        }
        let replay = Replay {
            about: read_about(&saved.folder),
            started: day(saved).into(),
            chat: SavedChat::default(),
            _playing: library.play(&saved.folder),
        };
        let place = self.tabs.len();
        self.add_tab(place, Channel::saved(&name, pieces, &self.past), Some(replay), cx);
        self.watch(place, window, cx);
        let folder = saved.folder.clone();
        cx.spawn(async move |app, cx| {
            let lines = cx.background_executor().spawn(async move { read_chat(&folder) }).await;
            let _ = app.update(cx, |app, _| {
                if let Some(replay) =
                    app.tabs.iter_mut().find(|tab| tab.name == name).and_then(|tab| tab.replay.as_mut())
                {
                    replay.chat = SavedChat::new(lines);
                }
            });
        })
        .detach();
    }

    /// Lets the chat of recordings follow their pictures.
    pub(super) fn move_saved_chat(&mut self, cx: &mut Context<Self>) {
        let kept = kept_messages(cx);
        for tab in &mut self.tabs {
            let (Some(replay), Some(screen)) = (&mut tab.replay, &tab.screen) else { continue };
            let Some(next) = replay.chat.go_to(screen.moment().0 / 1000) else { continue };
            let (places, starts_over) = match next {
                Next::More(places) => (places, false),
                Next::Instead(places) => (places, true),
            };
            let mut lines = replay.chat.lines(places).to_vec();
            self.chat.fetch_images_of(&lines);
            for line in &mut lines {
                line.verdict = self.setup.filters.verdict(line, &tab.name, None);
            }
            tab.room.update(cx, |room, cx| {
                if starts_over {
                    room.clear();
                }
                lines.into_iter().for_each(|line| room.add(line, kept));
                cx.notify();
            });
        }
    }

    pub(super) fn library_page(&self, page: &LibraryPage, look: &Look, cx: &mut Context<Self>) -> Div {
        let rows = page.shown().into_iter().enumerate().map(|(place, (saved, about))| {
            let tag = match saved {
                Saved { is_running: true, .. } => Some(("recording", look.recording)),
                Saved { is_kept: true, .. } => Some(("kept", look.current)),
                _ => None,
            };
            let is_clip = saved.name.ends_with(CLIP);
            let name = saved.name.strip_suffix(CLIP).unwrap_or(&saved.name).to_owned();
            let kind = if is_clip { "clip" } else { "" };
            let first = div()
                .flex()
                .gap_2()
                .child(div().font(look.name_font.clone()).child(name))
                .child(div().text_color(look.dim).child(kind))
                .child(div().flex_1())
                .children(tag.map(|(tag, color)| div().text_color(color).child(tag)))
                .child(div().w(px(110.0)).text_right().child(day(saved)))
                .child(div().w(px(72.0)).text_right().child(duration(saved.seconds)))
                .child(div().w(px(72.0)).text_right().child(size(saved.size)));
            let categories: Vec<&str> = about.categories.iter().map(SharedString::as_ref).collect();
            let outlook = self.desk.outlook(&saved.name, saved.seconds).filter(|_| saved.is_running);
            let outlook = outlook.map(|outlook| div().text_color(look.recording).child(outlook));
            let second = format!("{}  {}", categories.join(", "), about.title);
            let row = div()
                .id(("recording", place))
                .px_3()
                .py_1()
                .child(first)
                .children(outlook)
                .child(div().truncate().text_color(look.dim).child(second))
                .on_click(cx.listener(move |app, event: &gpui::ClickEvent, window, cx| {
                    if let Some(Page::Recordings(page)) = &mut app.page {
                        page.row = place;
                    }
                    if event.click_count() == 2 {
                        app.press_on_library("Enter", window, cx);
                    }
                    cx.notify();
                }));
            if place == page.row { row.bg(look.picked) } else { row }
        });
        let rows: Vec<_> = rows.collect();
        let is_empty = rows.is_empty();
        let list = div()
            .id("recordings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&page.scroll)
            .py_1()
            .children(rows)
            .children(is_empty.then(|| {
                let text = match &page.found {
                    Some((wanted, _)) => format!("Nothing has {wanted}"),
                    None => format!(
                        "Nothing is recorded yet. {} records a channel",
                        self.key_of(&crate::keys::Command::Record)
                    ),
                };
                div().p_3().text_color(look.dim).child(text)
            }));
        let hint = "Enter plays, m keeps, dd deletes, u brings back, s stops, e makes an MP4, y copies the path, o shows the files, / searches, chat included";
        let hint =
            div().flex_none().px_3().py_2().border_t_1().border_color(look.line).text_color(look.dim).child(hint);
        self.page(look)
            .p_0()
            .gap_0()
            .w_full()
            .h_full()
            .max_w(px(980.0))
            .max_h(px(760.0))
            .children(self.desk.room.map(|room| self.room_for_recordings(page, room, look)))
            .child(list)
            .child(hint)
    }

    /// How much room recordings take and have, in words and as a bar.
    fn room_for_recordings(&self, page: &LibraryPage, room: Room, look: &Look) -> Div {
        let rules = rules(&self.setup.settings);
        let gigabytes = |bytes: u64| format!("{:.0} GB", bytes as f64 / 1e9);
        let kept: u64 = page.all.iter().filter(|(saved, _)| saved.is_kept).map(|(saved, _)| saved.size).sum();
        let whole = rules.limit.max(room.used).max(1) as f32;
        let part = |bytes: u64, color| div().h_full().w(relative(bytes as f32 / whole)).bg(color);
        let bar = div()
            .h(px(6.0))
            .w_full()
            .flex()
            .bg(look.line)
            .child(part(kept, look.current))
            .child(part(room.used.saturating_sub(kept), look.dim));
        let left = self.seconds_left().unwrap_or(0.0);
        let hours = format!("{} h {} min", (left / 3600.0) as u64, (left / 60.0) as u64 % 60);
        let what = if self.desk.count() > 0 { "of what records now" } else { "at 1080p60" };
        let says = format!(
            "{} of {}, {} of them kept. Room for {hours} {what}. The disk has {} left, and {} stay free.",
            size(room.used),
            gigabytes(rules.limit),
            size(kept),
            gigabytes(room.free),
            gigabytes(rules.floor),
        );
        let beyond = (room.used > rules.limit).then(|| {
            let names = page.all.iter().filter(|(saved, _)| page.beyond.contains(&saved.folder));
            let names: Vec<String> = names.map(|(saved, _)| format!("{} of {}", saved.name, day(saved))).collect();
            let text = match names.is_empty() {
                true => "That is more than the limit, so nothing is recorded. All of it is kept.".to_owned(),
                false => format!(
                    "That is more than the limit, so nothing is recorded. X deletes {}. Nothing goes before that.",
                    names.join(", ")
                ),
            };
            div().text_color(look.alert).child(text)
        });
        div()
            .flex_none()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .border_b_1()
            .border_color(look.line)
            .child(div().font(look.name_font.clone()).text_size(look.size * 1.4).child("Recordings"))
            .child(bar)
            .child(says)
            .children(beyond)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short() {
        assert_eq!(size(82_400_000), "82 MB");
        assert_eq!(size(3_840_000_000), "3.8 GB");
    }
}
