//! The line at the bottom: what the keys do now, what plays, and what records.

use gpui::{
    Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};

use super::elements::{quiet_key, recording_dot, typed_text};
use super::{App, Mode, Page};
use crate::hint;
use crate::icons::{Icon, icon};
use crate::info::{duration, size};
use crate::keys::Command;
use crate::theme::{ModeStyle, Theme};

/// The width below which only what matters most has room.
const NARROW: f32 = 1100.0;

fn line_height(theme: &Theme) -> Pixels {
    theme.status_height - theme.scaled(4.0)
}

/// Holds parts of the line. Those without room go to a second line, which does not show.
fn parts_that_fit(theme: &Theme) -> Div {
    let gap = theme.scaled(18.0);
    let parts = div().h(line_height(theme)).ml(-gap).flex().flex_wrap().items_center().gap_x(gap).overflow_hidden();
    // The first part always stays on the first line, so it is an empty one.
    parts.child(div().h_full())
}

impl App {
    /// What the keys do now, in a word.
    fn mode_name(&self) -> &'static str {
        match (self.mode, &self.page) {
            (Mode::Writing, _) => "insert",
            (Mode::Searching, _) => "search",
            (Mode::Picking, _) => "go to",
            (Mode::Commanding, _) => "command",
            (Mode::Asking, _) => "insert",
            (Mode::Normal, Some(Page::Options(_))) => "settings",
            (Mode::Normal, Some(Page::Recordings(_))) => "recordings",
            (Mode::Normal, Some(Page::Help)) => "help",
            (Mode::Normal, _) if self.is_picking_anything() => "pick",
            (Mode::Normal, _) if self.tabs.get(self.watched()).is_some_and(|tab| tab.replay.is_some()) => "playback",
            (Mode::Normal, _) => "normal",
        }
    }

    pub(super) fn status(&self, area: Div, width: f32, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let is_narrow = px(width) < theme.scaled(NARROW);
        let mode = div().h_full().flex().flex_none().items_center().min_w(theme.scaled(96.0)).px(theme.scaled(12.0));
        let mode = match theme.mode {
            ModeStyle::Plain => mode.font_weight(FontWeight::BOLD).text_color(theme.current),
            ModeStyle::Filled => mode.font_weight(FontWeight::BOLD).bg(theme.current).text_color(theme.on_current),
            ModeStyle::Italic => {
                mode.font(theme.name_font.clone()).italic().text_size(theme.scaled(15.0)).text_color(theme.current)
            }
        };
        let name = self.mode_name();
        let name = if theme.mode == ModeStyle::Italic { name.to_owned() } else { name.to_uppercase() };
        let mut line = area
            .occlude()
            .flex()
            .items_center()
            .gap(theme.scaled(18.0))
            .pr(theme.scaled(12.0))
            .bg(theme.bar)
            .border_t_1()
            .border_color(theme.line)
            .text_color(theme.dim)
            .text_size(theme.size)
            .line_height(line_height(theme))
            .child(match (self.mode, &self.page) {
                (Mode::Normal, None) => mode.child(name).into_any_element(),
                _ => self.button("mode", mode.child(name), Command::Normal, cx).into_any_element(),
            });
        let facts = match self.mode {
            Mode::Searching => self.search_facts(theme, cx),
            _ if self.is_searching(cx) => self.search_facts(theme, cx),
            _ => self.playing_facts(is_narrow, theme),
        };
        // A note goes after a moment, and a mistake stays until its file is right.
        let note = self.note.as_ref().map(|(note, _)| (note, theme.text));
        let mistake = self.setup.mistakes.first().map(|mistake| (mistake, theme.alert));
        let news = note.or(mistake).map(|(text, color)| {
            let news = div().min_w_0().truncate().text_color(color).child(text.clone());
            news.debug_selector(|| text.to_string())
        });
        let typed = div()
            .flex_none()
            .font(theme.code_font.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.alert)
            .child(self.typed.join(" "));
        let recordings = parts_that_fit(theme).min_w_0().justify_end().children(self.recording_facts(theme));
        // The first fact keeps its room for the longest, then the recordings.
        let mut facts = facts.into_iter();
        let first = facts.next().map(|first| first.flex_shrink(1.0).min_w_0().overflow_hidden());
        let more = parts_that_fit(theme).flex_none().max_w_full().children(facts);
        let row = || div().flex_1().min_w_0().flex().gap(theme.scaled(18.0));
        let more = row().child(more).children(news);
        line = line.children(first).child(row().child(more).child(typed).child(recordings));
        let free = self.desk.room.filter(|_| !is_narrow);
        line = line.children(free.map(|free| part(format!("{:.0} GB free", free.free as f64 / 1e9))));
        let update = self.next_update_step().title().map(|title| {
            let sign = div().flex_none().text_color(theme.alert).child(icon(Icon::Update, theme.scaled(15.0)));
            let hint = hint::with_key(title, self.key_of(&Command::Update));
            self.button("other-version", sign, Command::Update, cx).tooltip(hint)
        });
        line = line.children(update);
        let pages = [(Icon::Recordings, Command::Recordings), (Icon::Settings, Command::Settings)];
        line.children(pages.map(|(sign, does)| {
            self.icon_button(sign, theme.scaled(15.0), does, theme, cx).hover(|page| page.text_color(theme.text))
        }))
    }

    fn search_facts(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Div> {
        let (place, count) = self.room().map_or((0, 0), |room| room.read(cx).matching());
        let searched = self.room().map_or(SharedString::default(), |room| room.read(cx).searched());
        let code = div().flex_none().flex().items_center().font(theme.code_font.clone()).text_color(theme.text);
        let code = if self.mode == Mode::Searching {
            let typed = typed_text(self.input(), theme.size, line_height(theme)).w(theme.scaled(220.0));
            code.child("/").child(self.left_by_a_click(typed, cx))
        } else {
            code.child(format!("/{searched}"))
        };
        let found = if place > 0 { format!("{place} of {count}") } else { format!("{count} found") };
        let moves = [Command::NextMatch, Command::PreviousMatch].map(|command| quiet_key(self.key_of(&command), theme));
        vec![code, part(found), div().flex_none().flex().gap(theme.scaled(5.0)).children(moves)]
    }

    /// The channel, its quality and how far behind it is.
    fn playing_facts(&self, is_narrow: bool, theme: &Theme) -> Vec<Div> {
        let Some(tab) = self.tabs.get(self.watched()) else { return Vec::new() };
        let label = |index: usize| {
            let name =
                div().min_w_0().truncate().debug_selector(move || format!("name {index}")).text_color(theme.text);
            name.child(format!("{} {}", index + 1, self.tabs[index].title()))
        };
        let second = self.tabs.iter().position(|tab| Some(&tab.name) == self.second.as_ref());
        let mut facts = match (&self.pinned, second) {
            (Some(_), _) if self.watched() != self.current => vec![
                part("Chat").flex().gap(theme.scaled(5.0)).child(label(self.current)),
                part("Video")
                    .flex()
                    .gap(theme.scaled(5.0))
                    .child(label(self.watched()))
                    .child(icon(Icon::Pin, theme.scaled(13.0))),
            ],
            (_, Some(second)) => vec![
                part("")
                    .flex()
                    .gap(theme.scaled(5.0))
                    .child(label(self.watched()))
                    .child(part("with"))
                    .child(label(second)),
                part(format!("Sound from {}", tab.title())),
            ],
            _ => vec![label(self.watched())],
        };
        if let Some(notice) = &self.trouble {
            facts.push(part(notice.text()));
            return facts;
        }
        let Some(screen) = &tab.screen else { return facts };
        if screen.is_saved() {
            facts.extend(screen.place().map(part));
            return facts;
        }
        if let Some(picture) = tab.picture.as_ref().filter(|_| !is_narrow) {
            facts.push(part(picture.facts.quality.clone()));
        }
        let behind = if screen.is_live() {
            format!("{:.0} s behind", screen.behind())
        } else {
            format!("{} behind", duration(screen.behind()))
        };
        facts.push(part(if screen.is_paused() { format!("Paused, {behind}") } else { behind }));
        if self.is_muted {
            facts.push(div().flex_none().child(icon(Icon::Muted, theme.scaled(14.0))));
        }
        if let Some(from) = self.picked_from {
            let seconds = (screen.moment() - from).abs();
            facts.push(part(format!("Clip of {seconds:.0} s")));
        }
        facts
    }

    fn recording_facts(&self, theme: &Theme) -> Vec<Div> {
        let running = self.desk.running().map(|(name, progress)| {
            let recorded = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(theme.scaled(6.0))
                .child(recording_dot(progress.state, theme))
                .child(self.display_name(name));
            recorded.child(size(progress.bytes as u64))
        });
        running.collect()
    }
}

fn part(text: impl Into<SharedString>) -> Div {
    div().flex_none().child(text.into())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{TestAppContext, px, size};

    use crate::app::trial::Trial;
    use crate::keys::Command;

    #[gpui::test]
    fn the_names_of_two_pictures_leave_the_icons_in_sight(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "a_channel_with_a_very_long_name"], cx);
        trial.app(|app, window, cx| app.do_now(Command::SecondPicture, window, cx));
        for width in [1200.0, 800.0, 600.0, 400.0, 300.0] {
            trial.cx.simulate_resize(size(px(width), px(700.0)));
            trial.pass(Duration::from_millis(20));
            let settings = trial.cx.debug_bounds("settings").expect("an icon");
            assert!(settings.right() <= px(width), "{settings:?} in {width}");
        }
    }

    #[gpui::test]
    fn a_long_name_stays_on_one_line(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["averyveryverylongloginxyz", "wwwwwwwwwwwwwwwwwwwwwwwww"], cx);
        for has_second in [false, true] {
            for width in [1200.0, 600.0, 400.0, 300.0] {
                trial.cx.simulate_resize(size(px(width), px(700.0)));
                trial.pass(Duration::from_millis(20));
                let names: &[&'static str] = if has_second { &["name 0", "name 1"] } else { &["name 0"] };
                for name in names {
                    let name = trial.cx.debug_bounds(name).expect("a name");
                    assert!(name.size.height < px(30.0), "{name:?} in {width}");
                    assert!(name.right() <= trial.cx.debug_bounds("settings").expect("an icon").left(), "{name:?}");
                }
            }
            trial.app(|app, window, cx| app.do_now(Command::SecondPicture, window, cx));
        }
    }

    #[gpui::test]
    fn many_recordings_leave_the_icons_in_sight(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, _, cx| {
            for number in 1..=8 {
                assert!(app.record(&format!("channel_{number}"), cx).expect("a recording"));
            }
        });
        for width in [1920.0, 1000.0, 500.0] {
            trial.cx.simulate_resize(size(px(width), px(700.0)));
            trial.pass(Duration::from_millis(20));
            let settings = trial.cx.debug_bounds("settings").expect("an icon");
            assert!(settings.right() <= px(width), "{settings:?} in {width}");
        }
    }

    #[gpui::test]
    fn a_mistake_in_a_file_hides_no_note(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, _, cx| {
            app.setup.mistakes.push("settings.kdl, line 3: no such setting".into());
            app.say("Saved", cx);
        });
        assert!(trial.cx.debug_bounds("Saved").is_some());
        trial.app(|app, _, cx| {
            app.note = None;
            cx.notify();
        });
        assert!(trial.cx.debug_bounds("settings.kdl, line 3: no such setting").is_some());
    }
}
