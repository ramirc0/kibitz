//! The line at the bottom: what the keys do now, what plays, and what records.

use gpui::{
    Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, SharedString,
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

/// A part that gives its room away when not all have enough, once those with a higher `turn` have none left.
fn yielding(part: Div, turn: i32) -> Div {
    part.min_w_0().flex_shrink(1e9_f32.powi(turn))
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
            let news = div().truncate().text_color(color).child(text.clone());
            news.debug_selector(|| text.to_string())
        });
        let typed = (!self.typed.is_empty()).then(|| {
            let typed = div().flex_none().font(theme.code_font.clone()).font_weight(FontWeight::SEMIBOLD);
            typed.debug_selector(|| "typed".to_owned()).text_color(theme.alert).child(self.typed.join(" "))
        });
        // The recordings give their room away first, then the facts, what plays, and last the news. While the viewer
        // types a search, that is the last.
        let (first_turn, news_turn) = if self.mode == Mode::Searching { (0, 1) } else { (1, 0) };
        let mut facts = facts.into_iter();
        let first = facts.next().map(|first| yielding(first, first_turn).overflow_hidden());
        let more = yielding(parts_that_fit(theme), 2).children(facts);
        let more = if news.is_none() { more.flex_grow(1.0) } else { more };
        let news = news.map(|news| yielding(news, news_turn).flex_grow(1.0));
        let recordings = yielding(parts_that_fit(theme), 3).justify_end().children(self.recording_facts(theme));
        line = line.children(first).child(more).children(news).children(typed).child(recordings);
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
            let color = self.page_color(&does, theme);
            let page = self.icon_button(sign, theme.scaled(15.0), does, theme, cx).text_color(color);
            page.hover(|page| page.text_color(theme.text))
        }))
    }

    /// The color of the icon that opens a page. While something records, the one of the recordings tells so.
    fn page_color(&self, does: &Command, theme: &Theme) -> Hsla {
        let tells = *does == Command::Recordings && self.desk.running().next().is_some();
        if tells { theme.recording } else { theme.dim }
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
    let text = text.into();
    div().flex_none().debug_selector(|| text.to_string()).child(text.clone())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{TestAppContext, px, size};

    use crate::app::trial::Trial;
    use crate::keys::Command;
    use crate::theme::Theme;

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
    fn what_is_typed_and_what_the_app_says_have_room(cx: &mut TestAppContext) {
        let channels = ["averyveryverylongloginxyz", "ferry"];
        let mut trial = Trial::start("keys.preset \"vim\"", &channels, cx);
        let mut cut = Vec::new();
        for change in [None, Some(Command::SecondPicture), Some(Command::Record)] {
            trial.app(|app, window, cx| change.iter().for_each(|does| app.do_now(does.clone(), window, cx)));
            for width in [1600.0, 1280.0, 960.0, 640.0, 500.0, 400.0, 360.0] {
                trial.cx.simulate_resize(size(px(width), px(700.0)));
                trial.pass(Duration::from_millis(20));
                trial.app(|app, _, cx| app.say("Copied", cx));
                trial.press("g");
                let mut bounds = |part| trial.cx.debug_bounds(part).unwrap_or_else(|| panic!("{part} in {width}"));
                let (name, note, typed) = (bounds("name 0"), bounds("Copied"), bounds("typed"));
                let (icon, settings) = (bounds("recordings"), bounds("settings"));
                let parts = [name.right(), note.left(), note.right(), typed.left(), typed.right(), icon.left()];
                if !parts.is_sorted() || note.size.width < px(57.0) || settings.right() > px(width) {
                    cut.push(format!("{width} after {change:?}: {parts:?}"));
                }
                trial.press("Escape");
            }
        }
        assert!(cut.is_empty(), "{cut:#?}");
    }

    #[gpui::test]
    fn a_recording_pushes_no_fact_out_of_the_line(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry", "averyveryverylongloginxyz"], cx);
        trial.app(|app, window, cx| app.do_now(Command::SecondPicture, window, cx));
        let widths_with_the_fact = |trial: &mut Trial| -> Vec<u16> {
            let widths = (360..1400).step_by(20).filter(|width| {
                trial.cx.simulate_resize(size(px((*width).into()), px(700.0)));
                trial.pass(Duration::from_millis(20));
                trial.cx.debug_bounds("Sound from ferry").expect("a fact").bottom() <= px(700.0)
            });
            widths.collect()
        };
        let before = widths_with_the_fact(&mut trial);
        assert!(before.len() > 20 && before[0] > 400, "{before:?}");
        trial.app(|app, _, cx| app.record("averyveryverylongloginxyz", cx).expect("a recording"));
        assert_eq!(widths_with_the_fact(&mut trial), before);
    }

    #[gpui::test]
    fn the_icon_of_the_recordings_tells_that_one_runs(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        let color = |trial: &mut Trial, does| trial.app(|app, _, cx| app.page_color(&does, cx.global::<Theme>()));
        let quiet = color(&mut trial, Command::Recordings);
        trial.app(|app, _, cx| app.record("ferry", cx).expect("a recording"));
        assert_ne!(color(&mut trial, Command::Recordings), quiet);
        assert_eq!(color(&mut trial, Command::Settings), quiet);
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
