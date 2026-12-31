//! The page with all recordings, and playing one.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use chrono::{DateTime, Local, NaiveDate};
use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, Div, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Pixels, SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px, relative,
};
use gpui_component::scroll::ScrollableElement;
use recorder::{Library, Playing, Room, Saved};

use super::elements::{action, card, choice, heading, name, recording_dot, search_field, tips};
use super::recording::CLIP;
use super::{App, Ask, Page, rules};
use crate::channel::Channel;
use crate::icons::{Icon, icon};
use crate::info::{duration, size};
use crate::moment::Moment;
use crate::mp4;
use crate::record::State;
use crate::room::{Images, kept_messages};
use crate::saved::{About, Next, SavedChat, mentions, read_about, read_chat};
use crate::still::still;
use crate::theme::Theme;

/// The width below which rows leave out the length.
const NARROW: f32 = 560.0;

/// The width of a clip with its edges.
const CLIP_WIDTH: f32 = 194.0;

/// The room on each side of the clips.
const BESIDE_CLIPS: f32 = 20.0;

/// The height of a window below which the list needs the room of the bar above it.
const LOW: f32 = 480.0;

/// How strongly a deleted recording shows.
const DELETED_OPACITY: f32 = 0.55;

/// Time between two looks at a recording that plays while it still runs.
const FOLLOW_INTERVAL: Duration = Duration::from_secs(3);

/// The page with all recordings.
#[derive(Default)]
pub struct LibraryPage {
    /// The recordings, and after them the clips. Deleted ones show for as long as they are on the disk.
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
    /// The name of the channel on Twitch.
    pub login: SharedString,
    /// What it is of: the name of the channel as it writes it, and whether this is a clip.
    pub channel: SharedString,
    /// What the channel said about it.
    pub about: About,
    /// When it was recorded.
    pub started: SharedString,
    chat: SavedChat,
    _playing: Playing,
}

impl LibraryPage {
    /// Everything, or what was found.
    fn shown(&self) -> Vec<&(Saved, About)> {
        let is_found = |folder: &PathBuf| self.found.as_ref().is_none_or(|(_, found)| found.contains(folder));
        self.all.iter().filter(|(saved, _)| is_found(&saved.folder)).collect()
    }

    /// The channels that the recordings are of.
    pub fn channels(&self) -> impl Iterator<Item = String> {
        self.all.iter().map(|(saved, _)| channel_of(saved).to_owned())
    }

    /// The titles of all recordings.
    pub fn titles(&self) -> impl Iterator<Item = &SharedString> {
        self.all.iter().map(|(_, about)| &about.title)
    }

    /// The names of the stills among all images.
    pub fn stills(&self) -> Vec<SharedString> {
        self.stills.iter().map(|folder| still_name(folder)).collect()
    }

    fn picked(&self) -> Option<&(Saved, About)> {
        self.shown().get(self.row).copied()
    }

    /// The rows of the page, by the places of what stands in them. Each recording has one, and clips share theirs.
    fn rows(&self, width: Pixels, theme: &Theme) -> Vec<Range<usize>> {
        let shown = self.shown();
        let clips = shown.iter().filter(|(saved, _)| is_clip(saved)).count();
        let room = width - theme.scaled(2.0 * BESIDE_CLIPS);
        let fitting = (room / theme.scaled(CLIP_WIDTH)).max(1.0) as usize;
        let recordings = shown.len() - clips;
        let clips = (recordings..shown.len()).step_by(fitting).map(|first| first..shown.len().min(first + fitting));
        (0..recordings).map(|place| place..place + 1).chain(clips).collect()
    }

    /// Moves the cursor down by this many rows, or up.
    fn move_by(&mut self, count: isize, rows: &[Range<usize>]) {
        let Some(row) = rows.iter().position(|row| row.contains(&self.row)) else { return };
        let next = &rows[row.saturating_add_signed(count).min(rows.len() - 1)];
        self.row = (next.start + self.row - rows[row].start).min(next.end - 1);
    }
}

/// The bytes that recordings take, by what becomes of them.
#[derive(Debug, Default, PartialEq, Eq)]
struct Shares {
    /// Those that stay until somebody deletes them.
    kept: u64,
    /// Those that are deleted, and still on the disk.
    deleted: u64,
}

impl Shares {
    /// Counts `all` recordings. A running one has booked more than the bytes that are `written`.
    fn of<'a>(all: impl Iterator<Item = &'a Saved>, written: impl Fn(&Saved) -> u64) -> Self {
        all.fold(Self::default(), |shares, saved| match saved {
            Saved { is_discarded: true, .. } => Self { deleted: shares.deleted + written(saved), ..shares },
            Saved { is_kept: true, .. } => Self { kept: shares.kept + written(saved), ..shares },
            _ => shares,
        })
    }
}

fn is_clip(saved: &Saved) -> bool {
    saved.name.ends_with(CLIP)
}

/// The name on Twitch of the channel that a recording or a clip is of.
fn channel_of(saved: &Saved) -> &str {
    saved.name.strip_suffix(CLIP).unwrap_or(&saved.name)
}

/// What the still of a recording is called among all images.
fn still_name(folder: &Path) -> SharedString {
    folder.display().to_string().into()
}

/// The day and time of a recording in a sentence of its own.
fn when(saved: &Saved) -> String {
    let started = DateTime::<Local>::from(saved.started);
    let is_today = started.date_naive() == Local::now().date_naive();
    started.format(if is_today { "Today, %H:%M" } else { "%A %-d %B, %H:%M" }).to_string()
}

/// The same where there is little room.
fn briefly_when(saved: &Saved) -> String {
    DateTime::<Local>::from(saved.started).format("%-d %b, %H:%M").to_string()
}

/// A day in as few words as say which one it is.
fn day_since(day: NaiveDate, today: NaiveDate) -> String {
    let form = match (today - day).num_days() {
        0 => return "today".to_owned(),
        1..7 => "%A",
        _ => "%-d %B",
    };
    day.format(form).to_string()
}

/// A day and time as people write it.
fn day(saved: &Saved) -> String {
    DateTime::<Local>::from(saved.started).format("%-d %b %H:%M").to_string()
}

impl App {
    /// Shows the page with all recordings, or closes it.
    pub(super) fn show_library(&mut self, cx: &mut Context<Self>) {
        if matches!(self.page, Some(Page::Recordings(_))) {
            return self.close_page(cx);
        }
        if let Err(error) = self.library() {
            return self.refuse(format!("{error:#}"), cx);
        }
        self.page = Some(Page::Recordings(Box::default()));
        self.look_at_library(cx);
    }

    /// Closes the page that is open. What was deleted on it is gone then.
    pub(super) fn close_page(&mut self, cx: &mut Context<Self>) {
        if let Some(Page::Recordings(page)) = self.page.take()
            && (!page.deleted.is_empty() || page.all.iter().any(|(saved, _)| saved.is_discarded))
        {
            self.delete_for_good(cx);
        }
        cx.notify();
    }

    /// Deletes what was marked as deleted, unless the page is open that can bring it back.
    pub(super) fn delete_for_good(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.page, Some(Page::Recordings(_))) {
            self.change_library(cx, |library| library.delete_discarded());
        }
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
            let read = async move {
                let all = library.saved()?.into_iter().map(|saved| {
                    let about = read_about(&saved.folder);
                    (saved, about)
                });
                let mut all: Vec<_> = all.collect();
                all.sort_by_key(|(saved, _)| is_clip(saved));
                std::io::Result::Ok((all, library.beyond_limit()?, library.room_left()?))
            };
            let seen = cx.background_executor().spawn(read).await;
            let _ = app.update(cx, |app, cx| {
                match (seen, &mut app.page) {
                    (Ok((all, beyond, room)), Some(Page::Recordings(page))) => {
                        (page.all, page.beyond) = (all, beyond);
                        page.row = page.row.min(page.shown().len().saturating_sub(1));
                        app.desk.room = Some(room);
                        if let Some(Page::Recordings(page)) = &app.page {
                            page.titles().for_each(|title| app.fetch_emoji_in(title));
                        }
                        app.make_stills(cx);
                        app.look_at_channels();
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
        let rows = page.rows(self.size.width, cx.global());
        let last = page.shown().len().saturating_sub(1);
        let picked = page.picked().map(|(saved, _)| saved.clone());
        let is_deleting = std::mem::take(&mut page.is_deleting);
        match key {
            "j" | "Down" => page.move_by(1, &rows),
            "k" | "Up" => page.move_by(-1, &rows),
            "l" | "Right" => page.row = (page.row + 1).min(last),
            "h" | "Left" => page.row = page.row.saturating_sub(1),
            "Ctrl-d" => page.move_by(10, &rows),
            "Ctrl-u" => page.move_by(-10, &rows),
            "g" | "Home" => page.row = 0,
            "G" | "End" => page.row = last,
            "/" => return self.ask(Ask::Recordings, SharedString::default(), window, cx),
            "u" => {
                let picked = picked.filter(|saved| saved.is_discarded).map(|saved| saved.folder);
                match picked.or_else(|| page.deleted.last().cloned()) {
                    Some(folder) => {
                        page.deleted.retain(|deleted| *deleted != folder);
                        self.change_library(cx, move |library| library.restore(&folder));
                    }
                    None => self.refuse("Nothing to restore", cx),
                }
            }
            "D" => {
                page.deleted.clear();
                self.change_library(cx, Library::delete_discarded);
            }
            "X" if !page.beyond.is_empty() => {
                let named = page.beyond.clone();
                self.change_library(cx, move |library| library.trim(&named));
            }
            _ => {
                let Some(saved) = picked else { return };
                return self.do_with_recording(key, is_deleting, saved, window, cx);
            }
        }
        if let Some(Page::Recordings(page)) = &self.page
            && let Some(row) = rows.iter().position(|row| row.contains(&page.row))
        {
            // The clips have a heading.
            page.scroll.scroll_to_item(row + usize::from(page.picked().is_some_and(|(saved, _)| is_clip(saved))));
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
            _ if saved.is_discarded => self.refuse("Deleted", cx),
            "Enter" => self.play(&saved, window, cx),
            "m" if saved.is_kept => self.change_library(cx, move |library| library.release(&folder)),
            "m" => self.change_library(cx, move |library| library.keep(&folder)),
            "s" if saved.is_running => {
                self.stop_recording(&saved.name, cx);
                self.look_at_library(cx);
            }
            "d" if !is_deleting => {
                if let Some(Page::Recordings(page)) = &mut self.page {
                    page.is_deleting = true;
                }
                self.say(if saved.is_running { "Press d again to stop and delete" } else { "Press d again" }, cx);
            }
            "d" => {
                if saved.is_running {
                    self.stop_recording(&saved.name, cx);
                }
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
            "e" if saved.is_running => self.refuse("Still recording", cx),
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
            Err(error) => return self.refuse(format!("{error:#}"), cx),
        };
        let pieces = library.pieces::<Moment>(&saved.folder).unwrap_or_default();
        if pieces.is_empty() {
            return self.refuse("Cannot be played", cx);
        }
        let name: SharedString = saved.folder.file_name().unwrap_or_default().to_string_lossy().into_owned().into();
        self.close_page(cx);
        if let Some(place) = self.tabs.iter().position(|tab| tab.name == name) {
            return self.watch(place, window, cx);
        }
        let login = channel_of(saved);
        let replay = Replay {
            login: login.to_owned().into(),
            channel: format!("{}{}", self.display_name(login), if is_clip(saved) { CLIP } else { "" }).into(),
            about: read_about(&saved.folder),
            started: day(saved).into(),
            chat: SavedChat::default(),
            _playing: library.play(&saved.folder),
        };
        let place = self.tabs.len();
        self.add_tab(place, Channel::saved(&name, pieces, &self.past), Some(replay), cx);
        self.watch(place, window, cx);
        self.follow_recording(name, saved.clone(), library, cx);
    }

    /// Reads the chat of a recording, and what is new while it still runs.
    fn follow_recording(&self, name: SharedString, saved: Saved, library: Arc<Library>, cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            loop {
                let runs = app.read_with(cx, |app, _| saved.is_running && app.desk.records(&saved.name));
                let (library, folder) = (library.clone(), saved.folder.clone());
                let read = async move { (library.pieces::<Moment>(&folder), read_chat(&folder)) };
                let (pieces, lines) = cx.background_executor().spawn(read).await;
                let is_open = app.update(cx, |app, _| {
                    let Some(tab) = app.tabs.iter_mut().find(|tab| tab.name == name) else { return false };
                    if let (Some(screen), Ok(pieces)) = (&tab.screen, pieces) {
                        screen.grow(pieces);
                    }
                    tab.replay.iter_mut().for_each(|replay| replay.chat.grow(lines.clone()));
                    true
                });
                if !runs.unwrap_or(false) || !is_open.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(FOLLOW_INTERVAL).await;
            }
        })
        .detach();
    }

    /// Lets the chat of recordings follow their pictures.
    pub(super) fn move_saved_chat(&mut self, cx: &mut Context<Self>) {
        let kept = kept_messages(cx);
        let own_name = self.account.as_ref().map(|account| account.login.as_str());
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
                line.verdict = self.setup.filters.verdict(line, &replay.login, own_name);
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

    fn still_of(&self, saved: &Saved, width: f32, height: f32, theme: &Theme, cx: &gpui::App) -> Div {
        let image = cx.global::<Images>().0.get(&still_name(&saved.folder));
        let still = div()
            .flex_none()
            .w(theme.scaled(width))
            .h(theme.scaled(height))
            .bg(theme.void)
            .rounded(theme.radius)
            .overflow_hidden();
        still.children(image.map(|image| img(image.clone()).size_full().object_fit(ObjectFit::Cover)))
    }

    pub(super) fn library_page(&self, page: &LibraryPage, width: f32, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_narrow = px(width) < theme.scaled(NARROW);
        let still_width = if is_narrow { 71.0 } else { 107.0 };
        let shown = page.shown();
        let recordings = shown.iter().filter(|(saved, _)| !is_clip(saved)).count();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (place, (saved, about)) in shown.iter().take(recordings).enumerate() {
            let title = self.display_name(&saved.name);
            // The library counts the room that a running one has booked.
            let running = self.desk.figures(&saved.name).filter(|_| saved.is_running);
            let taken = self.written(saved);
            let state = (saved.is_running && !saved.is_discarded).then(|| {
                // Its last bytes are being written if the desk no longer has it.
                let state = running.map_or(State::Ended, |figures| figures.state);
                let state = div().child(recording_dot(state, theme)).child(state.label());
                state.flex().items_center().gap(theme.scaled(7.0))
            });
            let fate = fate(saved, theme);
            let started = || {
                let started = if is_narrow { briefly_when(saved) } else { when(saved) };
                div().child(started).debug_selector(|| "when".to_owned())
            };
            let facts = div()
                .flex()
                .items_center()
                .gap(theme.scaled(16.0))
                .text_color(theme.dim)
                .child(name(title, theme).min_w_0().truncate().text_color(theme.text))
                .children((!is_narrow).then(|| started().flex_none()))
                .children((!is_narrow).then(|| div().flex_none().child(duration(saved.seconds))))
                .children(state.map(|state| state.flex_none()))
                .children(fate);
            let texts = div().flex_1().min_w_0().child(facts);
            let texts = texts.children(is_narrow.then(|| started().truncate().text_color(theme.dim)));
            let texts = texts.child(self.stream_title(&about.title, cx).text_color(theme.dim));
            let row = div()
                .id(("recording", place))
                .flex()
                .items_center()
                .gap(theme.scaled(16.0))
                .h(theme.scaled(82.0))
                .mx(theme.scaled(28.0))
                .mb(theme.scaled(8.0))
                .px(theme.scaled(11.0))
                .border_1()
                .rounded(theme.radius)
                .cursor_pointer()
                .child(self.still_of(saved, still_width, still_width * 9.0 / 16.0, theme, cx))
                .child(texts)
                .child(div().flex_none().child(size(taken)).debug_selector(|| "size".to_owned()))
                .on_click(cx.listener(move |app, event, window, cx| app.click_on_library(place, event, window, cx)));
            let row = match place == page.row {
                true => row.bg(theme.picked).border_color(theme.current).debug_selector(|| "picked".to_owned()),
                false => row.bg(theme.raised).border_color(theme.edge).hover(|row| row.bg(theme.picked)),
            };
            let row = if saved.is_discarded { row.opacity(DELETED_OPACITY) } else { row };
            rows.push(row.into_any_element());
        }
        if shown.len() > recordings {
            let clip = |place: usize| {
                let saved = &shown[place].0;
                let channel = self.display_name(channel_of(saved));
                let day = day_since(DateTime::<Local>::from(saved.started).date_naive(), Local::now().date_naive());
                let facts = format!("{:.0} s, {}, {day}", saved.seconds, size(saved.size));
                let clip = div()
                    .id(("clip", place))
                    .w(theme.scaled(CLIP_WIDTH))
                    .p(theme.scaled(8.0))
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .child(self.still_of(saved, 178.0, 100.0, theme, cx))
                    .child(
                        div()
                            .mt(theme.scaled(6.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(name(channel, theme).min_w_0().truncate())
                            .children(fate(saved, theme)),
                    )
                    .child(div().truncate().text_color(theme.dim).child(facts))
                    .on_click(
                        cx.listener(move |app, event, window, cx| app.click_on_library(place, event, window, cx)),
                    );
                let clip = if saved.is_discarded { clip.opacity(DELETED_OPACITY) } else { clip };
                if place == page.row {
                    clip.bg(theme.picked).debug_selector(|| "picked".to_owned())
                } else {
                    clip.hover(|clip| clip.bg(theme.stripe))
                }
            };
            let clips = page.rows(px(width), theme).into_iter().skip(recordings);
            let clips: Vec<_> = clips.map(|row| row.map(clip).collect::<Vec<_>>()).collect();
            rows.push(
                heading("Clips", 18.0, theme)
                    .px(theme.scaled(28.0))
                    .pt(theme.scaled(20.0))
                    .pb(theme.scaled(8.0))
                    .into_any_element(),
            );
            let beside_each_other = |row| div().flex().px(theme.scaled(BESIDE_CLIPS)).children(row).into_any_element();
            rows.extend(clips.into_iter().map(beside_each_other));
        }
        if shown.is_empty() {
            let text = if page.found.is_some() { "Nothing found" } else { "No recordings" };
            rows.push(
                div()
                    .px(theme.scaled(28.0))
                    .py(theme.scaled(16.0))
                    .text_color(theme.dim)
                    .child(text)
                    .into_any_element(),
            );
        }
        let list = div().id("recordings").size_full().overflow_y_scroll().track_scroll(&page.scroll);
        let list = list.pb(theme.scaled(16.0)).children(rows);
        let list = div().relative().flex_1().min_h_0().child(list).vertical_scrollbar(&page.scroll);
        let keys = page.picked().map(|(saved, _)| keys_for(saved)).unwrap_or_default();
        let keys = keys.into_iter().map(|(sign, typed, does)| {
            action(sign, typed, does, theme)
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.press_on_library(typed, window, cx);
                    cx.notify();
                }))
                .into_any_element()
        });
        let keys = tips(keys, theme).px(theme.scaled(28.0));
        let room = self.desk.room.map(|room| self.room_for_recordings(page, room, is_narrow, theme, cx));
        let page = div().size_full().flex().flex_col().children(room).child(list);
        page.child(keys)
    }

    /// The bytes of a recording without the room that a running one has booked ahead.
    fn written(&self, saved: &Saved) -> u64 {
        let figures = self.desk.figures(&saved.name).filter(|_| saved.is_running);
        figures.map_or(saved.size, |figures| figures.bytes as u64)
    }

    /// How much room recordings take and have.
    fn room_for_recordings(
        &self,
        page: &LibraryPage,
        room: Room,
        is_narrow: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let rules = rules(&self.setup.settings);
        let gigabytes = |bytes: u64| format!("{:.0} GB", bytes as f64 / 1e9);
        let booked = page.all.iter().map(|(saved, _)| saved.size.saturating_sub(self.written(saved)));
        let used = room.used.saturating_sub(booked.sum());
        let Shares { kept, deleted } = Shares::of(page.all.iter().map(|(saved, _)| saved), |saved| self.written(saved));
        let others = used.saturating_sub(kept + deleted);
        let whole = rules.limit.max(used).max(1) as f32;
        let part = |bytes: u64, color| div().h_full().w(relative(bytes as f32 / whole)).bg(color);
        let bar = div().h(theme.scaled(12.0)).w_full().flex().bg(theme.void).rounded(theme.radius).overflow_hidden();
        let bar =
            bar.child(part(kept, theme.current)).child(part(others, theme.faint)).child(part(deleted, theme.alert));
        let left = self.seconds_left().unwrap_or(0.0);
        let facts = [
            format!("{} of {}", size(used), gigabytes(rules.limit)),
            format!("{} h {} min left", (left / 3600.0) as u64, (left / 60.0) as u64 % 60),
            format!("{} free on disk", gigabytes(room.free)),
        ];
        let entry = |color, text: String| {
            div()
                .flex()
                .items_center()
                .gap(theme.scaled(7.0))
                .child(div().size(theme.scaled(10.0)).bg(color))
                .child(text)
        };
        let legend = div().flex().flex_wrap().gap_x(theme.scaled(22.0)).text_color(theme.dim);
        let legend = legend.child(entry(theme.current, format!("Kept, {}", size(kept))));
        let legend = legend.child(entry(theme.faint, format!("Not kept, {}", size(others))));
        let legend = legend.children((deleted > 0).then(|| {
            let delete = action(Icon::Delete, "D", "Delete now", theme);
            let delete = delete.on_click(cx.listener(|app, _, window, cx| app.press_on_library("D", window, cx)));
            entry(theme.alert, format!("Deleted, {}", size(deleted))).child(delete.ml(theme.scaled(9.0)))
        }));
        let input = matches!(self.ask, Some(Ask::Recordings)).then(|| self.input());
        let wanted = page.found.as_ref().map_or("", |(wanted, _)| wanted);
        let is_asked = input.is_some();
        let search = search_field(input, wanted, theme);
        let search = if is_asked { self.left_by_a_click(search, cx) } else { search };
        let search = search
            .id("search-recordings")
            .on_click(cx.listener(|app, _, window, cx| app.press_on_library("/", window, cx)));
        let is_low = self.size.height < theme.scaled(LOW);
        let facts = facts.map(|fact| div().flex_none().child(fact));
        let facts = div().flex().flex_wrap().children(facts);
        let facts = facts.gap_x(theme.scaled(22.0)).text_color(theme.dim);
        // What does not fit goes to a second line, which does not show then.
        let facts = if is_low { facts.h(theme.line_height).overflow_hidden() } else { facts };
        let search = search.debug_selector(|| "search".to_owned());
        let facts = if is_narrow {
            div().flex().flex_col().gap(theme.scaled(8.0)).child(facts).child(search.w_full())
        } else {
            let facts = div().flex().items_center().justify_between().gap(theme.scaled(16.0)).child(facts);
            facts.child(search.flex_none())
        };
        // Deleted ones make room by themselves.
        let beyond = (room.used.saturating_sub(deleted) > rules.limit).then(|| {
            let count = page.beyond.len();
            let delete = (count > 0).then(|| {
                let delete = choice(format!("Delete the oldest {count}"), true, theme).id("delete-oldest");
                delete.on_click(cx.listener(|app, _, window, cx| app.press_on_library("X", window, cx)))
            });
            let notice = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(theme.scaled(16.0))
                .px(theme.scaled(14.0))
                .py(theme.scaled(9.0));
            let notice = notice.bg(theme.alert_fill).border_l(px(3.0)).border_color(theme.alert);
            notice.child(name("Over the limit, recording is off", theme)).children(delete)
        });
        let around = theme.scaled(if is_low { 8.0 } else { 16.0 });
        card(theme)
            .flex_none()
            .mx(theme.scaled(28.0))
            .my(around)
            .p(around)
            .flex()
            .flex_col()
            .gap(theme.scaled(8.0))
            .child(facts)
            .children((!is_low).then_some([bar, legend]).into_iter().flatten())
            .children(beyond)
    }
}

/// Whether a recording is kept or deleted.
fn fate(saved: &Saved, theme: &Theme) -> Option<Div> {
    let (color, sign, text) = match saved {
        Saved { is_discarded: true, .. } => (theme.alert, Icon::Delete, "Deleted"),
        Saved { is_kept: true, .. } => (theme.current, Icon::Keep, "Kept"),
        _ => return None,
    };
    let fate = div().flex().flex_none().items_center().gap(theme.scaled(6.0)).text_color(color);
    Some(fate.child(icon(sign, theme.scaled(14.0))).child(text))
}

/// What can be done with a recording, and with which keys.
fn keys_for(saved: &Saved) -> Vec<(Icon, &'static str, &'static str)> {
    if saved.is_discarded {
        return vec![(Icon::Restore, "u", "Restore")];
    }
    let stop = saved.is_running.then_some((Icon::Stop, "s", "Stop"));
    let keep = if saved.is_kept { "Don't keep" } else { "Keep" };
    let keys = [
        (Icon::Play, "Enter", "Play"),
        (Icon::Keep, "m", keep),
        (Icon::Delete, "d", "Delete"),
        (Icon::VideoFile, "e", "Export"),
        (Icon::Copy, "y", "Copy path"),
        (Icon::Folder, "o", "Files"),
    ];
    stop.into_iter().chain(keys).collect()
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use chrono::Days;
    use gpui::{Point, TestAppContext};
    use recorder::Rules;

    use super::*;
    use crate::app::trial::Trial;
    use crate::chat::Line;
    use crate::filter::Verdict;
    use crate::record::RATE;
    use crate::saved::{CHAT, chat_line};

    /// Makes recordings with these names.
    fn record(names: &[&str], trial: &Trial) -> Vec<Saved> {
        let rules = Rules { floor: 0, ..Rules::default() };
        let library = Library::open(&trial.folder.join("recordings"), rules).expect("a library");
        for name in names {
            let mut recording = library.record(name, RATE);
            let video = include_bytes!("../../tests/files/stage/ferry/three-keyframes.ts");
            let start = Moment::now();
            recording.write(video, start.0, 6.0).expect("a disk");
            let line = Line { sent: start.0 / 1000, text: "hello".to_owned(), ..Line::default() };
            recording.write_note(CHAT, chat_line(&line).as_bytes()).expect("a disk");
        }
        library.saved().expect("recordings")
    }

    #[gpui::test]
    fn each_clip_plays_in_a_tab_of_its_channel(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        for clip in record(&["ferry clip"; 2], &trial) {
            trial.app(|app, window, cx| app.play(&clip, window, cx));
        }
        let channels: Vec<_> =
            trial.app(|app, _, _| app.tabs.iter().map(|tab| tab.channel_name().to_string()).collect());
        assert_eq!(channels, ["ferry"; 2]);
        assert_eq!(trial.app(|app, _, _| app.choices(&crate::settings::ALWAYS)), ["ferry"]);
    }

    #[gpui::test]
    fn a_filter_for_a_channel_counts_in_its_recordings(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        trial.app(|app, _, cx| app.add_filter("hide word hello in=ferry", cx));
        let recordings = record(&["ferry"], &trial);
        trial.app(|app, window, cx| app.play(&recordings[0], window, cx));
        for _ in 0..3 {
            trial.pass(Duration::from_millis(100));
        }
        let said = |trial: &mut Trial| {
            trial.app(|app, _, cx| {
                let room = app.tabs[0].room.read(cx);
                room.between(0, i64::MAX).map(|line| line.verdict).collect::<Vec<_>>()
            })
        };
        assert_eq!(said(&mut trial), [Verdict::Hide]);
        trial.app(|app, _, cx| app.judge_again(cx));
        assert_eq!(said(&mut trial), [Verdict::Hide]);
    }

    #[gpui::test]
    fn the_cursor_moves_among_clips_as_the_keys_say(cx: &mut TestAppContext) {
        fn picked_after(keys: &str, trial: &mut Trial) -> Point<Pixels> {
            trial.press(keys);
            trial.pass(Duration::from_millis(50));
            let list = trial.app(|app, _, _| match &app.page {
                Some(Page::Recordings(page)) => page.scroll.bounds(),
                _ => panic!("no list"),
            });
            let picked = trial.cx.debug_bounds("picked").expect("a row with the cursor");
            assert!(list.top() <= picked.top() && picked.bottom() <= list.bottom(), "{keys}: {picked:?} in {list:?}");
            picked.origin
        }

        let mut trial = Trial::start("", &[], cx);
        record(&["ferry", "ferry clip"].repeat(40).as_slice()[39..], &trial);
        trial.app(|app, _, cx| app.show_library(cx));
        picked_after("g", &mut trial);
        let last = picked_after("G", &mut trial);
        let above = picked_after("Up", &mut trial);
        assert!(above.x == last.x && above.y < last.y, "{above:?} is above {last:?}");
        let beside = picked_after("Right", &mut trial);
        assert!(beside.x > above.x && beside.y == above.y, "{beside:?} is beside {above:?}");

        trial.cx.simulate_resize(gpui::size(px(640.0), px(480.0)));
        trial.pass(Duration::from_millis(50));
        for keys in ["g", "Down", "G", "Up"] {
            picked_after(keys, &mut trial);
        }
    }

    #[gpui::test]
    fn a_recording_with_a_long_name_fits_into_a_narrow_window(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &[], cx);
        record(&["wwwwwwwwwwwwwwwwwwwwwwwww"], &trial);
        trial.app(|app, _, cx| app.show_library(cx));
        for width in [1280.0, 700.0, 560.0, 400.0, 320.0] {
            trial.cx.simulate_resize(gpui::size(px(width), px(640.0)));
            trial.pass(Duration::from_millis(50));
            let mut place = |name| trial.cx.debug_bounds(name).unwrap_or_else(|| panic!("no {name} in {width}"));
            let (when, size, search, picked) = (place("when"), place("size"), place("search"), place("picked"));
            assert!(when.right() <= size.left(), "{when:?} beside {size:?} in {width}");
            assert!(size.right() <= picked.right(), "{size:?} in {picked:?} in {width}");
            assert!(search.right() <= picked.right(), "{search:?} above {picked:?} in {width}");
        }
    }

    #[test]
    fn a_day_of_the_last_week_has_a_name() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 29).expect("a day");
        let names = [0, 1, 6, 7].map(|days| day_since(today - Days::new(days), today));
        assert_eq!(names, ["today", "Monday", "Wednesday", "22 December"]);
    }

    fn saved(size: u64) -> Saved {
        Saved {
            folder: PathBuf::new(),
            name: String::new(),
            started: SystemTime::UNIX_EPOCH,
            seconds: 0.0,
            size,
            is_kept: false,
            is_running: false,
            is_discarded: false,
        }
    }

    #[test]
    fn each_recording_counts_as_what_its_row_says() {
        let all = [
            saved(1),
            Saved { is_kept: true, ..saved(10) },
            Saved { is_kept: true, is_running: true, ..saved(100) },
            Saved { is_kept: true, is_discarded: true, ..saved(1_000) },
            Saved { is_discarded: true, ..saved(10_000) },
        ];
        let written = |saved: &Saved| if saved.is_running { 50 } else { saved.size };
        assert_eq!(Shares::of(all.iter(), written), Shares { kept: 60, deleted: 11_000 });
    }

    #[test]
    fn a_deleted_recording_can_only_come_back() {
        let keys = keys_for(&Saved { is_discarded: true, is_running: true, ..saved(1) });
        assert_eq!(keys.iter().map(|(_, key, _)| *key).collect::<Vec<_>>(), ["u"]);
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(size(82_400_000), "82 MB");
        assert_eq!(size(3_840_000_000), "3.8 GB");
    }
}
