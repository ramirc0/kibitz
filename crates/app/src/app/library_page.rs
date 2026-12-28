//! The page with all recordings, and playing one.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context as _;
use chrono::{DateTime, Local};
use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, Div, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px, relative,
};
use recorder::{Library, Playing, Room, Saved};

use super::elements::{choice, dot, field, heading, key, name, tip, tips};
use super::recording::CLIP;
use super::{App, Ask, Page, rules};
use crate::channel::Channel;
use crate::info::duration;
use crate::look::Look;
use crate::moment::Moment;
use crate::mp4;
use crate::room::{Images, kept_messages};
use crate::saved::{About, Next, SavedChat, mentions, read_about, read_chat};
use crate::still::still;

/// The width below which rows leave out the length.
const NARROW: f32 = 560.0;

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
    /// Recordings whose stills were made or are on their way.
    stills: HashSet<PathBuf>,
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
    /// The recordings, and after them the clips.
    fn shown(&self) -> Vec<&(Saved, About)> {
        let is_found = |folder: &PathBuf| self.found.as_ref().is_none_or(|(_, found)| found.contains(folder));
        let shown = self.all.iter().filter(|(saved, _)| !saved.is_discarded && is_found(&saved.folder));
        let (clips, recordings): (Vec<_>, Vec<_>) = shown.partition(|(saved, _)| is_clip(saved));
        recordings.into_iter().chain(clips).collect()
    }

    /// The names of the stills among all images.
    pub fn stills(&self) -> Vec<SharedString> {
        self.stills.iter().map(|folder| still_name(folder)).collect()
    }

    fn picked(&self) -> Option<&(Saved, About)> {
        self.shown().get(self.row).copied()
    }
}

fn is_clip(saved: &Saved) -> bool {
    saved.name.ends_with(CLIP)
}

/// What the still of a recording is called among all images.
fn still_name(folder: &Path) -> SharedString {
    folder.display().to_string().into()
}

/// The day and time of a recording in a sentence of its own.
fn when(saved: &Saved) -> String {
    let started = DateTime::<Local>::from(saved.started);
    let is_today = started.date_naive() == Local::now().date_naive();
    started.format(if is_today { "today, %H:%M" } else { "%A %-d %B, %H:%M" }).to_string()
}

/// A day and time as people write it.
fn day(saved: &Saved) -> String {
    DateTime::<Local>::from(saved.started).format("%-d %b %H:%M").to_string()
}

/// A size in gigabytes, or in megabytes if it is small.
pub fn size(bytes: u64) -> String {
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
                        app.make_stills(cx);
                    }
                    (Err(error), _) => app.say(format!("Recordings: {error}"), cx),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Makes the stills that are missing, one after the other.
    fn make_stills(&mut self, cx: &mut Context<Self>) {
        let (Ok(library), Some(Page::Recordings(page))) = (self.library(), &mut self.page) else { return };
        let folders = page.all.iter().map(|(saved, _)| saved.folder.clone());
        let missing: Vec<PathBuf> = folders.filter(|folder| page.stills.insert(folder.clone())).collect();
        cx.spawn(async move |app, cx| {
            for folder in missing {
                let (library, name) = (library.clone(), still_name(&folder));
                let make = async move {
                    let pieces = library.pieces::<Moment>(&folder)?;
                    still(pieces.get(pieces.len() / 3).context("nothing to play")?)
                };
                let made = cx.background_executor().spawn(make).await;
                let shown = app.update(cx, |app, cx| {
                    match made {
                        _ if !matches!(app.page, Some(Page::Recordings(_))) => return false,
                        Ok(image) => drop(cx.global_mut::<Images>().0.insert(name, Arc::new(image))),
                        Err(error) => log::info!("no still of {name}: {error:#}"),
                    }
                    cx.notify();
                    true
                });
                if !shown.unwrap_or(false) {
                    return;
                }
            }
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
            "j" | "Down" | "l" | "Right" => page.row = (page.row + 1).min(last),
            "k" | "Up" | "h" | "Left" => page.row = page.row.saturating_sub(1),
            "Ctrl-d" => page.row = (page.row + 10).min(last),
            "Ctrl-u" => page.row = page.row.saturating_sub(10),
            "g" | "Home" => page.row = 0,
            "G" | "End" => page.row = last,
            "/" => return self.ask(Ask::Recordings, SharedString::default(), window, cx),
            "u" => match page.deleted.pop() {
                Some(folder) => self.change_library(cx, move |library| library.restore(&folder)),
                None => self.say("Nothing to restore", cx),
            },
            "X" if !page.beyond.is_empty() => self.change_library(cx, Library::trim),
            _ => {
                let Some(saved) = picked else { return };
                return self.do_with_recording(key, is_deleting, saved, window, cx);
            }
        }
        if let Some(Page::Recordings(page)) = &self.page {
            // The clips are one row.
            let recordings = page.shown().iter().filter(|(saved, _)| !is_clip(saved)).count();
            page.scroll.scroll_to_item(page.row.min(recordings + 1));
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
                    Ok(_) => "Recording saved".to_owned(),
                    Err(error) => format!("{error:#}"),
                };
                self.say(note, cx);
            }
            "d" if saved.is_running => self.say("Still recording", cx),
            "d" if !is_deleting => {
                if let Some(Page::Recordings(page)) = &mut self.page {
                    page.is_deleting = true;
                }
                self.say("d again", cx);
            }
            "d" => {
                if let Some(Page::Recordings(page)) = &mut self.page {
                    page.deleted.push(folder.clone());
                }
                self.say("Deleted", cx);
                self.change_library(cx, move |library| library.discard(&folder));
            }
            "y" => {
                let path = mp4::saved_in(&folder).unwrap_or(folder);
                cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
                self.say("Path copied", cx);
            }
            "o" => cx.reveal_path(&mp4::saved_in(&folder).unwrap_or(folder)),
            "e" if saved.is_running => self.say("Still recording", cx),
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
            return self.say("Cannot be played", cx);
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

    fn click_on_library(&mut self, place: usize, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Page::Recordings(page)) = &mut self.page {
            page.row = place;
        }
        if event.click_count() == 2 {
            self.press_on_library("Enter", window, cx);
        }
        cx.notify();
    }

    fn still_of(&self, saved: &Saved, width: f32, height: f32, look: &Look, cx: &gpui::App) -> Div {
        let image = cx.global::<Images>().0.get(&still_name(&saved.folder));
        let still = div().flex_none().w(px(width)).h(px(height)).bg(look.void).rounded(look.radius).overflow_hidden();
        still.children(image.map(|image| img(image.clone()).size_full().object_fit(ObjectFit::Cover)))
    }

    pub(super) fn library_page(&self, page: &LibraryPage, width: f32, look: &Look, cx: &mut Context<Self>) -> Div {
        let is_narrow = width < NARROW;
        let shown = page.shown();
        let recordings = shown.iter().filter(|(saved, _)| !is_clip(saved)).count();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (place, (saved, about)) in shown.iter().take(recordings).enumerate() {
            let info = self.info_of(&saved.name);
            let title = info.map_or(saved.name.clone().into(), |info| info.name.clone());
            // The library counts the room that a running one has booked.
            let running = self.desk.figures(&saved.name).filter(|_| saved.is_running);
            let taken = running.map_or(saved.size, |figures| figures.bytes as u64);
            let state = match saved {
                Saved { is_running: true, .. } => {
                    Some(div().flex().items_center().gap(px(7.0)).child(dot(look)).child("recording"))
                }
                Saved { is_kept: true, .. } => Some(div().text_color(look.current).child("kept")),
                _ => None,
            };
            let facts = div()
                .flex()
                .items_center()
                .gap(px(16.0))
                .text_color(look.dim)
                .child(name(title, look).text_color(look.text))
                .child(when(saved))
                .children((!is_narrow).then(|| duration(saved.seconds)))
                .children(state);
            let texts = div().flex_1().min_w_0().child(facts);
            let texts = texts.child(div().truncate().text_color(look.dim).child(about.title.clone()));
            let row = div()
                .id(("recording", place))
                .flex()
                .items_center()
                .gap(px(16.0))
                .h(px(76.0))
                .px(px(28.0))
                .cursor_pointer()
                .child(self.still_of(saved, 107.0, 60.0, look, cx))
                .child(texts)
                .child(div().flex_none().child(size(taken)))
                .on_click(cx.listener(move |app, event, window, cx| app.click_on_library(place, event, window, cx)));
            let row = if place == page.row { row.bg(look.picked) } else { row.hover(|row| row.bg(look.stripe)) };
            rows.push(row.into_any_element());
        }
        if shown.len() > recordings {
            let clips = shown.iter().enumerate().skip(recordings).map(|(place, (saved, _))| {
                let channel = saved.name.strip_suffix(CLIP).unwrap_or(&saved.name).to_owned();
                let facts = format!("{:.0} s, {}, {}", saved.seconds, size(saved.size), when(saved));
                let clip = div()
                    .id(("clip", place))
                    .w(px(194.0))
                    .p(px(8.0))
                    .rounded(look.radius)
                    .cursor_pointer()
                    .child(self.still_of(saved, 178.0, 100.0, look, cx))
                    .child(name(channel, look).mt(px(6.0)))
                    .child(div().truncate().text_color(look.dim).child(facts))
                    .on_click(
                        cx.listener(move |app, event, window, cx| app.click_on_library(place, event, window, cx)),
                    );
                if place == page.row { clip.bg(look.picked) } else { clip.hover(|clip| clip.bg(look.stripe)) }
            });
            let clips = div().flex().flex_wrap().px(px(20.0)).pb(px(16.0)).children(clips.collect::<Vec<_>>());
            rows.push(heading("Clips", 18.0, look).px(px(28.0)).pt(px(20.0)).pb(px(8.0)).into_any_element());
            rows.push(clips.into_any_element());
        }
        if shown.is_empty() {
            let text = if page.found.is_some() { "Nothing found" } else { "No recordings" };
            rows.push(div().px(px(28.0)).py(px(16.0)).text_color(look.dim).child(text).into_any_element());
        }
        let list = div().id("recordings").flex_1().min_h_0().overflow_y_scroll().track_scroll(&page.scroll);
        let keys = [
            ("Enter", "play"),
            ("m", "keep"),
            ("d", "delete"),
            ("u", "restore"),
            ("e", "MP4"),
            ("y", "copy path"),
            ("o", "files"),
            ("/", "search"),
        ];
        let keys = keys.map(|(typed, does)| {
            let entry = tip(typed, does, look).id(typed).cursor_pointer().hover(|entry| entry.text_color(look.text));
            entry
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.press_on_library(typed, window, cx);
                    cx.notify();
                }))
                .into_any_element()
        });
        let room = self.desk.room.map(|room| self.room_for_recordings(page, room, look, cx));
        let page = div().size_full().flex().flex_col().children(room).child(list.children(rows));
        page.child(tips(keys, look).px(px(28.0)))
    }

    /// How much room recordings take and have.
    fn room_for_recordings(&self, page: &LibraryPage, room: Room, look: &Look, cx: &mut Context<Self>) -> Div {
        let rules = rules(&self.setup.settings);
        let gigabytes = |bytes: u64| format!("{:.0} GB", bytes as f64 / 1e9);
        let kept: u64 = page.all.iter().filter(|(saved, _)| saved.is_kept).map(|(saved, _)| saved.size).sum();
        let others = room.used.saturating_sub(kept);
        let whole = rules.limit.max(room.used).max(1) as f32;
        let part = |bytes: u64, color| div().h_full().w(relative(bytes as f32 / whole)).bg(color);
        let bar = div().h(px(12.0)).w_full().flex().bg(look.picked).rounded(look.radius).overflow_hidden();
        let bar = bar.child(part(kept, look.current)).child(part(others, look.faint));
        let left = self.seconds_left().unwrap_or(0.0);
        let facts = [
            format!("{} of {}", size(room.used), gigabytes(rules.limit)),
            format!("{} h {} min left", (left / 3600.0) as u64, (left / 60.0) as u64 % 60),
            format!("{} free on disk", gigabytes(room.free)),
        ];
        let entry = |color, text: String| {
            div().flex().items_center().gap(px(7.0)).child(div().size(px(10.0)).bg(color)).child(text)
        };
        let legend = div().flex().gap(px(22.0)).text_color(look.dim);
        let legend = legend.child(entry(look.current, format!("kept, {}", size(kept))));
        let legend = legend.child(entry(look.faint, format!("not kept, {}", size(others))));
        let search = match &page.found {
            _ if matches!(self.ask, Some(Ask::Recordings)) => self.text(),
            Some((wanted, _)) => div().child(wanted.clone()),
            None => div().text_color(look.faint).child("search"),
        };
        let search = field(look)
            .id("search-recordings")
            .flex()
            .items_center()
            .gap(px(7.0))
            .w(px(220.0))
            .cursor_pointer()
            .child(key("/", look))
            .child(search)
            .on_click(cx.listener(|app, _, window, cx| app.press_on_library("/", window, cx)));
        let title = div().flex().items_center().justify_between().gap(px(16.0));
        let title = title.child(heading("Recordings", 22.0, look)).child(search);
        let beyond = (room.used > rules.limit).then(|| {
            let count = page.beyond.len();
            let delete = (count > 0).then(|| {
                let delete = choice(format!("Delete the oldest {count}"), true, look).id("delete-oldest");
                delete.on_click(cx.listener(|app, _, window, cx| app.press_on_library("X", window, cx)))
            });
            let notice = div().flex().items_center().justify_between().gap(px(16.0)).px(px(14.0)).py(px(9.0));
            let notice = notice.bg(look.alert_fill).border_l(px(3.0)).border_color(look.alert);
            notice.child(name("Over the limit, recording is off", look)).children(delete)
        });
        div()
            .flex_none()
            .px(px(28.0))
            .pt(px(24.0))
            .pb(px(16.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(title)
            .child(div().flex().flex_wrap().gap_x(px(22.0)).text_color(look.dim).children(facts))
            .child(bar)
            .child(legend)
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
