//! The small parts that pages, boxes and panes are made of.

use gpui::{
    AnyElement, AnyView, App, AppContext, BoxShadow, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Stateful, Styled, Window, black, div, hsla, img, point, px, relative,
};
use gpui_component::input::{Input, InputState};

use crate::icons::{Icon, icon};
use crate::info::Info;
use crate::look::Look;
use crate::room::Images;

/// Text that says less than what is beside it.
pub fn small(look: &Look) -> Pixels {
    (look.size - px(1.0)).max(px(12.0))
}

/// A key as it is written on a keyboard.
fn cap(key: impl Into<SharedString>, look: &Look) -> Div {
    let size = (look.size - px(1.5)).max(px(11.0));
    div()
        .flex_none()
        .px(px(5.0))
        .font(look.code_font.clone())
        .text_size(size)
        .line_height(size * 1.48)
        .rounded(look.radius / 2.0)
        .child(key.into())
}

/// A key in a pane.
pub fn quiet_key(key: impl Into<SharedString>, look: &Look) -> Div {
    cap(key, look).text_color(look.dim).bg(look.picked)
}

/// A key in a box or on a page.
pub fn key(key: impl Into<SharedString>, look: &Look) -> Div {
    cap(key, look).text_color(look.text).bg(look.key)
}

/// A key and what it does.
pub fn tip(name: impl Into<SharedString>, does: impl Into<SharedString>, look: &Look) -> Div {
    div().flex().flex_none().items_center().gap(px(5.0)).child(key(name, look)).child(does.into())
}

/// Something that can be done here: its icon, what it is, and its key.
pub fn action(sign: Icon, typed: &'static str, does: &'static str, look: &Look) -> Stateful<Div> {
    div()
        .id(typed)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(|action| action.text_color(look.text))
        .child(icon(sign, look.size + px(2.0)))
        .child(does)
        .child(key(typed, look))
}

/// What something does and the key for it, beside the mouse.
struct Hint {
    does: SharedString,
    typed: SharedString,
}

impl Render for Hint {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = cx.global::<Look>();
        let hint = raised(look).font(look.font.clone()).flex().items_center().gap(px(8.0)).px(px(9.0)).py(px(4.0));
        hint.child(self.does.clone()).child(key(self.typed.clone(), look))
    }
}

/// Builds what shows beside the mouse when it rests on an icon.
pub fn hint(does: SharedString, typed: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let typed = SharedString::from(typed);
    move |_, cx| cx.new(|_| Hint { does: does.clone(), typed: typed.clone() }).into()
}

/// A row of keys along the lower side of a box or page.
pub fn tips(tips: impl IntoIterator<Item = AnyElement>, look: &Look) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_wrap()
        .gap_x(px(20.0))
        .gap_y(px(6.0))
        .px(px(18.0))
        .py(px(9.0))
        .text_color(look.dim)
        .border_t_1()
        .border_color(look.edge)
        .children(tips)
}

/// A box that lies over everything.
pub fn raised(look: &Look) -> Div {
    let shadow = BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.45),
        offset: point(px(0.0), px(14.0)),
        blur_radius: px(44.0),
        spread_radius: px(0.0),
        inset: false,
    };
    div()
        .bg(look.raised)
        .text_color(look.text)
        .text_size(look.size)
        .line_height(look.line_height)
        .border_1()
        .border_color(look.edge)
        .rounded(look.radius)
        .shadow(vec![shadow])
        .occlude()
}

/// Dims the window behind a box, and keeps the mouse away from it.
pub fn over_window() -> Div {
    div().absolute().inset_0().bg(black().opacity(0.5)).occlude()
}

/// A line in which something is typed.
pub fn field(look: &Look) -> Div {
    div()
        .px(px(10.0))
        .py(px(3.0))
        .bg(look.void)
        .text_color(look.text)
        .border_1()
        .border_color(look.edge)
        .rounded(look.radius)
}

/// The text of an input. An input has a height and a size of its own, which would push apart what is around it.
pub fn typed_text(input: &Entity<InputState>, size: Pixels, line_height: Pixels) -> Div {
    let input = Input::new(input).appearance(false).p_0().max_h(line_height).text_size(size).line_height(line_height);
    div().flex_1().min_w_0().child(input)
}

/// A field to search in. It has an input while the viewer types, and shows what was `wanted` before that.
pub fn search_field(input: Option<&Entity<InputState>>, wanted: &str, look: &Look) -> Div {
    let text = match input {
        Some(input) => typed_text(input, look.size, look.line_height),
        None if wanted.is_empty() => div().flex_1().text_color(look.faint).child("Search"),
        None => div().flex_1().min_w_0().truncate().child(SharedString::from(wanted.to_owned())),
    };
    let sign = div().text_color(look.dim).child(icon(Icon::Search, look.size));
    let field = field(look).flex().items_center().gap(px(8.0)).w(px(220.0)).cursor_pointer();
    field.child(sign).child(text).child(key("/", look))
}

/// The same text with a capital at its start.
pub fn capitalized(text: &str) -> SharedString {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect()).into()
}

/// A heading in the font of names.
pub fn heading(text: impl Into<SharedString>, size: f32, look: &Look) -> Div {
    let size = look.size * (size / 13.0);
    div().font(look.name_font.clone()).text_size(size).line_height(size * 1.3).child(text.into())
}

/// A bar that is filled up to a share of its length.
pub fn bar(share: f32, look: &Look) -> Div {
    let filled = div().h_full().w(relative(share.clamp(0.0, 1.0))).bg(look.current);
    div().h(px(5.0)).bg(look.faint).child(filled)
}

/// A switch. Where chats have frames, it is text.
pub fn switch(is_on: bool, look: &Look) -> Div {
    if look.is_framed {
        let color = if is_on { look.current } else { look.text };
        return div().flex_none().text_color(color).child(if is_on { "[x]" } else { "[ ]" });
    }
    let round = if look.radius > px(0.0) { px(9.0) } else { px(0.0) };
    let knob = div().size(px(12.0)).bg(look.panel).rounded(round);
    let switch = div().flex_none().flex().w(px(34.0)).h(px(18.0)).p(px(3.0)).rounded(round);
    let switch = switch.bg(if is_on { look.current } else { look.faint });
    if is_on { switch.justify_end().child(knob) } else { switch.child(knob) }
}

/// One of several things to choose from.
pub fn choice(text: impl Into<SharedString>, is_chosen: bool, look: &Look) -> Div {
    let choice = div().flex_none().px(px(10.0)).py(px(2.0)).rounded(look.radius).cursor_pointer().child(text.into());
    if is_chosen {
        choice.bg(look.current).text_color(look.on_current)
    } else {
        choice.bg(look.key).text_color(look.dim)
    }
}

/// A round dot, which marks a recording.
pub fn dot(look: &Look) -> Div {
    div().flex_none().size(px(7.0)).rounded_full().bg(look.recording)
}

/// A name in its font.
pub fn name(text: impl Into<SharedString>, look: &Look) -> Div {
    div().font(look.name_font.clone()).text_size(look.size + look.name_growth).child(text.into())
}

/// The picture of a channel, or its first letter while there is none.
pub fn face(info: Option<&Info>, name: &str, size: Pixels, look: &Look, cx: &App) -> AnyElement {
    let url = info.and_then(|info| info.face.as_ref());
    if let Some(image) = url.and_then(|url| cx.global::<Images>().0.get(url)) {
        return img(image.clone()).flex_none().size(size).rounded_full().into_any_element();
    }
    let letter = name.chars().next().unwrap_or(' ').to_uppercase().to_string();
    div()
        .flex_none()
        .size(size)
        .rounded_full()
        .bg(look.key)
        .text_color(look.dim)
        .text_size(size * 0.45)
        .font_weight(FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(letter)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{FontFallbacks, TestAppContext};

    use super::super::player::{Area, remember};
    use super::*;

    /// The same field at rest and while something is typed in it.
    struct Fields {
        input: Entity<InputState>,
        look: Look,
        areas: [Area; 2],
    }

    impl Render for Fields {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let look = &self.look;
            let [at_rest, typed_in] = &self.areas;
            let column = div().flex().flex_col().items_start().text_size(look.size).line_height(look.line_height);
            column
                .child(search_field(None, "", look).relative().child(remember(at_rest)))
                .child(search_field(Some(&self.input), "", look).relative().child(remember(typed_in)))
        }
    }

    #[gpui::test]
    fn a_field_keeps_its_size_when_it_is_typed_in(cx: &mut TestAppContext) {
        for text in [include_str!("../../files/looks/quiet.kdl"), include_str!("../../files/looks/paper.kdl")] {
            let look = Look::read(text, &FontFallbacks::from_fonts(Vec::new())).expect("a look that ships");
            cx.update(gpui_component::init);
            let areas: [Area; 2] = Default::default();
            let drawn = areas.clone();
            cx.add_window(|window, cx| Fields { input: cx.new(|cx| InputState::new(window, cx)), look, areas });
            cx.run_until_parked();
            let [at_rest, typed_in] = drawn.map(|area| area.get().size);
            assert!(at_rest.height > px(0.0));
            assert_eq!(at_rest, typed_in);
        }
    }
}
