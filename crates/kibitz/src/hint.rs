//! What shows beside the mouse when it rests on something.

use std::sync::Arc;

use gpui::{
    AnyView, App, AppContext, Context, Image, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
};

use crate::moving::Moving;
use crate::theme::Theme;

struct Hint {
    image: Option<Arc<Image>>,
    title: SharedString,
    /// Where the image comes from, or the key for what the title says.
    note: Option<SharedString>,
}

impl Render for Hint {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>();
        let note = self.note.clone().map(|note| div().text_color(theme.dim).child(note));
        let words = div().flex().items_center().gap(theme.scaled(10.0)).child(self.title.clone()).children(note);
        let frame = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme.scaled(6.0))
            .px(theme.scaled(10.0))
            .py(theme.scaled(5.0))
            .bg(theme.raised)
            .text_color(theme.text)
            .font(theme.font.clone())
            .text_size(theme.size)
            .line_height(theme.line_height)
            .border_1()
            .border_color(theme.edge)
            .rounded(theme.radius);
        let height = theme.scaled(56.0);
        frame.children(self.image.clone().map(|image| Moving { image, height, most_width: None })).child(words)
    }
}

/// Says what something does.
pub fn with_name(does: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    show(None, does, None)
}

/// Says what something does and which key does it too.
pub fn with_key(does: SharedString, key: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    show(None, does, Some(key.into()))
}

/// Shows an image in large, with its name and where it comes from.
pub fn with_image(
    image: Arc<Image>,
    name: SharedString,
    from: Option<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    show(Some(image), name, from)
}

fn show(
    image: Option<Arc<Image>>,
    title: SharedString,
    note: Option<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| cx.new(|_| Hint { image: image.clone(), title: title.clone(), note: note.clone() }).into()
}
