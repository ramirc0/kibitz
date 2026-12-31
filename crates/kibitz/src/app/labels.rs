//! Labels on everything that can be clicked. Typing one clicks it.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Styled, Window, canvas, div, px,
};

use super::App;
use crate::keys::Command;
use crate::room::Room;
use crate::theme::Theme;

/// The letters of labels, those under the fingers first.
const LETTERS: &str = "asdfghjklweruio";

/// How far a label hangs over the corner of its thing, so that the thing stays readable.
const ASIDE: Pixels = px(6.0);
const ABOVE: Pixels = px(12.0);

/// What a click on something does.
#[derive(Clone, Debug)]
pub enum Target {
    /// It goes to the channel at this place.
    Channel(usize),
    /// It does what a key does.
    Command(Command),
    /// It puts the cursor on the message with this number.
    Message(usize),
    /// It opens an address.
    Link(String),
}

/// Where the things are that can be clicked.
pub type Clickable = Rc<RefCell<Vec<(Bounds<Pixels>, Target)>>>;

/// Notes where its parent is, and what a click on it does.
pub fn clickable(all: &Clickable, target: Target) -> impl IntoElement + use<> {
    let all = all.clone();
    let note = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut gpui::App| {
        let seen = bounds.intersect(&window.content_mask().bounds);
        if !seen.is_empty() {
            all.borrow_mut().push((seen, target));
        }
    };
    canvas(note, |_, (), _, _| ()).absolute().inset_0()
}

/// The labels that show.
pub struct Labels {
    typed: String,
    /// The chat that stands still while they show.
    room: Option<Entity<Room>>,
    targets: Vec<(String, Bounds<Pixels>, Target)>,
}

impl Labels {
    /// Lets the chat move again.
    fn release(self, cx: &mut Context<App>) {
        if let Some(room) = self.room {
            room.update(cx, |room, cx| {
                room.release();
                cx.notify();
            });
        }
    }
}

/// As many labels as there are things. No label is the start of another one.
fn names(count: usize) -> Vec<String> {
    let letters = || LETTERS.chars();
    if count <= LETTERS.len() {
        return letters().take(count).map(String::from).collect();
    }
    letters().flat_map(|first| letters().map(move |second| format!("{first}{second}"))).take(count).collect()
}

impl App {
    /// Puts a label on everything that can be clicked.
    pub(super) fn show_labels(&mut self, cx: &mut Context<Self>) {
        let mut found = self.areas.clickable.borrow().clone();
        let room = self.room().filter(|room| self.areas.chats.borrow().contains(room)).cloned();
        if let Some(room) = &room {
            found.extend(room.read(cx).clickable.borrow().iter().cloned());
            room.update(cx, |room, _| room.hold());
        }
        let names = names(found.len());
        let targets = names.into_iter().zip(found).map(|(name, (bounds, target))| (name, bounds, target));
        self.labels = Some(Labels { typed: String::new(), room, targets: targets.collect() });
    }

    /// Reads a letter of a label.
    pub(super) fn press_label(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut labels) = self.labels.take() else { return };
        labels.typed.push_str(key);
        if let Some((_, _, target)) = labels.targets.iter().find(|(name, ..)| *name == labels.typed) {
            match target.clone() {
                Target::Channel(place) => self.watch(place, window, cx),
                Target::Command(command) => self.do_now(command, window, cx),
                Target::Message(number) => self.in_room(cx, |room| room.pick(number)),
                Target::Link(address) => cx.open_url(&address),
            }
        } else if labels.targets.iter().any(|(name, ..)| name.starts_with(&labels.typed)) {
            self.labels = Some(labels);
            return;
        }
        labels.release(cx);
    }

    /// Takes the labels away.
    pub(super) fn hide_labels(&mut self, cx: &mut Context<Self>) {
        if let Some(labels) = self.labels.take() {
            labels.release(cx);
        }
    }

    pub(super) fn labels(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(labels) = &self.labels else { return Vec::new() };
        let left =
            labels.targets.iter().filter_map(|(name, bounds, _)| Some((name.strip_prefix(&labels.typed)?, bounds)));
        let labels = left.map(|(name, bounds)| {
            div()
                .absolute()
                .left((bounds.left() - ASIDE).max(px(0.0)))
                .top((bounds.top() - ABOVE).max(px(0.0)))
                .px(theme.scaled(4.0))
                .bg(theme.alert)
                .text_color(theme.panel)
                .text_size(theme.scaled(11.5))
                .line_height(theme.scaled(16.0))
                .rounded(theme.radius / 2.0)
                .font(theme.code_font.clone())
                .font_weight(FontWeight::BOLD)
                .child(name.to_uppercase())
        });
        let leave = cx.listener(|app, _: &MouseDownEvent, _, cx| {
            app.hide_labels(cx);
            cx.notify();
        });
        let ground = div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, leave);
        [ground].into_iter().chain(labels).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Render, TestAppContext, size};

    use super::*;
    use crate::app::trial::Trial;

    /// Two things that can be clicked, of which the second is cut off.
    struct Cut(Clickable);

    impl Render for Cut {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let thing = |place| {
                let area = clickable(&self.0, Target::Message(place));
                div().relative().flex_none().h(px(40.0)).child(area)
            };
            div().flex().flex_col().h(px(40.0)).overflow_hidden().children([thing(0), thing(1)])
        }
    }

    #[gpui::test]
    fn labels_go_away_when_the_window_changes(cx: &mut TestAppContext) {
        let mut trial = Trial::start("", &["ferry"], cx);
        trial.app(|app, _, cx| app.show_labels(cx));
        trial.pass(Duration::from_millis(20));
        assert!(trial.app(|app, _, _| app.labels.is_some()));
        trial.cx.simulate_resize(size(px(700.0), px(600.0)));
        trial.pass(Duration::from_millis(20));
        assert!(trial.app(|app, _, _| app.labels.is_none()), "they would stand in the wrong places");
    }

    #[gpui::test]
    fn only_what_shows_gets_a_label(cx: &mut TestAppContext) {
        let all = Clickable::default();
        cx.add_window(|_, _| Cut(all.clone()));
        cx.run_until_parked();
        assert!(!all.borrow().is_empty());
        assert!(all.borrow().iter().all(|(_, target)| matches!(target, Target::Message(0))), "{all:?}");
    }

    #[test]
    fn no_label_starts_another_one() {
        for count in [0, 3, 15, 16, 100] {
            let names = names(count);
            assert_eq!(names.len(), count);
            for name in &names {
                assert_eq!(names.iter().filter(|other| other.starts_with(name)).count(), 1);
            }
        }
    }
}
