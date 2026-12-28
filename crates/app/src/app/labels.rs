//! Labels on everything that can be clicked. Typing one clicks it.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    Pixels, Styled, Window, canvas, div, px,
};

use super::App;
use crate::keys::Command;
use crate::theme::Theme;

/// The letters of labels, those under the fingers first.
const LETTERS: &str = "asdfghjklweruio";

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
    canvas(move |bounds, _, _| all.borrow_mut().push((bounds, target)), |_, (), _, _| ()).absolute().inset_0()
}

/// The labels that show.
pub struct Labels {
    typed: String,
    targets: Vec<(String, Bounds<Pixels>, Target)>,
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
        if let Some(room) = self.room() {
            found.extend(room.read(cx).clickable.borrow().iter().cloned());
        }
        let names = names(found.len());
        let targets = names.into_iter().zip(found).map(|(name, (bounds, target))| (name, bounds, target));
        self.labels = Some(Labels { typed: String::new(), targets: targets.collect() });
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
        }
    }

    pub(super) fn labels(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(labels) = &self.labels else { return Vec::new() };
        let left =
            labels.targets.iter().filter_map(|(name, bounds, _)| Some((name.strip_prefix(&labels.typed)?, bounds)));
        let labels = left.map(|(name, bounds)| {
            div()
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .px(px(4.0))
                .bg(theme.alert)
                .text_color(theme.panel)
                .text_size(px(11.5))
                .line_height(px(16.0))
                .rounded(theme.radius / 2.0)
                .font(theme.code_font.clone())
                .font_weight(FontWeight::BOLD)
                .child(name.to_uppercase())
        });
        let leave = cx.listener(|app, _: &MouseDownEvent, _, cx| {
            app.labels = None;
            cx.notify();
        });
        let ground = div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, leave);
        [ground].into_iter().chain(labels).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
